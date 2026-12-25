use pulse_protocol::{AgentInfo, AgentStatus, FileNode, FileSignals, PulseAction, StreamEvent};

use crate::noise::is_clone_eligible_path;
use crate::security::is_secret_path;

use super::super::agents::SUBAGENT_DONE_TTL_MS;

use super::super::signals::{
    build_file_signals, compute_uncompensated_gut_pct, record_oscillation,
};
use super::super::{AppState, InnerState, now_ms};
use super::{
    AGENT_FOLDER_WINDOW_MS, CONTENTION_WINDOW_MS, DELETED_FILE_TTL_MS, RETIRED_DELETED_FILE_TTL_MS,
    metrics,
};

impl AppState {
    pub async fn reconcile_file_metrics(
        &self,
        path_str: &str,
        deleted: bool,
        line_count: Option<u32>,
    ) {
        let maybe_updated = {
            let mut inner = self.inner.write().await;
            let meta = inner
                .files
                .get(path_str)
                .map(|n| (n.repo_root.clone(), n.baseline_line_count, n.line_count));
            if let Some((repo_root, base_lc, old_lc)) = meta {
                let effective_lc = if line_count.is_some() || deleted {
                    line_count
                } else {
                    old_lc
                };
                let new_gut = if deleted {
                    0
                } else {
                    let other_added = metrics::other_repo_lines_added(&inner, &repo_root, path_str);
                    compute_uncompensated_gut_pct(base_lc, effective_lc, other_added)
                };
                let mut updated = Vec::new();
                let mut grew = false;
                if let Some(node) = inner.files.get_mut(path_str) {
                    let action_stale = !deleted && node.last_action == PulseAction::Delete;
                    let lc_changed =
                        (line_count.is_some() || deleted) && node.line_count != line_count;
                    let gut_changed = node.signals.gutted_pct != new_gut;
                    let clear_deleted =
                        deleted && (!node.signals.is_empty() || !node.clones.is_empty());
                    if lc_changed
                        || node.deleted != deleted
                        || action_stale
                        || gut_changed
                        || clear_deleted
                    {
                        if let (Some(o), Some(n)) = (old_lc, effective_lc)
                            && n > o
                        {
                            grew = true;
                        }
                        if line_count.is_some() || deleted {
                            node.line_count = line_count;
                        }
                        node.deleted = deleted;
                        if action_stale {
                            node.last_action = PulseAction::Edit;
                        }
                        if deleted {
                            node.signals = FileSignals::default();
                            node.clones.clear();
                        } else {
                            node.signals.gutted_pct = new_gut;
                        }
                        updated.push(node.clone());
                    }
                }
                if grew {
                    for healed in recompute_repo_gut_signals(&mut inner, &repo_root) {
                        if let Some(slot) = updated.iter_mut().find(|u| u.path == healed.path) {
                            *slot = healed;
                        } else {
                            updated.push(healed);
                        }
                    }
                }
                if updated.is_empty() {
                    None
                } else {
                    inner.repos.get(&repo_root).cloned().map(|r| (updated, r))
                }
            } else {
                None
            }
        };
        if let Some((files, repo)) = maybe_updated {
            let seq = self.next_seq();
            self.emit(StreamEvent::GitStats { seq, repo, files });
        }
    }

