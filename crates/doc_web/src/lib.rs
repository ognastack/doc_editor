//! Downloading web pages for clippings. This is I/O, alongside `doc_storage`: it fetches a
//! page and nothing more; turning it into a note is `doc_markdown::clip` and the kernel's.
//!
//! Only `http` and `https`, with a time and size limit, following up to five redirects.
//! Certificates are checked against the operating system's store (so a company network that
//! inspects HTTPS with its own certificate still works), and `HTTPS_PROXY`/`HTTP_PROXY`/
//! `NO_PROXY` are honoured.

use std::sync::Arc;
use std::time::Duration;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use ureq::ResponseExt;
use ureq::tls::{RootCerts, TlsConfig};

/// A downloaded page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FetchedPage {
    /// Where the page ended up, after redirects.
    pub url: String,
    /// The page's HTML (plain text is wrapped in `<pre>`), decoded to UTF-8.
    pub html: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    /// Not an http(s) address.
    BadUrl(String),
    /// The server answered with an error status.
    Status(u16),
    /// Not a web page (a PDF, an image, …), with its content type.
    NotAPage(String),
    /// Larger than [`Limits::max_bytes`].
    TooLarge,
    /// No answer within [`Limits::timeout`].
    TimedOut,
    /// Anything else on the way: no network, unknown host, refused, a TLS failure.
    Network(String),
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FetchError::BadUrl(u) => write!(f, "“{u}” is not a web address (http or https)"),
            FetchError::Status(404) => write!(f, "the page was not found (404)"),
            FetchError::Status(code @ (401 | 403)) => write!(
                f,
                "the site refused to share the page ({code}); it may need a sign-in"
            ),
            FetchError::Status(code) => write!(f, "the site answered with an error ({code})"),
            FetchError::NotAPage(kind) => write!(f, "that address is not a web page ({kind})"),
            FetchError::TooLarge => write!(f, "the page is too large to clip"),
            FetchError::TimedOut => write!(f, "the site took too long to answer"),
            FetchError::Network(e) => write!(f, "the page could not be downloaded: {e}"),
        }
    }
}

impl std::error::Error for FetchError {}

/// How long and how much a download may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub timeout: Duration,
    pub max_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(20),
            max_bytes: 8 * 1024 * 1024,
        }
    }
}

/// `input` as an http(s) address: trimmed, `https://` added when it has no scheme
/// (`example.com/a`, `//example.com`), the host lowercased and an international one in
/// punycode (`bücher.de` → `xn--bcher-kva.de`). Other schemes (`file:`, `javascript:`),
/// user names (`a@b.com`) and bad ports are refused.
pub fn normalize_url(input: &str) -> Result<String, FetchError> {
    let s = input.trim().trim_matches(['<', '>']);
    let bad = || FetchError::BadUrl(s.to_owned());
    if s.is_empty() || s.contains(char::is_whitespace) {
        return Err(FetchError::BadUrl(input.trim().to_owned()));
    }
    let lower = s.to_ascii_lowercase();
    let (scheme, rest) = if let Some(rest) = lower.strip_prefix("https://") {
        ("https", &s[s.len() - rest.len()..])
    } else if let Some(rest) = lower.strip_prefix("http://") {
        ("http", &s[s.len() - rest.len()..])
    } else if let Some(rest) = s.strip_prefix("//") {
        ("https", rest)
    } else {
        // `mailto:x`, `file:…`, `javascript:1`; but `localhost:8080` is a host and port.
        if let Some(colon) = s.find(':') {
            let word = &lower[..colon];
            let known = matches!(
                word,
                "javascript" | "file" | "data" | "mailto" | "ftp" | "about" | "blob" | "vbscript"
            );
            let host_port = s[colon + 1..].starts_with(|c: char| c.is_ascii_digit());
            if known || (!word.contains(['.', '/', '[']) && !host_port) {
                return Err(bad());
            }
        }
        ("https", s)
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err(bad());
    }
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']').ok_or_else(bad)?;
        authority.split_at(close + 1)
    } else {
        match authority.rfind(':') {
            Some(i) => authority.split_at(i),
            None => (authority, ""),
        }
    };
    if let Some(digits) = port.strip_prefix(':')
        && digits.parse::<u16>().is_err()
    {
        return Err(bad());
    }
    if !port.is_empty() && !port.starts_with(':') {
        return Err(bad());
    }
    let host = if host.starts_with('[') {
        if host.len() < 3 {
            return Err(bad());
        }
        host.to_owned()
    } else {
        ascii_host(host).ok_or_else(bad)?
    };
    Ok(format!("{scheme}://{host}{port}{tail}"))
}

/// `host` lowercased, each non-ASCII label in punycode; `None` when it isn't a host name.
fn ascii_host(host: &str) -> Option<String> {
    let host = host.to_lowercase();
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    let mut labels = Vec::new();
    for label in host.split('.') {
        let label = if label.is_ascii() {
            label.to_owned()
        } else {
            format!("xn--{}", punycode(label)?)
        };
        let ok = !label.is_empty()
            && label.len() <= 63
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !ok {
            return None;
        }
        labels.push(label);
    }
    Some(labels.join("."))
}

