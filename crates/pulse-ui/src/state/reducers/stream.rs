use pulse_protocol::{
    AgentStatus, DiffBase, FileNode, PulseAction, SnapshotResponse, StreamEvent, TimelineEvent,
};

use crate::hosts::WorkerCmd;
use crate::orbit::metrics::{crossed_threshold, file_ttl_ms, is_contested};
use crate::state::milestones::{ArchMilestone, MilestoneKind};

use super::super::{AppState, HostConnStatus, InspectorState, now_ms};

const MAX_MILESTONES: usize = 64;
const BULK_NOTICE_TTL_MS: u64 = 20_000;

fn milestone_still_active(file: &FileNode, kind: MilestoneKind) -> bool {
    match kind {
        MilestoneKind::CodeGutted => file.signals.gutted_pct > 0 || file.signals.stub_count > 0,
        MilestoneKind::CloneDetected => !file.clones.is_empty(),
        MilestoneKind::SafetyEscape => file.signals.escape_delta > 0,
        MilestoneKind::TestSabotage => {
            file.signals.test_skips_added > 0 || file.signals.test_assertions_dropped > 0
        }
        MilestoneKind::SecretLeak => file.signals.secret_leak_line.is_some(),
        MilestoneKind::ThresholdCrossed(thr) => crossed_threshold(file) == Some(thr),
        MilestoneKind::ThrashLoop => file.thrash_score >= 50 || file.signals.oscillating,
        MilestoneKind::Contention => is_contested(file),
        MilestoneKind::AgentBlocked => true,
    }
}

fn scrub_reverse_clones_for(files: &mut [FileNode], updated_path: &str, deleted: bool) {
    let keep_peers: std::collections::HashSet<String> = if deleted {
        std::collections::HashSet::new()
    } else {
        files
            .iter()
            .find(|f| f.path == updated_path)
            .map(|f| f.clones.iter().map(|c| c.peer_path.clone()).collect())
            .unwrap_or_default()
    };
    // Daemon truncates each node's `clones` to top 2 while matching >2 peers symmetrically;
    // when at the 2-peer cap, rely on daemon's untruncated reverse-link purge updates.
    if !deleted && keep_peers.len() >= 2 {
        return;
    }
    for other in files.iter_mut() {
        if other.path != updated_path && !keep_peers.contains(&other.path) {
            other.clones.retain(|c| c.peer_path != updated_path);
        }
    }
}

impl AppState {
    pub fn record_heartbeat(&mut self, host_id: &str, server_time_ms: u64) {
        if let Some(idx) = self.host_index(host_id) {
            let h = &mut self.hosts[idx];
            h.status = HostConnStatus::Connected;
            h.last_event_ms = server_time_ms;
        }
    }

    pub fn apply_stream_batch(&mut self, batch: Vec<(String, StreamEvent)>) -> bool {
        if self.frozen {
            return false;
        }
        let mut changed = false;
        for (host_id, ev) in batch {
            if matches!(ev, StreamEvent::Heartbeat { .. }) {
                if let StreamEvent::Heartbeat { server_time_ms, .. } = ev {
                    self.record_heartbeat(&host_id, server_time_ms);
                }
                continue;
            }
            if self.apply_stream_event(&host_id, ev) {
                changed = true;
            }
        }
        changed
    }