    /// Full post-write reconciliation triggered on `tool_execution_end`: re-probes disk contents
    /// so content signals (stubs, escapes, secrets, test sabotage, GUT) and clone fingerprints
    /// reflect the written bytes rather than pre-edit bytes from `tool_execution_start`.
    pub async fn refresh_file_metrics(&self, raw_path: &str) {
        let Ok(valid) = self.jail.validate(raw_path, true) else {
            return;
        };
        let path_str = valid.to_string_lossy().into_owned();
        let redacted = is_secret_path(&valid);
        let meta = {
            let inner = self.inner.read().await;
            inner.files.get(&path_str).map(|n| {
                (
                    n.repo_root.clone(),
                    n.rel_path.clone(),
                    n.filename.clone(),
                    n.last_action,
                    inner
                        .baselines
                        .get(&path_str)
                        .and_then(|b| b.session_content.clone()),
                )
            })
        };
        let Some((repo_root, rel_path, filename, last_action, session_baseline_str)) = meta else {
            self.trigger_git_refresh(&valid);
            return;
        };

        let ts = now_ms();
        {
            let mut inner = self.inner.write().await;
            inner.last_hook_ms.insert(path_str.clone(), ts);
        }

        let want_fp = !redacted && is_clone_eligible_path(&valid);
        let metrics::DiskProbeResult {
            missing: deleted,
            line_count,
            fingerprint,
            content_probe,
            ..
        } = metrics::probe_file_on_disk(metrics::DiskProbeInput {
            valid_probe: valid.clone(),
            fname_probe: filename,
            rel_probe: rel_path,
            action: if last_action == PulseAction::Delete {
                PulseAction::Edit
            } else {
                last_action
            },
            redacted,
            from_hook: false,
            want_fp,
            session_baseline_str,
        })
        .await;

        let maybe_updated = {
            let mut inner = self.inner.write().await;
            let in_bulk_grace = inner
                .bulk_grace_until_ms
                .get(&repo_root)
                .is_some_and(|until| ts <= *until);
            let oscillating = if deleted || in_bulk_grace {
                false
            } else {
                content_probe.as_ref().is_some_and(|p| {
                    let hist = inner.content_hashes.entry(path_str.clone()).or_default();
                    record_oscillation(hist, p.norm_hash, ts)
                })
            };
            let (clones, clone_peers) = metrics::apply_clone_fingerprint(
                &mut inner,
                &repo_root,
                &path_str,
                deleted,
                fingerprint,
            );
            let (other_added, other_asserts) = metrics::compute_repo_compensation(
                &mut inner,
                &repo_root,
                &path_str,
                content_probe.as_ref(),
                ts,
            );
            let base_lc = inner
                .files
                .get(&path_str)
                .and_then(|n| n.baseline_line_count);
            let new_signals = if deleted {
                FileSignals::default()
            } else {
                build_file_signals(
                    content_probe.as_ref(),
                    oscillating,
                    base_lc,
                    line_count,
                    other_added,
                    other_asserts,
                )
            };

            let mut updated = clone_peers;
            if let Some(node) = inner.files.get_mut(&path_str) {
                let action_stale = !deleted && node.last_action == PulseAction::Delete;
                let lc_changed = (line_count.is_some() || deleted) && node.line_count != line_count;
                let sig_changed = node.signals != new_signals;
                let clones_changed = clones.as_ref().is_some_and(|c| *c != node.clones)
                    || (deleted && !node.clones.is_empty());
                if lc_changed
                    || node.deleted != deleted
                    || node.redacted != redacted
                    || action_stale
                    || sig_changed
                    || clones_changed
                {
                    if line_count.is_some() || deleted {
                        node.line_count = line_count;
                    }
                    node.deleted = deleted;
                    node.redacted = redacted;
                    if action_stale || (oscillating && node.last_action == PulseAction::Create) {
                        node.last_action = PulseAction::Edit;
                    }
                    if oscillating {
                        node.thrash_score = node.thrash_score.max(75);
                    }
                    node.signals = new_signals;
                    if let Some(cl) = clones {
                        node.clones = cl;
                    } else if deleted {
                        node.clones.clear();
                    }
                    if let Some(slot) = updated.iter_mut().find(|u| u.path == node.path) {
                        *slot = node.clone();
                    } else {
                        updated.push(node.clone());
                    }
                }
            }
            if !deleted {
                for healed in recompute_repo_gut_signals(&mut inner, &repo_root) {
                    if let Some(slot) = updated.iter_mut().find(|u| u.path == healed.path) {
                        *slot = healed;
                    } else {
                        updated.push(healed);
                    }
                }
            }
            if updated.is_empty() {
                None
            } else {
                inner.repos.get(&repo_root).cloned().map(|r| (updated, r))
            }
        };

        if let Some((files, repo)) = maybe_updated {
            let seq = self.next_seq();
            self.emit(StreamEvent::GitStats { seq, repo, files });
        }
        if deleted || !redacted {
            self.trigger_git_refresh(&valid);
        }
    }

    pub async fn prune_cold_files(&self) {
        let ttl_ms = self.config.file_ttl_secs.saturating_mul(1000);
        if ttl_ms == 0 {
            return;
        }
        let now = now_ms();
        let (pruned, pruned_agents): (Vec<String>, Vec<AgentInfo>) = {
            let mut inner = self.inner.write().await;
            let expired: Vec<String> = inner
                .files
                .iter()
                .filter(|(_, f)| {
                    let limit = if f.deleted {
                        let removed = f.lines_removed.max(f.baseline_line_count.unwrap_or(0));
                        let del_ttl = if removed >= 50 {
                            RETIRED_DELETED_FILE_TTL_MS
                        } else {
                            DELETED_FILE_TTL_MS
                        };
                        del_ttl.min(ttl_ms)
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
            let mut updated_agents = Vec::new();
            for agent in inner.agents.values_mut() {
                let before = agent.subagents.len();
                agent.subagents.retain(|s| {
                    !matches!(s.status, AgentStatus::Done | AgentStatus::Idle)
                        || now.saturating_sub(s.updated_at_ms) <= SUBAGENT_DONE_TTL_MS
                });
                if agent.subagents.len() != before {
                    let mut wire = agent.clone();
                    wire.output_tail = None;
                    updated_agents.push(wire);
                }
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
                .last_fs_mutation_ms
                .retain(|_, ts| now.saturating_sub(*ts) <= 60_000);
            inner.bulk_grace_until_ms.retain(|_, until| now <= *until);
            inner
                .bulk_windows
                .retain(|_, w| now.saturating_sub(w.window_start_ms) <= 60_000);
            (expired, updated_agents)
        };
        if !pruned.is_empty() {
            let seq = self.next_seq();
            self.emit(StreamEvent::FilesPruned { seq, paths: pruned });
        }
        for agent in pruned_agents {
            let seq = self.next_seq();
            self.emit(StreamEvent::AgentUpdate { seq, agent });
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
        let other_added = super::metrics::other_repo_lines_added(inner, repo_root, &path_str);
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
