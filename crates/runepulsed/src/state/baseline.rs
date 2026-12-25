use std::collections::HashMap;
use std::path::Path;

use crate::git::{find_git_root, git_show_head_file};
use crate::security::{is_secret_path, read_safe_file};

use super::{AppState, now_ms};

const BASELINE_MAX_BYTES: usize = 16 * 1024 * 1024;
const BASELINE_FILE_CAP_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug)]
pub struct FileBaseline {
    pub session_content: Option<String>,
    pub turn_content: Option<String>,
    pub has_preexisting_dirty: bool,
    pub approx_bytes: usize,
    pub last_used_ms: u64,
}

#[derive(Default)]
pub(super) struct BaselineCache {
    entries: HashMap<String, FileBaseline>,
    total_bytes: usize,
}

impl BaselineCache {
    pub(super) fn contains(&self, path: &str) -> bool {
        self.entries.contains_key(path)
    }

    pub(super) fn get(&self, path: &str) -> Option<&FileBaseline> {
        self.entries.get(path)
    }

    pub(super) fn remove(&mut self, path: &str) {
        if let Some(removed) = self.entries.remove(path) {
            self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
        }
    }

    /// Resets an untracked/added file's session baseline to empty (`0L`) when a raced write
    /// mistakenly captured post-write content as `session_content`.
    pub(super) fn reset_session_empty(&mut self, path: &str, ts: u64) {
        if let Some(existing) = self.entries.get_mut(path) {
            let old_bytes = existing.approx_bytes;
            existing.session_content = Some(String::new());
            let new_bytes = existing.turn_content.as_ref().map_or(0, String::len);
            existing.approx_bytes = new_bytes;
            existing.last_used_ms = ts;
            self.total_bytes = self
                .total_bytes
                .saturating_sub(old_bytes)
                .saturating_add(new_bytes);
        } else {
            self.entries.insert(
                path.to_string(),
                FileBaseline {
                    session_content: Some(String::new()),
                    turn_content: Some(String::new()),
                    has_preexisting_dirty: false,
                    approx_bytes: 0,
                    last_used_ms: ts,
                },
            );
        }
    }

    pub(super) fn upsert(
        &mut self,
        path: String,
        content: Option<String>,
        is_turn_boundary: bool,
        preexisting_dirty: bool,
        ts: u64,
        max_bytes: usize,
    ) {
        if let Some(existing) = self.entries.get_mut(&path) {
            if is_turn_boundary {
                let old_bytes = existing.approx_bytes;
                existing.turn_content = content;
                let new_bytes = existing.session_content.as_ref().map_or(0, String::len)
                    + existing.turn_content.as_ref().map_or(0, String::len);
                existing.approx_bytes = new_bytes;
                existing.last_used_ms = ts;
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(old_bytes)
                    .saturating_add(new_bytes);
            }
        } else {
            let bytes = content.as_ref().map_or(0, String::len);
            let approx = bytes.saturating_mul(2);
            self.entries.insert(
                path,
                FileBaseline {
                    session_content: content.clone(),
                    turn_content: content,
                    has_preexisting_dirty: preexisting_dirty,
                    approx_bytes: approx,
                    last_used_ms: ts,
                },
            );
            self.total_bytes = self.total_bytes.saturating_add(approx);
        }

        while self.total_bytes > max_bytes && !self.entries.is_empty() {
            let oldest_key = self
                .entries
                .iter()
                .min_by_key(|(_, b)| b.last_used_ms)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest_key {
                if let Some(removed) = self.entries.remove(&k) {
                    self.total_bytes = self.total_bytes.saturating_sub(removed.approx_bytes);
                }
            } else {
                break;
            }
        }
    }
}

impl AppState {
    pub async fn capture_baseline_if_needed(
        &self,
        path: &Path,
        is_turn_boundary: bool,
        is_new_create: bool,
    ) {
        if is_secret_path(path) {
            return;
        }
        let path_str = path.to_string_lossy().into_owned();
        let needs_session = {
            let inner = self.inner.read().await;
            !inner.baselines.contains(&path_str)
        };
        if !needs_session && !is_turn_boundary {
            return;
        }
        let content = if needs_session && is_new_create {
            // Brand-new file: session baseline is empty (0 lines), never its post-write contents.
            Some(String::new())
        } else if needs_session && is_turn_boundary {
            // If a hook arrived after a fast write/edit already hit disk, prefer git HEAD when
            // the file wasn't previously dirty so baseline reflects pre-edit content.
            let preexisting_dirty = {
                let inner = self.inner.read().await;
                inner
                    .files
                    .get(&path_str)
                    .and_then(|f| f.git_status.as_ref())
                    .is_some()
                    || inner.dirty_paths.values().any(|s| s.contains(&path_str))
            };
            let head_content = if !preexisting_dirty
                && let Some(root) = find_git_root(path)
                && let Ok(rel) = path.strip_prefix(&root)
            {
                let rel_s = rel.to_string_lossy().into_owned();
                git_show_head_file(&root, &rel_s, BASELINE_FILE_CAP_BYTES as usize).await
            } else {
                None
            };
            if head_content.is_some() {
                head_content
            } else {
                let path_owned = path.to_path_buf();
                tokio::task::spawn_blocking(move || {
                    read_safe_file(&path_owned, BASELINE_FILE_CAP_BYTES)
                        .ok()
                        .and_then(|r| r.content)
                })
                .await
                .ok()
                .flatten()
            }
        } else {
            let path_owned = path.to_path_buf();
            tokio::task::spawn_blocking(move || {
                read_safe_file(&path_owned, BASELINE_FILE_CAP_BYTES)
                    .ok()
                    .and_then(|r| r.content)
            })
            .await
            .ok()
            .flatten()
        };
        let ts = now_ms();

        let mut inner = self.inner.write().await;
        let preexisting_dirty = inner
            .files
            .get(&path_str)
            .and_then(|f| f.git_status.as_ref())
            .is_some()
            || inner.dirty_paths.values().any(|s| s.contains(&path_str));
        inner.baselines.upsert(
            path_str,
            content,
            is_turn_boundary,
            preexisting_dirty,
            ts,
            BASELINE_MAX_BYTES,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_cache_evicts_oldest_lru_and_updates_turn_content() {
        let mut cache = BaselineCache::default();
        cache.upsert("a".into(), Some("12345".into()), false, true, 10, 24);
        assert_eq!(cache.total_bytes, 10);
        assert!(cache.get("a").unwrap().has_preexisting_dirty);

        cache.upsert("b".into(), Some("1234567".into()), false, false, 20, 24);
        assert_eq!(cache.total_bytes, 24);

        // Inserting "c" pushes total past 24, evicting oldest ("a")
        cache.upsert("c".into(), Some("12345".into()), false, false, 30, 24);
        assert!(cache.get("a").is_none());
        assert!(cache.get("b").is_some());
        assert!(cache.get("c").is_some());

        // Turn boundary updates turn_content without replacing session_content
        cache.upsert("c".into(), Some("new".into()), true, false, 40, 24);
        let entry = cache.get("c").unwrap();
        assert_eq!(entry.session_content.as_deref(), Some("12345"));
        assert_eq!(entry.turn_content.as_deref(), Some("new"));
    }
}
