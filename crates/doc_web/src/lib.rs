//! Downloading web pages for clippings. This is I/O, alongside `doc_storage`: it fetches a
//! page and nothing more; turning it into a note is `doc_markdown::clip` and the kernel's.
//!
//! Only `http` and `https`, with a time and size limit, following up to five redirects.
//! Certificates are checked against the operating system's store (so a company network that
//! inspects HTTPS with its own certificate still works), and `HTTPS_PROXY`/`HTTP_PROXY`/
//! `NO_PROXY` are honoured.

use std::io::Read;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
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
    /// A redirect to somewhere that can't be opened (another scheme, a user name), or more
    /// than five.
    BadRedirect(String),
    /// Stopped by the caller before it finished.
    Cancelled,
    /// Anything else on the way: no network, unknown host, refused, a TLS failure. The text
    /// says so in words (never a library's message).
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
            FetchError::BadRedirect(why) => write!(f, "the site redirected {why}"),
            FetchError::Cancelled => write!(f, "the download was stopped"),
            FetchError::Network(e) => write!(f, "{e}"),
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
    if s.is_empty() || s.contains(|c: char| c.is_whitespace() || c.is_control()) {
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
        && (digits.is_empty()
            || !digits.bytes().all(|b| b.is_ascii_digit())
            || digits.parse::<u16>().is_err())
    {
        return Err(bad());
    }
    if !port.is_empty() && !port.starts_with(':') {
        return Err(bad());
    }
    let host = if let Some(inner) = host.strip_prefix('[') {
        let inner = inner.strip_suffix(']').ok_or_else(bad)?;
        let ip: std::net::Ipv6Addr = inner.parse().map_err(|_| bad())?;
        format!("[{ip}]")
    } else {
        ascii_host(host).ok_or_else(bad)?
    };
    Ok(format!("{scheme}://{host}{port}{tail}"))
}

/// `host` lowercased, each non-ASCII label in punycode; `None` when it isn't a host name.
fn ascii_host(host: &str) -> Option<String> {
    // As browsers map them: fullwidth letters and ideographic full stops are plain ones.
    let mapped: String = host
        .chars()
        .map(|c| match c {
            '\u{3002}' | '\u{FF0E}' | '\u{FF61}' => '.',
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            c => c,
        })
        .collect();
    // Invisible characters would make look-alike hosts.
    if mapped.chars().any(|c| {
        matches!(c, '\u{00AD}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{206F}' | '\u{FEFF}')
    }) {
        return None;
    }
    let host = mapped.to_lowercase();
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
            && !label.starts_with('-')
            && !label.ends_with('-')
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
    fetch_with(url, limits, true, &AtomicBool::new(false))
}

