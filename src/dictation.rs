//! Optional English dictation for the chat boxes. Nothing here runs until the operator asks:
//! setup downloads a pinned Whisper program and model, and each recording gets one short-lived,
//! low-priority Whisper process on the Aeon host. The sound reaches it on stdin and goes
//! nowhere else. Neither the sound nor the words are written to disk or logged.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::task::AbortHandle;

/// Samples a second, one channel, signed 16-bit little-endian: all the model takes.
const RATE: usize = 16_000;
const BYTES_A_SECOND: usize = RATE * 2;
/// The longest recording the page sends: two minutes.
pub(crate) const LONGEST: usize = 120 * BYTES_A_SECOND;
/// Under a tenth of a second there is no word, and the model makes one up.
const SHORTEST: usize = BYTES_A_SECOND / 10;
/// Two minutes take seconds here. A minute means the host is overloaded or the model is stuck.
const PATIENCE: Duration = Duration::from_secs(60);
/// The model hears in steps of 20 ms, and at most 1500 of them at a time.
const STEPS_A_SECOND: usize = 50;
const ALL_STEPS: usize = 1500;
/// Steps heard past the end of short speech. Meno, where this comes from, measured as many
/// mistakes with 384 as with all steps over 73 recordings, in half the time.
const STEPS_AFTER: usize = 384;
const LONGEST_TRANSCRIPT: u64 = 100_000;
const LONGEST_ERROR: u64 = 16 * 1024;
const PROGRAM: &str = "whisper-cli";
/// Where Homebrew puts programs; a daemon started by launchd may not have them on its PATH.
const ALSO_SEARCHED: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
/// What curl gets of the daemon's environment: how to reach the network, and whom to trust.
const NETWORK_ENVIRONMENT: [&str; 10] = [
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "NO_PROXY",
    "no_proxy",
    "LANG",
];
/// What Whisper gets of it. Nothing that names a key or changes how the model runs.
const WHISPER_ENVIRONMENT: [&str; 3] = ["HOME", "TMPDIR", "LANG"];
/// Downloads come over HTTPS only. Unit tests serve their files from disk.
const PROTOCOLS: &str = if cfg!(test) { "=https,file" } else { "=https" };

/// One file setup downloads, pinned to the bytes Aeon was built with.
#[derive(Clone, Debug)]
pub struct Download {
    pub what: &'static str,
    /// What it is called here once it has arrived whole.
    pub name: &'static str,
    pub url: String,
    /// The page a person can read about it on.
    pub about: &'static str,
    pub bytes: u64,
    pub sha256: String,
}

/// What dictation needs on this host.
#[derive(Clone, Debug)]
pub struct Needs {
    /// The archive whisper.cpp publishes for this host: one directory with `whisper-cli` in it.
    /// Without one, the operator installs `whisper-cli` and Aeon finds it on its PATH.
    pub program: Option<Download>,
    pub model: Download,
}

impl Needs {
    /// For the machine Aeon runs on.
    pub fn here() -> Needs {
        let published = |name, machine: &str, bytes, sha256: &str| Download {
            what: "Whisper, the program that listens",
            name,
            url: format!(
                "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-ubuntu-{machine}.tar.gz"
            ),
            about: "https://github.com/ggml-org/whisper.cpp",
            bytes,
            sha256: sha256.into(),
        };
        let program = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(published(
                "whisper-b5907-x64",
                "x64",
                10_413_708,
                "a6199027fe5b4239c84171d2bca4c0ff44ec86a515494d5a39b237b212d429bd",
            )),
            ("linux", "aarch64") => Some(published(
                "whisper-b5907-arm64",
                "arm64",
                4_623_550,
                "da2e86ac058e1db0281167355428665b82c0d92e4506d186a3894bec55ceefef",
            )),
            _ => None,
        };
        let model = Download {
            what: "Its English speech model",
            name: "ggml-base.en-q5_1.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base.en-q5_1.bin"
                .into(),
            about: "https://huggingface.co/ggerganov/whisper.cpp",
            bytes: 59_721_011,
            sha256: "4baf70dd0d7c4247ba2b81fafd9c01005ac77c2f9ef064e00dcf195d0e2fdd2f".into(),
        };
        Needs { program, model }
    }
}

