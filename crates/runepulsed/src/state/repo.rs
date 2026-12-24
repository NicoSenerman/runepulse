use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use pulse_protocol::{FileNode, PulseAction, RepoInfo, StreamEvent};

use crate::git::{GitFileStat, find_git_root};
use crate::security::{count_safe_file_lines, is_secret_path};

use super::{AppState, now_ms};

impl AppState {
    pub async fn promote_repo_if_allowed(&self, candidate: &Path) -> Option<String> {
        let git_root = find_git_root(candidate);
        let is_git = git_root.is_some();
        let root = git_root.unwrap_or_else(|| {
            if candidate.is_dir() {
                candidate.to_path_buf()
            } else {
                candidate
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| candidate.to_path_buf())
            }
        });
        let valid = self.jail.validate(&root.to_string_lossy(), false).ok()?;
        if !valid.is_dir() {
            return None;
        }
        let root_str = valid.to_string_lossy().into_owned();
        let name = valid
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root_str.clone());

        let newly_added = {
            let mut inner = self.inner.write().await;
            if let Some(r) = inner.repos.get_mut(&root_str) {
                r.last_activity_ms = now_ms();
                None
            } else {
                let info = RepoInfo {
                    root: root_str.clone(),
                    name,
                    branch: None,
                    dirty_files: 0,
                    last_activity_ms: now_ms(),
                };
                inner.repos.insert(root_str.clone(), info.clone());
                Some(info)
            }
        };

        if let Some(repo) = newly_added {
            if is_git {
                let _ = self.repo_watch_tx.send(valid.clone());
                let _ = self.git_refresh_tx.send(valid);
            }
            let seq = self.next_seq();
            self.emit(StreamEvent::RepoAdded { seq, repo });
        }
        Some(root_str)
    }

    pub async fn apply_git_stats(
        &self,
        canon_root: &Path,
        branch: Option<String>,
        stats: HashMap<String, GitFileStat>,
    ) {
        let root_str = canon_root.to_string_lossy().into_owned();
        let ts = now_ms();

        let candidate_paths: Vec<(String, PathBuf, bool)> = {
            let inner = self.inner.read().await;
            inner
                .files
                .values()
                .filter(|f| f.repo_root == root_str)
                .map(|f| {
                    let full_path = PathBuf::from(&f.path);
                    let redacted = is_secret_path(&full_path);
                    (f.path.clone(), full_path, redacted)
                })
                .collect()
        };

        let counted: HashMap<String, (bool, Option<u32>)> =
            tokio::task::spawn_blocking(move || {
                let mut out = HashMap::with_capacity(candidate_paths.len());
                for (full_str, full_path, redacted) in candidate_paths {
                    let deleted = !full_path.exists();
                    let lc = if deleted || redacted {
                        None
                    } else {
                        count_safe_file_lines(&full_path)
                    };
                    out.insert(full_str, (deleted, lc));
                }
                out
            })
            .await
            .unwrap_or_default();

        let mut dirty_set = HashSet::with_capacity(stats.len());
        let mut untracked_set = HashSet::new();
        for (rel, st) in &stats {
            let full_str = canon_root.join(rel).to_string_lossy().into_owned();
            if st.status.contains('?') {
                untracked_set.insert(full_str.clone());
            }
            dirty_set.insert(full_str);
        }

        let mut updated_files: Vec<FileNode> = Vec::new();
        let repo_info = {
            let mut inner = self.inner.write().await;
            inner.dirty_paths.insert(root_str.clone(), dirty_set);
            inner
                .untracked_paths
                .insert(root_str.clone(), untracked_set);

            let mut committed_clean_paths = Vec::new();
            for file in inner.files.values_mut() {
                if file.repo_root == root_str && !stats.contains_key(&file.rel_path) {
                    let redacted = is_secret_path(Path::new(&file.path));
                    let (fs_deleted, line_count) = counted
                        .get(&file.path)
                        .copied()
                        .unwrap_or((file.deleted, file.line_count));
                    let was_dirty =
                        file.git_status.is_some() || file.lines_added > 0 || file.lines_removed > 0;
                    let stale_del = !fs_deleted && file.last_action == PulseAction::Delete;
                    let stale_new = !fs_deleted
                        && file.last_action == PulseAction::Create
                        && (was_dirty || file.baseline_line_count.is_some_and(|b| b > 0));
                    let lc_changed =
                        (line_count.is_some() || fs_deleted) && file.line_count != line_count;
                    let changed = was_dirty
                        || file.deleted != fs_deleted
                        || file.redacted != redacted
                        || lc_changed
                        || stale_del
                        || stale_new;
                    if changed {
                        file.git_status = None;
                        file.lines_added = 0;
                        file.lines_removed = 0;
                        file.deleted = fs_deleted;
                        file.redacted = redacted;
                        if stale_del || stale_new {
                            file.last_action = PulseAction::Edit;
                        }
                        if line_count.is_some() || fs_deleted {
                            file.line_count = line_count;
                            // Reconcile baseline after clean commit or branch/merge switch
                            if !fs_deleted && (was_dirty || file.touching_agents.is_empty()) {
                                file.baseline_line_count = line_count;
                                file.signals.gutted_pct = 0;
                                if was_dirty {
                                    committed_clean_paths.push(file.path.clone());
                                }
                            }
                        }
                        if fs_deleted {
                            file.clones.clear();
                        }
                        updated_files.push(file.clone());
                    }
                }
            }
            for p in committed_clean_paths {
                inner.baselines.remove(&p);
            }

            // Enrich ONLY files that already have live touches — never seed stale git-dirty files
            for (rel, st) in &stats {
                let full_path = canon_root.join(rel);
                let full_str = full_path.to_string_lossy().into_owned();
                if let Some(node) = inner.files.get_mut(&full_str) {
                    let redacted = is_secret_path(&full_path);
                    let (fs_deleted, line_count) = counted
                        .get(&full_str)
                        .copied()
                        .unwrap_or((false, node.line_count));
                    let deleted = st.status.contains('D') || fs_deleted;
                    let is_untracked = st.status.contains('?');
                    let is_added = st.status.contains('A');
                    let added = if is_untracked && st.added == 0 {
                        line_count.unwrap_or(0)
                    } else {
                        st.added
                    };
                    let stale_del = !deleted && node.last_action == PulseAction::Delete;
                    let stale_new = !deleted
                        && !is_untracked
                        && !is_added
                        && node.last_action == PulseAction::Create;
                    let fix_untracked_base =
                        (is_untracked || is_added) && node.baseline_line_count != Some(0);
                    let changed = node.git_status.as_deref() != Some(st.status.as_str())
                        || node.lines_added != added
                        || node.lines_removed != st.removed
                        || node.deleted != deleted
                        || node.redacted != redacted
                        || node.line_count != line_count
                        || stale_del
                        || stale_new
                        || fix_untracked_base;
                    if changed {
                        node.git_status = Some(st.status.clone());
                        node.lines_added = added;
                        node.lines_removed = st.removed;
                        node.deleted = deleted;
                        node.redacted = redacted;
                        node.line_count = line_count;
                        if stale_del || stale_new {
                            node.last_action = PulseAction::Edit;
                        }
                        if fix_untracked_base {
                            node.baseline_line_count = Some(0);
                        }
                        updated_files.push(node.clone());
                    }
                }
            }

            // Re-evaluate sibling GUT alarms now that untracked/new baselines are reconciled
            for healed in super::files::recompute_repo_gut_signals(&mut inner, &root_str) {
                if !updated_files.iter().any(|u| u.path == healed.path) {
                    updated_files.push(healed);
                }
            }

            let repo = inner.repos.entry(root_str.clone()).or_insert_with(|| {
                let name = canon_root
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root_str.clone());
                RepoInfo {
                    root: root_str.clone(),
                    name,
                    branch: branch.clone(),
                    dirty_files: stats.len(),
                    last_activity_ms: ts,
                }
            });
            repo.branch = branch;
            repo.dirty_files = stats.len();
            repo.clone()
        };

        let seq = self.next_seq();
        self.emit(StreamEvent::GitStats {
            seq,
            repo: repo_info,
            files: updated_files,
        });
    }
}
