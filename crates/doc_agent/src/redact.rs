//! Taking secrets (the editor tools' token and endpoint) out of text the agent sends back.

/// What stands in for a secret in text the agent sends back.
pub const REDACTED: &str = "[redacted]";

/// Where `secret` starts in `text`, ignoring ASCII case (a token is hex, which an agent may
/// repeat in capitals).
fn find_ignoring_case(text: &str, secret: &str, from: usize) -> Option<usize> {
    let (t, s) = (text.as_bytes(), secret.as_bytes());
    if s.is_empty() || t.len() < s.len() {
        return None;
    }
    (from..=t.len() - s.len()).find(|&i| t[i..i + s.len()].eq_ignore_ascii_case(s))
}

/// `text` with each of `secrets` replaced by [`REDACTED`], in any ASCII case.
pub fn redact(text: String, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|s| !s.is_empty())
        .fold(text, |text, secret| {
            let Some(first) = find_ignoring_case(&text, secret, 0) else {
                return text;
            };
            let mut out = String::with_capacity(text.len());
            let mut done = 0;
            let mut at = Some(first);
            while let Some(i) = at {
                // A match is whole characters of `secret`, so it starts and ends on character bounds.
                out.push_str(&text[done..i]);
                out.push_str(REDACTED);
                done = i + secret.len();
                at = find_ignoring_case(&text, secret, done);
            }
            out.push_str(&text[done..]);
            out
        })
}

/// Shortest start of a secret that [`redact_cut`] takes off the end of a cut text.
const MIN_CUT_SECRET: usize = 8;

/// `text`, cut from something longer, redacted ([`redact`]) and without a start of a secret
/// at its end, which the cut could have left (at least [`MIN_CUT_SECRET`] characters of it).
pub fn redact_cut(text: String, secrets: &[String]) -> String {
    let mut text = redact(text, secrets);
    let tail = secrets
        .iter()
        .filter_map(|secret| {
            let s = secret.as_bytes();
            let t = text.as_bytes();
            (MIN_CUT_SECRET.min(s.len()).max(1)..s.len().min(t.len() + 1))
                .rev()
                .find(|&n| t[t.len() - n..].eq_ignore_ascii_case(&s[..n]))
        })
        .max();
    if let Some(n) = tail {
        text.truncate(text.len() - n);
        text.push_str(REDACTED);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets() -> Vec<String> {
        vec!["0123456789abcdef".to_owned(), String::new()]
    }

    #[test]
    fn secrets_go_in_any_case_and_every_time() {
        assert_eq!(
            redact("a 0123456789ABCDEF b 0123456789abcdef".into(), &secrets()),
            "a [redacted] b [redacted]"
        );
        assert_eq!(redact("nothing".into(), &secrets()), "nothing");
        assert_eq!(
            redact("é0123456789abcdefé".into(), &secrets()),
            "é[redacted]é"
        );
    }

    #[test]
    fn a_cut_text_loses_the_start_of_a_secret_at_its_end() {
        assert_eq!(
            redact_cut("x 0123456789ABCDE".into(), &secrets()),
            "x [redacted]"
        );
        assert_eq!(redact_cut("x 01234567".into(), &secrets()), "x [redacted]");
        // Too short a start to be worth anything, and so too likely to be other text.
        assert_eq!(redact_cut("x 0123".into(), &secrets()), "x 0123");
        assert_eq!(
            redact_cut("x 0123456789abcdef".into(), &secrets()),
            "x [redacted]"
        );
        assert_eq!(redact_cut(String::new(), &secrets()), "");
    }
}
