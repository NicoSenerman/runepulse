use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};

use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use crate::config::is_forbidden_root;

pub const MAX_LINE_COUNT_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_SOCKET_LINE_BYTES: usize = 256 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum PathError {
    NotAbsolute,
    ContainsNul,
    Traversal,
    OutsideJail,
    SymlinkLoopOrNotFound,
}

#[derive(Clone, Debug)]
pub struct PathJail {
    roots: Vec<PathBuf>,
}

impl PathJail {
    pub fn new(raw_roots: Vec<PathBuf>) -> Self {
        let roots = raw_roots
            .into_iter()
            .filter(|p| !is_forbidden_root(p))
            .filter_map(|p| std::fs::canonicalize(p).ok())
            .filter(|p| !is_forbidden_root(p))
            .collect();
        Self { roots }
    }

    #[cfg(test)]
    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    pub fn validate(&self, raw: &str, allow_missing_leaf: bool) -> Result<PathBuf, PathError> {
        if raw.contains('\0') {
            return Err(PathError::ContainsNul);
        }
        let path = Path::new(raw);
        if !path.is_absolute() {
            return Err(PathError::NotAbsolute);
        }

        if let Ok(canon) = std::fs::canonicalize(path) {
            if self.is_within_roots(&canon) {
                return Ok(canon);
            }
            return Err(PathError::OutsideJail);
        }

        if !allow_missing_leaf {
            return Err(PathError::SymlinkLoopOrNotFound);
        }

        // Deleted file: walk up to nearest existing ancestor and validate tail segments lexically.
        let mut tail: Vec<std::ffi::OsString> = Vec::new();
        let mut cur = path;
        loop {
            if let Ok(canon_ancestor) = std::fs::canonicalize(cur) {
                if !self.is_within_roots(&canon_ancestor) {
                    return Err(PathError::OutsideJail);
                }
                let mut rebuilt = canon_ancestor;
                for seg in tail.into_iter().rev() {
                    if seg == "." || seg == ".." || seg.is_empty() {
                        return Err(PathError::Traversal);
                    }
                    rebuilt.push(&seg);
                    if let Ok(meta) = std::fs::symlink_metadata(&rebuilt)
                        && meta.file_type().is_symlink()
                    {
                        return Err(PathError::OutsideJail);
                    }
                }
                if self.is_within_roots(&rebuilt) {
                    return Ok(rebuilt);
                }
                return Err(PathError::OutsideJail);
            }
            match cur.components().next_back() {
                Some(Component::Normal(name)) => {
                    tail.push(name.to_os_string());
                    cur = cur.parent().ok_or(PathError::OutsideJail)?;
                }
                Some(Component::ParentDir | Component::CurDir) => return Err(PathError::Traversal),
                _ => return Err(PathError::OutsideJail),
            }
        }
    }

    pub fn is_within_roots(&self, canonical: &Path) -> bool {
        self.roots.iter().any(|r| canonical.starts_with(r))
    }

    pub fn is_jail_root(&self, canonical: &Path) -> bool {
        self.roots.iter().any(|r| r == canonical)
    }
}

pub fn is_secret_path(path: &Path) -> bool {
    for comp in path.components() {
        if let Component::Normal(os) = comp {
            let s = os.to_string_lossy().to_ascii_lowercase();
            if matches!(
                s.as_str(),
                ".ssh" | ".gnupg" | ".aws" | ".kube" | ".docker" | "gcloud"
            ) {
                return true;
            }
        }
    }
    let Some(name) = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
    else {
        return false;
    };

    if name == ".env"
        || name == ".envrc"
        || name.starts_with(".env.")
        || name.ends_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".p12")
        || name.ends_with(".pfx")
        || name.ends_with(".age")
        || name.ends_with(".gpg")
        || name.ends_with(".kdbx")
        || name.ends_with(".jks")
        || name.ends_with(".keystore")
        || name.ends_with(".tfstate")
        || name.ends_with(".tfvars")
        || name.ends_with("_rsa")
        || name.ends_with("_ed25519")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || name.starts_with("id_dsa")
        || matches!(
            name.as_str(),
            ".npmrc"
                | ".netrc"
                | ".pypirc"
                | ".htpasswd"
                | ".git-credentials"
                | "auth.json"
                | "credentials.json"
                | "kubeconfig"
                | "master.key"
                | "credentials.yml.enc"
        )
    {
        return true;
    }

    if name.contains("secret") || name.contains("credential") || name.contains("token") {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let is_code = matches!(
            ext.as_str(),
            "rs" | "ts"
                | "tsx"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "mts"
                | "cts"
                | "py"
                | "go"
                | "md"
                | "mdx"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "hpp"
                | "java"
                | "kt"
                | "swift"
                | "rb"
                | "php"
                | "cs"
                | "zig"
                | "css"
                | "scss"
                | "sass"
                | "less"
                | "html"
                | "svelte"
                | "vue"
                | "astro"
        );
        if !is_code {
            return true;
        }
    }

    false
}

