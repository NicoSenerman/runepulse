use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use pulse_protocol::{FileNode, FileSignals, PulseAction, RepoInfo, StreamEvent, TimelineEvent};

use crate::git::{GitFileStat, find_git_root};
use crate::noise::is_hard_noise_path;
use crate::security::{count_safe_file_lines, is_secret_path};

use super::files::BULK_THRESHOLD;
use super::{AppState, MAX_TIMELINE, now_ms};

const NON_GIT_PROJECT_MARKERS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "deno.json",
    "Makefile",
];

impl AppState {
    pub async fn promote_repo_if_allowed(&self, candidate: &Path) -> Option<String> {
        let git_root = find_git_root(candidate);
        let is_git = git_root.is_some();
        let root = if let Some(gr) = git_root {
            gr
        } else {
            let start_dir = if candidate.is_dir() {
                candidate.to_path_buf()
            } else {
                candidate
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| candidate.to_path_buf())
            };
            self.resolve_non_git_root(&start_dir).await
        };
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

    /// Walks upward from `start_dir` strictly inside `PathJail` (stopping before jail roots)
    /// so non-git projects coalesce under their nearest registered ancestor or project-marker
    /// directory (`Cargo.toml`, `package.json`, etc.) instead of fracturing per subdirectory.
    async fn resolve_non_git_root(&self, start_dir: &Path) -> PathBuf {
        let Ok(canon_start) = self.jail.validate(&start_dir.to_string_lossy(), false) else {
            return start_dir.to_path_buf();
        };
        let mut ancestors: Vec<PathBuf> = Vec::new();
        let mut cur = canon_start.as_path();
        loop {
            if !self.jail.is_within_roots(cur) || self.jail.is_jail_root(cur) {
                break;
            }
            ancestors.push(cur.to_path_buf());
            let Some(parent) = cur.parent() else {
                break;
            };
            cur = parent;
        }
        if ancestors.is_empty() {
            return canon_start;
        }
        {
            let inner = self.inner.read().await;
            for dir in &ancestors {
                let s = dir.to_string_lossy();
                if inner.repos.contains_key(s.as_ref()) {
                    return dir.clone();
                }
            }
        }
        for dir in &ancestors {
            if NON_GIT_PROJECT_MARKERS.iter().any(|m| dir.join(m).exists()) {
                return dir.clone();
            }
        }
        canon_start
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
        let mut newly_deleted_pulses: Vec<(FileNode, TimelineEvent)> = Vec::new();
        let mut bulk_deleted_paths: Option<Vec<String>> = None;
        let (repo_info, repo_changed) = {
            let mut inner = self.inner.write().await;
            let prev_branch = inner.repos.get(&root_str).and_then(|r| r.branch.clone());
            let branch_switched = prev_branch.is_some() && prev_branch != branch;
            if branch_switched {
                let repo_paths: Vec<String> = inner
                    .files
                    .values()
                    .filter(|f| f.repo_root == root_str)
                    .map(|f| f.path.clone())
                    .collect();
                for p in repo_paths {
                    inner.content_hashes.remove(&p);
                }
            }

            inner.dirty_paths.insert(root_str.clone(), dirty_set);
            inner
                .untracked_paths
                .insert(root_str.clone(), untracked_set);

            let mut committed_clean_paths = Vec::new();
            let mut thrash_recompute_paths = Vec::new();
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
                    let should_reset_signals =
                        !fs_deleted && (was_dirty || branch_switched) && !file.signals.is_empty();
                    let changed = was_dirty
                        || file.deleted != fs_deleted
                        || file.redacted != redacted
                        || lc_changed
                        || stale_del
                        || stale_new
                        || should_reset_signals;
                    if changed {
                        let had_osc = file.signals.oscillating;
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
                            if !fs_deleted
                                && (was_dirty || branch_switched || file.touching_agents.is_empty())
                            {
                                file.baseline_line_count = line_count;
                                file.signals = FileSignals::default();
                                if was_dirty || branch_switched {
                                    committed_clean_paths.push(file.path.clone());
                                }
                            }
                        } else if should_reset_signals {
                            file.signals = FileSignals::default();
                            committed_clean_paths.push(file.path.clone());
                        }
                        if had_osc && !file.signals.oscillating {
                            thrash_recompute_paths.push(file.path.clone());
                        }
                        if fs_deleted {
                            file.clones.clear();
                            file.signals = FileSignals::default();
                        }
                        updated_files.push(file.clone());
                    }
                }
            }
            for p in &committed_clean_paths {
                inner.baselines.remove(p);
                inner.content_hashes.remove(p);
                if let Some(deltas) = inner.test_assert_deltas.get_mut(&root_str) {
                    deltas.remove(p);
                }
            }
            for p in thrash_recompute_paths {
                let recent = inner
                    .mutation_times
                    .get(&p)
                    .map(|q| q.len() as u16)
                    .unwrap_or(0);
                let touches = inner.touches.get(&p).cloned().unwrap_or_default();
                if let Some(f) = inner.files.get_mut(&p) {
                    f.thrash_score = super::files::compute_thrash_score(recent, &touches, 0, ts);
                    if let Some(slot) = updated_files.iter_mut().find(|u| u.path == p) {
                        *slot = f.clone();
                    }
                }
            }

            // Enrich ONLY files that already have live touches — never seed stale git-dirty files
            let mut reset_session_paths = Vec::new();
            let mut newly_deleted_live_paths = Vec::new();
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
                    let need_del_cleanup = deleted
                        && (node.last_action != PulseAction::Delete
                            || !node.signals.is_empty()
                            || !node.clones.is_empty());
                    let changed = node.git_status.as_deref() != Some(st.status.as_str())
                        || node.lines_added != added
                        || node.lines_removed != st.removed
                        || node.deleted != deleted
                        || node.redacted != redacted
                        || node.line_count != line_count
                        || stale_del
                        || stale_new
                        || fix_untracked_base
                        || need_del_cleanup;
                    if changed {
                        node.git_status = Some(st.status.clone());
                        node.lines_added = added;
                        node.lines_removed = st.removed;
                        node.deleted = deleted;
                        node.redacted = redacted;
                        node.line_count = line_count;
                        if deleted {
                            node.last_action = PulseAction::Delete;
                            node.signals = FileSignals::default();
                            node.clones.clear();
                            newly_deleted_live_paths.push(full_str.clone());
                        } else if stale_del || stale_new {
                            node.last_action = PulseAction::Edit;
                        }
                        if fix_untracked_base {
                            node.baseline_line_count = Some(0);
                            reset_session_paths.push(full_str.clone());
                        }
                        updated_files.push(node.clone());
                    }
                }
            }
            for p in reset_session_paths {
                inner.baselines.reset_session_empty(&p, ts);
            }
            for del_p in newly_deleted_live_paths {
                inner.clone_index.remove_file(&root_str, &del_p);
                for peer in inner.files.values_mut() {
                    let before = peer.clones.len();
                    peer.clones.retain(|c| c.peer_path != del_p);
                    if peer.clones.len() != before {
                        if let Some(slot) = updated_files.iter_mut().find(|u| u.path == peer.path) {
                            *slot = peer.clone();
                        } else {
                            updated_files.push(peer.clone());
                        }
                    }
                }
            }

            // Surface live git-tracked `D` deletions (e.g. retiring dead modules via `rm`/`git rm`)
            // without flooding on first repo poll, branch switches, or resurrecting TTL-pruned files.
            let current_deleted: Vec<(String, String, &GitFileStat)> = stats
                .iter()
                .filter(|(_, st)| st.status.contains('D'))
                .filter_map(|(rel, st)| {
                    let full_path = canon_root.join(rel);
                    if is_hard_noise_path(&full_path) {
                        return None;
                    }
                    Some((rel.clone(), full_path.to_string_lossy().into_owned(), st))
                })
                .collect();
            let current_d_set: HashSet<String> = current_deleted
                .iter()
                .map(|(_, full, _)| full.clone())
                .collect();
            let already_initialized = inner.git_initialized_repos.contains(&root_str);
            inner.git_initialized_repos.insert(root_str.clone());
            if !already_initialized || branch_switched {
                inner
                    .seen_deleted_paths
                    .insert(root_str.clone(), current_d_set);
            } else {
                let unseen: Vec<(String, String, &GitFileStat)> = {
                    let inner_ref = &mut *inner;
                    let files_ref = &inner_ref.files;
                    let prev_seen = inner_ref
                        .seen_deleted_paths
                        .entry(root_str.clone())
                        .or_default();
                    prev_seen.retain(|p| current_d_set.contains(p));
                    let list: Vec<(String, String, &GitFileStat)> = current_deleted
                        .into_iter()
                        .filter(|(_, full, _)| {
                            !prev_seen.contains(full) && !files_ref.contains_key(full)
                        })
                        .collect();
                    // Track ALL currently deleted paths (including already-live files) so TTL
                    // pruning never resurrects a live-edited file that was later `git rm`'d.
                    for p in current_d_set {
                        prev_seen.insert(p);
                    }
                    list
                };
                if unseen.len() > BULK_THRESHOLD {
                    bulk_deleted_paths = Some(unseen.into_iter().map(|(rel, _, _)| rel).collect());
                } else {
                    for (rel, full_str, st) in unseen {
                        let full_path = Path::new(&full_str);
                        let folder = Path::new(&rel)
                            .parent()
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let filename = full_path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| rel.clone());
                        let redacted = is_secret_path(full_path);
                        let base_lc = (st.removed > 0).then_some(st.removed);
                        let node = FileNode {
                            path: full_str.clone(),
                            repo_root: root_str.clone(),
                            rel_path: rel.clone(),
                            folder,
                            filename,
                            last_action: PulseAction::Delete,
                            last_agent_id: None,
                            last_agent_label: None,
                            touching_agents: Vec::new(),
                            git_status: Some(st.status.clone()),
                            lines_added: 0,
                            lines_removed: st.removed,
                            redacted,
                            deleted: true,
                            first_seen_ms: ts,
                            last_touched_ms: ts,
                            last_mutated_ms: Some(ts),
                            touch_count: 1,
                            last_line: None,
                            line_count: None,
                            baseline_line_count: base_lc,
                            recent_mutations_3m: 1,
                            thrash_score: 0,
                            active_mutators: Vec::new(),
                            clones: Vec::new(),
                            signals: FileSignals::default(),
                        };
                        inner.files.insert(full_str.clone(), node.clone());
                        let ev = TimelineEvent {
                            seq: 0,
                            ts_ms: ts,
                            agent_id: None,
                            agent_label: None,
                            subagent_id: None,
                            action: PulseAction::Delete,
                            path: Some(full_str),
                            repo_root: Some(root_str.clone()),
                            line_start: None,
                            line_end: None,
                            exit_code: None,
                            summary: format!("deleted {rel}"),
                        };
                        newly_deleted_pulses.push((node, ev));
                    }
                }
            }

            // Re-evaluate sibling GUT alarms now that untracked/new baselines are reconciled;
            // upsert into `updated_files` so healed nodes overwrite stale pre-heal snapshots!
            for healed in super::files::recompute_repo_gut_signals(&mut inner, &root_str) {
                if let Some(slot) = updated_files.iter_mut().find(|u| u.path == healed.path) {
                    *slot = healed;
                } else {
                    updated_files.push(healed);
                }
            }

            let existed = inner.repos.contains_key(&root_str);
            let prev_dirty = inner.repos.get(&root_str).map(|r| r.dirty_files);
            let repo_meta_changed =
                !existed || prev_branch != branch || prev_dirty != Some(stats.len());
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
            (repo.clone(), repo_meta_changed)
        };

        for (file, mut event) in newly_deleted_pulses {
            let seq = self.next_seq();
            event.seq = seq;
            {
                let mut inner = self.inner.write().await;
                if inner.timeline.len() >= MAX_TIMELINE {
                    inner.timeline.pop_front();
                }
                inner.timeline.push_back(event.clone());
            }
            self.emit(StreamEvent::FilePulse { seq, file, event });
        }
        if let Some(paths) = bulk_deleted_paths {
            let seq = self.next_seq();
            let file_count = paths.len();
            self.emit(StreamEvent::BulkPulse {
                seq,
                ts_ms: ts,
                repo_root: repo_info.root.clone(),
                repo_name: repo_info.name.clone(),
                file_count,
                sample_paths: paths.into_iter().take(5).collect(),
            });
        }
        if !updated_files.is_empty() || repo_changed {
            let seq = self.next_seq();
            self.emit(StreamEvent::GitStats {
                seq,
                repo: repo_info,
                files: updated_files,
            });
        }
    }
}
