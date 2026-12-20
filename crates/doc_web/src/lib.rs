//! Downloading web pages for clippings. This is I/O, alongside `doc_storage`: it fetches a
//! page and nothing more; turning it into a note is `doc_markdown::clip` and the kernel's.
//!
//! Only `http` and `https`, with a time and size limit, following up to five redirects.
//! Certificates are checked against the operating system's store (so a company network that
//! inspects HTTPS with its own certificate still works), and `HTTPS_PROXY`/`HTTP_PROXY`/
//! `NO_PROXY` are honoured.

use std::sync::Arc;
use std::time::Duration;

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
/// (`example.com/a`). Other schemes (`file:`, `javascript:`) are refused.
pub fn normalize_url(input: &str) -> Result<String, FetchError> {
    let s = input.trim().trim_matches(['<', '>']);
    if s.is_empty() || s.contains(char::is_whitespace) {
        return Err(FetchError::BadUrl(input.trim().to_owned()));
    }
    let lower = s.to_ascii_lowercase();
    let url = if lower.starts_with("http://") || lower.starts_with("https://") {
        s.to_owned()
    } else if let Some(colon) = s.find(':')
        && !s[..colon].contains(['.', '/'])
        && !s[colon + 1..].starts_with(|c: char| c.is_ascii_digit())
    {
        // `mailto:x`, `file:///…`; but `localhost:8080` is a host and port.
        return Err(FetchError::BadUrl(s.to_owned()));
    } else {
        format!("https://{s}")
    };
    let host = url
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or(""))
        .unwrap_or("");
    if host.is_empty() || host.starts_with(':') {
        return Err(FetchError::BadUrl(s.to_owned()));
    }
    Ok(url)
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
    let body = response
        .body_mut()
        .with_config()
        .limit(limits.max_bytes)
        .read_to_string()
        .map_err(map_error)?;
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
        assert_eq!(normalize_url("HTTP://x.io").unwrap(), "HTTP://x.io");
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
