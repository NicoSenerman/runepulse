use std::path::Path;

use pulse_protocol::{
    CloneLink, FileNode, FileSignals, LineTouch, PulseAction, StreamEvent, TimelineEvent,
};

use crate::noise::{
    is_baseline_skipped_path, is_clone_eligible_path, is_fs_only_noise_path, is_hard_noise_path,
};
use crate::security::{count_safe_file_lines, count_str_lines, is_secret_path, read_safe_file};

use super::clones::{FileFingerprint, build_fingerprint};
use super::signals::{
    analyze_content, build_file_signals, compute_uncompensated_gut_pct, record_oscillation,
};
use super::{AppState, InnerState, MAX_TIMELINE, now_ms};

const MAX_TOUCHES_PER_FILE: usize = 32;
const MAX_MUTATION_TIMESTAMPS: usize = 16;
const THRASH_WINDOW_MS: u64 = 180_000;
const CONTENTION_WINDOW_MS: u64 = 300_000;
const AGENT_FOLDER_WINDOW_MS: u64 = 600_000;
const DELETED_FILE_TTL_MS: u64 = 5 * 60 * 1000;
const CLONE_READ_CAP_BYTES: u64 = 128 * 1024;
const DEDUP_WINDOW_MS: u64 = 1200;
const BULK_WINDOW_MS: u64 = 500;
pub const BULK_THRESHOLD: usize = 10;

pub struct FilePulseInput<'a> {
    pub raw_path: &'a str,
    pub action: PulseAction,
    pub agent_id: Option<String>,
    pub agent_label: Option<String>,
    pub subagent_id: Option<String>,
    pub line_start: Option<u32>,
    pub line_end: Option<u32>,
    pub summary: String,
    pub from_hook: bool,
}

impl AppState {
    pub async fn record_file_pulse(&self, input: FilePulseInput<'_>) {
        let FilePulseInput {
            raw_path,
            mut action,
            agent_id,
            agent_label,
            subagent_id,
            line_start,
            line_end,
            summary,
            from_hook,
        } = input;

        let Ok(valid) = self.jail.validate(raw_path, true) else {
            return;
        };
        if is_hard_noise_path(&valid) || (!from_hook && is_fs_only_noise_path(&valid)) {
            return;
        }
        if valid.is_dir() {
            self.promote_repo_if_allowed(&valid).await;
            return;
        }
        let path_str = valid.to_string_lossy().into_owned();
        let ts = now_ms();

        if !from_hook {
            let inner = self.inner.read().await;
            if let Some(last) = inner.last_hook_ms.get(&path_str)
                && ts.saturating_sub(*last) < DEDUP_WINDOW_MS
            {
                return;
            }
            // Never fabricate brand-new DEL orbs for untracked/unknown FS deletions (e.g. deleted dirs or temp files)
            if action == PulseAction::Delete
                && !inner.files.contains_key(&path_str)
                && !inner.dirty_paths.values().any(|s| s.contains(&path_str))
            {
                return;
            }
        }

        // Normalize atomic-rename `Create` on already-tracked files (non-zero baseline -> Edit)
        let (is_existing_tracked, has_existing_baseline) = {
            let inner = self.inner.read().await;
            let tracked = inner
                .files
                .get(&path_str)
                .is_some_and(|n| n.baseline_line_count.is_some_and(|b| b > 0));
            let has_bl = inner.baselines.contains(&path_str);
            (tracked, has_bl)
        };
        if action == PulseAction::Create && is_existing_tracked {
            action = PulseAction::Edit;
        }

        if action.is_mutation()
            && action != PulseAction::Delete
            && !is_baseline_skipped_path(&valid)
        {
            let is_new_create = action == PulseAction::Create && !has_existing_baseline;
            self.capture_baseline_if_needed(&valid, from_hook, is_new_create)
                .await;
        }

        let repo_root = self
            .promote_repo_if_allowed(&valid)
            .await
            .unwrap_or_else(|| {
                valid
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "/".to_string())
            });

