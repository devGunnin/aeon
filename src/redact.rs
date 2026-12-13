//! Keeps credentials out of the database: text that came from an agent or a command is
//! passed through `redact` before it is stored.

use std::sync::{Arc, RwLock};

const MASK: &str = "[redacted]";
/// Prefixes of well-known tokens; the token runs until a character no token contains.
const TOKEN_PREFIXES: [&str; 11] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "xoxb-",
    "xoxp-",
    "glpat-",
    "AKIA",
];
/// Words after which the next word is a secret (`Authorization: Bearer <token>`).
const SECRET_LABELS: [&str; 2] = ["bearer ", "x-access-token:"];
const MIN_TOKEN_CHARS: usize = 16;

#[derive(Clone, Default)]
pub(crate) struct Redactor {
    credential: Arc<RwLock<Option<String>>>,
}

impl Redactor {
    pub fn set_bus(&self, url: &str) {
        *self.credential.write().unwrap() = bus_credential(url).map(str::to_owned);
    }

    pub fn redact(&self, text: &str) -> String {
        redact_with(text, self.credential.read().unwrap().as_deref())
    }
}

pub(crate) fn bus_credential(url: &str) -> Option<&str> {
    url.split_once("/#").map(|(_, token)| token).filter(|token| !token.is_empty())
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=')
}

/// `text` with anything that looks like an access token masked.
pub fn redact(text: &str) -> String {
    redact_with(text, None)
}

pub(crate) fn redact_with(text: &str, credential: Option<&str>) -> String {
    debug_assert!(credential.is_none_or(|token| !token.is_empty()));
    let masked =
        credential.filter(|token| text.contains(token)).map(|token| text.replace(token, MASK));
    let text = masked.as_deref().unwrap_or(text);
    let lower = text.to_ascii_lowercase();
    debug_assert_eq!(lower.len(), text.len(), "ASCII lowercasing keeps byte offsets");
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let token_end = token_at(rest, &lower[at..], at == 0 || !prev_is_word(text, at));
        if let Some((keep, end)) = token_end {
            out.push_str(&rest[..keep]);
            out.push_str(MASK);
            at += end;
            continue;
        }
        let c = rest.chars().next().expect("at is inside the text");
        out.push(c);
        at += c.len_utf8();
    }
    out
}

fn prev_is_word(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
}

/// If a secret starts here: how many leading bytes to keep, and where the secret ends.
fn token_at(rest: &str, lower_rest: &str, at_word_start: bool) -> Option<(usize, usize)> {
    if !at_word_start {
        return None;
    }
    if let Some(range) = bus_token_at(rest) {
        return Some(range);
    }
    let token_len = |from: &str| from.find(|c| !is_token_char(c)).unwrap_or(from.len());
    for label in SECRET_LABELS {
        if lower_rest.starts_with(label) {
            let len = token_len(&rest[label.len()..]);
            return (len >= MIN_TOKEN_CHARS).then_some((label.len(), label.len() + len));
        }
    }
    if !TOKEN_PREFIXES.iter().any(|prefix| rest.starts_with(prefix)) {
        return None;
    }
    let len = token_len(rest);
    (len >= MIN_TOKEN_CHARS).then_some((0, len))
}

fn bus_token_at(rest: &str) -> Option<(usize, usize)> {
    let authority = rest.strip_prefix("http://127.0.0.1:")?;
    let port_len = authority.bytes().take_while(u8::is_ascii_digit).count();
    authority[..port_len].parse::<u16>().ok()?;
    let fragment = authority[port_len..].strip_prefix("/#")?;
    let (token, tail) = fragment.split_at_checked(32)?;
    if !token.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')) {
        return None;
    }
    if tail.starts_with(|c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return None;
    }
    let start = rest.len() - fragment.len();
    Some((start, start + token.len()))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::{Redactor, redact};

    #[test]
    fn masks_tokens_and_keeps_the_rest() {
        let text = "push with ghp_abcdefghijklmnopqrstuvwxyz0123456789 to origin";
        assert_eq!(redact(text), "push with [redacted] to origin");
        let header = "curl -H 'Authorization: Bearer abcdefghijklmnop.qrstuvwxyz' https://x";
        assert_eq!(redact(header), "curl -H 'Authorization: Bearer [redacted]' https://x");
        let bus = "http://127.0.0.1:4242/#0123456789abcdef0123456789abcdef";
        assert_eq!(redact(bus), "http://127.0.0.1:4242/#[redacted]");
        assert_eq!(redact(&format!("see ({bus}).")), "see (http://127.0.0.1:4242/#[redacted]).");
        let url = "https://x-access-token:abcdefghijklmnopqrstu@github.com/a/b";
        assert_eq!(redact(url), "https://x-access-token:[redacted]@github.com/a/b");
        let key = format!("key {}{} done", "sk-", "proj0123456789abcdef");
        assert_eq!(redact(&key), "key [redacted] done");
    }

    #[test]
    fn masks_bus_tokens_in_truncated_and_formatted_output() {
        let url = "http://127.0.0.1:4242/#";
        let token = "0123456789abcdef0123456789abcdef";
        for (before, after) in [
            ("", "…"),
            (r#"{"text":""#, r#"\n"}"#),
            ("**", "**"),
            ("| ", "|"),
            ("", "—"),
            ("", "&x"),
        ] {
            assert_eq!(
                redact(&format!("{before}{url}{token}{after}")),
                format!("{before}{url}[redacted]{after}")
            );
        }
    }

    #[test]
    fn masks_the_active_credential_with_or_without_a_url() {
        let token = "0123456789abcdef0123456789abcdef";
        let prefix = "http://127.0.0.1:4242/#";
        let url = format!("{prefix}{token}");
        let redactor = Redactor::default();
        redactor.set_bus(&url);
        for markup in ["_", "*", "**", "`"] {
            assert_eq!(
                redactor.redact(&format!("{markup}{url}{markup}")),
                format!("{markup}{prefix}[redacted]{markup}")
            );
        }
        assert_eq!(redactor.redact(&format!("{url}_")), format!("{prefix}[redacted]_"));
        assert_eq!(redactor.redact(&format!("x{token}_")), "x[redacted]_");
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        for text in [
            "fix the task-runner; ask-me later",
            "commit 4f2a9c1 on agora/12-add-login",
            "sk-short",
            "the bearer of news",
            "naïve café ☕ ghp_",
            "https://example.com/#/settings/notifications",
            "/#installation-instructions",
            "http://127.0.0.1:4242/#installation-instructions",
            "http://127.0.0.1:4242/#0123456789abcdef0123456789abcdef-details",
            "http://127.0.0.1:4242/#0123456789abcdef0123456789abcdef0",
            "https://example.com/#0123456789abcdef0123456789abcdef",
        ] {
            assert_eq!(redact(text), text);
        }
    }

    #[test]
    fn redacts_a_large_diff_line_within_two_seconds() {
        let line = format!("+{}\n", "Ab+/".repeat(125 * 1024));
        let text = format!("{line}+Bearer abcdefghijklmnop\n");
        let (send, recv) = mpsc::channel();
        let worker = std::thread::spawn(move || send.send(redact(&text)));
        let redacted = recv.recv_timeout(Duration::from_secs(2)).expect("redacting a 500 KiB line");
        worker.join().unwrap().unwrap();
        assert_eq!(redacted.len(), line.len() + "+Bearer [redacted]\n".len());
        assert_eq!(redacted.strip_prefix(&line), Some("+Bearer [redacted]\n"));
    }
}
