use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use similar::TextDiff;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const EMPTY_TREE_HASH: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const GIT_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_ROOT_CACHE_TTL: Duration = Duration::from_secs(30);

type GitRootCacheMap = HashMap<PathBuf, (Option<PathBuf>, Instant)>;

pub fn find_git_root(path: &Path) -> Option<PathBuf> {
    static CACHE: OnceLock<Mutex<GitRootCacheMap>> = OnceLock::new();
    let start_dir = if path.is_dir() { path } else { path.parent()? };
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    if let Ok(guard) = cache.lock()
        && let Some((cached, at)) = guard.get(start_dir)
        && now.duration_since(*at) <= GIT_ROOT_CACHE_TTL
    {
        return cached.clone();
    }

    let mut cur = Some(start_dir);
    let mut found = None;
    while let Some(dir) = cur {
        if dir.join(".git").exists() {
            found = Some(dir.to_path_buf());
            break;
        }
        cur = dir.parent();
    }
    if let Ok(mut guard) = cache.lock() {
        if guard.len() >= 512 {
            guard.retain(|_, (_, at)| now.duration_since(*at) <= GIT_ROOT_CACHE_TTL);
            if guard.len() >= 512 {
                guard.clear();
            }
        }
        guard.insert(start_dir.to_path_buf(), (found.clone(), now));
    }
    found
}