        let rel_path = valid
            .strip_prefix(&repo_root)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|_| path_str.clone());
        let folder = Path::new(&rel_path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let filename = valid
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| rel_path.clone());
        let redacted = is_secret_path(&valid);

        let valid_probe = valid.clone();
        let fname_probe = filename.clone();
        let rel_probe = rel_path.clone();
        let want_fp = action.is_mutation()
            && !redacted
            && (action != PulseAction::Delete || !from_hook)
            && is_clone_eligible_path(&valid);
        let session_baseline_str = if want_fp {
            self.inner
                .read()
                .await
                .baselines
                .get(&path_str)
                .and_then(|b| b.session_content.clone())
        } else {
            None
        };
        let (fs_deleted, line_count, fingerprint, content_probe) =
            tokio::task::spawn_blocking(move || {
                let missing = !valid_probe.exists();
                if missing || redacted || (from_hook && action == PulseAction::Delete) {
                    return (missing, None, None, None);
                }
                if want_fp
                    && let Ok(rf) = read_safe_file(&valid_probe, CLONE_READ_CAP_BYTES)
                    && !rf.binary
                    && let Some(content) = rf.content
                {
                    let lc = Some(count_str_lines(&content));
                    let fp = build_fingerprint(fname_probe, &content);
                    let probe =
                        analyze_content(&rel_probe, &content, session_baseline_str.as_deref());
                    return (false, lc, Some(fp), Some(probe));
                }
                (false, count_safe_file_lines(&valid_probe), None, None)
            })
            .await
            .unwrap_or((false, None, None, None));

        // If a Layer-3 FS Delete arrived after an atomic rename/recreate and the file is live on disk,
        // normalize to Edit instead of sticking a false DEL badge on a living file.
        if !from_hook && action == PulseAction::Delete && !fs_deleted {
            action = PulseAction::Edit;
        }

        // Drop ephemeral Layer-3 Create/Edit files that vanished before probe completed
        if !from_hook && fs_deleted && action != PulseAction::Delete {
            let tracked = self.inner.read().await.files.contains_key(&path_str);
            if !tracked {
                return;
            }
        }

        // Prevent `write_file` pre-create hook from flashing red DEL before file hits disk
        let deleted = action == PulseAction::Delete
            || (fs_deleted && !(from_hook && action == PulseAction::Create));
        let seq = self.next_seq();

        let (file_node, event, bulk_event, suppress_individual, agent_changed, healed_peers) = {
            let mut inner = self.inner.write().await;
            if from_hook {
                inner.last_hook_ms.insert(path_str.clone(), ts);
            }
            if let Some(repo) = inner.repos.get_mut(&repo_root) {
                repo.last_activity_ms = ts;
            }
            let mut updated_agent = None;
            if let Some(ref aid) = agent_id {
                if action.is_mutation() {
                    let folders = inner.agent_folders.entry(aid.clone()).or_default();
                    folders.insert(format!("{repo_root}/{folder}"), ts);
                    folders.retain(|_, t| ts.saturating_sub(*t) <= AGENT_FOLDER_WINDOW_MS);
                    let folder_cnt = folders.len() as u16;
                    if let Some(agent) = inner.agents.get_mut(aid) {
                        if agent.repo_root.is_none() {
                            agent.repo_root = Some(repo_root.clone());
                        }
                        let mut dirty = false;
                        if agent.mutated_folders != folder_cnt {
                            agent.mutated_folders = folder_cnt;
                            dirty = true;
                        }
                        if let Some(ref home_repo) = agent.repo_root
                            && home_repo != &repo_root
                        {
                            let rname = repo_root
                                .rsplit('/')
                                .next()
                                .unwrap_or(&repo_root)
                                .to_string();
                            if agent.drifted_repo.as_deref() != Some(rname.as_str()) {
                                agent.drifted_repo = Some(rname);
                                dirty = true;
                            }
                        }
                        if dirty {
                            updated_agent = Some(agent.clone());
                        }
                    }
                } else if let Some(agent) = inner.agents.get_mut(aid)
                    && agent.repo_root.is_none()
                {
                    agent.repo_root = Some(repo_root.clone());
                }
            }

            let mut bulk = None;
            let mut suppress = false;
            if !from_hook && action.is_mutation() {
                let repo_name = inner
                    .repos
                    .get(&repo_root)
                    .map(|r| r.name.clone())
                    .unwrap_or_else(|| repo_root.clone());
                let w = inner.bulk_windows.entry(repo_root.clone()).or_default();
                if ts.saturating_sub(w.window_start_ms) > BULK_WINDOW_MS {
                    w.window_start_ms = ts;
                    w.paths.clear();
                    w.emitted = false;
                }
                w.paths.insert(rel_path.clone());
                if w.paths.len() > BULK_THRESHOLD {
                    suppress = true;
                    if !w.emitted || w.paths.len() % 10 == 0 {
                        w.emitted = true;
                        bulk = Some(StreamEvent::BulkPulse {
                            seq,
                            ts_ms: ts,
                            repo_root: repo_root.clone(),
                            repo_name,
                            file_count: w.paths.len(),
                            sample_paths: w.paths.iter().take(5).cloned().collect(),
                        });
                    }
                }
            }

            if suppress {
                // Keep already-tracked nodes accurate during bulk bursts instead of freezing stale counts
                if let Some(node) = inner.files.get_mut(&path_str) {
                    node.deleted = deleted;
                    if !deleted && node.last_action == PulseAction::Delete {
                        node.last_action = PulseAction::Edit;
                    }
                    node.redacted = redacted;
                    if line_count.is_some() || deleted {
                        node.line_count = line_count;
                    }
                    if deleted {
                        node.clones.clear();
                    }
                }
                let healed = recompute_repo_gut_signals(&mut inner, &repo_root);
                let repo_for_healed = if healed.is_empty() {
                    None
                } else {
                    inner.repos.get(&repo_root).cloned().map(|r| (r, healed))
                };
                (None, None, bulk, true, updated_agent, repo_for_healed)
            } else {
                if let (Some(aid), Some(ls)) = (agent_id.clone(), line_start) {
                    let entry = inner.touches.entry(path_str.clone()).or_default();
                    entry.push(LineTouch {
                        line_start: ls,
                        line_end: line_end.unwrap_or(ls),
                        agent_id: aid,
                        agent_label: agent_label.clone().unwrap_or_default(),
                        action,
                        ts_ms: ts,
                    });
                    if entry.len() > MAX_TOUCHES_PER_FILE {
                        let excess = entry.len() - MAX_TOUCHES_PER_FILE;
                        entry.drain(0..excess);
                    }
                }

                // Track mutation-only velocity (3m window) and active mutators (5m window)
                let (recent_muts, active_mutators) =
                    update_mutation_windows(&mut inner, &path_str, action, agent_id.as_deref(), ts);

                let bash_streak = agent_id
                    .as_deref()
                    .and_then(|aid| inner.agents.get(aid))
                    .map_or(0, |a| a.bash_error_streak);
                let oscillating = content_probe.as_ref().is_some_and(|p| {
                    let hist = inner.content_hashes.entry(path_str.clone()).or_default();
                    record_oscillation(hist, p.norm_hash, ts)
                });
                let mut thrash_score = compute_thrash_score(
                    recent_muts,
                    inner
                        .touches
                        .get(&path_str)
                        .map(Vec::as_slice)
                        .unwrap_or(&[]),
                    bash_streak,
                    ts,
                );
                if oscillating {
                    thrash_score = thrash_score.max(75);
                }

                // Clone detection on mutated files
                let clones = apply_clone_fingerprint(
                    &mut inner,
                    &repo_root,
                    &path_str,
                    deleted,
                    fingerprint,
                );

                let baseline_lc = inner
                    .baselines
                    .get(&path_str)
                    .and_then(|b| b.session_content.as_deref())
                    .map(count_str_lines)
                    .or_else(|| {
                        if action == PulseAction::Create {
                            Some(0)
                        } else {
                            line_count
                        }
                    });

                if let Some(ref p) = content_probe
                    && p.test_assert_delta > 0
                {
                    let repo_tests = inner
                        .test_assert_deltas
                        .entry(repo_root.clone())
                        .or_default();
                    repo_tests.insert(path_str.clone(), (p.test_assert_delta, ts));
                    repo_tests.retain(|_, (_, t)| ts.saturating_sub(*t) <= CONTENTION_WINDOW_MS);
                }
                let other_repo_lines_added: i64 = inner
                    .files
                    .values()
                    .filter(|f| f.repo_root == repo_root && f.path != path_str && !f.deleted)
                    .map(|f| {
                        let base = f.baseline_line_count.unwrap_or(0);
                        let cur = f.line_count.unwrap_or(base);
                        (i64::from(cur) - i64::from(base)).max(0)
                    })
                    .sum();
                let other_repo_test_asserts_gained: i32 = inner
                    .test_assert_deltas
                    .get(&repo_root)
                    .map(|m| {
                        m.iter()
                            .filter(|(p, (_, t))| {
                                p.as_str() != path_str.as_str()
                                    && ts.saturating_sub(*t) <= CONTENTION_WINDOW_MS
                            })
                            .map(|(_, (d, _))| (*d).max(0))
                            .sum()
                    })
                    .unwrap_or(0);
                let effective_base_lc = inner
                    .files
                    .get(&path_str)
                    .and_then(|n| n.baseline_line_count)
                    .or(baseline_lc);
                let computed_signals = if deleted {
                    Some(FileSignals::default())
                } else if action.is_mutation() {
                    Some(build_file_signals(
                        content_probe.as_ref(),
                        oscillating,
                        effective_base_lc,
                        line_count,
                        other_repo_lines_added,
                        other_repo_test_asserts_gained,
                    ))
                } else {
                    None
                };

                let node = inner
                    .files
                    .entry(path_str.clone())
                    .and_modify(|n| {
                        let preserve_create = n.last_action == PulseAction::Create
                            && action == PulseAction::Edit
                            && (n.git_status.as_deref() == Some("??")
                                || ts.saturating_sub(n.first_seen_ms) < 15_000);
                        if !preserve_create {
                            n.last_action = action;
                        }
                        if let Some(ref aid) = agent_id {
                            n.last_agent_id = Some(aid.clone());
                            if !n.touching_agents.contains(aid) {
                                n.touching_agents.push(aid.clone());
                            }
                        }
                        if agent_label.is_some() {
                            n.last_agent_label = agent_label.clone();
                        }
                        n.redacted = redacted;
                        n.deleted = deleted;
                        n.last_touched_ms = ts;
                        if action.is_mutation() {
                            n.last_mutated_ms = Some(ts);
                        }
                        n.touch_count = n.touch_count.saturating_add(1);
                        if line_start.is_some() {
                            n.last_line = line_start;
                        }
                        if line_count.is_some() || deleted {
                            n.line_count = line_count;
                        }
                        if n.baseline_line_count.is_none() {
                            n.baseline_line_count = baseline_lc;
                        }
                        n.recent_mutations_3m = recent_muts;
                        n.thrash_score = thrash_score;
                        n.active_mutators = active_mutators.clone();
                        if let Some(ref cl) = clones {
                            n.clones = cl.clone();
                        } else if deleted {
                            n.clones.clear();
                        }
                        if let Some(ref sig) = computed_signals {
                            n.signals = sig.clone();
                        }
                    })
                    .or_insert_with(|| FileNode {
                        path: path_str.clone(),
                        repo_root: repo_root.clone(),
                        rel_path: rel_path.clone(),
                        folder,
                        filename,
                        last_action: action,
                        last_agent_id: agent_id.clone(),
                        last_agent_label: agent_label.clone(),
                        touching_agents: agent_id.clone().into_iter().collect(),
                        git_status: None,
                        lines_added: 0,
                        lines_removed: 0,
                        redacted,
                        deleted,
                        first_seen_ms: ts,
                        last_touched_ms: ts,
                        last_mutated_ms: if action.is_mutation() { Some(ts) } else { None },
                        touch_count: 1,
                        last_line: line_start,
                        line_count,
                        baseline_line_count: baseline_lc,
                        recent_mutations_3m: recent_muts,
                        thrash_score,
                        active_mutators,
                        clones: clones.unwrap_or_default(),
                        signals: computed_signals.clone().unwrap_or_default(),
                    })
                    .clone();

                let ev = TimelineEvent {
                    seq,
                    ts_ms: ts,
                    agent_id,
                    agent_label,
                    subagent_id,
                    action,
                    path: Some(path_str.clone()),
                    repo_root: Some(repo_root.clone()),
                    line_start,
                    line_end,
                    exit_code: None,
                    summary,
                };
                if inner.timeline.len() >= MAX_TIMELINE {
                    inner.timeline.pop_front();
                }
                inner.timeline.push_back(ev.clone());

                // Re-evaluate sibling GUT alarms in this repo whenever lines were added
                let healed_peers = if action.is_mutation() && !deleted {
                    let healed = recompute_repo_gut_signals(&mut inner, &repo_root);
                    if healed.is_empty() {
                        None
                    } else {
                        inner.repos.get(&repo_root).cloned().map(|r| (r, healed))
                    }
                } else {
                    None
                };

                (
                    Some(node),
                    Some(ev),
                    bulk,
                    false,
                    updated_agent,
                    healed_peers,
                )
            }
        };

        if action.is_mutation() {
            self.trigger_git_refresh(&valid);
        }

        if let Some(agent) = agent_changed {
            let a_seq = self.next_seq();
            self.emit(StreamEvent::AgentUpdate { seq: a_seq, agent });
        }

        if let Some(b) = bulk_event {
            self.emit(b);
        } else if !suppress_individual && let (Some(file), Some(event)) = (file_node, event) {
            self.emit(StreamEvent::FilePulse { seq, file, event });
        }

        if let Some((repo, files)) = healed_peers {
            let g_seq = self.next_seq();
            self.emit(StreamEvent::GitStats {
                seq: g_seq,
                repo,
                files,
            });
        }
    }

    pub async fn record_non_file_event(
        &self,
        action: PulseAction,
        agent_id: Option<String>,
        agent_label: Option<String>,
        subagent_id: Option<String>,
        exit_code: Option<i32>,
        summary: String,
    ) {
        let seq = self.next_seq();
        let ev = TimelineEvent {
            seq,
            ts_ms: now_ms(),
            agent_id,
            agent_label,
            subagent_id,
            action,
            path: None,
            repo_root: None,
            line_start: None,
            line_end: None,
            exit_code,
            summary,
        };
        {
            let mut inner = self.inner.write().await;
            if inner.timeline.len() >= MAX_TIMELINE {
                inner.timeline.pop_front();
            }
            inner.timeline.push_back(ev.clone());
        }
        self.emit(StreamEvent::TimelinePulse { seq, event: ev });
    }

    /// Emits a single `BulkPulse` for a repo-wide FS burst (e.g. `git checkout` / `git merge`)
    /// without fabricating individual orbs for untouched files, and schedules a git refresh so
    /// every already-tracked file in that repo reconciles its exact on-disk metrics.
    pub async fn record_bulk_fs_burst(&self, repo_root: &Path, paths: Vec<std::path::PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let Some(root_str) = self.promote_repo_if_allowed(repo_root).await else {
            return;
        };
        let ts = now_ms();
        let file_count = paths.len();
        let sample_paths: Vec<String> = paths
            .iter()
            .take(5)
            .map(|p| {
                p.strip_prefix(&root_str)
                    .or_else(|_| p.strip_prefix(repo_root))
                    .map(|r| r.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| p.to_string_lossy().into_owned())
            })
            .collect();
        let repo_name = {
            let mut inner = self.inner.write().await;
            if let Some(repo) = inner.repos.get_mut(&root_str) {
                repo.last_activity_ms = ts;
                repo.name.clone()
            } else {
                root_str.rsplit('/').next().unwrap_or(&root_str).to_string()
            }
        };
        let seq = self.next_seq();
        self.emit(StreamEvent::BulkPulse {
            seq,
            ts_ms: ts,
            repo_root: root_str.clone(),
            repo_name,
            file_count,
            sample_paths,
        });
        self.trigger_git_refresh_root(std::path::PathBuf::from(root_str));
    }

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

