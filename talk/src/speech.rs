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
const STALL: Duration = Duration::from_secs(60);
const INFERENCE: Duration = Duration::from_secs(180);
const MAX_TEXT: usize = 4096;
const MAX_WAV: usize = 32 * 1024 * 1024;

pub struct Speech {
    mode: Mode,
    home: PathBuf,
    idle: Arc<Mutex<Option<Worker>>>,
    download: std::sync::Mutex<Option<(u64, u64)>>,
}

#[derive(Clone, Copy)]
pub enum Mode {
    Hear,
    Speak,
}

impl Speech {
    pub fn new(home: &Path, mode: Mode) -> Self {
        Self { mode, home: home.into(), idle: Arc::default(), download: Default::default() }
    }

    pub fn progress(&self) -> Option<(u64, u64)> {
        *self.download.lock().unwrap()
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
                let mut worker = Worker::start(&self.home, self.mode)?;
                Setup(self).wait(&mut worker.output, STALL).await?;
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

// Progress belongs to a single startup, including when its caller is cancelled.
struct Setup<'a>(&'a Speech);

impl Drop for Setup<'_> {
    fn drop(&mut self) {
        *self.0.download.lock().unwrap() = None;
    }
}

impl Setup<'_> {
    async fn wait(self, output: &mut (impl AsyncReadExt + Unpin), stall: Duration) -> Result<()> {
        loop {
            match timeout(stall, reply(output)).await.context(
                "Local speech setup stalled. Check network access and free cache space, then retry",
            )?? {
                Reply::Progress(done, total) => {
                    *self.0.download.lock().unwrap() = (total > 0).then_some((done, total));
                }
                Reply::Ready => return Ok(()),
                Reply::Data(_) => bail!("Unexpected speech reply"),
            }
        }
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
    fn start(home: &Path, mode: Mode) -> Result<Self> {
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
        Ok(Self { child, input, output, expires: Instant::now() })
    }

    async fn convert(&mut self, data: &[u8]) -> Result<Vec<u8>> {
        self.input.write_u32(data.len() as u32).await?;
        self.input.write_all(data).await?;
        self.input.flush().await?;
        match reply(&mut self.output).await? {
            Reply::Data(data) => Ok(data),
            _ => bail!("Unexpected speech reply"),
        }
    }
}

enum Reply {
    Progress(u64, u64),
    Ready,
    Data(Vec<u8>),
}

async fn reply(output: &mut (impl AsyncReadExt + Unpin)) -> Result<Reply> {
    let tag = output.read_u8().await.context(
        "Speech worker stopped before replying. Check the local Python runtime and available memory",
    )?;
    let size = output.read_u32().await? as usize;
    match (tag, size) {
        (b'R', 0) => Ok(Reply::Ready),
        (b'P', 16) => {
            let done = output.read_u64().await?;
            let total = output.read_u64().await?;
            ensure!(done <= total, "Invalid speech download size");
            Ok(Reply::Progress(done, total))
        }
        (b'E', 0..=4096) | (b'W', 0..=MAX_WAV) => {
            let mut data = vec![0; size];
            output.read_exact(&mut data).await.context("Incomplete speech reply")?;
            if tag == b'E' {
                bail!("Local speech: {}", String::from_utf8_lossy(&data));
            }
            Ok(Reply::Data(data))
        }
        _ => bail!("Invalid speech worker response"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_downloads() {
        let result = std::process::Command::new("python3")
            .args(["-I", "-S", "-B", "tests/test_speech.py"])
            .status()
            .unwrap();
        assert!(result.success());
    }

    #[tokio::test]
    async fn progress_extends_setup_until_the_worker_stalls() {
        let speech = Speech::new(Path::new("."), Mode::Hear);
        let (mut worker, mut output) = tokio::io::duplex(128);
        let stall = Duration::from_millis(200);
        let feed = async {
            for done in 1..=3 {
                worker.write_all(b"P\0\0\0\x10").await.unwrap();
                worker.write_u64(done).await.unwrap();
                worker.write_u64(10).await.unwrap();
                tokio::time::sleep(stall / 2).await;
                assert_eq!(speech.progress(), Some((done, 10)));
            }
            worker.write_all(b"R\0\0\0\0").await.unwrap();
        };
        let (ready, ()) = tokio::join!(Setup(&speech).wait(&mut output, stall), feed);
        ready.unwrap();
        assert_eq!(speech.progress(), None);

        worker.write_all(b"P\0\0\0\x10").await.unwrap();
        worker.write_u64(1).await.unwrap();
        worker.write_u64(10).await.unwrap();
        let error = Setup(&speech).wait(&mut output, stall).await.unwrap_err();
        assert!(error.to_string().contains("stalled"));
        assert_eq!(speech.progress(), None);
    }
}