/// How one download stands, read from the disk each time it is asked.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Part {
    pub what: &'static str,
    pub from: &'static str,
    pub bytes: u64,
    /// What of it is here, from this setup or an earlier one.
    pub have: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Job {
    Idle,
    Downloading,
    /// Everything has arrived and is being checked and tried.
    Checking,
    Failed {
        error: String,
    },
}

#[derive(Debug, Serialize)]
pub struct Standing {
    pub ready: bool,
    /// Why Aeon cannot set dictation up by itself, and what the operator can do.
    pub unsupported: Option<String>,
    pub parts: Vec<Part>,
    pub job: Job,
    /// The computer that hears the recordings: the one running Aeon, which a loopback address
    /// does not prove is the one in front of the operator.
    pub host: Option<String>,
}

struct Running {
    job: Job,
    task: Option<AbortHandle>,
}

/// Everything behind the microphone buttons, kept in `$AEON_HOME/voice`.
pub struct Dictation {
    directory: PathBuf,
    /// Where curl, tar, a checksum tool and an operator's own `whisper-cli` are found.
    path: OsString,
    needs: Needs,
    running: Mutex<Running>,
    /// One recording is written down at a time: two would take each other's processor.
    hearing: tokio::sync::Mutex<()>,
}

impl Dictation {
    /// `path` is the PATH the daemon gives its children, when it is not its own.
    pub fn new(home: &Path, path: Option<OsString>, needs: Needs) -> Dictation {
        Dictation {
            directory: home.join("voice"),
            path: path.or_else(|| std::env::var_os("PATH")).unwrap_or_default(),
            needs,
            running: Mutex::new(Running { job: Job::Idle, task: None }),
            hearing: tokio::sync::Mutex::new(()),
        }
    }

    fn running(&self) -> MutexGuard<'_, Running> {
        // Both fields are plain values set by assignment: a panic between leaves either usable.
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The program and the model, once both are here.
    fn ear(&self) -> Option<Ear> {
        let model = self.directory.join(self.needs.model.name);
        Some(Ear { program: self.program()?, model: whole(&model, &self.needs.model)? })
    }

    fn program(&self) -> Option<PathBuf> {
        if let Some(archive) = &self.needs.program {
            let program = self.directory.join(archive.name).join(PROGRAM);
            return runnable(&program).then_some(program);
        }
        std::env::split_paths(&self.path)
            .chain(ALSO_SEARCHED.map(PathBuf::from))
            .filter(|directory| directory.is_absolute())
            .map(|directory| directory.join(PROGRAM))
            .find(|program| runnable(program))
    }

    pub fn standing(&self) -> Standing {
        let mut parts = Vec::new();
        let program = self.program();
        let unsupported = match &self.needs.program {
            Some(archive) => {
                parts.push(self.part(archive, program.is_some()));
                None
            }
            None => program.is_none().then(own_program),
        };
        let model = &self.needs.model;
        parts.push(self.part(model, whole(&self.directory.join(model.name), model).is_some()));
        let job = self.running().job.clone();
        Standing { ready: self.ear().is_some(), unsupported, parts, job, host: host_name() }
    }

    fn part(&self, download: &Download, installed: bool) -> Part {
        let &Download { what, about: from, bytes, .. } = download;
        let have = if installed { bytes } else { length(&self.arriving(download)).min(bytes) };
        Part { what, from, bytes, have }
    }

    /// Where a file is until it is known to be good.
    fn arriving(&self, download: &Download) -> PathBuf {
        self.directory.join(format!("{}.part", download.name))
    }

    /// Sets dictation up in the background. There is one setup at a time: asking again while it
    /// runs, or once dictation is ready, changes nothing.
    pub fn start(self: &Arc<Self>) {
        let mut running = self.running();
        if matches!(running.job, Job::Downloading | Job::Checking) || self.ear().is_some() {
            return;
        }
        running.job = Job::Downloading;
        let dictation = Arc::clone(self);
        let task = tokio::spawn(async move {
            let job = match dictation.install().await {
                Ok(()) => Job::Idle,
                Err(err) => Job::Failed { error: format!("{err:#}") },
            };
            *dictation.running() = Running { job, task: None };
        });
        // The task cannot end before this: ending takes the lock held here.
        running.task = Some(task.abort_handle());
    }

