mod metrics;
mod reconcile;
#[cfg(test)]
mod tests;

use std::path::Path;

use pulse_protocol::{FileNode, FileSignals, LineTouch, PulseAction, StreamEvent, TimelineEvent};

use crate::noise::{
    is_baseline_skipped_path, is_clone_eligible_path, is_fs_only_noise_path, is_hard_noise_path,
};
use crate::security::{count_str_lines, is_secret_path};

use super::signals::{build_file_signals, record_oscillation};
use super::{AppState, MAX_TIMELINE, now_ms};

pub(in crate::state) use metrics::compute_thrash_score;
pub(in crate::state) use reconcile::recompute_repo_gut_signals;

const MAX_TOUCHES_PER_FILE: usize = 32;
pub(super) const MAX_MUTATION_TIMESTAMPS: usize = 16;
pub(super) const THRASH_WINDOW_MS: u64 = 180_000;
pub(super) const CONTENTION_WINDOW_MS: u64 = 300_000;
pub(super) const AGENT_FOLDER_WINDOW_MS: u64 = 600_000;
pub(super) const DELETED_FILE_TTL_MS: u64 = 5 * 60 * 1000;
pub(super) const CLONE_READ_CAP_BYTES: u64 = 128 * 1024;
const DEDUP_WINDOW_MS: u64 = 1200;
pub(super) const BULK_WINDOW_MS: u64 = 500;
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
            // Never fabricate brand-new DEL orbs for untracked/unknown FS deletions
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
            metrics::probe_file_on_disk(metrics::DiskProbeInput {
                valid_probe: valid.clone(),
                fname_probe: filename.clone(),
                rel_probe: rel_path.clone(),
                action,
                redacted,
                from_hook,
                want_fp,
                session_baseline_str,
            })
            .await;

        // Normalize Layer-3 FS Delete after atomic rename/recreate when file is live on disk.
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
            let updated_agent = metrics::update_agent_folder_drift(
                &mut inner,
                agent_id.as_deref(),
                action,
                &repo_root,
                &folder,
                ts,
            );

            let (suppress, bulk) = if !from_hook && action.is_mutation() {
                metrics::update_bulk_window(&mut inner, &repo_root, &rel_path, seq, ts)
            } else {
                (false, None)
            };

            if suppress {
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

                let (recent_muts, active_mutators) = metrics::update_mutation_windows(
                    &mut inner,
                    &path_str,
                    action,
                    agent_id.as_deref(),
                    ts,
                );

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

                let clones = metrics::apply_clone_fingerprint(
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

                let (other_repo_lines_added, other_repo_test_asserts_gained) =
                    metrics::compute_repo_compensation(
                        &mut inner,
                        &repo_root,
                        &path_str,
                        content_probe.as_ref(),
                        ts,
                    );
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
}
