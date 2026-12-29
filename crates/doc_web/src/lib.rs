//! Downloading web pages for clippings. This is I/O, alongside `doc_storage`: it fetches a
//! page and nothing more; turning it into a note is `doc_markdown::clip` and the kernel's.
//!
//! Only `http` and `https`, with a time and size limit, following up to five redirects.
//! Certificates are checked against the operating system's store (so a company network that
//! inspects HTTPS with its own certificate still works), and `HTTPS_PROXY`/`HTTP_PROXY`/
//! `NO_PROXY` are honoured.
//!
//! Only public addresses are fetched: a page (or a redirect) pointing at this computer
//! (`localhost`, `127.0.0.1`), the local network (`192.168.…`, `10.…`, `fd00::…`) or a cloud
//! metadata service (`169.254.169.254`) is refused, checked on the address each host name
//! resolves to (so a name that resolves to one is refused too) for every hop.

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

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
    /// The address (or one a redirect led to) is on this computer or the local network, with
    /// the host as named.
    Private(String),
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
            FetchError::Private(host) => write!(
                f,
                "“{host}” is on this computer or the local network, which the clipper doesn't open"
            ),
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
pub fn ascii_host(host: &str) -> Option<String> {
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
        } else if label.chars().count() > 63 {
            // Each character takes at least one letter of the encoding: too long already, and
            // encoding a long one takes time that grows with the square of its length.
            return None;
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

/// Whether `ip` is a public internet address: not this computer, the local network, a
/// link-local or metadata address, multicast, documentation or otherwise reserved space.
/// IPv6 addresses that carry an IPv4 one (mapped, 6to4, NAT64) are judged by it.
fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0                                   // "this network"
        || a == 10                             // private
        || a == 127                            // loopback
        || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT
        || (a == 169 && b == 254)              // link-local, cloud metadata
        || (a == 172 && (16..32).contains(&b)) // private
        || (a == 192 && b == 0 && c == 0)      // IETF protocol assignments
        || (a == 192 && b == 0 && c == 2)      // documentation
        || (a == 192 && b == 88 && c == 99)    // 6to4 relay
        || (a == 192 && b == 168)              // private
        || (a == 198 && (18..20).contains(&b)) // benchmarking
        || (a == 198 && b == 51 && c == 100)   // documentation
        || (a == 203 && b == 0 && c == 113)    // documentation
        || a >= 224) // multicast, reserved, broadcast
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    let seg = ip.segments();
    let embedded_v4 = |hi: u16, lo: u16| {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        Ipv4Addr::new(a, b, c, d)
    };
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    match seg[0] {
        // Unspecified, loopback, IPv4-compatible (deprecated) and discard-only.
        0 | 0x100 => false,
        // NAT64 well-known prefix 64:ff9b::/96.
        0x64 if seg[1] == 0xff9b && seg[2..6] == [0; 4] => {
            is_public_v4(embedded_v4(seg[6], seg[7]))
        }
        0x64 if seg[1] == 0xff9b => false, // local-use NAT64 64:ff9b:1::/48
        // Teredo, benchmarking, ORCHID and other IETF assignments, documentation.
        0x2001 if seg[1] < 0x200 || seg[1] == 0xdb8 => false,
        // 6to4: the IPv4 address in bits 16–48.
        0x2002 => is_public_v4(embedded_v4(seg[1], seg[2])),
        // Documentation (2001:db8::/32 above, 3fff::/20).
        0x3fff if seg[1] < 0x1000 => false,
        // Unique local, link-local, site-local, multicast.
        s if s >= 0xfc00 => false,
        _ => true,
    }
}

