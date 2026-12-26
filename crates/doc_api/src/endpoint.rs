//! Where the app listens, and the token that proves a client may talk to it.

use std::io;

use interprocess::local_socket::Name;
#[cfg(unix)]
use interprocess::local_socket::{GenericFilePath, ToFsName};
#[cfg(windows)]
use interprocess::local_socket::{GenericNamespaced, ToNsName};

/// The variable that tells a shell (and `doc` in it) where the editor listens.
pub const ENV_ENDPOINT: &str = "DOC_EDITOR_ENDPOINT";
/// The variable holding the token for that endpoint.
pub const ENV_TOKEN: &str = "DOC_EDITOR_TOKEN";

/// A fresh random token: 32 bytes as hex.
pub fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// Whether two tokens match, taking the same time whatever the difference.
pub fn tokens_match(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// The longest socket path used. `sun_path` holds 104 bytes on macOS and the BSDs (108 on
/// Linux), including the final NUL, and macOS's per-user `$TMPDIR` alone is about 50.
#[cfg(unix)]
const MAX_SOCKET_PATH: usize = 100;

/// A new endpoint for this process: a socket file in a folder only this user can open
/// (Unix), or a named pipe with an unguessable name (Windows).
pub fn new_endpoint() -> io::Result<String> {
    let id = &new_token()?[..16];
    #[cfg(unix)]
    {
        socket_path(&socket_folders(), &format!("api-{id}.sock"))
    }
    #[cfg(windows)]
    {
        Ok(format!("doc-editor-api-{}-{id}", std::process::id()))
    }
}

/// The socket name for an endpoint string.
pub fn endpoint_name(endpoint: &str) -> io::Result<Name<'_>> {
    #[cfg(unix)]
    {
        endpoint.to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        endpoint.to_ns_name::<GenericNamespaced>()
    }
}

/// The socket's path: `file` in the first of `folders` (parent, folder name) that can be made
/// private and gives a path short enough for a socket.
#[cfg(unix)]
fn socket_path(folders: &[(std::path::PathBuf, String)], file: &str) -> io::Result<String> {
    let mut failure = None;
    for (parent, name) in folders {
        match private_dir(parent, name) {
            Ok(dir) => {
                let path = dir.join(file);
                if path.as_os_str().len() <= MAX_SOCKET_PATH {
                    return Ok(path.to_string_lossy().into_owned());
                }
                failure = Some(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} is too long for a socket", path.display()),
                ));
            }
            Err(e) => failure = Some(e),
        }
    }
    Err(failure.unwrap_or_else(|| io::Error::other("no folder for the editor API's socket")))
}

/// Where the socket's folder may go, best first: `$XDG_RUNTIME_DIR/doc-editor` (when it is an
/// absolute path), `<temp>/doc-editor-<uid>`, then `/tmp/doc-editor-<uid>` (short, for a long
/// `$TMPDIR`).
#[cfg(unix)]
fn socket_folders() -> Vec<(std::path::PathBuf, String)> {
    let uid = unsafe { libc::geteuid() };
    let mut folders = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|d| d.is_absolute())
    {
        folders.push((runtime, "doc-editor".to_owned()));
    }
    let temp = std::env::temp_dir();
    let tmp = std::path::PathBuf::from("/tmp");
    if temp != tmp {
        folders.push((temp, format!("doc-editor-{uid}")));
    }
    folders.push((tmp, format!("doc-editor-{uid}")));
    folders
}

/// `parent/name`, made with mode 0700, and refused if it is a link, or someone else's; others'
/// access is removed. When the name is taken by something that isn't this user's folder
/// (another user can make it first in a shared `/tmp`), a folder `name-<8 hex>` that an
/// earlier launch made is reused if it is this user's, a real folder and mode 0700; otherwise
/// a new one with a random suffix is made. Creating it fails if it exists, so it is never
/// someone else's.
#[cfg(unix)]
fn private_dir(parent: &std::path::Path, name: &str) -> io::Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;

    let dir = parent.join(name);
    match claim_dir(&dir) {
        Ok(()) => Ok(dir),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            if let Some(earlier) = earlier_private_dir(parent, name) {
                return Ok(earlier);
            }
            let fresh = parent.join(format!("{name}-{}", &new_token()?[..8]));
            std::fs::DirBuilder::new().mode(0o700).create(&fresh)?;
            claim_dir(&fresh)?;
            Ok(fresh)
        }
        Err(e) => Err(e),
    }
}