/// [`fetch_page`], stopping with [`FetchError::Cancelled`] soon after `cancel` is set
/// (between redirects and between chunks of the page).
pub fn fetch_page_cancellable(
    url: &str,
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<FetchedPage, FetchError> {
    fetch_with(url, limits, true, cancel)
}

/// Redirects followed at most.
const MAX_REDIRECTS: usize = 5;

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
        // Redirects are followed here, each target checked as a typed address is.
        .max_redirects(0)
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

/// `location` (a redirect's target) resolved against `base` (an absolute http(s) address).
fn resolve(base: &str, location: &str) -> String {
    let location = location.trim();
    let has_scheme = location.split_once(':').is_some_and(|(word, _)| {
        !word.is_empty()
            && word.starts_with(|c: char| c.is_ascii_alphabetic())
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    });
    if has_scheme {
        return location.to_owned();
    }
    let (scheme, rest) = base.split_once("://").unwrap_or(("https", base));
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(host_end);
    if let Some(net) = location.strip_prefix("//") {
        return format!("{scheme}://{net}");
    }
    if location.starts_with('/') {
        return format!("{scheme}://{host}{location}");
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    if location.starts_with('?') {
        return format!("{scheme}://{host}{path}{location}");
    }
    let dir = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    format!("{scheme}://{host}{dir}{location}")
}

fn fetch_with(
    url: &str,
    limits: Limits,
    use_proxy_env: bool,
    cancel: &AtomicBool,
) -> Result<FetchedPage, FetchError> {
    let mut url = normalize_url(url)?;
    let agent = agent(limits, use_proxy_env);
    let mut hops = 0;
    let mut response = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FetchError::Cancelled);
        }
        let response = agent
            .get(&url)
            .header(
                "Accept",
                "text/html,application/xhtml+xml;q=0.9,text/plain;q=0.8,*/*;q=0.1",
            )
            .header("Accept-Encoding", "gzip")
            .call()
            .map_err(map_error)?;
        let status = response.status().as_u16();
        if !(300..400).contains(&status) || status == 304 {
            if !(200..300).contains(&status) {
                return Err(FetchError::Status(status));
            }
            break response;
        }
        let location = response
            .headers()
            .get("location")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .ok_or(FetchError::BadRedirect("without saying where".into()))?;
        hops += 1;
        if hops > MAX_REDIRECTS {
            return Err(FetchError::BadRedirect("too many times".into()));
        }
        // Checked as a typed address is: no other schemes, no user names or passwords.
        let target = resolve(&url, location);
        url = normalize_url(&target).map_err(|_| {
            let shown: String = target.chars().take(80).collect();
            FetchError::BadRedirect(format!("to “{shown}”, which can't be opened"))
        })?;
    };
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
    let encodings: Vec<String> = response
        .headers()
        .get_all("content-encoding")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty() && e != "identity")
        .collect();
    let raw = read_limited(response.body_mut().as_reader(), limits.max_bytes, cancel)?;
    let bytes = decompress(raw, &encodings, limits.max_bytes, cancel)?;
    let body = decode(&bytes, &content_type, is_html);
    let html = if is_html {
        body
    } else {
        format!("<pre>{}</pre>", escape_html(&body))
    };
    Ok(FetchedPage { url, html })
}

/// Read `reader` to its end: at most `max` bytes, stopping when `cancel` is set.
fn read_limited(
    mut reader: impl Read,
    max: u64,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, FetchError> {
    let mut out = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FetchError::Cancelled);
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => return Ok(out),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_error(&e)),
        };
        if out.len() as u64 + n as u64 > max {
            return Err(FetchError::TooLarge);
        }
        out.extend_from_slice(&chunk[..n]);
    }
}

/// Undo `encodings` (as `Content-Encoding` lists them, applied in that order), each result at
/// most `max` bytes. Only gzip is asked for; anything else is refused.
fn decompress(
    mut bytes: Vec<u8>,
    encodings: &[String],
    max: u64,
    cancel: &AtomicBool,
) -> Result<Vec<u8>, FetchError> {
    for encoding in encodings.iter().rev() {
        if encoding != "gzip" && encoding != "x-gzip" {
            return Err(FetchError::Network(format!(
                "the page is compressed in a way the clipper can't read ({encoding})"
            )));
        }
        let decoder = flate2::read::MultiGzDecoder::new(bytes.as_slice());
        bytes = read_limited(decoder, max, cancel).map_err(|e| match e {
            FetchError::Network(_) | FetchError::TimedOut => {
                FetchError::Network("the page's compressed data is damaged".into())
            }
            other => other,
        })?;
    }
    Ok(bytes)
}

