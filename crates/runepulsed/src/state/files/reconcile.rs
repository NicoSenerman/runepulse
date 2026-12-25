use pulse_protocol::{FileNode, PulseAction, StreamEvent};

use crate::security::count_safe_file_lines;

use super::super::signals::compute_uncompensated_gut_pct;
use super::super::{AppState, InnerState, now_ms};
use super::{AGENT_FOLDER_WINDOW_MS, CONTENTION_WINDOW_MS, DELETED_FILE_TTL_MS};

impl AppState {
    pub async fn reconcile_file_metrics(
        &self,
        path_str: &str,
        deleted: bool,
        line_count: Option<u32>,
    ) {
        let maybe_updated = {
            let mut inner = self.inner.write().await;
            if let Some(node) = inner.files.get_mut(path_str) {
                let action_stale = !deleted && node.last_action == PulseAction::Delete;
                let lc_changed = (line_count.is_some() || deleted) && node.line_count != line_count;
                if lc_changed || node.deleted != deleted || action_stale {
                    if line_count.is_some() || deleted {
                        node.line_count = line_count;
                    }
                    node.deleted = deleted;
                    if action_stale {
                        node.last_action = PulseAction::Edit;
                    }
                    let node_clone = node.clone();
                    let repo = inner.repos.get(&node_clone.repo_root).cloned();
                    repo.map(|r| (node_clone, r))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((node, repo)) = maybe_updated {
            let seq = self.next_seq();
            self.emit(StreamEvent::GitStats {
                seq,
                repo,
                files: vec![node],
            });
        }
    }

    pub async fn refresh_file_metrics(&self, raw_path: &str) {
        let Ok(valid) = self.jail.validate(raw_path, true) else {
            return;
        };
        let path_str = valid.to_string_lossy().into_owned();
        let valid_c = valid.clone();
        let (deleted, line_count) = tokio::task::spawn_blocking(move || {
            let missing = !valid_c.exists();
            let lc = if missing {
                None
            } else {
                count_safe_file_lines(&valid_c)
            };
            (missing, lc)
        })
        .await
        .unwrap_or((false, None));

        {
            let mut inner = self.inner.write().await;
            inner.last_hook_ms.insert(path_str.clone(), now_ms());
        }
        self.reconcile_file_metrics(&path_str, deleted, line_count)
            .await;
        self.trigger_git_refresh(&valid);
    }

    pub async fn prune_cold_files(&self) {
        let ttl_ms = self.config.file_ttl_secs.saturating_mul(1000);
        if ttl_ms == 0 {
            return;
        }
        let now = now_ms();
        let pruned: Vec<String> = {
            let mut inner = self.inner.write().await;
            let expired: Vec<String> = inner
                .files
                .iter()
                .filter(|(_, f)| {
                    let limit = if f.deleted {
                        DELETED_FILE_TTL_MS.min(ttl_ms)
                    } else {
                        ttl_ms
                    };
                    now.saturating_sub(f.last_touched_ms) > limit
                })
                .map(|(k, _)| k.clone())
                .collect();
            for k in &expired {
                if let Some(removed) = inner.files.remove(k) {
                    inner.clone_index.remove_file(&removed.repo_root, k);
                }
                for peer in inner.files.values_mut() {
                    peer.clones.retain(|c| c.peer_path != *k);
                }
                inner.baselines.remove(k);
                inner.touches.remove(k);
                inner.mutation_times.remove(k);
                inner.mutating_agents.remove(k);
                inner.content_hashes.remove(k);
            }
            inner.test_assert_deltas.retain(|_, m| {
                m.retain(|_, (_, ts)| now.saturating_sub(*ts) <= CONTENTION_WINDOW_MS);
                !m.is_empty()
            });
            inner.agent_folders.retain(|_, m| {
                m.retain(|_, ts| now.saturating_sub(*ts) <= AGENT_FOLDER_WINDOW_MS);
                !m.is_empty()
            });
            inner
                .last_hook_ms
                .retain(|_, ts| now.saturating_sub(*ts) <= 60_000);
            inner
                .bulk_windows
                .retain(|_, w| now.saturating_sub(w.window_start_ms) <= 60_000);
            expired
        };
        if !pruned.is_empty() {
            let seq = self.next_seq();
            self.emit(StreamEvent::FilesPruned { seq, paths: pruned });
        }
    }
}

/// Recomputes `gutted_pct` for any file in `repo_root` that currently carries a GUT alarm
/// whenever sibling files in the same repo gain lines or have their baselines reconciled.
/// Returns the updated `FileNode`s whose `gutted_pct` actually changed.
pub(in crate::state) fn recompute_repo_gut_signals(
    inner: &mut InnerState,
    repo_root: &str,
) -> Vec<FileNode> {
    let candidates: Vec<(String, Option<u32>, Option<u32>, u8)> = inner
        .files
        .values()
        .filter(|f| f.repo_root == repo_root && !f.deleted && f.signals.gutted_pct > 0)
        .map(|f| {
            (
                f.path.clone(),
                f.baseline_line_count,
                f.line_count,
                f.signals.gutted_pct,
            )
        })
        .collect();

    if candidates.is_empty() {
        return Vec::new();
    }

    let mut updated = Vec::new();
    for (path_str, base_lc, cur_lc, old_gut) in candidates {
        let other_added: i64 = inner
            .files
            .values()
            .filter(|f| f.repo_root == repo_root && f.path != path_str && !f.deleted)
            .map(|f| {
                let base = f.baseline_line_count.unwrap_or(0);
                let cur = f.line_count.unwrap_or(base);
                (i64::from(cur) - i64::from(base)).max(0)
            })
            .sum();
        let new_gut = compute_uncompensated_gut_pct(base_lc, cur_lc, other_added);
        if new_gut != old_gut
            && let Some(node) = inner.files.get_mut(&path_str)
        {
            node.signals.gutted_pct = new_gut;
            updated.push(node.clone());
        }
    }
    updated
}