fn update_mutation_windows(
    inner: &mut InnerState,
    path_str: &str,
    action: PulseAction,
    agent_id: Option<&str>,
    ts: u64,
) -> (u16, Vec<String>) {
    let times = inner
        .mutation_times
        .entry(path_str.to_string())
        .or_default();
    while times
        .front()
        .is_some_and(|t| ts.saturating_sub(*t) > THRASH_WINDOW_MS)
    {
        times.pop_front();
    }
    if action.is_mutation() {
        times.push_back(ts);
        while times.len() > MAX_MUTATION_TIMESTAMPS {
            times.pop_front();
        }
    }
    let recent_muts = times.len() as u16;

    let mutators = inner
        .mutating_agents
        .entry(path_str.to_string())
        .or_default();
    mutators.retain(|_, last_ts| ts.saturating_sub(*last_ts) <= CONTENTION_WINDOW_MS);
    if action.is_mutation()
        && let Some(aid) = agent_id
    {
        mutators.insert(aid.to_string(), ts);
    }
    let mut active_mutators: Vec<String> = mutators.keys().cloned().collect();
    active_mutators.sort();
    (recent_muts, active_mutators)
}

pub(in crate::state) fn compute_thrash_score(
    recent_mutations_3m: u16,
    touches: &[LineTouch],
    bash_error_streak: u16,
    now: u64,
) -> u8 {
    let mut score: u32 = match recent_mutations_3m {
        0..=2 => 0,
        3 => 30,
        4 => 45,
        5..=6 => 62,
        _ => 78,
    };

    // Line-locality concentration: >= 3 mutation touches within ±30 lines inside 3m
    let recent_lines: Vec<u32> = touches
        .iter()
        .filter(|t| t.action.is_mutation() && now.saturating_sub(t.ts_ms) <= THRASH_WINDOW_MS)
        .map(|t| t.line_start)
        .collect();
    if recent_lines.len() >= 3 {
        let concentrated = recent_lines.iter().any(|&anchor| {
            recent_lines
                .iter()
                .filter(|&&l| anchor.abs_diff(l) <= 30)
                .count()
                >= 3
        });
        if concentrated {
            score += 24;
        }
    }

    if recent_mutations_3m >= 2 && bash_error_streak > 0 {
        score += u32::from(bash_error_streak.min(3)) * 15;
    }

    score.min(100) as u8
}

