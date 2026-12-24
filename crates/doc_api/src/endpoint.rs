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

/// A new endpoint for this process: a socket file in a folder only this user can open
/// (Unix), or a named pipe with an unguessable name (Windows).
pub fn new_endpoint() -> io::Result<String> {
    let id = &new_token()?[..16];
    #[cfg(unix)]
    {
        let dir = private_dir()?;
        Ok(dir
            .join(format!("api-{}-{id}.sock", std::process::id()))
            .to_string_lossy()
            .into_owned())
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

/// `$XDG_RUNTIME_DIR/doc-editor`, else `<temp>/doc-editor-<uid>`: made with mode 0700, and
/// refused if it is a link, or someone else's, or others can open it.
#[cfg(unix)]
fn private_dir() -> io::Result<std::path::PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let uid = unsafe { libc::geteuid() };
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()) {
        Some(runtime) => std::path::PathBuf::from(runtime).join("doc-editor"),
        None => std::env::temp_dir().join(format!("doc-editor-{uid}")),
    };
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is not a folder of this user's", dir.display()),
        ));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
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
}