/// An IPv4 address written as old resolvers read one: `2130706433`, `0x7f000001`, `127.1`,
/// `0177.0.0.1` (each part decimal, `0x` hex or `0` octal). `None` when `host` isn't one.
fn legacy_ipv4(host: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut nums = Vec::with_capacity(parts.len());
    for part in &parts {
        let (digits, radix) =
            if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
                (hex, 16)
            } else if part.len() > 1 && part.starts_with('0') {
                (&part[1..], 8)
            } else {
                (*part, 10)
            };
        if digits.is_empty() && radix != 16 {
            return None;
        }
        if !digits.chars().all(|c| c.is_digit(radix)) {
            return None;
        }
        // Too large for any part: still a number, so still an address (and not public).
        nums.push(
            u64::from_str_radix(if digits.is_empty() { "0" } else { digits }, radix)
                .unwrap_or(u64::MAX),
        );
    }
    let (last, init) = nums.split_last()?;
    if init.iter().any(|&n| n > 255) || *last >= 1u64 << (8 * (5 - nums.len())) {
        // Not a valid address; report it as 0.0.0.0, which is refused.
        return Some(Ipv4Addr::UNSPECIFIED);
    }
    let mut value = *last;
    for (i, &n) in init.iter().enumerate() {
        value |= n << (8 * (3 - i));
    }
    Some(Ipv4Addr::from(value as u32))
}

/// Refuses `url` (a [`normalize_url`] result) when its host names a non-public address
/// directly: an IP literal in any notation, or `localhost` / `*.localhost` (in any case,
/// with or without the root's trailing dot). Host names are checked again on what they
/// resolve to ([`PublicOnly`]); this covers requests sent through a proxy, which resolves
/// them itself.
///
/// Through a proxy only literal IPs and localhost names are refused: a name that the
/// proxy resolves to a private address is not looked up here, because company proxies
/// often stand where there is no local DNS, and looking up would break clipping there.
fn check_host(url: &str, allow: Option<IpAddr>) -> Result<(), FetchError> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let authority = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    let host = if let Some(v6) = authority.strip_prefix('[') {
        &v6[..v6.find(']').unwrap_or(v6.len())]
    } else {
        authority.rsplit_once(':').map_or(authority, |(h, _)| h)
    };
    // `localhost.` and `127.0.0.1.` are the same hosts, spelled from the DNS root.
    let name = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
    let ip = name
        .parse::<Ipv6Addr>()
        .map(IpAddr::V6)
        .ok()
        .or_else(|| legacy_ipv4(&name).map(IpAddr::V4));
    let blocked = match ip {
        Some(ip) => !is_public(ip) && Some(ip) != allow,
        None => name == "localhost" || name.ends_with(".localhost"),
    };
    if blocked {
        return Err(FetchError::Private(host.to_owned()));
    }
    Ok(())
}

/// The system resolver, keeping only public addresses (a name that resolves only to private
/// ones is refused), so the address connected to is the one checked. The configured proxy's
/// own address is let through: a company proxy usually is on the local network.
#[derive(Debug)]
struct PublicOnly {
    /// One address let through anyway (tests serve on loopback).
    allow: Option<IpAddr>,
}

/// Marks a lookup [`PublicOnly`] refused, inside the [`std::io::Error`] it returns.
#[derive(Debug)]
struct PrivateHost(String);

impl std::fmt::Display for PrivateHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} resolves only to non-public addresses", self.0)
    }
}

impl std::error::Error for PrivateHost {}

impl Resolver for PublicOnly {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: NextTimeout,
    ) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let addrs = DefaultResolver::default().resolve(uri, config, timeout)?;
        let host = uri.host().unwrap_or("");
        let is_proxy = config.proxy().is_some_and(|p| {
            p.host().eq_ignore_ascii_case(host)
                && uri
                    .port_u16()
                    .or_else(|| match uri.scheme_str() {
                        Some("https") => Some(443),
                        Some("http") => Some(80),
                        _ => None,
                    })
                    .is_none_or(|port| port == p.port())
        });
        if is_proxy {
            return Ok(addrs);
        }
        let mut kept = self.empty();
        for addr in addrs.iter() {
            if is_public(addr.ip()) || Some(addr.ip()) == self.allow {
                kept.push(*addr);
            }
        }
        if kept.is_empty() {
            return Err(ureq::Error::Io(std::io::Error::other(PrivateHost(
                host.trim_start_matches('[')
                    .trim_end_matches(']')
                    .to_owned(),
            ))));
        }
        Ok(kept)
    }
}