fn apply_clone_fingerprint(
    inner: &mut InnerState,
    repo_root: &str,
    path_str: &str,
    deleted: bool,
    fingerprint: Option<FileFingerprint>,
) -> Option<Vec<CloneLink>> {
    if deleted {
        inner.clone_index.remove_file(repo_root, path_str);
        for peer in inner.files.values_mut() {
            peer.clones.retain(|c| c.peer_path != path_str);
        }
        return Some(Vec::new());
    }
    let fp = fingerprint?;
    let (links, reverse) = inner.clone_index.upsert_and_match(repo_root, path_str, fp);
    for (peer_path, rev_link) in reverse {
        if let Some(peer) = inner.files.get_mut(&peer_path) {
            if let Some(existing) = peer
                .clones
                .iter_mut()
                .find(|c| c.peer_path == rev_link.peer_path)
            {
                *existing = rev_link;
            } else {
                peer.clones.push(rev_link);
                peer.clones
                    .sort_by_key(|a| std::cmp::Reverse(a.shared_lines));
                peer.clones.truncate(2);
            }
        }
    }
    Some(links)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::DaemonConfig;
    use crate::git::GitFileStat;
    use std::collections::HashMap;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn test_state(root: &Path) -> Arc<AppState> {
        let cfg = DaemonConfig {
            allowed_roots: vec![root.to_path_buf()],
            ..DaemonConfig::default()
        };
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (gtx, _grx) = tokio::sync::mpsc::unbounded_channel();
        AppState::new(cfg, tx, gtx)
    }

    struct TempDirGuard(PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn make_tempdir(tag: &str) -> TempDirGuard {
        let p = std::env::temp_dir().join(format!(
            "runepulse-test-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&p).unwrap();
        TempDirGuard(p)
    }

    fn make_lines(n: usize, prefix: &str) -> String {
        (0..n)
            .map(|i| format!("export const {prefix}_{i} = {i};\n"))
            .collect()
    }

    #[tokio::test]
    async fn vertical_module_split_clears_gut_alarm_and_avoids_fake_del_or_new() {
        let dir = make_tempdir("gut-split");
        let repo = dir.0.join("app");
        let parts = repo.join("parts");
        fs::create_dir_all(&parts).unwrap();
        fs::create_dir(repo.join(".git")).unwrap();

        let main_file = repo.join("ClientList.tsx");
        fs::write(&main_file, make_lines(1000, "old")).unwrap();

        let state = test_state(&dir.0);

        // 1. Seed existing 1000L file baseline via initial Edit
        state
            .record_file_pulse(FilePulseInput {
                raw_path: main_file.to_str().unwrap(),
                action: PulseAction::Edit,
                agent_id: None,
                agent_label: None,
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "edit".into(),
                from_hook: false,
            })
            .await;

        // 2. Atomic rename shrinks ClientList.tsx 1000L -> 350L (emits Create from FS watcher!)
        fs::write(&main_file, make_lines(350, "slim")).unwrap();
        state
            .record_file_pulse(FilePulseInput {
                raw_path: main_file.to_str().unwrap(),
                action: PulseAction::Create,
                agent_id: None,
                agent_label: None,
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "create".into(),
                from_hook: false,
            })
            .await;

        let snap1 = state.snapshot().await;
        let main_node1 = snap1
            .files
            .iter()
            .find(|f| f.filename == "ClientList.tsx")
            .unwrap();
        assert_eq!(
            main_node1.last_action,
            PulseAction::Edit,
            "atomic Create on tracked 1000L file must normalize to Edit, not NEW"
        );
        assert_eq!(
            main_node1.signals.gutted_pct, 65,
            "temporarily uncompensated before sibling modules appear"
        );

        // 3. Agent writes 2 extracted sibling modules (+700L total) via Layer-3 FS Create
        let part_a = parts.join("ClientListItems.tsx");
        let part_b = parts.join("ClientListFilters.tsx");
        fs::write(&part_a, make_lines(400, "items")).unwrap();
        fs::write(&part_b, make_lines(300, "filters")).unwrap();

        for p in [&part_a, &part_b] {
            state
                .record_file_pulse(FilePulseInput {
                    raw_path: p.to_str().unwrap(),
                    action: PulseAction::Create,
                    agent_id: None,
                    agent_label: None,
                    subagent_id: None,
                    line_start: None,
                    line_end: None,
                    summary: "create".into(),
                    from_hook: false,
                })
                .await;
        }

        let snap2 = state.snapshot().await;
        let part_a_node = snap2
            .files
            .iter()
            .find(|f| f.filename == "ClientListItems.tsx")
            .unwrap();
        assert_eq!(
            part_a_node.baseline_line_count,
            Some(0),
            "brand-new created module must have baseline 0, not post-write 400"
        );
        let main_node2 = snap2
            .files
            .iter()
            .find(|f| f.filename == "ClientList.tsx")
            .unwrap();
        assert_eq!(
            main_node2.signals.gutted_pct, 0,
            "creating +700L sibling modules must automatically clear GUT alarm on ClientList.tsx"
        );

        // 4. Spurious FS Delete on live part_a (atomic rename) must normalize to Edit, not DEL
        state
            .record_file_pulse(FilePulseInput {
                raw_path: part_a.to_str().unwrap(),
                action: PulseAction::Delete,
                agent_id: None,
                agent_label: None,
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "delete".into(),
                from_hook: false,
            })
            .await;

        let snap3 = state.snapshot().await;
        let part_a_after = snap3
            .files
            .iter()
            .find(|f| f.filename == "ClientListItems.tsx")
            .unwrap();
        assert!(!part_a_after.deleted);
        // Newly created file preserves Create (NEW) and never flashes DEL while alive on disk
        assert_eq!(part_a_after.last_action, PulseAction::Create);
        assert_eq!(part_a_after.line_count, Some(400));

        // Spurious FS Delete on an existing tracked file (ClientList.tsx) normalizes to Edit
        state
            .record_file_pulse(FilePulseInput {
                raw_path: main_file.to_str().unwrap(),
                action: PulseAction::Delete,
                agent_id: None,
                agent_label: None,
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "delete".into(),
                from_hook: false,
            })
            .await;
        let snap3b = state.snapshot().await;
        let main_after_del = snap3b
            .files
            .iter()
            .find(|f| f.filename == "ClientList.tsx")
            .unwrap();
        assert!(!main_after_del.deleted);
        assert_eq!(main_after_del.last_action, PulseAction::Edit);

        // 5. Git stats marking untracked file that was first seen as Edit reconciles baseline to 0
        let part_c = parts.join("ClientListModals.tsx");
        fs::write(&part_c, make_lines(180, "modals")).unwrap();
        state
            .record_file_pulse(FilePulseInput {
                raw_path: part_c.to_str().unwrap(),
                action: PulseAction::Edit,
                agent_id: None,
                agent_label: None,
                subagent_id: None,
                line_start: None,
                line_end: None,
                summary: "edit".into(),
                from_hook: false,
            })
            .await;
        let mut stats = HashMap::new();
        stats.insert(
            "parts/ClientListModals.tsx".to_string(),
            GitFileStat {
                status: "??".into(),
                added: 180,
                removed: 0,
            },
        );
        let canon_repo = fs::canonicalize(&repo).unwrap();
        state
            .apply_git_stats(&canon_repo, Some("main".into()), stats)
            .await;
        let snap4 = state.snapshot().await;
        let part_c_node = snap4
            .files
            .iter()
            .find(|f| f.filename == "ClientListModals.tsx")
            .unwrap();
        assert_eq!(part_c_node.baseline_line_count, Some(0));
    }
}