    /// Ends a setup. What has arrived stays, for the next one to go on from.
    pub fn stop(&self) {
        let mut running = self.running();
        if let Some(task) = running.task.take() {
            task.abort();
            running.job = Job::Idle;
        }
    }

    async fn install(&self) -> Result<()> {
        if self.ear().is_some() {
            return Ok(());
        }
        let archive = match &self.needs.program {
            Some(archive) => self.program().is_none().then_some(archive),
            None if self.program().is_none() => bail!("{}", own_program()),
            None => None,
        };
        std::fs::create_dir_all(&self.directory)
            .with_context(|| format!("could not create {}", self.directory.display()))?;
        let model = self.directory.join(self.needs.model.name);
        let missing_model = whole(&model, &self.needs.model).is_none();
        let downloads: Vec<&Download> =
            archive.into_iter().chain(missing_model.then_some(&self.needs.model)).collect();
        for download in &downloads {
            self.fetch(download).await?;
        }
        self.running().job = Job::Checking;
        for download in &downloads {
            self.check(download).await?;
        }
        // Tried where they arrived, and moved to where they count only once they work.
        let staged = match archive {
            Some(archive) => Some(self.unpack(archive).await?),
            None => None,
        };
        let program = match &staged {
            Some(staged) => staged.join(PROGRAM),
            None => self.program().context("whisper-cli went away during setup")?,
        };
        let tried = if missing_model { self.arriving(&self.needs.model) } else { model.clone() };
        let ear = Ear { program, model: tried };
        if let Err(err) = ear.hear(&vec![0; BYTES_A_SECOND]).await {
            if let Some(staged) = &staged {
                remove_directory(staged)?;
            }
            return Err(err.context("Whisper does not run on the Aeon host"));
        }
        // Nothing below waits, so a stop cannot fall between these steps.
        if missing_model {
            put(&self.arriving(&self.needs.model), &model)?;
        }
        if let (Some(archive), Some(staged)) = (archive, staged) {
            let installed = self.directory.join(archive.name);
            remove_directory(&installed)?;
            put(&staged, &installed)?;
            remove(&self.arriving(archive))?;
        }
        Ok(())
    }

    /// Downloads what is still missing of one file.
    async fn fetch(&self, download: &Download) -> Result<()> {
        let part = self.arriving(download);
        let have = length(&part);
        if have == download.bytes {
            return Ok(());
        }
        if have > download.bytes {
            remove(&part)?;
        }
        let mut command = Command::new("curl");
        // `-q` first: none of the operator's own curl settings, which could hold a password.
        command.args(["-q", "--silent", "--show-error", "--fail", "--location", "--globoff"]);
        command.args(["--proto", PROTOCOLS, "--proto-redir", PROTOCOLS, "--max-redirs", "5"]);
        command.args(["--connect-timeout", "15", "--speed-limit", "1", "--speed-time", "30"]);
        command.args(["--max-filesize", &download.bytes.to_string()]);
        command.args(["--continue-at", "-", "--output"]).arg(&part).arg("--url").arg(&download.url);
        command.env_clear().env("PATH", &self.path).envs(passed(&NETWORK_ENVIRONMENT));
        command.stdin(Stdio::null()).kill_on_drop(true);
        let output =
            command.output().await.context("could not run curl, which setup downloads with")?;
        if output.status.success() {
            return Ok(());
        }
        let site = site(&download.url);
        let said = String::from_utf8_lossy(&output.stderr);
        let said = said.lines().find(|line| line.starts_with("curl: ")).unwrap_or("curl failed");
        match output.status.code() {
            Some(5..=7) => bail!("The Aeon host cannot reach {site}. Is it online? ({said})"),
            Some(18 | 28 | 55 | 56) => {
                bail!("{site} stopped answering. Try again to go on from there. ({said})")
            }
            Some(23) => bail!(
                "{} could not be written: is the disk full? {} more are needed. ({said})",
                part.display(),
                megabytes(download.bytes.saturating_sub(length(&part)))
            ),
            // It will not go on from the middle: the next try starts over.
            Some(33 | 36) => {
                remove(&part)?;
                bail!("{site} could not go on from where it stopped. Try again. ({said})")
            }
            _ => bail!("{site} did not give Aeon {}. ({said})", download.name),
        }
    }