pub struct SafeFileRead {
    pub content: Option<String>,
    pub binary: bool,
    pub truncated: bool,
    pub size_bytes: u64,
}

pub fn read_safe_file(path: &Path, max_bytes: u64) -> std::io::Result<SafeFileRead> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    let size_bytes = meta.len();
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if size_bytes > max_bytes {
        return Ok(SafeFileRead {
            content: None,
            binary: false,
            truncated: true,
            size_bytes,
        });
    }

    let mut head = [0u8; 8192];
    let head_cap = head.len().min(max_bytes as usize + 1);
    let n = file.read(&mut head[..head_cap])?;
    if n as u64 > max_bytes {
        return Ok(SafeFileRead {
            content: None,
            binary: false,
            truncated: true,
            size_bytes: n as u64,
        });
    }
    if head[..n].contains(&0) {
        return Ok(SafeFileRead {
            content: None,
            binary: true,
            truncated: false,
            size_bytes,
        });
    }

    let cap = (size_bytes.min(max_bytes) as usize).max(n);
    let mut buf = Vec::with_capacity(cap);
    buf.extend_from_slice(&head[..n]);
    let remaining = max_bytes.saturating_sub(n as u64);
    file.take(remaining.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Ok(SafeFileRead {
            content: None,
            binary: false,
            truncated: true,
            size_bytes: buf.len() as u64,
        });
    }
    if buf.contains(&0) {
        return Ok(SafeFileRead {
            content: None,
            binary: true,
            truncated: false,
            size_bytes,
        });
    }

    match String::from_utf8(buf) {
        Ok(text) => Ok(SafeFileRead {
            content: Some(text),
            binary: false,
            truncated: false,
            size_bytes,
        }),
        Err(_) => Ok(SafeFileRead {
            content: None,
            binary: true,
            truncated: false,
            size_bytes,
        }),
    }
}

pub fn count_str_lines(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let bytes = text.as_bytes();
    let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
    let total = if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines + 1
    };
    total as u32
}

pub fn count_safe_file_lines(path: &Path) -> Option<u32> {
    probe_safe_file_lines(path).0
}

/// Counts lines in a regular non-secret file while reporting whether NUL bytes marked it binary
/// (without conflating oversized >2 MB text files with binaries).
pub fn probe_safe_file_lines(path: &Path) -> (Option<u32>, bool) {
    if is_secret_path(path) {
        return (None, false);
    }
    let Ok(mut file) = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    else {
        return (None, false);
    };
    let Ok(meta) = file.metadata() else {
        return (None, false);
    };
    if !meta.is_file() || meta.len() > MAX_LINE_COUNT_BYTES {
        return (None, false);
    }
    let mut buf = [0u8; 8192];
    let mut total_bytes: u64 = 0;
    let mut newlines: u32 = 0;
    let mut last_byte: Option<u8> = None;
    loop {
        let Ok(n) = file.read(&mut buf) else {
            return (None, false);
        };
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        if chunk.contains(&0) {
            return (None, true);
        }
        total_bytes += n as u64;
        if total_bytes > MAX_LINE_COUNT_BYTES {
            return (None, false);
        }
        for &b in chunk {
            if b == b'\n' {
                newlines = newlines.saturating_add(1);
            }
        }
        last_byte = Some(chunk[n - 1]);
    }
    let lines = match last_byte {
        None => Some(0),
        Some(b'\n') => Some(newlines),
        Some(_) => Some(newlines.saturating_add(1)),
    };
    (lines, false)
}

/// Result of reading a newline-delimited frame with a byte cap.
pub enum CappedLine {
    Complete(String),
    /// Frame exceeded `max_bytes`; carries a small UTF-8 prefix so callers can rescue metadata
    /// (e.g. `toolCallId` on oversized `tool_execution_end` frames) without buffering megabytes.
    OverflowPrefix(String),
}

/// Reads a single newline-delimited line up to `max_bytes`, discarding oversized frames.
pub async fn read_line_capped<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    match read_line_or_overflow_prefix(reader, buf, max_bytes, 0).await? {
        None => Ok(None),
        Some(CappedLine::Complete(s)) => Ok(Some(s)),
        Some(CappedLine::OverflowPrefix(_)) => Ok(Some(String::new())),
    }
}

