//! The private link lives only as long as the copy of aeon-talk we started.
//! Never ask a process that happens to be listening on the port for a link.
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use super::{Ctx, tailscale};

pub(crate) struct Launcher {
    pub(crate) app_port: u16,
    running: Mutex<Option<Running>>,
}

struct Running {
    child: Child,
    pairing: String,
    remote: Option<String>,
}

const INSTALL: &str =
    "Install Talk on the Aeon computer with the installer’s --talk option, then tap Talk again.";

impl Launcher {
    pub(super) fn new(app_port: u16) -> Self {
        Self { app_port, running: Mutex::default() }
    }

    pub(crate) async fn open(&self, ctx: &Ctx, phone: Option<String>) -> Result<String, String> {
        let port = self.app_port.checked_add(2).ok_or("Choose an Aeon port below 65534.")?;
        let pc = format!("http://127.0.0.1:{port}");
        // Re-read Serve on every phone tap, even when Talk is already up.
        // On a PC start, enable both routes so a phone can join later.
        let mut running = self.running.lock().await;
        if phone.is_none()
            && let Some(talk) = running.as_mut()
            && talk.alive()
        {
            return Ok(format!("{pc}/#{}", talk.pairing));
        }
        let remote = if !ctx.allow_origins.is_empty()
            && let Ok((app, talk)) = tailscale::talk(self.app_port, port).await
            && ctx.allow_origins.iter().any(|allowed| allowed.is_same(&app))
            && phone.as_ref().is_none_or(|origin| *origin == app.to_string())
            && !ctx.site.is_asset(&talk)
        {
            Some(talk.to_string())
        } else {
            None
        };
        let destination = match &phone {
            None => &pc,
            Some(_) => remote.as_ref().ok_or_else(|| format!(
                "Use private Tailscale Serve for Chat and a separate HTTPS port for Talk at {pc}. Keep Funnel off. You can also open Talk on the Aeon computer."
            ))?,
        };
        // Only a phone tap gets here with Talk up. Talk reads its routes at startup, so one
        // that started without this route, such as before Serve was ready, starts again.
        let talk = if let Some(talk) = running.as_mut()
            && talk.alive()
            && talk.remote == remote
        {
            talk
        } else {
            if let Some(mut old) = running.take() {
                // Waits for it to end, which frees the port.
                let _ = old.child.kill().await;
            }
            running.insert(self.start(ctx, port, &pc, remote.clone()).await?)
        };
        Ok(format!("{destination}/#{}", talk.pairing))
    }

    /// Only the child we paired can frame a still on the corresponding asset site.
    pub(crate) async fn frame_parent(&self, local: bool) -> Option<String> {
        let mut running = self.running.lock().await;
        let talk = running.as_mut()?;
        if !talk.alive() {
            return None;
        }
        if local {
            Some(format!("http://127.0.0.1:{}", self.app_port + 2))
        } else {
            talk.remote.clone()
        }
    }

    async fn start(
        &self,
        ctx: &Ctx,
        port: u16,
        pc: &str,
        remote: Option<String>,
    ) -> Result<Running, String> {
        let mut command = Command::new(ctx.aeon_dir.join("aeon-talk"));
        command.args(["--port", &port.to_string(), "--aeon-port", &self.app_port.to_string()]);
        command.env("AEON_TALK_AEON_HOME", &ctx.home);
        command.env("AEON_TALK_ASSETS", ctx.site.origin_for("127.0.0.1").unwrap());
        command.env_remove("AEON_TALK_REMOTE_ASSETS");
        if let Some(address) = &remote {
            command.arg("--tailscale");
            if let Some(site) = ctx.site.origin_for(address.trim_start_matches("https://")) {
                command.env("AEON_TALK_REMOTE_ASSETS", site);
            }
        }
        crate::engines::contain(&mut command);
        let mut child =
            command.stdin(Stdio::null()).stdout(Stdio::null()).spawn().map_err(|_| INSTALL)?;
        // Talk prints the local link first, then the private HTTPS one if enabled.
        // Use only the nonce, never a destination or diagnostics from stderr.
        let mut lines = BufReader::new(child.stderr.take().unwrap().take(4096)).lines();
        let read = async {
            let mut pairing = None;
            for expected in std::iter::once(pc).chain(remote.as_deref()) {
                let line = lines.next_line().await.ok()??;
                let key = line
                    .strip_prefix("Private Talk link (keep it to yourself)  ")?
                    .strip_prefix(expected)?
                    .strip_prefix("/#")?;
                if key.len() != 48
                    || !key.bytes().all(|b| b.is_ascii_hexdigit())
                    || pairing.as_deref().is_some_and(|first| first != key)
                {
                    return None;
                }
                pairing = Some(key.to_owned());
            }
            pairing
        };
        let pairing = tokio::time::timeout(Duration::from_secs(8), read).await.ok().flatten()
            .ok_or_else(|| format!("Talk couldn’t start. Stop any separate copy using port {port} or reinstall Talk, then tap again."))?;
        let mut talk = Running { child, pairing, remote };
        if !talk.alive() {
            return Err("Talk closed during startup. Reinstall Talk and tap again.".into());
        }
        Ok(talk)
    }
}

impl Running {
    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}
