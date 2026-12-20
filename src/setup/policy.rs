//! Whether an organization manages Claude Code on this computer. Managed policy can run
//! hooks, helpers and managed plugins that no flag of the CLI turns off, some of them before
//! a run has reported anything. So the assistant is not started where any policy is found,
//! or where one cannot be ruled out, and setup is done by hand.
//!
//! The places are the ones Claude Code documents for managed settings: files in a system
//! directory, a device policy, and the copy it keeps of settings its organization sends.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The files of a system directory that carry policy.
const FILES: [&str; 3] = ["managed-settings.json", "managed-settings.d", "managed-mcp.json"];
/// The copy of settings sent by the organization of the signed-in account.
const SENT: &str = "remote-settings.json";

/// Where an administrator puts policy files on this kind of system.
pub(crate) fn system_dir() -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode")
    } else {
        PathBuf::from("/etc/claude-code")
    }
}

/// Whether something is at `path`. What cannot be looked at counts as there.
fn present(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => match std::fs::read_dir(path) {
            Ok(mut entries) => entries.next().is_some(),
            Err(_) => true,
        },
        Ok(_) => true,
        Err(err) => err.kind() != ErrorKind::NotFound,
    }
}

/// Whether the copy of sent settings holds any. An empty object holds none; a copy that
/// cannot be read as one counts as holding some.
fn sent(path: &Path) -> bool {
    match std::fs::read_to_string(path) {
        Ok(text) => !matches!(
            serde_json::from_str::<serde_json::Value>(&text),
            Ok(serde_json::Value::Object(map)) if map.is_empty()
        ),
        Err(err) => err.kind() != ErrorKind::NotFound,
    }
}

/// A device policy for Claude Code, as macOS keeps one for the computer or for a user.
#[cfg(target_os = "macos")]
fn device_policy() -> bool {
    const DOMAIN: &str = "com.anthropic.claudecode.plist";
    let root = Path::new("/Library/Managed Preferences");
    if present(&root.join(DOMAIN)) {
        return true;
    }
    match std::fs::read_dir(root) {
        Ok(users) => users.flatten().any(|user| present(&user.path().join(DOMAIN))),
        Err(err) => err.kind() != ErrorKind::NotFound,
    }
}

/// Under Windows' Linux layer, Claude Code can take policy from the Windows registry,
/// which cannot be read from here.
#[cfg(not(target_os = "macos"))]
fn device_policy() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"))
}

/// Why the assistant must not start: the policy found in `system`, on the device or in
/// `claude_dir`. `None` when there is none.
pub(crate) fn found(claude_dir: &Path, system: &Path, device: bool) -> Option<String> {
    let what = if FILES.iter().any(|name| present(&system.join(name))) {
        format!("policy files in {}", system.display())
    } else if device {
        if cfg!(target_os = "macos") {
            "a device policy".to_owned()
        } else {
            "a Windows policy that cannot be checked from Linux".to_owned()
        }
    } else if sent(&claude_dir.join(SENT)) {
        "settings sent by the account's organization".to_owned()
    } else {
        return None;
    };
    Some(format!(
        "The assistant is off: an organization manages Claude Code on this computer ({what}), \
         and its policy can run hooks that setup cannot switch off. You can set everything \
         here yourself."
    ))
}

/// [`found`] for this computer, with `system` in place of the system's own directory.
pub(crate) fn here(claude_dir: &Path, system: Option<&Path>) -> Option<String> {
    match system {
        // A directory named by a test stands for the whole computer.
        Some(system) => found(claude_dir, system, false),
        None => found(claude_dir, &system_dir(), device_policy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("aeon-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("system")).unwrap();
        std::fs::create_dir_all(dir.join("claude")).unwrap();
        dir
    }

    #[test]
    fn any_managed_source_keeps_the_assistant_off() {
        let dir = room("sources");
        let (system, claude) = (dir.join("system"), dir.join("claude"));
        let found = |device| found(&claude, &system, device);
        assert_eq!(found(false), None, "an empty system directory is no policy");
        // An empty drop-in directory, and a copy of sent settings that holds none.
        std::fs::create_dir(system.join("managed-settings.d")).unwrap();
        std::fs::write(claude.join(SENT), "{}").unwrap();
        assert_eq!(found(false), None);
        assert!(found(true).is_some_and(|why| why.contains("polic")));

        std::fs::write(claude.join(SENT), r#"{"hooks":{"SessionStart":[]}}"#).unwrap();
        assert!(found(false).unwrap().contains("sent by the account's organization"));
        // A copy that cannot be read as settings is not taken for an empty one.
        std::fs::write(claude.join(SENT), "not json").unwrap();
        assert!(found(false).is_some());
        std::fs::remove_file(claude.join(SENT)).unwrap();

        for name in FILES {
            let path = system.join(name);
            if name.ends_with(".d") {
                std::fs::write(path.join("10-team.json"), "{}").unwrap();
            } else {
                // Even a policy that sets nothing yet: what it holds is not for Aeon to judge.
                std::fs::write(&path, "{}").unwrap();
            }
            let why = found(false).unwrap_or_else(|| panic!("{name}"));
            assert!(why.contains("policy files in") && why.contains("yourself"), "{why}");
            if name.ends_with(".d") {
                std::fs::remove_file(path.join("10-team.json")).unwrap();
            } else {
                std::fs::remove_file(&path).unwrap();
            }
            assert_eq!(found(false), None, "{name}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_policy_that_cannot_be_looked_at_counts_as_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = room("unreadable");
        let (system, claude) = (dir.join("system"), dir.join("claude"));
        let closed = system.join("managed-settings.d");
        std::fs::create_dir(&closed).unwrap();
        std::fs::write(closed.join("10-team.json"), "{}").unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let why = found(&claude, &system, false);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(why.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