/// RFC 3492 punycode of one label (without the `xn--`).
fn punycode(input: &str) -> Option<String> {
    const BASE: u32 = 36;
    const TMIN: u32 = 1;
    const TMAX: u32 = 26;
    const SKEW: u32 = 38;
    const DAMP: u32 = 700;
    fn adapt(mut delta: u32, points: u32, first: bool) -> u32 {
        delta = if first { delta / DAMP } else { delta / 2 };
        delta += delta / points;
        let mut k = 0;
        while delta > ((BASE - TMIN) * TMAX) / 2 {
            delta /= BASE - TMIN;
            k += BASE;
        }
        k + (BASE - TMIN + 1) * delta / (delta + SKEW)
    }
    fn digit(d: u32) -> char {
        if d < 26 {
            char::from(b'a' + d as u8)
        } else {
            char::from(b'0' + (d - 26) as u8)
        }
    }
    let points: Vec<u32> = input.chars().map(u32::from).collect();
    let mut out: String = input.chars().filter(char::is_ascii).collect();
    let basic = out.len() as u32;
    let mut handled = basic;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias) = (128u32, 0u32, 72u32);
    while (handled as usize) < points.len() {
        let m = *points.iter().filter(|&&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in &points {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        TMIN
                    } else if k >= bias + TMAX {
                        TMAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(out)
}

/// Download the page at `url` (see [`normalize_url`]). Blocks: run it off the UI thread.
pub fn fetch_page(url: &str, limits: Limits) -> Result<FetchedPage, FetchError> {
    fetch_with(url, limits, true)
}

fn agent(limits: Limits, use_proxy_env: bool) -> ureq::Agent {
    // `ring`, not rustls's preferred aws-lc: aws-lc is a C library built with cmake (and NASM
    // on Windows), which every CI and release build would need. `ring` is standard TLS 1.2/1.3
    // without post-quantum key exchange, which is what rustls's deprecation note is about.
    #[allow(deprecated)]
    let provider = rustls::crypto::ring::default_provider();
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .unversioned_rustls_crypto_provider(Arc::new(provider))
        .build();
    let mut config = ureq::config::Config::builder()
        .tls_config(tls)
        .timeout_global(Some(limits.timeout))
        .max_redirects(5)
        .user_agent(concat!(
            "Mozilla/5.0 (compatible; DocEditor/",
            env!("CARGO_PKG_VERSION"),
            "; web clipper)"
        ));
    if !use_proxy_env {
        config = config.proxy(None);
    }
    config.build().new_agent()
}

fn fetch_with(url: &str, limits: Limits, use_proxy_env: bool) -> Result<FetchedPage, FetchError> {
    let url = normalize_url(url)?;
    let mut response = agent(limits, use_proxy_env)
        .get(&url)
        .header(
            "Accept",
            "text/html,application/xhtml+xml;q=0.9,text/plain;q=0.8,*/*;q=0.1",
        )
        .call()
        .map_err(map_error)?;
    let final_url = response.get_uri().to_string();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("text/html")
        .to_ascii_lowercase();
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_owned();
    let is_html = mime.is_empty() || mime == "text/html" || mime == "application/xhtml+xml";
    if !is_html && mime != "text/plain" {
        return Err(FetchError::NotAPage(mime));
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(limits.max_bytes)
        .read_to_vec()
        .map_err(map_error)?;
    let body = decode(&bytes, &content_type, is_html);
    let html = if is_html {
        body
    } else {
        format!("<pre>{}</pre>", escape_html(&body))
    };
    Ok(FetchedPage {
        url: final_url,
        html,
    })
}

/// The page's text: in the charset its byte-order mark, its `Content-Type` or (for HTML) a
/// `<meta charset>` near its start names, else UTF-8. Bytes that don't fit become `�`
/// rather than failing the clip.
fn decode(bytes: &[u8], content_type: &str, is_html: bool) -> String {
    let header = content_type.split(';').skip(1).find_map(|param| {
        let (key, value) = param.split_once('=')?;
        (key.trim() == "charset").then(|| value.trim().trim_matches(['"', '\'']))
    });
    let encoding = Encoding::for_bom(bytes)
        .map(|(e, _)| e)
        .or_else(|| header.and_then(|l| Encoding::for_label(l.as_bytes())))
        .or_else(|| is_html.then(|| meta_charset(bytes)).flatten())
        .unwrap_or(UTF_8);
    encoding.decode(bytes).0.into_owned()
}

/// The charset a `<meta charset=…>` or `<meta http-equiv … content="…; charset=…">` in the
/// first 4 KiB names. UTF-16 there means UTF-8, as browsers read it.
fn meta_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    let mut rest = head.as_str();
    while let Some(i) = rest.find("charset=") {
        rest = &rest[i + "charset=".len()..];
        let label: String = rest
            .trim_start_matches(['"', '\'', ' '])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect();
        if let Some(found) = Encoding::for_label(label.as_bytes()) {
            return Some(if found == UTF_16LE || found == UTF_16BE {
                UTF_8
            } else {
                found
            });
        }
    }
    None
}

fn map_error(e: ureq::Error) -> FetchError {
    match e {
        ureq::Error::StatusCode(code) => FetchError::Status(code),
        ureq::Error::BodyExceedsLimit(_) => FetchError::TooLarge,
        ureq::Error::Timeout(_) => FetchError::TimedOut,
        ureq::Error::BadUri(u) => FetchError::BadUrl(u),
        ureq::Error::HostNotFound => FetchError::Network("the site's address was not found".into()),
        ureq::Error::ConnectionFailed => {
            FetchError::Network("the site could not be reached".into())
        }
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => {
            FetchError::Network("the site redirected too many times".into())
        }
        ureq::Error::Io(io) if io.kind() == std::io::ErrorKind::TimedOut => FetchError::TimedOut,
        other => FetchError::Network(other.to_string()),
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    use super::*;

    /// Serve `responses` (raw HTTP bytes) to successive connections on a loopback port.
    fn serve(responses: Vec<Vec<u8>>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for response in responses {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{addr}")
    }

    fn ok(content_type: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn status(code: u16) -> Vec<u8> {
        format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
    }

    fn local(url: &str) -> Result<FetchedPage, FetchError> {
        fetch_with(url, Limits::default(), false)
    }

    #[test]
    fn addresses_are_normalized_or_refused() {
        assert_eq!(
            normalize_url(" example.com/a ").unwrap(),
            "https://example.com/a"
        );
        assert_eq!(normalize_url("<https://x.io>").unwrap(), "https://x.io");
        assert_eq!(
            normalize_url("HTTP://X.io/Path").unwrap(),
            "http://x.io/Path"
        );
        assert_eq!(
            normalize_url("bücher.de/ä").unwrap(),
            "https://xn--bcher-kva.de/ä"
        );
        assert_eq!(
            normalize_url("https://münchen.example").unwrap(),
            "https://xn--mnchen-3ya.example"
        );
        assert_eq!(
            normalize_url("//example.com").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            normalize_url("[::1]:8080/x").unwrap(),
            "https://[::1]:8080/x"
        );
        assert_eq!(
            normalize_url("localhost:8080/p").unwrap(),
            "https://localhost:8080/p"
        );
        for bad in [
            "",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:a@b",
            "two words",
            "https://",
            "a@b.com",
            "https://user@x.example",
            "javascript:1",
            "file:1/etc/passwd",
            "example.com:abc",
            "example.com:99999",
            "exa mple.com",
            "ex!ample.com",
        ] {
            assert!(normalize_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_page_is_downloaded_after_redirects() {
        let base = serve(vec![
            b"HTTP/1.1 301 Moved\r\nLocation: /final\r\nContent-Length: 0\r\n\r\n".to_vec(),
            ok(
                "text/html; charset=utf-8",
                "<html><body><p>héllo</p></body></html>".as_bytes(),
            ),
        ]);
        let page = local(&format!("{base}/start")).unwrap();
        assert_eq!(page.url, format!("{base}/final"));
        assert_eq!(page.html, "<html><body><p>héllo</p></body></html>");
    }

    #[test]
    fn other_charsets_are_decoded_and_plain_text_is_wrapped() {
        let base = serve(vec![ok("text/html; charset=iso-8859-1", b"<p>caf\xe9</p>")]);
        assert_eq!(local(&base).unwrap().html, "<p>café</p>");
        // Named only in the page, or not at all (a stray byte), or by an unknown label.
        let base = serve(vec![ok(
            "text/html",
            b"<html><head><meta charset=\"windows-1252\"></head><p>caf\xe9</p>",
        )]);
        assert!(local(&base).unwrap().html.contains("<p>café</p>"));
        let base = serve(vec![ok("text/html", b"<p>caf\xe9</p>")]);
        assert_eq!(local(&base).unwrap().html, "<p>caf\u{FFFD}</p>");
        let base = serve(vec![ok("text/html; charset=bogus-xyz", b"<p>ok</p>")]);
        assert_eq!(local(&base).unwrap().html, "<p>ok</p>");
        let base = serve(vec![ok("text/plain", b"a < b")]);
        assert_eq!(local(&base).unwrap().html, "<pre>a &lt; b</pre>");
    }

    #[test]
    fn errors_say_what_went_wrong() {
        let base = serve(vec![
            status(404),
            status(403),
            ok("application/pdf", b"%PDF"),
        ]);
        assert_eq!(local(&base), Err(FetchError::Status(404)));
        let refused = local(&base).unwrap_err();
        assert_eq!(refused, FetchError::Status(403));
        assert!(refused.to_string().contains("may need a sign-in"));
        assert_eq!(
            local(&base),
            Err(FetchError::NotAPage("application/pdf".into()))
        );
        // Nothing listens any more.
        assert!(matches!(local(&base), Err(FetchError::Network(_))));

        let base = serve(vec![ok("text/html", &[b'x'; 2048])]);
        let limits = Limits {
            max_bytes: 1024,
            ..Limits::default()
        };
        assert_eq!(fetch_with(&base, limits, false), Err(FetchError::TooLarge));
    }
}