    pub fn tick_cooldown(&mut self) -> bool {
        let now = now_ms();
        let mut nudge_expired = false;
        if let Some(ts) = self.nudge_copied_ms
            && now.saturating_sub(ts) >= 2_500
        {
            self.nudge_copied_ms = None;
            nudge_expired = true;
        }
        let repo_drag_before = self.repo_drag_motion.len();
        self.repo_drag_motion.retain(|_, m| {
            m.dragging
                || m.released_ms
                    .is_some_and(|ts| now.saturating_sub(ts) < 1_200)
        });
        let mut drag_expired = self.repo_drag_motion.len() != repo_drag_before;
        if self.orb_drag.as_ref().is_some_and(|m| {
            !m.dragging
                && m.released_ms
                    .is_some_and(|ts| now.saturating_sub(ts) >= 1_200)
        }) {
            self.orb_drag = None;
            drag_expired = true;
        }
        if self.frozen {
            return nudge_expired || drag_expired;
        }
        self.cooldown_ticks = self.cooldown_ticks.wrapping_add(1);
        let mut any_fresh = false;
        let mut any_hot = false;
        let mut any_live = false;
        let mut pruned_any = false;
        for h in &mut self.hosts {
            let before = h.files.len();
            h.files
                .retain(|f| now.saturating_sub(f.last_touched_ms) <= file_ttl_ms(f));
            if h.files.len() != before {
                pruned_any = true;
            }
            let bulk_before = h.bulk_notices.len();
            h.bulk_notices
                .retain(|_, (_, ts)| now.saturating_sub(*ts) < BULK_NOTICE_TTL_MS);
            if h.bulk_notices.len() != bulk_before {
                pruned_any = true;
            }
            if !h.bulk_notices.is_empty() {
                any_fresh = true;
            }
            for f in &h.files {
                any_live = true;
                let age = now.saturating_sub(f.last_touched_ms);
                if age <= 22_000 {
                    any_fresh = true;
                } else if age <= 90_000 {
                    any_hot = true;
                }
            }
        }
        if let Some((ref fhid, ref froot)) = self.focused_repo {
            let still_has = self
                .host_index(fhid)
                .is_some_and(|i| self.hosts[i].files.iter().any(|f| &f.repo_root == froot));
            if !still_has {
                self.focused_repo = None;
                pruned_any = true;
            }
        }
        if pruned_any && (!self.orb_offsets.is_empty() || !self.repo_offsets.is_empty()) {
            let live_files: std::collections::HashSet<(String, String)> = self
                .hosts
                .iter()
                .flat_map(|h| {
                    h.files
                        .iter()
                        .map(move |f| (h.config.id.clone(), f.path.clone()))
                })
                .collect();
            self.orb_offsets.retain(|k, _| live_files.contains(k));
            let live_repos: std::collections::HashSet<(String, String)> = self
                .hosts
                .iter()
                .flat_map(|h| {
                    h.files
                        .iter()
                        .map(move |f| (h.config.id.clone(), f.repo_root.clone()))
                })
                .collect();
            self.repo_offsets.retain(|k, _| live_repos.contains(k));
        }
        let should_redraw = nudge_expired
            || drag_expired
            || pruned_any
            || any_fresh
            || (any_hot && self.cooldown_ticks.is_multiple_of(3))
            || (any_live && self.cooldown_ticks.is_multiple_of(15));
        if should_redraw {
            self.tick_epoch = self.tick_epoch.wrapping_add(1);
        }
        should_redraw
    }

    pub fn apply_snapshot(&mut self, host_id: &str, snap: SnapshotResponse) {
        if self.frozen {
            return;
        }
        let Some(idx) = self.host_index(host_id) else {
            return;
        };
        let h = &mut self.hosts[idx];
        h.status = HostConnStatus::Connected;
        h.agents = snap.agents;
        h.repos = snap.repos;
        h.files = snap.files;
        h.timeline = snap.timeline.into_iter().collect();
        h.last_event_ms = snap.server_time_ms;
    }