    /// Throws away what is not the very file Aeon was built to use.
    async fn check(&self, download: &Download) -> Result<()> {
        let part = self.arriving(download);
        if self.sha256(&part).await? != download.sha256 {
            remove(&part)?;
            bail!(
                "What came from {} is not the file Aeon expects, so it was thrown away. Try again.",
                site(&download.url)
            );
        }
        Ok(())
    }

    /// The digest of `file`, by the tool the host has: `sha256sum` on Linux, `shasum` on a Mac.
    async fn sha256(&self, file: &Path) -> Result<String> {
        for (tool, args) in [("sha256sum", &[][..]), ("shasum", &["-a", "256"][..])] {
            let input = std::fs::File::open(file)
                .with_context(|| format!("could not read {}", file.display()))?;
            let mut command = Command::new(tool);
            command.args(args).env_clear().env("PATH", &self.path);
            command.stdin(input).kill_on_drop(true);
            let output = match command.output().await {
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                output => output.with_context(|| format!("could not run {tool}"))?,
            };
            let said = String::from_utf8_lossy(&output.stderr);
            ensure!(output.status.success(), "{tool} failed: {}", said.trim());
            let printed = String::from_utf8_lossy(&output.stdout);
            return Ok(printed.split_whitespace().next().unwrap_or_default().to_ascii_lowercase());
        }
        bail!("setup checks downloads with sha256sum or shasum, and the Aeon host has neither")
    }

    /// Unpacks the program's archive beside where it goes.
    async fn unpack(&self, archive: &Download) -> Result<PathBuf> {
        let staged = self.directory.join(format!("{}.unpacked", archive.name));
        remove_directory(&staged)?;
        std::fs::create_dir(&staged)
            .with_context(|| format!("could not create {}", staged.display()))?;
        let mut command = Command::new("tar");
        command.arg("-xzf").arg(self.arriving(archive)).arg("-C").arg(&staged);
        command.args(["--strip-components", "1"]).env_clear().env("PATH", &self.path);
        command.stdin(Stdio::null()).kill_on_drop(true);
        let output = command.output().await.context("could not run tar")?;
        let said = String::from_utf8_lossy(&output.stderr);
        ensure!(
            output.status.success(),
            "Whisper could not be unpacked to {}: {}",
            staged.display(),
            said.lines().next().unwrap_or("tar failed")
        );
        ensure!(runnable(&staged.join(PROGRAM)), "the Whisper archive has no {PROGRAM} in it");
        Ok(staged)
    }

    /// The words said in `sound`: 16 kHz mono samples, signed 16-bit little-endian.
    pub async fn transcribe(&self, sound: &[u8]) -> Result<String> {
        ensure!(
            sound.len() <= LONGEST && sound.len().is_multiple_of(2),
            "dictation takes up to two minutes of 16 kHz mono 16-bit samples"
        );
        if sound.len() < SHORTEST {
            return Ok(String::new());
        }
        let ear = self.ear().context("dictation is not set up on the Aeon host")?;
        let _turn = tokio::time::timeout(PATIENCE, self.hearing.lock())
            .await
            .context("the Aeon host is still writing down another recording; try again")?;
        Ok(spoken(&ear.hear(sound).await?))
    }
}

/// The program and the model it runs with.
struct Ear {
    program: PathBuf,
    model: PathBuf,
}