/// Download the page at `url` (see [`normalize_url`]). Blocks: run it off the UI thread.
pub fn fetch_page(url: &str, limits: Limits) -> Result<FetchedPage, FetchError> {
    fetch_with(url, limits, true, None, &AtomicBool::new(false))
}

/// [`fetch_page`], stopping with [`FetchError::Cancelled`] soon after `cancel` is set
/// (between redirects and between chunks of the page).
pub fn fetch_page_cancellable(
    url: &str,
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<FetchedPage, FetchError> {
    fetch_with(url, limits, true, None, cancel)
}

/// Redirects followed at most.
const MAX_REDIRECTS: usize = 5;

/// `Content-Encoding` layers undone at most (real servers send one).
const MAX_ENCODINGS: usize = 2;

fn agent(limits: Limits, use_proxy_env: bool, allow: Option<IpAddr>) -> ureq::Agent {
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
    ureq::Agent::with_parts(
        config.build(),
        DefaultConnector::default(),
        PublicOnly { allow },
    )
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
    if location.starts_with('#') {
        let page = path.split('#').next().unwrap_or("");
        return format!("{scheme}://{host}{page}{location}");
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

/// `url` as sent on the wire: without its fragment, and with bytes a URI can't hold
/// (non-ASCII, spaces, quotes, angle brackets and the like) percent-encoded, as browsers send
/// them.
fn wire_url(url: &str) -> String {
    let url = url.split('#').next().unwrap_or(url);
    let mut out = String::with_capacity(url.len());
    for &b in url.as_bytes() {
        if b.is_ascii_graphic() && !b"\"<>\\^`{|}".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `allow`: one non-public address fetched anyway (tests serve on loopback).
fn fetch_with(
    url: &str,
    limits: Limits,
    use_proxy_env: bool,
    allow: Option<IpAddr>,
    cancel: &AtomicBool,
) -> Result<FetchedPage, FetchError> {
    let mut url = normalize_url(url)?;
    let agent = agent(limits, use_proxy_env, allow);
    // One time limit for all hops and the page, not one each.
    let deadline = Instant::now() + limits.timeout;
    let mut hops = 0;
    let mut response = loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(FetchError::Cancelled);
        }
        check_host(&url, allow)?;
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or(FetchError::TimedOut)?;
        let response = agent
            .get(&wire_url(&url))
            .config()
            .timeout_global(Some(remaining))
            .build()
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
        // Checked as a typed address is: no other schemes, no user names or passwords. A
        // target is absolute by now, so one without `http(s)://` is another scheme
        // (`evil.host:8080/x` is scheme `evil.host`), not a host to guess `https://` for.
        let target = resolve(&url, location);
        let lower = target.to_ascii_lowercase();
        let absolute = lower.starts_with("http://") || lower.starts_with("https://");
        url = normalize_url(&target)
            .ok()
            .filter(|_| absolute)
            .ok_or_else(|| {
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
    let unreadable =
        || FetchError::Network("the page is compressed in a way the clipper can't read".into());
    let mut encodings: Vec<String> = Vec::new();
    for value in response.headers().get_all("content-encoding") {
        let value = value.to_str().map_err(|_| unreadable())?;
        for e in value.split(',') {
            let e = e.trim().to_ascii_lowercase();
            if !e.is_empty() && e != "identity" {
                encodings.push(e);
            }
        }
        // Each layer is decompressed in full: a long list is a way to burn time.
        if encodings.len() > MAX_ENCODINGS {
            return Err(unreadable());
        }
    }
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
        ureq::Error::Io(io) => match io.get_ref().and_then(|e| e.downcast_ref::<PrivateHost>()) {
            Some(PrivateHost(host)) => FetchError::Private(host.clone()),
            None => io_error(&io),
        },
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

    /// The test servers' address, which is fetched although it isn't public.
    const LOOPBACK: Option<IpAddr> = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));

    fn local(url: &str) -> Result<FetchedPage, FetchError> {
        fetch_with(
            url,
            Limits::default(),
            false,
            LOOPBACK,
            &AtomicBool::new(false),
        )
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

    /// Clipping downloads the page alone: its images, preloads, scripts and styles (which
    /// could carry what a page learned to another address) are never fetched.
    #[test]
    fn a_clipped_page_is_the_only_request() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let at = format!("http://{addr}");
        let html = format!(
            "<html><head><link rel=preload href='{at}/font.woff2' as=font>\
             <link rel=stylesheet href='{at}/s.css'><script src='{at}/s.js'></script>\
             <meta http-equiv=refresh content='0;url={at}/next'></head><body>\
             <article><h1>T</h1><p>Text <img src='{at}/i.png'> <img srcset='{at}/j.png 2x'>\
             <iframe src='{at}/f'></iframe></p></article></body></html>"
        );
        let page = ok("text/html", html.as_bytes());
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = requests.clone();
        listener.set_nonblocking(true).unwrap();
        let server = std::thread::spawn(move || {
            // Listen a while after the page is served, for any request it would set off.
            let mut until = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < until {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut buf = [0u8; 4096];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let line = String::from_utf8_lossy(&buf[..n])
                            .lines()
                            .next()
                            .unwrap_or("")
                            .to_owned();
                        seen.lock().unwrap().push(line);
                        let _ = stream.write_all(&page);
                        until = std::time::Instant::now() + std::time::Duration::from_millis(400);
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
        });
        let fetched = local(&format!("{at}/article")).unwrap();
        assert!(fetched.html.contains("i.png"));
        server.join().unwrap();
        assert_eq!(
            *requests.lock().unwrap(),
            vec!["GET /article HTTP/1.1".to_owned()]
        );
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
            fetch_with(&base, limits, false, LOOPBACK, &AtomicBool::new(false)),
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
            fetch_with(&base, limits, false, LOOPBACK, &AtomicBool::new(false)),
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
            fetch_with(&base, Limits::default(), false, LOOPBACK, &cancel),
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

    #[test]
    fn local_and_private_addresses_are_refused() {
        // Typed (in any notation) or reached by a redirect from a page that is allowed.
        for url in [
            "http://127.0.0.1:1/",
            "http://127.1/",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0177.0.0.1/",
            "http://0/",
            "http://localhost/",
            "http://app.localhost:8080/",
            "http://localhost./",
            "http://LocalHost./x",
            "http://app.localhost.:8080/",
            "http://127.0.0.1./",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[::ffff:a9fe:a9fe]/",
            "http://169.254.169.254/latest/meta-data/",
            "http://10.0.0.1/",
            "http://172.16.5.4/",
            "http://192.168.1.1/",
            "http://100.64.0.1/",
            "http://[fd00::1]/",
            "http://[fe80::1]/",
            "http://[2002:7f00:1::]/",
            "http://[64:ff9b::a00:1]/",
            "http://224.0.0.1/",
            "http://255.255.255.255/",
            "http://4294967296/",
        ] {
            assert!(
                matches!(
                    fetch_with(url, Limits::default(), false, None, &AtomicBool::new(false)),
                    Err(FetchError::Private(_))
                ),
                "{url}"
            );
            // (The test server's own address, 127.0.0.1 in any notation, is let through.)
            if check_host(url, LOOPBACK).is_err() {
                let base = serve(vec![redirect(url)]);
                assert!(matches!(local(&base), Err(FetchError::Private(_))), "{url}");
            }
        }
        // Refused from the spelling alone, as through a proxy nothing here looks names up.
        for url in [
            "https://localhost./",
            "https://LOCALHOST/",
            "https://a.b.localhost./",
            "https://127.0.0.1./",
        ] {
            assert!(check_host(url, None).is_err(), "{url}");
        }
        assert!(check_host("https://example.com./", None).is_ok());
        assert!(check_host("https://localhost.example.com/", None).is_ok());
        // A name that resolves to a private address is refused at the lookup itself, the
        // address connected to.
        let resolver = PublicOnly { allow: None };
        let uri: ureq::http::Uri = "http://localhost:1/".parse().unwrap();
        let err = resolver
            .resolve(
                &uri,
                &ureq::config::Config::default(),
                NextTimeout::default(),
            )
            .unwrap_err();
        assert!(matches!(map_error(err), FetchError::Private(h) if h == "localhost"));
        // Public addresses pass.
        for ip in [
            "93.184.216.34",
            "8.8.8.8",
            "2606:4700::1111",
            "64:ff9b::808:808",
        ] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        assert!(check_host("https://example.com/a", None).is_ok());
        assert!(check_host("https://1.2.3.4:80/a", None).is_ok());
        assert_eq!(legacy_ipv4("1.2.3"), Some(Ipv4Addr::new(1, 2, 0, 3)));
        assert_eq!(legacy_ipv4("example"), None);
        assert!(
            FetchError::Private("localhost".into())
                .to_string()
                .contains("local network")
        );
    }

    #[test]
    fn one_time_limit_covers_every_hop() {
        // Each hop answers after 300 ms; a 500 ms limit runs out on the second.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                std::thread::sleep(Duration::from_millis(300));
                let _ = stream.write_all(&redirect("/next"));
            }
        });
        let limits = Limits {
            timeout: Duration::from_millis(500),
            ..Limits::default()
        };
        let started = Instant::now();
        assert_eq!(
            fetch_with(&base, limits, false, LOOPBACK, &AtomicBool::new(false)),
            Err(FetchError::TimedOut)
        );
        assert!(started.elapsed() < Duration::from_millis(800));
    }

    #[test]
    fn international_paths_are_percent_encoded_on_the_wire() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
            let _ = stream.write_all(&ok("text/html", b"<p>ok</p>"));
        });
        let page = local(&format!("{base}/wiki/España?q=\"ü\"#Historia")).unwrap();
        assert_eq!(page.html, "<p>ok</p>");
        let request = rx.recv().unwrap();
        assert!(
            request.starts_with("GET /wiki/Espa%C3%B1a?q=%22%C3%BC%22 HTTP/1.1"),
            "{request}"
        );
        // The address kept is the readable one.
        assert_eq!(page.url, format!("{base}/wiki/España?q=\"ü\"#Historia"));
    }

    #[test]
    fn redirect_targets_resolve_like_a_browser() {
        assert_eq!(
            resolve("https://a.example/x/y?q#old", "#top"),
            "https://a.example/x/y?q#top"
        );
        // `host:port/x` is a URI with scheme `host`, not a host to add `https://` to.
        let base = serve(vec![redirect("evil.example:8080/x")]);
        assert!(matches!(local(&base), Err(FetchError::BadRedirect(_))));
        // A huge non-ASCII label is refused before it is encoded.
        let started = Instant::now();
        assert!(normalize_url(&format!("{}.com", "ü".repeat(20_000))).is_err());
        let distinct: String = (0..20_000u32)
            .filter_map(|i| char::from_u32(0x4e00 + i))
            .collect();
        assert!(normalize_url(&format!("{distinct}.com")).is_err());
        assert!(started.elapsed() < Duration::from_millis(200));
    }

    #[test]
    fn long_encoding_lists_are_refused_before_decompressing() {
        let page = b"<p>zipped</p>";
        let mut body = page.to_vec();
        for _ in 0..3 {
            body = gzip(&body);
        }
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: gzip, gzip, gzip\r\n",
            &body,
        )]);
        assert!(matches!(local(&base), Err(FetchError::Network(_))));
        let base = serve(vec![with_headers(
            "Content-Type: text/html\r\nContent-Encoding: gzip\r\nContent-Encoding: gzip\r\nContent-Encoding: gzip\r\n",
            &body,
        )]);
        assert!(matches!(local(&base), Err(FetchError::Network(_))));
        let mut raw =
            b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Encoding: gz\xffip\r\n"
                .to_vec();
        let zipped = gzip(page);
        raw.extend_from_slice(
            format!(
                "Content-Length: {}\r\nConnection: close\r\n\r\n",
                zipped.len()
            )
            .as_bytes(),
        );
        raw.extend_from_slice(&zipped);
        let base = serve(vec![raw]);
        assert!(matches!(local(&base), Err(FetchError::Network(_))));
    }
}