    pub fn apply_stream_event(&mut self, host_id: &str, ev: StreamEvent) -> bool {
        if self.frozen {
            return false;
        }
        let Some(idx) = self.host_index(host_id) else {
            return false;
        };
        let mut notify_open_file: Option<(String, DiffBase)> = None;
        let mut new_milestones: Vec<ArchMilestone> = Vec::new();
        let mut reconciled_files: Vec<FileNode> = Vec::new();
        let mut ui_changed = true;
        {
            let h = &mut self.hosts[idx];
            h.status = HostConnStatus::Connected;
            match ev {
                StreamEvent::Heartbeat { server_time_ms, .. } => {
                    h.last_event_ms = server_time_ms;
                    ui_changed = false;
                }
                StreamEvent::AgentUpdate { mut agent, .. } => {
                    h.last_event_ms = agent.updated_at_ms;
                    let existing_pos = h.agents.iter().position(|a| a.id == agent.id);
                    let was_blocked = existing_pos
                        .is_some_and(|pos| h.agents[pos].status == AgentStatus::Blocked);
                    if agent.status == AgentStatus::Blocked && !was_blocked {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: agent.active_path.clone(),
                            kind: MilestoneKind::AgentBlocked,
                            ts_ms: agent.updated_at_ms,
                        });
                    }
                    // Preserve cached `output_tail` when daemon omits unchanged tail (`None`);
                    // clear cached tail when daemon sends the explicit empty sentinel `Some("")`.
                    if agent.output_tail.as_deref() == Some("") {
                        agent.output_tail = None;
                    } else if agent.output_tail.is_none()
                        && let Some(pos) = existing_pos
                    {
                        agent.output_tail = h.agents[pos].output_tail.clone();
                    }
                    if let Some(pos) = existing_pos {
                        let prev = &h.agents[pos];
                        let unchanged =
                            prev.status == agent.status
                                && prev.label == agent.label
                                && prev.harness == agent.harness
                                && prev.repo_root == agent.repo_root
                                && prev.blocked_reason == agent.blocked_reason
                                && prev.active_tool == agent.active_tool
                                && prev.active_path == agent.active_path
                                && prev.last_exit_code == agent.last_exit_code
                                && prev.output_tail == agent.output_tail
                                && prev.bash_error_streak == agent.bash_error_streak
                                && prev.mutated_folders == agent.mutated_folders
                                && prev.drifted_repo == agent.drifted_repo
                                && prev.subagents.len() == agent.subagents.len()
                                && prev.subagents.iter().zip(agent.subagents.iter()).all(
                                    |(a, b)| {
                                        a.id == b.id
                                            && a.role == b.role
                                            && a.status == b.status
                                            && a.active_tool == b.active_tool
                                            && a.active_path == b.active_path
                                    },
                                );
                        h.agents[pos] = agent;
                        if unchanged {
                            ui_changed = false;
                        }
                    } else {
                        h.agents.push(agent);
                    }
                }
                StreamEvent::AgentRemoved { agent_id, .. } => {
                    h.agents.retain(|a| a.id != agent_id);
                }
                StreamEvent::FilePulse { file, event, .. } => {
                    h.last_event_ms = file.last_touched_ms;
                    let pulse_path = file.path.clone();
                    let file_deleted = file.deleted;
                    let prev = h.files.iter().find(|f| f.path == file.path);
                    if let Some(thr) = crossed_threshold(&file)
                        && prev.and_then(crossed_threshold) != Some(thr)
                    {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::ThresholdCrossed(thr),
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    if file.thrash_score >= 50 && prev.is_none_or(|p| p.thrash_score < 50) {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::ThrashLoop,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    if is_contested(&file) && prev.is_none_or(|p| !is_contested(p)) {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::Contention,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    if file.signals.secret_leak_line.is_some()
                        && prev.is_none_or(|p| p.signals.secret_leak_line.is_none())
                    {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::SecretLeak,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    let has_test_sabotage = file.signals.test_skips_added > 0
                        || file.signals.test_assertions_dropped > 0;
                    if has_test_sabotage
                        && prev.is_none_or(|p| {
                            p.signals.test_skips_added == 0
                                && p.signals.test_assertions_dropped == 0
                        })
                    {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::TestSabotage,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    let has_gut = file.signals.gutted_pct > 0 || file.signals.stub_count > 0;
                    if has_gut
                        && prev
                            .is_none_or(|p| p.signals.gutted_pct == 0 && p.signals.stub_count == 0)
                    {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::CodeGutted,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    if file.signals.escape_delta > 0
                        && prev.is_none_or(|p| p.signals.escape_delta == 0)
                    {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::SafetyEscape,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    if !file.clones.is_empty() && prev.is_none_or(|p| p.clones.is_empty()) {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: Some(pulse_path.clone()),
                            kind: MilestoneKind::CloneDetected,
                            ts_ms: file.last_touched_ms,
                        });
                    }
                    reconciled_files.push(file.clone());
                    if let Some(pos) = h.files.iter().position(|f| f.path == file.path) {
                        h.files[pos] = file;
                    } else {
                        h.files.push(file);
                    }
                    scrub_reverse_clones_for(&mut h.files, &pulse_path, file_deleted);
                    if h.timeline.len() >= 250 {
                        h.timeline.pop_front();
                    }
                    h.timeline.push_back(event);

                    match &mut self.inspector {
                        Some(InspectorState::File(fi))
                            if fi.host_id == host_id && fi.path == pulse_path =>
                        {
                            if fi.auto_follow {
                                notify_open_file = Some((pulse_path, fi.diff_base));
                            } else {
                                fi.pending_update_ms = Some(now_ms());
                            }
                        }
                        Some(InspectorState::Folder(fo)) if fo.host_id == host_id => {
                            fo.sync_live_update(&h.files);
                            if let Some(ref mut fi) = fo.selected_file
                                && fi.path == pulse_path
                            {
                                if fi.auto_follow {
                                    notify_open_file = Some((pulse_path, fi.diff_base));
                                } else {
                                    fi.pending_update_ms = Some(now_ms());
                                }
                            }
                        }
                        _ => {}
                    }
                }
                StreamEvent::TimelinePulse { event, .. } => {
                    h.last_event_ms = event.ts_ms;
                    if h.timeline.len() >= 250 {
                        h.timeline.pop_front();
                    }
                    h.timeline.push_back(event);
                }
                StreamEvent::BulkPulse {
                    seq,
                    ts_ms,
                    repo_root,
                    repo_name,
                    file_count,
                    sample_paths,
                } => {
                    h.last_event_ms = ts_ms;
                    h.bulk_notices
                        .insert(repo_root.clone(), (file_count, ts_ms));
                    let sample = sample_paths
                        .first()
                        .map(|s| format!(" · {s}"))
                        .unwrap_or_default();
                    if h.timeline.len() >= 250 {
                        h.timeline.pop_front();
                    }
                    h.timeline.push_back(TimelineEvent {
                        seq,
                        ts_ms,
                        agent_id: None,
                        agent_label: None,
                        subagent_id: None,
                        action: PulseAction::Edit,
                        path: None,
                        repo_root: Some(repo_root),
                        line_start: None,
                        line_end: None,
                        exit_code: None,
                        summary: format!("{repo_name}: bulk sync ({file_count} files{sample})"),
                    });
                }
                StreamEvent::GitStats { repo, files, .. } => {
                    if let Some(pos) = h.repos.iter().position(|r| r.root == repo.root) {
                        h.repos[pos] = repo;
                    } else {
                        h.repos.push(repo);
                    }
                    for f in files {
                        reconciled_files.push(f.clone());
                        let f_path = f.path.clone();
                        let f_del = f.deleted;
                        if let Some(pos) = h.files.iter().position(|x| x.path == f.path) {
                            h.files[pos] = f;
                        } else if f.deleted {
                            h.files.push(f);
                        }
                        scrub_reverse_clones_for(&mut h.files, &f_path, f_del);
                    }
                    if let Some(InspectorState::Folder(ref mut fo)) = self.inspector
                        && fo.host_id == host_id
                    {
                        fo.sync_live_update(&h.files);
                    }
                }
                StreamEvent::RepoAdded { repo, .. } => {
                    if let Some(pos) = h.repos.iter().position(|r| r.root == repo.root) {
                        h.repos[pos] = repo;
                    } else {
                        h.repos.push(repo);
                    }
                }
                StreamEvent::FilesPruned { paths, .. } => {
                    let pruned_set: std::collections::HashSet<&str> =
                        paths.iter().map(String::as_str).collect();
                    h.files.retain(|f| !pruned_set.contains(f.path.as_str()));
                    for f in &mut h.files {
                        f.clones
                            .retain(|c| !pruned_set.contains(c.peer_path.as_str()));
                    }
                    if let Some(InspectorState::Folder(ref mut fo)) = self.inspector
                        && fo.host_id == host_id
                    {
                        fo.refresh_index(&h.files);
                    }
                }
            }
        }

        // Reconcile existing milestones: prune any alarm that just healed via FilePulse or GitStats
        for f in &reconciled_files {
            self.milestones.retain(|m| {
                if m.host_id == host_id && m.path.as_deref() == Some(f.path.as_str()) {
                    milestone_still_active(f, m.kind)
                } else {
                    true
                }
            });
        }

        // Append deduplicated new milestones
        for m in new_milestones {
            if self
                .milestones
                .iter()
                .any(|e| e.host_id == m.host_id && e.path == m.path && e.kind == m.kind)
            {
                continue;
            }
            if self.milestones.len() >= MAX_MILESTONES {
                self.milestones.remove(0);
            }
            self.milestones.push(m);
        }

        if let Some((path, diff_base)) = notify_open_file {
            self.send_cmd(WorkerCmd::FetchFile {
                host_id: host_id.to_string(),
                path,
                diff_base,
            });
        }
        ui_changed
    }
}