async fn run_git(root: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .kill_on_drop(true);
    let output = tokio::time::timeout(GIT_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn repo_branch(root: &Path) -> Option<String> {
    let out = run_git(root, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    let trimmed = out.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitFileStat {
    pub status: String,
    pub added: u32,
    pub removed: u32,
}

pub fn parse_porcelain_branch_header(header: &str) -> Option<String> {
    let rest = header.strip_prefix("## ")?.trim();
    if rest.is_empty() {
        return None;
    }
    if let Some(after) = rest.strip_prefix("No commits yet on ") {
        let b = after.trim();
        return if b.is_empty() {
            None
        } else {
            Some(b.to_string())
        };
    }
    if let Some(after) = rest.strip_prefix("Initial commit on ") {
        let b = after.trim();
        return if b.is_empty() {
            None
        } else {
            Some(b.to_string())
        };
    }
    if rest.starts_with("HEAD (") {
        return Some("HEAD".to_string());
    }
    let branch = rest.split("...").next().unwrap_or(rest).trim();
    if branch.is_empty() {
        None
    } else {
        Some(branch.to_string())
    }
}

pub fn parse_porcelain_z(
    porcelain: &str,
    map: &mut HashMap<String, GitFileStat>,
) -> Option<String> {
    let mut branch: Option<String> = None;
    let mut iter = porcelain.split('\0');
    while let Some(entry) = iter.next() {
        if entry.starts_with("## ") {
            branch = parse_porcelain_branch_header(entry);
            continue;
        }
        let Some(code_raw) = entry.get(..2) else {
            continue;
        };
        let Some(rel_raw) = entry.get(3..) else {
            continue;
        };
        if rel_raw.is_empty() {
            continue;
        }
        let code = code_raw.trim().to_string();
        let rel = rel_raw.to_string();
        if code.starts_with('R') || code.starts_with('C') {
            let _ = iter.next();
        }
        map.entry(rel).or_default().status = if code.is_empty() {
            "M".to_string()
        } else {
            code
        };
    }
    branch
}

pub fn parse_numstat_z(numstat: &str, map: &mut HashMap<String, GitFileStat>) {
    for entry in numstat.split('\0') {
        if entry.is_empty() {
            continue;
        }
        let mut parts = entry.splitn(3, '\t');
        let (Some(a), Some(r), Some(rel)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        let added = a.parse::<u32>().unwrap_or(0);
        let removed = r.parse::<u32>().unwrap_or(0);
        let st = map.entry(rel.to_string()).or_default();
        st.added = added;
        st.removed = removed;
        if st.status.is_empty() {
            st.status = "M".to_string();
        }
    }
}

/// Batched `.gitignore` check using `git check-ignore --stdin -z`.
/// Note: exit status 0 = some ignored, 1 = none ignored, 128 = error.
pub async fn check_ignored_batch(root: &Path, rel_paths: &[String]) -> HashSet<String> {
    if rel_paths.is_empty() {
        return HashSet::new();
    }
    let mut cmd = Command::new("git");
    cmd.arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--stdin", "-z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(mut child) = cmd.spawn() else {
        return HashSet::new();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = Vec::with_capacity(rel_paths.len() * 32);
        for p in rel_paths {
            payload.extend_from_slice(p.as_bytes());
            payload.push(0);
        }
        let _ = stdin.write_all(&payload).await;
        drop(stdin);
    }
    let Ok(Ok(output)) = tokio::time::timeout(GIT_TIMEOUT, child.wait_with_output()).await else {
        return HashSet::new();
    };
    // Exit 0 => ignored matches printed; exit 1 => none ignored; other => fail open
    if output.status.code() != Some(0) {
        return HashSet::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
        .collect()
}

/// Blocking variant of `check_ignored_batch` for BFS watch tree construction.
pub fn check_ignored_batch_blocking(root: &Path, rel_paths: &[String]) -> HashSet<String> {
    use std::io::Write;
    if rel_paths.is_empty() {
        return HashSet::new();
    }
    let Ok(mut child) = std::process::Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(["check-ignore", "--stdin", "-z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return HashSet::new();
    };
    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = Vec::with_capacity(rel_paths.len() * 32);
        for p in rel_paths {
            payload.extend_from_slice(p.as_bytes());
            payload.push(0);
        }
        let _ = stdin.write_all(&payload);
        drop(stdin);
    }
    let Ok(output) = child.wait_with_output() else {
        return HashSet::new();
    };
    if output.status.code() != Some(0) {
        return HashSet::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim_end_matches('/').to_string())
        .collect()
}

/// Runs `git status --porcelain=v1 --branch -z -uall` and `git diff HEAD --numstat` concurrently,
/// cutting 4 sequential git subprocesses down to 2 parallel calls.
/// Returns `None` if `git status` fails (timeout, lock, or non-git directory) so callers never
/// misinterpret a failed poll as a clean commit.
pub async fn repo_branch_and_status_numstat(
    root: &Path,
) -> Option<(Option<String>, HashMap<String, GitFileStat>)> {
    let status_fut = run_git(
        root,
        &["status", "--porcelain=v1", "--branch", "-z", "-uall"],
    );
    let diff_fut = async {
        let args_head = [
            "-c",
            "core.quotepath=false",
            "diff",
            "HEAD",
            "--numstat",
            "--no-renames",
            "-z",
        ];
        if let Some(out) = run_git(root, &args_head).await {
            return Some(out);
        }
        let args_empty = [
            "-c",
            "core.quotepath=false",
            "diff",
            EMPTY_TREE_HASH,
            "--numstat",
            "--no-renames",
            "-z",
        ];
        run_git(root, &args_empty).await
    };

    let (porcelain, numstat) = tokio::join!(status_fut, diff_fut);
    let porcelain = porcelain?;
    let mut map: HashMap<String, GitFileStat> = HashMap::new();
    let branch = parse_porcelain_z(&porcelain, &mut map);
    if let Some(ns) = numstat {
        parse_numstat_z(&ns, &mut map);
    }
    Some((branch, map))
}

pub async fn is_path_tracked_in_git(root: &Path, rel: &str) -> bool {
    run_git(root, &["ls-files", "--error-unmatch", "--", rel])
        .await
        .is_some()
}

pub async fn git_show_head_file(root: &Path, rel: &str, max_bytes: usize) -> Option<String> {
    let spec = format!("HEAD:{rel}");
    let content = run_git(root, &["show", &spec]).await?;
    if content.len() > max_bytes || content.as_bytes().contains(&0) {
        return None;
    }
    Some(content)
}

pub async fn file_head_diff(root: &Path, rel: &str) -> Option<(String, u32, u32)> {
    let diff = match run_git(root, &["diff", "HEAD", "--unified=3", "--", rel]).await {
        Some(d) => d,
        None => run_git(root, &["diff", EMPTY_TREE_HASH, "--unified=3", "--", rel]).await?,
    };
    if diff.trim().is_empty() {
        return None;
    }
    let (added, removed) = count_unified_diff_lines(&diff);
    Some((diff, added, removed))
}

pub fn unified_diff_from_texts(
    old_label: &str,
    new_label: &str,
    old_text: &str,
    new_text: &str,
) -> Option<(String, u32, u32)> {
    if old_text == new_text {
        return None;
    }
    let diff = TextDiff::from_lines(old_text, new_text);
    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header(old_label, new_label)
        .to_string();
    if unified.trim().is_empty() {
        return None;
    }
    let (added, removed) = count_unified_diff_lines(&unified);
    Some((unified, added, removed))
}

fn count_unified_diff_lines(diff: &str) -> (u32, u32) {
    let mut added = 0u32;
    let mut removed = 0u32;
    for line in diff.lines() {
        if line.starts_with("+++") || line.starts_with("---") || line.starts_with("@@") {
            continue;
        }
        if line.starts_with('+') {
            added += 1;
        } else if line.starts_with('-') {
            removed += 1;
        }
    }
    (added, removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unified_diff_counts_lines() {
        let (diff, added, removed) =
            unified_diff_from_texts("a/foo.rs", "b/foo.rs", "a\nb\nc\n", "a\nx\ny\nc\n").unwrap();
        assert!(diff.contains("--- a/foo.rs"));
        assert_eq!(added, 2);
        assert_eq!(removed, 1);
    }

    #[test]
    fn parses_porcelain_and_numstat_nul_delimited() {
        let mut map = HashMap::new();
        let branch = parse_porcelain_z(
            "## main...origin/main\0 M src/lib.rs\0?? src/new.rs\0R  new_name.rs\0old_name.rs\0",
            &mut map,
        );
        parse_numstat_z("12\t4\tsrc/lib.rs\0-\t-\tbin.png\0", &mut map);
        assert_eq!(branch.as_deref(), Some("main"));
        assert_eq!(map["src/lib.rs"].status, "M");
        assert_eq!(map["src/lib.rs"].added, 12);
        assert_eq!(map["src/lib.rs"].removed, 4);
        assert_eq!(map["src/new.rs"].status, "??");
        assert_eq!(map["new_name.rs"].status, "R");
        assert!(!map.contains_key("old_name.rs"));
        assert_eq!(map["bin.png"].status, "M");
    }
}