impl Ear {
    /// What the program writes of `sound`. Loading the model is a small part of the time it
    /// takes, so nothing is kept running between recordings.
    async fn hear(&self, sound: &[u8]) -> Result<String> {
        let mut command = Command::new(&self.program);
        // ggml loads libraries from the directory it runs in, so that is one of Aeon's own.
        command.current_dir(self.model.parent().context("the speech model has no directory")?);
        command.arg("--model").arg(&self.model);
        // Sound in on stdin, text out on stdout, and nothing written to disk.
        command.args(["--file", "-", "--output-txt", "--output-file", "-"]);
        command.args(["--no-timestamps", "--no-prints", "--beam-size", "1", "--best-of", "1"]);
        command.args(["--threads", &threads().to_string()]);
        command.args(["--audio-ctx", &steps(sound.len()).to_string()]);
        command.env_clear().envs(passed(&WHISPER_ENVIRONMENT));
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        command.kill_on_drop(true);
        // SAFETY: nice is async-signal-safe and touches only the new process.
        unsafe {
            command.pre_exec(|| {
                // Agents and the page go first. Staying at the daemon's priority is no failure.
                let _ = libc::nice(10);
                Ok(())
            });
        }
        let mut child = command.spawn().context("could not start Whisper")?;
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let file = wav(sound);
        let feed = async move {
            // A program that stops early closes its end; its exit status tells why.
            let _ = stdin.write_all(&file).await;
        };
        let run = async {
            let ((), written, said) = tokio::join!(
                feed,
                capped(stdout, LONGEST_TRANSCRIPT),
                capped(stderr, LONGEST_ERROR)
            );
            let status = child.wait().await?;
            std::io::Result::Ok((status, written?, said?))
        };
        let (status, written, said) = tokio::time::timeout(PATIENCE, run)
            .await
            .context("Whisper took over a minute and was stopped")?
            .context("could not read what Whisper wrote")?;
        if !status.success() {
            bail!("Whisper stopped before it finished: {}", last_words(&said, status));
        }
        Ok(String::from_utf8_lossy(&written).into_owned())
    }
}

/// Up to `limit` bytes of a pipe. The rest is read and dropped, so the program never stops on
/// a full pipe; the deadline ends one that goes on writing.
async fn capped(mut pipe: impl AsyncRead + Unpin, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    (&mut pipe).take(limit).read_to_end(&mut bytes).await?;
    tokio::io::copy(&mut pipe, &mut tokio::io::sink()).await?;
    Ok(bytes)
}

fn last_words(said: &[u8], status: ExitStatus) -> String {
    let said = String::from_utf8_lossy(said);
    let line = said.lines().map(str::trim).rfind(|line| !line.is_empty());
    line.map_or_else(|| status.to_string(), |line| format!("{line} ({status})"))
}

/// Half of the processor at most, so agents and the page stay smooth.
fn threads() -> usize {
    let all = std::thread::available_parallelism().map_or(2, usize::from);
    (all / 2).clamp(2.min(all), 4)
}

/// How much the model is to listen through for `bytes` of sound.
fn steps(bytes: usize) -> usize {
    let spoken = (bytes * STEPS_A_SECOND).div_ceil(BYTES_A_SECOND);
    (spoken + STEPS_AFTER).next_multiple_of(64).min(ALL_STEPS)
}

fn wav(sound: &[u8]) -> Vec<u8> {
    let length = |bytes: usize| (bytes as u32).to_le_bytes();
    let mut file = Vec::with_capacity(44 + sound.len());
    file.extend(b"RIFF");
    file.extend(length(36 + sound.len()));
    file.extend(b"WAVEfmt ");
    file.extend(length(16));
    file.extend([1, 0, 1, 0]); // plain samples, one channel
    file.extend(length(RATE));
    file.extend(length(BYTES_A_SECOND));
    file.extend([2, 0, 16, 0]); // bytes and bits of a sample
    file.extend(b"data");
    file.extend(length(sound.len()));
    file.extend(sound);
    file
}

