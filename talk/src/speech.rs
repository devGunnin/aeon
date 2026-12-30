//! One lazy process per model. Requests are serialized per model so that
//! synthesis never queues in front of recognition when the Captain cuts in.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep_until, timeout};

const WORKER: &str = include_str!("speech.py");
const WARM: Duration = Duration::from_secs(90);
const SETUP: Duration = Duration::from_secs(600);
const INFERENCE: Duration = Duration::from_secs(180);
const MAX_TEXT: usize = 4096;
const MAX_WAV: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub struct Speech {
    mode: Mode,
    home: PathBuf,
    idle: Arc<Mutex<Option<Worker>>>,
}

#[derive(Clone, Copy)]
pub enum Mode {
    Hear,
    Speak,
}

impl Speech {
    pub fn new(home: &Path, mode: Mode) -> Self {
        Self { mode, home: home.into(), idle: Arc::default() }
    }

    pub async fn prepare(&self) -> Result<()> {
        self.request(None).await?;
        Ok(())
    }

    pub async fn speak(&self, text: &str) -> Result<Vec<u8>> {
        let text = text.trim();
        ensure!(!text.is_empty(), "Kokoro needs some text to speak");
        ensure!(
            text.len() <= MAX_TEXT,
            "Split the text into utterances of at most {MAX_TEXT} UTF-8 bytes"
        );
        self.request(Some(text.as_bytes())).await
    }

    pub async fn transcribe(&self, pcm: &[u8]) -> Result<String> {
        ensure!(pcm.len().is_multiple_of(2), "Talk received an incomplete 16-bit audio sample");
        ensure!(pcm.len() <= 120 * 32000, "Talk accepts up to two minutes of audio per utterance");
        if pcm.len() < 3200 || pcm.iter().all(|&byte| byte == 0) {
            return Ok(String::new());
        }
        Ok(String::from_utf8(self.request(Some(pcm)).await?)?)
    }

    async fn request(&self, data: Option<&[u8]>) -> Result<Vec<u8>> {
        // Hold the lock through the exchange. A cancelled waiter owns nothing. Once
        // active, the future owns the child, so cancellation discards any partial frame.
        let mut slot = self.idle.lock().await;
        if let Some(worker) = slot.as_mut()
            && worker.child.try_wait()?.is_some()
        {
            slot.take();
        }
        let mut worker = match slot.take() {
            Some(worker) => worker,
            None => {
                let worker = timeout(SETUP, Worker::start(&self.home, self.mode)).await.context(
                    "Local speech setup timed out. Check network access and free cache space, then retry",
                )??;
                tokio::spawn(unload_idle(Arc::downgrade(&self.idle), worker.child.id()));
                worker
            }
        };
        let output = match data {
            Some(input) => timeout(INFERENCE, worker.convert(input))
                .await
                .context("Local speech timed out. Retry with a shorter utterance")??,
            None => vec![],
        };
        worker.expires = Instant::now() + WARM;
        *slot = Some(worker);
        Ok(output)
    }
}

async fn unload_idle(slot: Weak<Mutex<Option<Worker>>>, pid: Option<u32>) {
    let mut expires = Instant::now() + WARM;
    loop {
        sleep_until(expires).await;
        let Some(slot) = slot.upgrade() else { return };
        let mut slot = slot.lock().await;
        let Some(worker) = slot.as_ref() else { return };
        if worker.child.id() != pid {
            return;
        }
        expires = worker.expires;
        if expires <= Instant::now() {
            slot.take();
            return;
        }
    }
}

struct Worker {
    child: Child,
    input: ChildStdin,
    output: ChildStdout,
    expires: Instant,
}

impl Worker {
    async fn start(home: &Path, mode: Mode) -> Result<Self> {
        let mut cmd = Command::new("python3");
        cmd.args(["-I", "-S", "-u", "-B", "-c", WORKER]).arg(home).arg(match mode {
            Mode::Hear => "hear",
            Mode::Speak => "speak",
        });
        cmd.env_clear();
        for name in [
            "PATH",
            "HOME",
            "LANG",
            "TMPDIR",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "HTTPS_PROXY",
            "https_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        for name in ["OPENBLAS_NUM_THREADS", "OMP_NUM_THREADS", "MKL_NUM_THREADS"] {
            cmd.env(name, "1");
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("Could not start speech. Check that python3 is on the Talk server's PATH")?;
        let input = child.stdin.take().context("Could not open speech stdin")?;
        let output = child.stdout.take().context("Could not open speech stdout")?;
        let mut worker = Self { child, input, output, expires: Instant::now() };
        worker.reply(b'R').await?;
        Ok(worker)
    }

    async fn convert(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        self.input.write_u32(data.len() as u32).await?;
        self.input.write_all(data).await?;
        self.input.flush().await?;
        self.reply(b'W').await
    }

    async fn reply(&mut self, expected: u8) -> Result<Vec<u8>> {
        let tag = self.output.read_u8().await.context(
            "Speech worker stopped before replying. Check the local Python runtime and available memory",
        )?;
        let size = self.output.read_u32().await? as usize;
        ensure!(
            matches!((tag, size), (b'E', 0..=4096) | (b'R', 0) | (b'W', 0..=MAX_WAV)),
            "Invalid speech worker response"
        );
        let mut data = vec![0; size];
        self.output.read_exact(&mut data).await.context("Incomplete speech reply")?;
        if tag == b'E' {
            bail!("Local speech: {}", String::from_utf8_lossy(&data));
        }
        ensure!(tag == expected, "Unexpected speech reply");
        Ok(data)
    }
}
