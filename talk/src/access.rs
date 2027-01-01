//! Dedicated loopback listener. Remote use is opt-in and only via private HTTPS Serve.
use std::io::Read;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::process::Command;

/// The launcher supplies the dedicated shelf for each route. Never accept a URL
/// from a card, the browser or the model as a frame origin.
pub fn asset_origin(key: &str, talk: &str) -> Option<String> {
    let value = std::env::var(key).ok()?;
    let url = reqwest::Url::parse(&value).ok()?;
    let local = talk.starts_with("http://");
    let valid = if local {
        url.scheme() == "http" && url.host_str() == Some("127.0.0.1")
    } else {
        url.scheme() == "https"
    };
    (valid && url.origin().ascii_serialization() == value && value != talk).then_some(value)
}

pub fn nonce() -> Result<String> {
    let mut bytes = [0; 24];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub async fn discover(talk: u16, aeon: u16) -> Result<(String, Option<String>)> {
    let result = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("tailscale").args(["serve", "status", "--json"]).kill_on_drop(true).output(),
    )
    .await
    .context("tailscale serve status timed out")??;
    ensure!(result.status.success(), "Check tailscale serve status and try again.");
    let status = serde_json::from_slice(&result.stdout)?;
    ensure!(private(&status), "Disable Funnel before opening Talk remotely.");
    let origin = route(&status, talk).context("Set up a dedicated HTTPS Serve port for Talk")?;
    Ok((origin, route(&status, aeon)))
}

fn private(status: &Value) -> bool {
    match status {
        Value::Object(map) => map.iter().all(|(key, value)| {
            if key == "AllowFunnel" {
                value.as_object().is_some_and(|routes| routes.values().all(|route| route == false))
            } else {
                private(value)
            }
        }),
        Value::Array(list) => list.iter().all(private),
        _ => true,
    }
}

fn route(status: &Value, local: u16) -> Option<String> {
    let mut routes = status["Web"].as_object()?.iter().filter_map(|(authority, config)| {
        let (host, port) = authority.rsplit_once(':')?;
        let handlers = &config["Handlers"];
        if !host.ends_with(".ts.net")
            || !host.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
            || port.parse::<u16>().is_err()
            || status["TCP"][port]["HTTPS"] != true
            || handlers.as_object()?.len() != 1
            || handlers["/"]["Proxy"] != format!("http://127.0.0.1:{local}")
        {
            return None;
        }
        Some(format!("https://{}", if port == "443" { host } else { authority }))
    });
    let first = routes.next()?;
    routes.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn https_and_no_public_or_shared_routes() {
        let mut s = json!({"TCP":{"443":{"HTTPS":true}},"Web":{"a.example.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:7422"}}}}});
        assert!(private(&s));
        assert_eq!(route(&s, 7422).as_deref(), Some("https://a.example.ts.net"));
        assert!(route(&s, 7420).is_none());
        s["Foreground"] = json!({"session":{"AllowFunnel":{"site":true}}});
        assert!(!private(&s));
        s["Web"]["a.example.ts.net:443"]["Handlers"]["/other"] = json!({});
        assert!(route(&s, 7422).is_none());
    }
}