pub async fn read_line_or_overflow_prefix<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
    overflow_prefix_bytes: usize,
) -> std::io::Result<Option<CappedLine>> {
    buf.clear();
    let mut overflowed = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !overflowed {
                return Ok(None);
            }
            break;
        }
        if let Some(nl) = available.iter().position(|&b| b == b'\n') {
            let chunk = &available[..=nl];
            if !overflowed && buf.len() + chunk.len() <= max_bytes {
                buf.extend_from_slice(chunk);
            } else {
                if !overflowed && overflow_prefix_bytes > 0 && buf.len() < overflow_prefix_bytes {
                    let take = (overflow_prefix_bytes - buf.len()).min(chunk.len());
                    buf.extend_from_slice(&chunk[..take]);
                }
                overflowed = true;
            }
            let consumed = nl + 1;
            reader.consume(consumed);
            break;
        } else {
            let len = available.len();
            if !overflowed && buf.len() + len <= max_bytes {
                buf.extend_from_slice(available);
            } else {
                if !overflowed && overflow_prefix_bytes > 0 && buf.len() < overflow_prefix_bytes {
                    let take = (overflow_prefix_bytes - buf.len()).min(len);
                    buf.extend_from_slice(&available[..take]);
                }
                overflowed = true;
            }
            reader.consume(len);
        }
    }
    if overflowed {
        let keep = buf.len().min(overflow_prefix_bytes);
        return Ok(Some(CappedLine::OverflowPrefix(
            String::from_utf8_lossy(&buf[..keep]).into_owned(),
        )));
    }
    Ok(Some(CappedLine::Complete(
        String::from_utf8_lossy(buf).into_owned(),
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn rejects_home_and_root_as_jail_roots() {
        let home = crate::config::home_dir();
        assert!(is_forbidden_root(&home));
        assert!(is_forbidden_root(Path::new("/")));
        assert!(is_forbidden_root(Path::new("/tmp")));
        let jail = PathJail::new(vec![home.clone(), PathBuf::from("/")]);
        assert!(jail.roots().is_empty());
    }

    #[test]
    fn jail_blocks_traversal_and_symlink_escape_and_allows_deleted_leaf() {
        let base = std::env::temp_dir().join(format!("runepulse-jail-test-{}", std::process::id()));
        let allowed = base.join("projects");
        let outside = base.join("outside");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(allowed.join("repo/src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(allowed.join("repo/src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(outside.join("secret.txt"), "topsecret").unwrap();
        symlink(outside.join("secret.txt"), allowed.join("repo/escape.txt")).unwrap();

        let jail = PathJail::new(vec![allowed.clone()]);
        assert!(
            jail.validate(allowed.join("repo/src/main.rs").to_str().unwrap(), false)
                .is_ok()
        );
        assert_eq!(
            jail.validate(allowed.join("repo/escape.txt").to_str().unwrap(), false),
            Err(PathError::OutsideJail)
        );
        assert_eq!(
            jail.validate(
                allowed
                    .join("repo/../../outside/secret.txt")
                    .to_str()
                    .unwrap(),
                true
            ),
            Err(PathError::OutsideJail)
        );
        let deleted = allowed.join("repo/src/deleted.rs");
        assert!(jail.validate(deleted.to_str().unwrap(), true).is_ok());
        assert_eq!(
            jail.validate(deleted.to_str().unwrap(), false),
            Err(PathError::SymlinkLoopOrNotFound)
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn secret_denylist_catches_dotenv_variants_and_keys() {
        assert!(is_secret_path(Path::new("/a/b/.env")));
        assert!(is_secret_path(Path::new("/a/b/.envrc")));
        assert!(is_secret_path(Path::new("/a/b/.env.local")));
        assert!(is_secret_path(Path::new("/a/b/.prod.env")));
        assert!(is_secret_path(Path::new("/a/b/.staging.env")));
        assert!(is_secret_path(Path::new("/a/b/server.pem")));
        assert!(is_secret_path(Path::new("/a/b/id_ed25519")));
        assert!(is_secret_path(Path::new("/a/.ssh/config")));
        assert!(is_secret_path(Path::new("/a/.kube/config")));
        assert!(is_secret_path(Path::new("/a/b/auth.json")));
        assert!(is_secret_path(Path::new("/a/b/app-secrets.json")));
        assert!(is_secret_path(Path::new("/a/b/api-tokens.yaml")));
        assert!(is_secret_path(Path::new("/a/b/terraform.tfstate")));
        assert!(!is_secret_path(Path::new("/a/b/tokens.rs")));
        assert!(!is_secret_path(Path::new("/a/b/theme-tokens.css")));
        assert!(!is_secret_path(Path::new("/a/b/main.rs")));
    }

    #[test]
    fn read_safe_file_and_line_count_handle_binary_cap_and_lines() {
        let base = std::env::temp_dir().join(format!("runepulse-read-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let bin = base.join("img.bin");
        std::fs::write(&bin, b"PNG\0\x01\x02").unwrap();
        let r = read_safe_file(&bin, 1024).unwrap();
        assert!(r.binary);
        assert!(r.content.is_none());
        assert_eq!(count_safe_file_lines(&bin), None);

        let big = base.join("big.txt");
        std::fs::write(&big, "a".repeat(2048)).unwrap();
        let r2 = read_safe_file(&big, 1024).unwrap();
        assert!(r2.truncated);
        assert!(r2.content.is_none());

        let txt = base.join("three.rs");
        std::fs::write(&txt, "a\nb\nc").unwrap();
        assert_eq!(count_safe_file_lines(&txt), Some(3));
        std::fs::write(&txt, "a\nb\nc\n").unwrap();
        assert_eq!(count_safe_file_lines(&txt), Some(3));

        let _ = std::fs::remove_dir_all(&base);
    }
}
