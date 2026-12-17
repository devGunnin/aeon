//! End to end: voice dictation through the API. It stands idle until it is set up, then takes
//! one recording and answers with its words, keeping no sound. Only the operator may set it up
//! or send a recording; an agent may read how it stands.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use aeon::model::Delivery;
use common::*;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const SAMPLES_A_SECOND: usize = 16_000;
const ONE_SECOND: usize = 2 * SAMPLES_A_SECOND;
const MODEL: &str = "ggml-base.en-q5_1.bin";
const MODEL_BYTES: u64 = 59_721_011;
const LONGEST: usize = 120 * ONE_SECOND;

/// Where the daemon looks for the Whisper it set up itself, or on its PATH where none is
/// published for this computer.
fn program_directory(world: &World) -> PathBuf {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        world.home.join("voice/whisper-b5907-x64")
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        world.home.join("voice/whisper-b5907-arm64")
    } else {
        world.bin.clone()
    }
}

/// A Whisper that writes down what it was asked and given, and says the same words each time.
fn fake_whisper(world: &World) -> PathBuf {
    let log = world.root.join("whisper-log");
    fs::create_dir_all(&log).unwrap();
    let directory = program_directory(world);
    fs::create_dir_all(&directory).unwrap();
    let body = format!(
        "#!/bin/sh\nlog='{}'\nprintf '%s\\n' \"$*\" >> \"$log/args\"\n/usr/bin/env > \"$log/env\"\n\
         /bin/cat > \"$log/heard.wav\"\nprintf ' Hello [BLANK_AUDIO]\\n there.\\n'\n",
        log.display()
    );
    let program = directory.join("whisper-cli");
    fs::write(&program, body).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    // As long as the real model, and as empty: the fake reads none of it.
    let model = fs::File::create(world.home.join("voice").join(MODEL)).unwrap();
    model.set_len(MODEL_BYTES).unwrap();
    log
}

fn runs(log: &Path) -> usize {
    fs::read_to_string(log.join("args")).map_or(0, |args| args.lines().count())
}

/// A recording, sent as the browser sends it. With `send_body` false only the head goes, which
/// is all a daemon that refuses it by its length reads.
async fn post_sound(
    addr: SocketAddr,
    content_type: &str,
    length: usize,
    send_body: bool,
) -> (u16, Value) {
    let head = format!(
        "POST /api/dictation/transcribe HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\
         Content-Type: {content_type}\r\nContent-Length: {length}\r\n\r\n"
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    if send_body {
        // A soft tone, so that it is not silence.
        let sound: Vec<u8> =
            (0..length / 2).flat_map(|at| (((at % 40) as i16 - 20) * 300).to_le_bytes()).collect();
        stream.write_all(&sound).await.unwrap();
        if length % 2 == 1 {
            stream.write_all(&[0]).await.unwrap();
        }
    }
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let response = String::from_utf8_lossy(&response);
    let (head, body) = response.split_once("\r\n\r\n").expect("an HTTP response");
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or(Value::String(body.into())))
}

