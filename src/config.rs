//! Small per-user files, kept outside the library: this server's id and the saved devices.

use std::io;
use std::path::{Path, PathBuf};

use tracing::warn;

const SERVER_ID_FILE: &str = "server-id";

/// `$XDG_CONFIG_HOME/runami`, or `~/.config/runami`.
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        // The XDG specification says relative paths must be ignored.
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::home_dir().map(|home| home.join(".config")))
        .map(|dir| dir.join("runami"))
}

/// Replaces a file in one step, so a crash can't leave half of it behind.
pub fn write_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, contents)?;
    std::fs::rename(&temporary, path)
}

/// Server ids are used in URLs and shown to other devices, so only plain ones are accepted.
pub fn is_valid_server_id(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Returns the saved server id, creating it on the first run.
pub fn load_server_id(dir: Option<&Path>) -> String {
    let path = dir.map(|dir| dir.join(SERVER_ID_FILE));
    if let Some(saved) = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()) {
        let saved = saved.trim();
        if is_valid_server_id(saved) {
            return saved.to_string();
        }
    }

    let id = random_uuid();
    let result = match &path {
        Some(path) => write_file(path, id.as_bytes()),
        None => Err(io::Error::other("no home directory")),
    };
    if let Err(e) = result {
        warn!("Could not save the server id, it will change on restart: {}", e);
    }
    id
}

/// A version 4 UUID.
fn random_uuid() -> String {
    let mut bytes: [u8; 16] = rand::random();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_id_is_created_once_and_kept() {
        let dir = std::env::temp_dir().join(format!("runami-id-{}", std::process::id()));
        let first = load_server_id(Some(&dir));
        assert_eq!(first.len(), 36);
        assert!(is_valid_server_id(&first));
        assert_eq!(load_server_id(Some(&dir)), first);

        std::fs::write(dir.join(SERVER_ID_FILE), "<bad>").unwrap();
        assert!(is_valid_server_id(&load_server_id(Some(&dir))));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