/// An I/O failure in words.
fn io_error(e: &std::io::Error) -> FetchError {
    use std::io::ErrorKind;
    match e.kind() {
        ErrorKind::TimedOut | ErrorKind::WouldBlock => FetchError::TimedOut,
        ErrorKind::ConnectionRefused => {
            FetchError::Network("the site refused the connection".into())
        }
        ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::UnexpectedEof
        | ErrorKind::BrokenPipe => {
            FetchError::Network("the site closed the connection before the page arrived".into())
        }
        _ if e.to_string().contains("lookup address") => {
            FetchError::Network("the site's address was not found".into())
        }
        ErrorKind::NotConnected | ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => {
            FetchError::Network("the site could not be reached; check the network".into())
        }
        _ => FetchError::Network("the page could not be downloaded".into()),
    }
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
/// first 4 KiB names (only inside `<meta>` tags). UTF-16 there means UTF-8 and
/// `x-user-defined` windows-1252, as browsers read them.
fn meta_charset(bytes: &[u8]) -> Option<&'static Encoding> {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_ascii_lowercase();
    let mut rest = head.as_str();
    while let Some(i) = rest.find("<meta") {
        rest = &rest[i + "<meta".len()..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        let Some(at) = tag.find("charset") else {
            continue;
        };
        let Some(value) = tag[at + "charset".len()..].trim_start().strip_prefix('=') else {
            continue;
        };
        let label: String = value
            .trim_start_matches(['"', '\'', ' '])
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'))
            .collect();
        if let Some(found) = Encoding::for_label(label.as_bytes()) {
            return Some(if found == UTF_16LE || found == UTF_16BE {
                UTF_8
            } else if found == encoding_rs::X_USER_DEFINED {
                encoding_rs::WINDOWS_1252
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
            FetchError::BadRedirect("too many times".into())
        }
        ureq::Error::Io(io) => io_error(&io),
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) | ureq::Error::Pem(_) => {
            FetchError::Network("the site's secure connection could not be verified".into())
        }
        ureq::Error::Protocol(_) | ureq::Error::Http(_) | ureq::Error::LargeResponseHeader(..) => {
            FetchError::Network("the site's answer was not valid HTTP".into())
        }
        ureq::Error::ConnectProxyFailed(_) | ureq::Error::InvalidProxyUrl => {
            FetchError::Network("the proxy could not be used; check HTTPS_PROXY".into())
        }
        _ => FetchError::Network("the page could not be downloaded".into()),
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
        fetch_with(url, Limits::default(), false, &AtomicBool::new(false))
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
        assert_eq!(
            fetch_with(&base, limits, false, &AtomicBool::new(false)),
            Err(FetchError::TooLarge)
        );
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        use std::io::Write as _;
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn with_headers(headers: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    fn redirect(to: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes()
    }

    #[test]
    fn redirects_are_checked_like_typed_addresses() {
        let base = serve(vec![]);
        let port = base.rsplit(':').next().unwrap().to_owned();
        let creds = format!("http://user:pass@127.0.0.1:{port}/");
        for to in [
            creds.as_str(),
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://x/",
        ] {
            let base = serve(vec![redirect(to)]);
            match local(&base) {
                Err(FetchError::BadRedirect(why)) => {
                    assert!(why.contains("can't be opened"), "{why}")
                }
                other => panic!("{to}: {other:?}"),
            }
        }
        let base = serve(vec![
            b"HTTP/1.1 301 Moved\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
        ]);
        assert!(matches!(local(&base), Err(FetchError::BadRedirect(_))));
        // Relative targets resolve against the page.
        assert_eq!(
            resolve("https://a.example/x/y?q", "z"),
            "https://a.example/x/z"
        );
        assert_eq!(
            resolve("https://a.example/x/y", "/r"),
            "https://a.example/r"
        );
        assert_eq!(
            resolve("https://a.example/x/y", "?p=1"),
            "https://a.example/x/y?p=1"
        );
        assert_eq!(
            resolve("https://a.example/x", "//b.example/s"),
            "https://b.example/s"
        );
        assert_eq!(
            resolve("https://a.example/", "HTTP://B.example"),
            "HTTP://B.example"
        );
        // Six hops is one too many.
        let mut hops: Vec<Vec<u8>> = (0..6).map(|_| redirect("/again")).collect();
        hops.push(ok("text/html", b"<p>x</p>"));
        let base = serve(hops);
        assert!(matches!(local(&base), Err(FetchError::BadRedirect(_))));
    }

    #[test]
    fn odd_statuses_and_encodings() {
        for code in [204u16, 304, 999] {
            let base = serve(vec![
                format!("HTTP/1.1 {code} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .into_bytes(),
            ]);
            let got = local(&base);
            if code == 204 {
                assert_eq!(got.unwrap().html, "");
            } else {
                assert_eq!(got, Err(FetchError::Status(code)));
            }
        }
        let page = b"<p>zipped</p>";
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: GZIP\r\n",
            &gzip(page),
        )]);
        assert_eq!(local(&base).unwrap().html, "<p>zipped</p>");
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: gzip, gzip\r\n",
            &gzip(&gzip(page)),
        )]);
        assert_eq!(local(&base).unwrap().html, "<p>zipped</p>");
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: gzip\r\n",
            b"not gzip at all",
        )]);
        let err = local(&base).unwrap_err().to_string();
        assert_eq!(err, "the page's compressed data is damaged");
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: br\r\n",
            b"xx",
        )]);
        assert!(local(&base).unwrap_err().to_string().contains("(br)"));
        // A bomb is cut at the limit after decompressing.
        let bomb = gzip(&vec![b'a'; 3 * 1024 * 1024]);
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: gzip\r\n",
            &bomb,
        )]);
        let limits = Limits {
            max_bytes: 1024 * 1024,
            ..Limits::default()
        };
        assert_eq!(
            fetch_with(&base, limits, false, &AtomicBool::new(false)),
            Err(FetchError::TooLarge)
        );
    }

    #[test]
    fn meta_charsets_are_read_from_meta_tags_only() {
        let script =
            b"<script>var s='charset=shift_jis'</script><meta charset=windows-1252>caf\xe9";
        assert_eq!(meta_charset(script), Some(encoding_rs::WINDOWS_1252));
        assert_eq!(
            meta_charset(b"<meta charset = \"windows-1252\">"),
            Some(encoding_rs::WINDOWS_1252)
        );
        assert_eq!(
            meta_charset(b"<meta charset=x-user-defined>"),
            Some(encoding_rs::WINDOWS_1252)
        );
        assert_eq!(meta_charset(b"<p>charset=gbk</p>"), None);
    }

    #[test]
    fn errors_are_in_words_and_downloads_can_be_stopped() {
        // Nothing listens on this port any more.
        let port = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let err = local(&format!("http://127.0.0.1:{port}/"))
            .unwrap_err()
            .to_string();
        assert!(
            err == "the site refused the connection" || err == "the site could not be reached",
            "{err}"
        );
        let base = serve(vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nshort".to_vec(),
        ]);
        let err = local(&base).unwrap_err().to_string();
        assert!(!err.contains("io:") && !err.contains("os error"), "{err}");
        let base = serve(vec![b"NOT HTTP\r\n\r\n".to_vec()]);
        assert_eq!(
            local(&base).unwrap_err().to_string(),
            "the site's answer was not valid HTTP"
        );

        let base = serve(vec![ok("text/html", b"<p>x</p>")]);
        let cancel = AtomicBool::new(true);
        assert_eq!(
            fetch_with(&base, Limits::default(), false, &cancel),
            Err(FetchError::Cancelled)
        );
    }

    #[test]
    fn hosts_and_ports_must_be_real() {
        for bad in [
            "example.com:+80",
            "[::1]:+1",
            "[zz]",
            "http://[::1ü]:80/x",
            "[127.0.0.1]",
            "https://a/\0",
            "-.com",
            "ex\u{200b}ample.com",
            "example.com:",
        ] {
            assert!(normalize_url(bad).is_err(), "{bad:?}");
        }
        assert_eq!(
            normalize_url("ＥＸＡＭＰＬＥ.com").unwrap(),
            "https://example.com"
        );
        assert_eq!(
            normalize_url("example。com/a").unwrap(),
            "https://example.com/a"
        );
        assert_eq!(normalize_url("[0:0::1]:80").unwrap(), "https://[::1]:80");
    }
}
