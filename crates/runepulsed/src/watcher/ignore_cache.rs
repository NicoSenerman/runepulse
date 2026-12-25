use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::git::check_ignored_batch_blocking;
use crate::noise::is_fs_ignored_dir_name;

const IGNORE_CACHE_TTL: Duration = Duration::from_secs(60);
const IGNORE_CACHE_MAX_ENTRIES: usize = 2048;

/// Collects non-ignored directories under `root` level-by-level, pruning both built-in noise dirs
/// and `.gitignore`-matched subtrees before descending so Linux inotify stays clean and fast.
pub(super) fn collect_watchable_dirs(
    git_root: Option<&Path>,
    start: &Path,
    cap: usize,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut frontier: VecDeque<PathBuf> = VecDeque::new();
    frontier.push_back(start.to_path_buf());

    while !frontier.is_empty() && dirs.len() < cap {
        let level: Vec<PathBuf> = frontier.drain(..).collect();
        let mut next_candidates: Vec<PathBuf> = Vec::new();

        for dir in level {
            if dirs.len() >= cap {
                break;
            }
            dirs.push(dir.clone());
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in rd.flatten() {
                let p = entry.path();
                let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if is_fs_ignored_dir_name(name) {
                    continue;
                }
                if let Ok(meta) = std::fs::symlink_metadata(&p)
                    && meta.is_dir()
                    && !meta.file_type().is_symlink()
                {
                    next_candidates.push(p);
                }
            }
        }

        if next_candidates.is_empty() {
            break;
        }

        let ignored_rels = if let Some(root) = git_root {
            let rels: Vec<String> = next_candidates
                .iter()
                .filter_map(|p| p.strip_prefix(root).ok())
                .map(|r| format!("{}/", r.to_string_lossy()))
                .collect();
            check_ignored_batch_blocking(root, &rels)
        } else {
            HashSet::new()
        };

        for cand in next_candidates {
            if let Some(root) = git_root
                && let Ok(rel) = cand.strip_prefix(root)
                && ignored_rels.contains(rel.to_string_lossy().as_ref())
            {
                continue;
            }
            frontier.push_back(cand);
        }
    }
    dirs
}

#[derive(Default)]
pub(super) struct RepoIgnoreCache {
    entries: HashMap<String, (bool, Instant)>,
}

impl RepoIgnoreCache {
    pub(super) fn get_fresh(&self, rel: &str, now: Instant) -> Option<bool> {
        let (ignored, at) = self.entries.get(rel)?;
        if now.duration_since(*at) <= IGNORE_CACHE_TTL {
            Some(*ignored)
        } else {
            None
        }
    }

    pub(super) fn ancestor_ignored(&self, rel: &str, now: Instant) -> bool {
        let mut cur = Path::new(rel);
        while let Some(parent) = cur.parent() {
            let s = parent.to_string_lossy();
            if s.is_empty() {
                break;
            }
            if self.get_fresh(s.as_ref(), now) == Some(true) {
                return true;
            }
            cur = parent;
        }
        false
    }

    pub(super) fn insert(&mut self, rel: String, ignored: bool, now: Instant) {
        if self.entries.len() >= IGNORE_CACHE_MAX_ENTRIES {
            self.entries
                .retain(|_, (_, at)| now.duration_since(*at) <= IGNORE_CACHE_TTL);
            if self.entries.len() >= IGNORE_CACHE_MAX_ENTRIES {
                self.entries.clear();
            }
        }
        self.entries.insert(rel, (ignored, now));
    }
}
