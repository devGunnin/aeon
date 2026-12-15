//! End to end: an image in the operator's message, from the upload to the orchestrator's turn.

mod common;

use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use aeon::model::Delivery;
use common::*;
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The start of a PNG: as much as its size takes to read.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend([8, 2, 0, 0, 0]);
    bytes
}

/// A form field's name, its file name or "", and its content.
type Field<'a> = (&'a str, &'a str, &'a [u8]);

/// Posts `fields` as a form; the status and JSON body.
async fn upload(addr: SocketAddr, headers: &str, fields: &[Field<'_>]) -> (u16, Value) {
    let mut body = Vec::new();
    for (field, file, content) in fields {
        let file = if file.is_empty() { String::new() } else { format!("; filename=\"{file}\"") };
        let head =
            format!("--XX\r\nContent-Disposition: form-data; name=\"{field}\"{file}\r\n\r\n");
        body.extend(head.as_bytes());
        body.extend(*content);
        body.extend(b"\r\n");
    }
    body.extend(b"--XX--\r\n");
    let head = format!(
        "POST /api/chat/images HTTP/1.1\r\nHost: {addr}\r\n{headers}Connection: close\r\n\
         Content-Type: multipart/form-data; boundary=XX\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&body).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").expect("an HTTP response");
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap_or_else(|_| panic!("{head}\n{body}")))
}

async fn get(addr: SocketAddr, path: &str) -> (u16, String) {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let text = String::from_utf8_lossy(&response).to_ascii_lowercase();
    (text.split_whitespace().nth(1).unwrap().parse().unwrap(), text)
}

