//! Reading a PDF's text in a helper process.
//!
//! PDF parsing can't be made safe inside the app: a crafted file of a few hundred bytes can
//! overflow the parser's stack (which `catch_unwind` can't catch), and a small one can
//! inflate to gigabytes. So the app runs this binary again as a helper (`--pdf-text-helper`),
//! sends it the bytes, and kills it if it runs too long. A crash or runaway ends only the
//! helper; the viewer then says the PDF couldn't be read.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use doc_kernel::files::{BINARY_READ_LIMIT, extract_pdf_text};

/// The argument that makes this binary a PDF text helper.
const HELPER_ARG: &str = "--pdf-text-helper";
/// How long the helper may take before it is stopped.
const TIME_LIMIT: Duration = Duration::from_secs(20);
/// The most text read back from the helper (the text of 500 pages fits well inside this).
const MAX_OUTPUT: u64 = 64 * 1024 * 1024;
/// How much memory the helper may use, where the system enforces it.
#[cfg(unix)]
const MEMORY_LIMIT: u64 = 1536 * 1024 * 1024;

/// When started as a helper, read a PDF from stdin, write its text to stdout and exit.
pub fn run_if_helper() {
    if std::env::args().nth(1).as_deref() != Some(HELPER_ARG) {
        return;
    }
    limit_memory();
    let mut bytes = Vec::new();
    let _ = std::io::stdin()
        .take(BINARY_READ_LIMIT + 1)
        .read_to_end(&mut bytes);
    let out = encode(extract_pdf_text(&bytes));
    let _ = std::io::stdout().write_all(&out);
    std::process::exit(0);
}

#[cfg(unix)]
fn limit_memory() {
    let limit = libc::rlimit {
        rlim_cur: MEMORY_LIMIT as libc::rlim_t,
        rlim_max: MEMORY_LIMIT as libc::rlim_t,
    };
    // SAFETY: setrlimit only reads the struct passed by reference.
    unsafe {
        libc::setrlimit(libc::RLIMIT_AS, &limit);
        libc::setrlimit(libc::RLIMIT_DATA, &limit);
    }
}

#[cfg(not(unix))]
fn limit_memory() {}

/// Read a PDF's text in a helper process (see the module docs).
pub fn read_pdf_text(bytes: &[u8]) -> Result<Vec<String>, String> {
    let failed = || "This PDF couldn't be read: it may be damaged.".to_owned();
    let exe = std::env::current_exe().map_err(|_| failed())?;
    let mut child = Command::new(exe)
        .arg(HELPER_ARG)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start reading this PDF ({e})."))?;
    let mut stdin = child.stdin.take().ok_or_else(failed)?;
    let input = bytes.to_vec();
    // Feed and drain on threads, so a full pipe never stalls either side.
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let mut stdout = child.stdout.take().ok_or_else(failed)?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        // One byte past the limit shows the text was cut.
        let _ = (&mut stdout).take(MAX_OUTPUT + 1).read_to_end(&mut out);
        out
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if started.elapsed() < TIME_LIMIT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let _ = writer.join();
    let out = reader.join().unwrap_or_default();
    let Some(status) = status else {
        return Err("This PDF took too long to read. Open it in its app.".into());
    };
    if !status.success() {
        return Err(failed());
    }
    decode(&out).ok_or_else(failed)?
}

/// The helper's answer: `O` and each page followed by a NUL, or `E` and the reason.
fn encode(result: Result<Vec<String>, String>) -> Vec<u8> {
    match result {
        Ok(pages) => {
            let mut out = b"O".to_vec();
            for page in &pages {
                out.extend(page.bytes().filter(|&b| b != 0));
                out.push(0);
            }
            out
        }
        Err(reason) => [b"E".as_slice(), reason.as_bytes()].concat(),
    }
}

/// [`encode`]'s answer read back; `None` if it isn't one.
fn decode(out: &[u8]) -> Option<Result<Vec<String>, String>> {
    if out.len() as u64 > MAX_OUTPUT {
        return Some(Err(
            "This PDF has more text than can be shown. Open it in its app.".into(),
        ));
    }
    match out.split_first() {
        Some((b'O', rest)) => Some(Ok(String::from_utf8_lossy(rest)
            .split_terminator('\0')
            .map(str::to_owned)
            .collect())),
        Some((b'E', rest)) => Some(Err(String::from_utf8_lossy(rest).into_owned())),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_round_trip_through_the_helper_format() {
        let pages = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for case in [pages(&[]), pages(&[""]), pages(&["one", "", "three"])] {
            assert_eq!(decode(&encode(Ok(case.clone()))), Some(Ok(case)));
        }
        assert_eq!(
            decode(&encode(Err("bad".into()))),
            Some(Err("bad".to_string()))
        );
        assert_eq!(decode(b""), None);
        let mut big = b"O".to_vec();
        big.resize(MAX_OUTPUT as usize + 1, b'x');
        assert!(matches!(decode(&big), Some(Err(_))));
    }
}