fn error(reply: &Value) -> &str {
    reply["error"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn dictation_stands_idle_until_set_up_then_writes_a_recording_down() {
    let world = World::new("dictation-api", Delivery::Local);
    let daemon = world.start().await;
    let addr = daemon.addr;

    let (status, standing) = http(addr, "GET", "/api/dictation", None).await;
    assert_eq!(status, 200, "{standing}");
    assert_eq!(standing["ready"], false, "{standing}");
    assert_eq!(standing["job"]["status"], "idle", "{standing}");
    assert!(standing["host"].as_str().is_some_and(|host| !host.is_empty()), "{standing}");
    let parts = standing["parts"].as_array().unwrap();
    assert!(
        parts.iter().all(|part| part["have"] == 0),
        "nothing is downloaded by itself: {standing}"
    );
    assert!(parts.iter().any(|part| part["bytes"] == MODEL_BYTES), "{standing}");
    assert!(!world.home.join("voice").exists(), "asking how it stands creates nothing");

    let (status, reply) = post_sound(addr, "application/octet-stream", ONE_SECOND, true).await;
    assert_eq!(status, 400, "{reply}");
    assert!(error(&reply).contains("not set up"), "{reply}");
    let (status, reply) = post_sound(addr, "application/json", ONE_SECOND, true).await;
    assert_eq!(status, 400, "{reply}");
    assert!(error(&reply).contains("application/octet-stream"), "{reply}");
    let (status, reply) = post_sound(addr, "application/octet-stream", ONE_SECOND + 1, true).await;
    assert_eq!(status, 400, "half a sample is no recording: {reply}");
    let (status, reply) = post_sound(addr, "application/octet-stream", LONGEST + 2, false).await;
    assert_eq!(status, 413, "more than two minutes is refused by its length: {reply}");

    let log = fake_whisper(&world);
    let (_, standing) = http(addr, "GET", "/api/dictation", None).await;
    assert_eq!(standing["ready"], true, "{standing}");
    assert!(standing["parts"].as_array().unwrap().iter().all(|part| part["have"] == part["bytes"]));

    let (status, reply) = post_sound(addr, "application/octet-stream", ONE_SECOND, true).await;
    assert_eq!(status, 200, "{reply}");
    assert_eq!(reply["text"], "Hello there.", "what Whisper adds about the sound is left out");
    let args = fs::read_to_string(log.join("args")).unwrap();
    for wanted in
        ["--file -", "--output-txt", "--output-file -", "--no-timestamps", "--audio-ctx 448"]
    {
        assert!(args.contains(wanted), "{wanted} in {args}");
    }
    assert!(args.contains(&format!("--model {}", world.home.join("voice").join(MODEL).display())));
    let heard = fs::read(log.join("heard.wav")).unwrap();
    assert_eq!(heard.len(), 44 + ONE_SECOND, "the recording goes in whole, as a WAV file");
    assert_eq!((&heard[..4], &heard[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
    assert_eq!(u32::from_le_bytes(heard[24..28].try_into().unwrap()), 16_000);
    let environment = fs::read_to_string(log.join("env")).unwrap();
    if std::env::var_os("CARGO_MANIFEST_DIR").is_some() {
        assert!(
            !environment.contains("CARGO_"),
            "Whisper gets none of Aeon's environment: {environment}"
        );
    }

    let (status, reply) = post_sound(addr, "application/octet-stream", 1000, true).await;
    assert_eq!((status, &reply["text"]), (200, &Value::from("")), "{reply}");
    assert_eq!(runs(&log), 1, "a click too short to be speech is not written down");

    let mut kept: Vec<_> = fs::read_dir(world.home.join("voice"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    kept.sort();
    let mut expected = vec![MODEL.to_string()];
    if program_directory(&world).starts_with(world.home.join("voice")) {
        expected.push(program_directory(&world).file_name().unwrap().to_str().unwrap().into());
        expected.sort();
    }
    assert_eq!(kept, expected, "no recording is kept");

    let (status, standing) = http(addr, "DELETE", "/api/dictation/setup", None).await;
    assert_eq!((status, &standing["job"]["status"]), (200, &Value::from("idle")));
    assert_eq!(standing["ready"], true, "stopping a setup that is not running keeps what is there");
    daemon.stop().await.unwrap();
}

/// Runs `script` in bash as a process an agent started, with the daemon's port as `$1`.
#[cfg(target_os = "linux")]
async fn as_agent(home: &Path, port: u16, script: &str) -> String {
    let output = tokio::process::Command::new("bash")
        .args(["-c", script, "bash", &port.to_string()])
        .env("AEON_AGENT", "orchestrator")
        .env("AEON_HOME", home)
        .output()
        .await
        .unwrap();
    assert!(output.status.success());
    String::from_utf8_lossy(&[output.stdout, output.stderr].concat()).into_owned()
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_agent_can_neither_set_dictation_up_nor_send_it_a_recording() {
    let world = World::new("dictation-agent", Delivery::Local);
    let daemon = world.start().await;
    let port = daemon.addr.port();
    let log = fake_whisper(&world);
    let request = |head: &str| {
        format!(
            r#"exec 3<>"/dev/tcp/127.0.0.1/$1"
            printf '{head}' >&3
            cat <&3"#
        )
    };
    let sound = "POST /api/dictation/transcribe HTTP/1.1\\r\\nHost: localhost\\r\\nConnection: close\\r\\n\
                 Content-Type: application/octet-stream\\r\\nContent-Length: 4\\r\\n\\r\\n\\0\\0\\0\\0";
    let setup = "POST /api/dictation/setup HTTP/1.1\\r\\nHost: localhost\\r\\nConnection: close\\r\\n\
                 Content-Length: 0\\r\\n\\r\\n";
    let stop = "DELETE /api/dictation/setup HTTP/1.1\\r\\nHost: localhost\\r\\nConnection: close\\r\\n\\r\\n";
    for head in [sound, setup, stop] {
        let answer = as_agent(&world.home, port, &request(head)).await;
        assert!(answer.starts_with("HTTP/1.1 403"), "{head}: {answer}");
        assert!(answer.contains("only the operator does this"), "{answer}");
    }
    assert_eq!(runs(&log), 0, "nothing was written down for an agent");

    let read =
        "GET /api/dictation HTTP/1.1\\r\\nHost: localhost\\r\\nConnection: close\\r\\n\\r\\n";
    let answer = as_agent(&world.home, port, &request(read)).await;
    assert!(answer.starts_with("HTTP/1.1 200") && answer.contains("\"ready\":true"), "{answer}");
    daemon.stop().await.unwrap();
}
