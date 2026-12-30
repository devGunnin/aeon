//! Read existing private Serve routes for the app and its companion listeners.
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use tokio::process::Command;

use crate::origin::AllowedOrigin;

pub(super) async fn discover(app: u16, assets: u16) -> Result<(AllowedOrigin, AllowedOrigin)> {
    origins(&status().await?, app, assets)
}

// The standalone Talk executable recognizes only numeric loopback targets.
pub(super) async fn talk(app: u16, talk: u16) -> Result<(AllowedOrigin, AllowedOrigin)> {
    routes(&status().await?, app, talk, false)
}

async fn status() -> Result<Value> {
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new("tailscale").args(["serve", "status", "--json"]).kill_on_drop(true).output(),
    )
    .await
    .context("tailscale serve status timed out")?
    .context("could not run tailscale serve status")?;
    ensure!(
        output.status.success(),
        "tailscale serve status failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

// Foreground sessions can have their own AllowFunnel maps.
fn private(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().all(|(key, entry)| {
            if key == "AllowFunnel" {
                entry.as_object().is_some_and(|routes| routes.values().all(|v| v == false))
            } else {
                private(entry)
            }
        }),
        Value::Array(list) => list.iter().all(private),
        _ => true,
    }
}

fn origins(status: &Value, app: u16, assets: u16) -> Result<(AllowedOrigin, AllowedOrigin)> {
    routes(status, app, assets, true)
}

fn routes(
    status: &Value,
    app: u16,
    other: u16,
    localhost_ok: bool,
) -> Result<(AllowedOrigin, AllowedOrigin)> {
    ensure!(private(status), "refusing Tailscale discovery with Funnel enabled");
    let web = status["Web"].as_object().context("no Tailscale Serve web routes")?;
    let route = |local: u16| -> Result<AllowedOrigin> {
        let target = format!("http://127.0.0.1:{local}");
        let localhost = format!("http://localhost:{local}");
        let mut matches = web.iter().filter(|(_, site)| {
            let proxy = &site["Handlers"]["/"]["Proxy"];
            proxy == &target || proxy == &localhost
        });
        let (authority, site) =
            matches.next().with_context(|| format!("no Tailscale Serve root proxy to {target}"))?;
        ensure!(matches.next().is_none(), "multiple Tailscale Serve routes to {target}");
        ensure!(localhost_ok || site["Handlers"]["/"]["Proxy"] == target, "use {target} for Talk");
        let (host, port) = authority.rsplit_once(':').context("expected a Serve host and port")?;
        ensure!(
            host.ends_with(".ts.net")
                && status["TCP"][port]["HTTPS"] == true
                && site["Handlers"].as_object().is_some_and(|handlers| handlers.len() == 1),
            "expected a dedicated HTTPS Serve route to {target}"
        );
        let origin = if port == "443" { host } else { authority };
        AllowedOrigin::parse(&format!("https://{origin}"))
    };
    let app = route(app)?;
    let other = route(other)?;
    ensure!(
        app.host_name() == other.host_name() && !app.is_same(&other),
        "expected separate HTTPS ports on one Tailscale host"
    );
    Ok((app, other))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_dedicated_private_routes_to_the_bound_ports() {
        let status = json!({
            "TCP": {"443": {"HTTPS":true}, "10000":{"HTTPS":true}},
            "Web": {
                "aeon.example.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:7430"}}},
                "aeon.example.ts.net:10000":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:17430"}}}
            }
        });
        let resolve = |s: &Value| origins(s, 7430, 17430);
        let (app, assets) = resolve(&status).unwrap();
        assert_eq!(app.to_string(), "https://aeon.example.ts.net");
        assert_eq!(assets.to_string(), "https://aeon.example.ts.net:10000");
        assert!(origins(&status, 7430, 30001).is_err());
        assert!(origins(&status, 7430, 7430).is_err());
        for (pointer, value) in [
            ("/TCP/10000/HTTPS", json!(false)),
            (
                "/Web/aeon.example.ts.net:10000/Handlers",
                json!({"/files":{"Proxy":"http://127.0.0.1:17430"}}),
            ),
        ] {
            let mut invalid = status.clone();
            *invalid.pointer_mut(pointer).unwrap() = value;
            assert!(resolve(&invalid).is_err());
        }
        let mut duplicate = status.clone();
        duplicate["Web"]["aeon.example.ts.net:443"]["Handlers"]["/"]["Proxy"] =
            json!("http://localhost:7430");
        assert!(resolve(&duplicate).is_ok());
        assert!(routes(&duplicate, 7430, 17430, false).is_err());
        duplicate["TCP"]["8443"] = json!({"HTTPS":true});
        duplicate["Web"]["aeon.example.ts.net:8443"] =
            status["Web"]["aeon.example.ts.net:443"].clone();
        assert!(resolve(&duplicate).is_err());
        let mut public = status;
        public["AllowFunnel"] = json!({"aeon.example.ts.net:443":true});
        assert!(resolve(&public).is_err());
        public["AllowFunnel"] = json!({});
        public["Foreground"] =
            json!({"session":{"AllowFunnel":{"aeon.example.ts.net:10000":true}}});
        assert!(resolve(&public).is_err());
    }
}