fn stored(home: &Path) -> Vec<String> {
    let Ok(files) = fs::read_dir(home.join("chat")) else { return Vec::new() };
    let mut names: Vec<_> =
        files.map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
async fn attached_images_reach_the_turn_and_survive_a_restart() {
    let world = World::new("chat-images", Delivery::Local);
    let daemon = world.start().await;
    let (before, after) = (png(40, 30), png(3000, 2000));
    let (status, body) = upload(
        daemon.addr,
        "",
        &[
            ("text", "", b" SAY: they differ "),
            ("image", "before.png", &before),
            ("image", "after <b>.png", &after),
            ("preview", "preview", &png(1280, 853)),
        ],
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let message = &body["messages"][0];
    let images = message["images"].as_array().unwrap();
    assert_eq!((message["text"].as_str(), images.len()), (Some("SAY: they differ"), 2));
    assert_eq!((&images[0]["width"], &images[0]["preview"]), (&40.into(), &Value::Null));
    assert_eq!((&images[1]["name"], &images[1]["size"]), (&"after <b>.png".into(), &29.into()));
    assert!(!body.to_string().contains("IHDR"), "the record holds no bytes");

    // Each image is a mention of its own file, in the message's place in the prompt.
    let prompt =
        wait_for("the orchestrator's turn", || world.orchestrator_prompts().into_iter().next())
            .await;
    let home = world.home.canonicalize().unwrap();
    for (index, (image, bytes)) in images.iter().zip([&before, &after]).enumerate() {
        let path = home.join(image["src"].as_str().unwrap());
        let start = format!("[image {} of 2, ", index + 1);
        let line = prompt.lines().find(|line| line.starts_with(&start)).expect(&prompt);
        assert!(line.contains(&format!(" @\"{}\"]", path.display())), "{line}");
        assert_eq!(&fs::read(&path).unwrap(), bytes, "the original, unchanged");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(prompt.find("SAY: they differ").unwrap() < prompt.find("[image 1 of 2").unwrap());

    // The event a reconnecting client replays carries them, and so does a new daemon.
    let (_, events) = http(daemon.addr, "GET", "/api/events?after=0&limit=1000", None).await;
    let event =
        events["events"].as_array().unwrap().iter().find(|e| e["data"]["images"].is_array());
    assert_eq!(event.expect("a chat event")["data"], *message);
    daemon.stop().await.unwrap();
    let daemon = world.start().await;
    let (_, chat) = http(daemon.addr, "GET", "/api/chat", None).await;
    assert_eq!(chat["messages"][0], *message);
    assert!(chat["messages"][1].get("images").is_none(), "{chat}");
    let (status, head) =
        get(daemon.asset_addr, &format!("/{}", images[1]["src"].as_str().unwrap())).await;
    assert_eq!(status, 200);
    for wanted in ["content-type: image/png", "immutable", "nosniff", "sandbox; default-src 'none'"]
    {
        assert!(head.contains(wanted), "{wanted}: {head}");
    }

    // A lost file costs its picture and nothing else.
    fs::remove_dir_all(world.home.join("chat")).unwrap();
    assert_eq!(http(daemon.addr, "GET", "/api/chat", None).await.1["messages"][0], *message);
    assert_eq!(
        get(daemon.asset_addr, &format!("/{}", images[0]["src"].as_str().unwrap())).await.0,
        404
    );
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_cannot_be_kept_is_refused_whole() {
    let world = World::new("chat-images-refused", Delivery::Local);
    let daemon = world.start().await;
    let image = png(4, 4);
    let mut large = png(4, 4);
    large.resize(20_000_001, 0);
    let many = vec![("image", "a.png", image.as_slice()); 9];
    let endless = vec![b'T'; 2_000_001];
    let cases: [(&[Field], &str); 9] = [
        (
            &[("image", "ok.png", &image), ("image", "x.svg", b"<svg/>")],
            "“x.svg” was refused: only PNG, JPEG, WebP and GIF",
        ),
        (
            &[("image", "scan.png", &large)],
            "“scan.png” is too large: an image can have up to 20 MB",
        ),
        (&[("image", "a.png", &image), ("preview", "p", b"<html>")], "the preview of “a.png”"),
        (&[("preview", "p", &image)], "a preview comes after its image"),
        (&[("text", "", b"hello")], "the message has no image"),
        (&[("text", "", b"/calm on"), ("image", "a.png", &image)], "/calm takes no images"),
        (&[("file", "a.png", &image)], "unknown form field `file`"),
        (&many, "a message takes up to 8 images"),
        (
            &[("text", "", &endless), ("image", "a.png", &image)],
            "the text is too long: beside images it can have up to 2 MB",
        ),
    ];
    for (fields, why) in cases {
        let (status, body) = upload(daemon.addr, "", fields).await;
        assert_eq!(status, 400, "{why}: {body}");
        assert!(body["error"].as_str().unwrap().starts_with(why), "{why}: {body}");
    }
    let (status, body) =
        upload(daemon.addr, "Origin: https://evil.example\r\n", &[("image", "a.png", &image)])
            .await;
    assert_eq!(status, 403, "{body}");
    let own = format!("Origin: http://{}\r\n", daemon.asset_addr);
    assert_eq!(upload(daemon.addr, &own, &[("image", "a.png", &image)]).await.0, 403);

    // A home that cannot take the files: the operator is told, and no message claims them.
    fs::write(world.home.join("chat"), "in the way").unwrap();
    let (status, body) = upload(daemon.addr, "", &[("image", "a.png", &image)]).await;
    assert_eq!(status, 400, "{body}");
    assert!(body["error"].as_str().unwrap().starts_with("could not create"), "{body}");
    let (_, chat) = http(daemon.addr, "GET", "/api/chat", None).await;
    assert_eq!(chat["messages"].as_array().unwrap().len(), 0, "{chat}");
    assert_eq!(stored(&world.home), Vec::<String>::new());

    fs::remove_file(world.home.join("chat")).unwrap();
    let longest = &endless[1..];
    let (status, body) =
        upload(daemon.addr, "", &[("text", "", longest), ("image", "a.png", &image)]).await;
    assert_eq!(status, 200, "two million bytes are allowed");
    assert_eq!(body["messages"][0]["text"].as_str().unwrap().len(), longest.len());
    daemon.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_stored_images_are_served() {
    let world = World::new("chat-images-paths", Delivery::Local);
    let daemon = world.start().await;
    let (_, body) = upload(daemon.addr, "", &[("image", "../../../escape.html", &png(4, 4))]).await;
    let src = body["messages"][0]["images"][0]["src"].as_str().unwrap().to_owned();
    assert_eq!(
        stored(&world.home),
        [src.strip_prefix("chat/").unwrap()],
        "its own name, its own place"
    );
    let chat = world.home.join("chat");
    symlink(world.home.join("aeon.db"), chat.join("link.png")).unwrap();
    fs::write(chat.join(".hidden.png"), png(4, 4)).unwrap();
    for path in [
        "/chat/link.png",
        "/chat/.hidden.png",
        "/chat/../aeon.db",
        "/chat/%2e%2e/aeon.db",
        "/chat/..%2faeon.db",
        "/chat/%2fetc%2fpasswd",
        "/chat/a%00.png",
        "/chat//aeon.db",
        "/Chat/a.png",
    ] {
        assert_eq!(get(daemon.asset_addr, path).await.0, 404, "{path}");
    }
    assert_eq!(get(daemon.asset_addr, &format!("/{src}")).await.0, 200);
    assert_eq!(get(daemon.addr, &format!("/{src}")).await.0, 404, "never from the app's origin");
    daemon.stop().await.unwrap();
}