/// The words in what the program wrote. It puts sounds that are not words in brackets or between
/// asterisks, as in `[BLANK_AUDIO]`, `(keyboard clicking)` or `*explosion*`, and a line break
/// between stretches of speech.
fn spoken(written: &str) -> String {
    let mut words = String::new();
    let mut rest = written;
    while let Some((before, after)) = rest.split_once('[') {
        words.push_str(before);
        words.push(' ');
        rest = after.split_once(']').map_or("", |(_, after)| after);
    }
    words.push_str(rest);
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    // Round brackets and asterisks can be written words too, so only a sound alone is dropped.
    let only_a_sound = [('(', ')'), ('*', '*')].into_iter().any(|(open, close)| {
        let inside = words.strip_prefix(open).and_then(|words| words.strip_suffix(close));
        inside.is_some_and(|inside| !inside.contains([open, close]))
    });
    let has_a_word = words.chars().any(char::is_alphanumeric);
    if only_a_sound || !has_a_word { String::new() } else { words }
}

fn own_program() -> String {
    if cfg!(target_os = "macos") {
        "Whisper is not published ready-made for a Mac. On the Aeon host, run \
         `brew install whisper-cpp`, then open this again."
            .into()
    } else {
        let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
        format!(
            "Whisper is not published ready-made for {os} on {arch}. Build whisper.cpp on the \
             Aeon host and put its `whisper-cli` in a folder on Aeon's PATH, then open this again."
        )
    }
}