/// A `parent/name-<8 hex>` folder made by an earlier launch (see [`private_dir`]): this user's,
/// not a link, and mode exactly 0700. Without this every launch would leave one more folder
/// behind while the usual name stays taken.
#[cfg(unix)]
fn earlier_private_dir(parent: &std::path::Path, name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::MetadataExt;

    let uid = unsafe { libc::geteuid() };
    let prefix = format!("{name}-");
    let mut found: Vec<std::path::PathBuf> = std::fs::read_dir(parent)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_prefix(&prefix))
                .is_some_and(|suffix| {
                    suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
                })
        })
        .map(|entry| entry.path())
        .filter(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|meta| {
                meta.is_dir() && meta.uid() == uid && meta.mode() & 0o777 == 0o700
            })
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

#[cfg(unix)]
fn claim_dir(dir: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let uid = unsafe { libc::geteuid() };
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a folder of this user's", dir.display()),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_random_and_compared_exactly() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(tokens_match(&a, &a.clone()));
        assert!(!tokens_match(&a, &b));
        assert!(!tokens_match(&a, &a[..63]));
    }

    #[cfg(unix)]
    #[test]
    fn the_socket_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let endpoint = new_endpoint().unwrap();
        let dir = std::path::Path::new(&endpoint).parent().unwrap();
        let mode = std::fs::metadata(dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[cfg(unix)]
    #[test]
    fn a_taken_folder_name_or_a_long_path_falls_back() {
        use std::os::unix::fs::PermissionsExt;
        let parent = tempfile::tempdir().unwrap();
        // Someone else's folder (here: a link) under the usual name.
        std::os::unix::fs::symlink("/", parent.path().join("doc-editor-x")).unwrap();
        let dir = private_dir(parent.path(), "doc-editor-x").unwrap();
        assert_ne!(dir, parent.path().join("doc-editor-x"));
        assert!(dir.starts_with(parent.path()));
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        // The next launch reuses that folder instead of making one more.
        assert_eq!(private_dir(parent.path(), "doc-editor-x").unwrap(), dir);
        let folders = || {
            std::fs::read_dir(parent.path())
                .unwrap()
                .filter(|e| {
                    e.as_ref()
                        .unwrap()
                        .file_name()
                        .to_string_lossy()
                        .starts_with("doc-editor-x-")
                })
                .count()
        };
        assert_eq!(folders(), 1);
        // A folder others can open is not reused (nor changed).
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let next = private_dir(parent.path(), "doc-editor-x").unwrap();
        assert_ne!(next, dir);
        assert_eq!(folders(), 2);
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o755
        );

        // A folder whose socket path would be too long is skipped for the next one.
        let deep = parent.path().join("d".repeat(MAX_SOCKET_PATH));
        std::fs::create_dir(&deep).unwrap();
        let short = tempfile::tempdir_in("/tmp").unwrap();
        let path = socket_path(
            &[
                (deep, "doc-editor-x".into()),
                (short.path().to_path_buf(), "doc-editor-x".into()),
            ],
            "api-0123456789abcdef.sock",
        )
        .unwrap();
        assert!(path.starts_with(short.path().to_str().unwrap()));
        assert!(path.len() <= MAX_SOCKET_PATH);
    }
}

/// A pipe's security descriptor that lets only the user running the editor open it (the
/// default would let every local user read it).
#[cfg(windows)]
pub(crate) fn only_this_user()
-> io::Result<interprocess::os::windows::security_descriptor::SecurityDescriptor> {
    use interprocess::os::windows::security_descriptor::SecurityDescriptor;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    // SAFETY: each call gets valid pointers and lengths; the token handle is closed and the
    // SID string freed before returning.
    let sid = unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
        // u64s, so the buffer is aligned for TOKEN_USER.
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        let ok = GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len);
        let err = io::Error::last_os_error();
        CloseHandle(token);
        if ok == 0 {
            return Err(err);
        }
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text: *mut u16 = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return Err(io::Error::last_os_error());
        }
        let n = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, n));
        LocalFree(text.cast());
        sid
    };
    // Protected DACL: full access for this user, nobody else.
    let sddl = widestring::U16CString::from_str(format!("D:P(A;;GA;;;{sid})"))
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    SecurityDescriptor::deserialize(&sddl)
}