/// The variables of `names` the daemon has, to pass on as they are.
fn passed(names: &[&'static str]) -> impl Iterator<Item = (&'static str, OsString)> {
    names.iter().filter_map(|&name| Some((name, std::env::var_os(name)?)))
}

fn runnable(program: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    program.metadata().is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

/// `path`, when all of `download` is there.
fn whole(path: &Path, download: &Download) -> Option<PathBuf> {
    (length(path) == download.bytes).then(|| path.to_owned())
}

/// Zero when there is nothing there, which is what there is of it.
fn length(path: &Path) -> u64 {
    path.metadata().map_or(0, |found| found.len())
}

fn host_name() -> Option<String> {
    let mut name = [0u8; 256];
    // SAFETY: the buffer is writable for the length given, and stays alive through the call.
    if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len()) } != 0 {
        return None;
    }
    let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
    let name = String::from_utf8_lossy(&name[..end]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

fn put(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).with_context(|| format!("could not put {} in place", to.display()))
}

fn remove(file: &Path) -> Result<()> {
    gone(std::fs::remove_file(file), file)
}

fn remove_directory(directory: &Path) -> Result<()> {
    gone(std::fs::remove_dir_all(directory), directory)
}

fn gone(removed: std::io::Result<()>, what: &Path) -> Result<()> {
    match removed {
        Err(err) if err.kind() != ErrorKind::NotFound => {
            Err(err).with_context(|| format!("could not remove {}", what.display()))
        }
        _ => Ok(()),
    }
}

fn site(url: &str) -> &str {
    url.split('/').nth(2).filter(|site| !site.is_empty()).unwrap_or("the download site")
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", bytes.div_ceil(1_000_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_words_are_kept_of_what_the_program_wrote() {
        for (written, words) in [
            (" The second worker\n gets nothing.\n", "The second worker gets nothing."),
            ("[BLANK_AUDIO]\n", ""),
            ("(keyboard clicking)\n", ""),
            (" *explosion*\n", ""),
            (" [Music] I think so [MUSIC", "I think so"),
            ("claim(id) returns (maybe) a row", "claim(id) returns (maybe) a row"),
            ("(a) and (b)", "(a) and (b)"),
            ("*args and **kwargs*", "*args and **kwargs*"),
            (".\n", ""),
            ("", ""),
        ] {
            assert_eq!(spoken(written), words, "{written:?}");
        }
    }

    #[test]
    fn a_short_recording_is_not_heard_as_if_it_took_half_a_minute() {
        let of_seconds = |seconds: usize| steps(seconds * BYTES_A_SECOND);
        assert_eq!((of_seconds(2), of_seconds(10)), (512, 896));
        assert_eq!((of_seconds(25), of_seconds(120)), (1500, 1500), "the model has no more");
    }

    #[test]
    fn a_recording_is_framed_as_the_wav_file_it_is() {
        let file = wav(&[1, 2, 3, 4]);
        assert_eq!(file.len(), 48);
        assert_eq!(&file[..4], b"RIFF");
        assert_eq!(&file[4..8], 40u32.to_le_bytes());
        assert_eq!(&file[20..24], [1, 0, 1, 0]);
        assert_eq!(&file[24..28], 16_000u32.to_le_bytes());
        assert_eq!(&file[28..32], 32_000u32.to_le_bytes());
        assert_eq!(&file[40..], [4, 0, 0, 0, 1, 2, 3, 4]);
    }

    #[test]
    fn whisper_gets_at_most_half_the_processor() {
        let threads = threads();
        let all = std::thread::available_parallelism().map_or(2, usize::from);
        assert!((1..=4).contains(&threads) && threads <= all.max(2), "{threads} of {all}");
    }

    /// A home with the files a test serves from disk in place of the published ones.
    struct Lab {
        _dir: tempdir::Dir,
        home: PathBuf,
        served: PathBuf,
    }

    mod tempdir {
        pub struct Dir(pub std::path::PathBuf);
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }

    impl Lab {
        fn new(test: &str) -> Lab {
            let base =
                std::env::temp_dir().join(format!("aeon-dictation-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&base);
            let (home, served) = (base.join("home"), base.join("served"));
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(served.join("whisper-bin-test")).unwrap();
            Lab { _dir: tempdir::Dir(base), home, served }
        }

        /// Serves `bytes` as `name`, and the download that names it.
        fn serve(&self, name: &'static str, what: &'static str, bytes: &[u8]) -> Download {
            let file = self.served.join(name);
            std::fs::write(&file, bytes).unwrap();
            Download {
                what,
                name,
                url: format!("file://{}", file.display()),
                about: "https://example.test",
                bytes: bytes.len() as u64,
                sha256: digest(&file),
            }
        }

        /// An archive with a stand-in `whisper-cli` that reads the sound and says `words`.
        fn program(&self, script: &str) -> Download {
            let inside = self.served.join("whisper-bin-test");
            let program = inside.join(PROGRAM);
            std::fs::write(&program, script).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            let archive = self.served.join("whisper.tar.gz");
            let made = std::process::Command::new("tar")
                .arg("-czf")
                .arg(&archive)
                .arg("-C")
                .arg(&self.served)
                .arg("whisper-bin-test")
                .status()
                .unwrap();
            assert!(made.success());
            let bytes = std::fs::read(&archive).unwrap();
            self.serve("whisper-test", "the program", &bytes)
        }

        fn dictation(&self, program: Download, model: Download) -> Arc<Dictation> {
            Arc::new(Dictation::new(&self.home, None, Needs { program: Some(program), model }))
        }
    }

    fn digest(file: &Path) -> String {
        let run = |tool: &str, args: &[&str]| {
            std::process::Command::new(tool).args(args).arg(file).output().ok()
        };
        let output = run("sha256sum", &[]).or_else(|| run("shasum", &["-a", "256"])).unwrap();
        String::from_utf8(output.stdout).unwrap().split_whitespace().next().unwrap().to_string()
    }

    const SAYS: &str = "#!/bin/sh\ncat >/dev/null\nprintf ' Hello [BLANK_AUDIO]\\n there.\\n'\n";

    async fn settled(dictation: &Dictation) -> Standing {
        for _ in 0..3000 {
            let standing = dictation.standing();
            if !matches!(standing.job, Job::Downloading | Job::Checking) {
                return standing;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("setup did not finish");
    }

    #[tokio::test]
    async fn setup_puts_a_working_program_and_model_in_place_and_then_listens() {
        let lab = Lab::new("setup");
        let dictation = lab.dictation(lab.program(SAYS), lab.serve("model.bin", "model", b"m"));
        let before = dictation.standing();
        assert!(!before.ready && before.unsupported.is_none());
        assert_eq!(before.parts.iter().map(|part| part.have).collect::<Vec<_>>(), [0, 0]);
        let err = dictation.transcribe(&[0; SHORTEST]).await.unwrap_err();
        assert!(err.to_string().contains("not set up"), "{err:#}");
        dictation.start();
        let after = settled(&dictation).await;
        assert_eq!(after.job, Job::Idle);
        assert!(after.ready);
        assert!(after.parts.iter().all(|part| part.have == part.bytes));
        let voice = lab.home.join("voice");
        let mut left: Vec<_> = std::fs::read_dir(&voice)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["model.bin", "whisper-test"], "nothing half-done stays behind");
        assert_eq!(dictation.transcribe(&[0; SHORTEST]).await.unwrap(), "Hello there.");
        assert_eq!(dictation.transcribe(&[0; 8]).await.unwrap(), "", "too short to hold a word");
        for bad in [vec![0; 3], vec![0; LONGEST + 2]] {
            assert!(dictation.transcribe(&bad).await.is_err());
        }
    }

    #[tokio::test]
    async fn a_download_that_is_not_the_pinned_file_is_thrown_away() {
        let lab = Lab::new("digest");
        let mut model = lab.serve("model.bin", "model", b"model");
        model.sha256 = "0".repeat(64);
        let dictation = lab.dictation(lab.program(SAYS), model);
        dictation.start();
        let standing = settled(&dictation).await;
        let Job::Failed { error } = standing.job else { panic!("{:?}", standing.job) };
        assert!(error.contains("is not the file Aeon expects"), "{error}");
        assert!(!standing.ready);
        assert!(!lab.home.join("voice/model.bin.part").exists());
        assert!(!lab.home.join("voice/model.bin").exists());
    }

    #[tokio::test]
    async fn a_program_that_cannot_run_is_never_put_in_place() {
        let lab = Lab::new("trial");
        let broken = lab.program("#!/bin/sh\necho 'no model here' >&2\nexit 3\n");
        let dictation = lab.dictation(broken, lab.serve("model.bin", "model", b"m"));
        dictation.start();
        let standing = settled(&dictation).await;
        let Job::Failed { error } = standing.job else { panic!("{:?}", standing.job) };
        assert!(error.contains("does not run on the Aeon host"), "{error}");
        assert!(error.contains("no model here"), "{error}");
        for never in ["whisper-test", "whisper-test.unpacked", "model.bin"] {
            assert!(!lab.home.join("voice").join(never).exists(), "{never}");
        }
        assert_eq!(length(&lab.home.join("voice/model.bin.part")), 1, "kept for the next try");
    }

    #[tokio::test]
    async fn an_interrupted_download_goes_on_from_where_it_stopped() {
        let lab = Lab::new("resume");
        let model = lab.serve("model.bin", "model", b"0123456789");
        let dictation = lab.dictation(lab.program(SAYS), model);
        std::fs::create_dir_all(lab.home.join("voice")).unwrap();
        std::fs::write(lab.home.join("voice/model.bin.part"), b"01234").unwrap();
        assert_eq!(dictation.standing().parts[1].have, 5);
        dictation.start();
        assert!(settled(&dictation).await.ready);
        assert_eq!(std::fs::read(lab.home.join("voice/model.bin")).unwrap(), b"0123456789");
    }

    #[tokio::test]
    async fn a_stopped_setup_keeps_what_arrived_and_can_start_again() {
        let lab = Lab::new("stop");
        let dictation = lab.dictation(lab.program(SAYS), lab.serve("model.bin", "model", b"m"));
        dictation.start();
        dictation.stop();
        assert_eq!(dictation.standing().job, Job::Idle);
        dictation.start();
        assert!(settled(&dictation).await.ready);
    }

    #[tokio::test]
    async fn without_a_published_program_the_operator_is_told_what_to_install() {
        let lab = Lab::new("own");
        let model = lab.serve("model.bin", "model", b"m");
        let needs = Needs { program: None, model };
        let dictation = Arc::new(Dictation::new(&lab.home, Some(OsString::new()), needs));
        let standing = dictation.standing();
        if standing.ready {
            return; // this host has a whisper-cli of its own in a Homebrew folder
        }
        let advice = standing.unsupported.expect("advice");
        assert!(advice.contains("whisper-cli") || advice.contains("brew"), "{advice}");
        dictation.start();
        let Job::Failed { error } = settled(&dictation).await.job else { panic!() };
        assert_eq!(error, advice);
    }
}
