use pulse_protocol::{AgentStatus, DiffBase, SnapshotResponse, StreamEvent};
use rune::Tx;

use crate::hosts::WorkerCmd;
use crate::orbit::metrics::{crossed_threshold, file_ttl_ms, is_contested};
use crate::state::milestones::{
    ArchMilestone, MilestoneKind, build_fallback_nudge, build_steering_nudge,
};
use crate::state::selectors::file_owner_agent;

use super::{
    AppState, HostConnStatus, InspectorState, SelectedHost, StageFilter, ViewMode, now_ms,
};

const MAX_MILESTONES: usize = 64;

impl AppState {
    pub fn touch_interaction(&mut self) {
        self.last_interaction_ms = now_ms();
    }

    pub fn mark_caught_up(&mut self) {
        self.milestones.clear();
        self.spotlight_away = false;
        self.last_interaction_ms = now_ms();
    }

    pub fn toggle_away_spotlight(&mut self) {
        self.spotlight_away = !self.spotlight_away;
    }

    pub fn copy_active_nudge(&mut self, tx: &mut Tx) -> bool {
        let Some(fi) = self.active_file_inspector() else {
            return false;
        };
        let host_id = fi.host_id.clone();
        let path = fi.path.clone();
        let fallback_rel = fi
            .data
            .as_ref()
            .and_then(|d| d.rel_path.clone())
            .unwrap_or_else(|| path.clone());
        let fallback_lc = fi.content_line_count;
        let fallback_added = fi.data.as_ref().map_or(0, |d| d.lines_added);
        let fallback_removed = fi.data.as_ref().map_or(0, |d| d.lines_removed);

        let prompt = if let Some(idx) = self.host_index(&host_id)
            && let Some(mut file) = self.hosts[idx]
                .files
                .iter()
                .find(|f| f.path == path)
                .cloned()
        {
            if let Some(lc) = fallback_lc {
                file.line_count = Some(lc);
            }
            let owner = file_owner_agent(self, &host_id, &path).cloned();
            build_steering_nudge(&file, owner.as_ref())
        } else {
            build_fallback_nudge(&fallback_rel, fallback_lc, fallback_added, fallback_removed)
        };

        tx.copy(prompt.clone());
        self.send_cmd(WorkerCmd::CopyClipboard(prompt));
        self.nudge_copied_ms = Some(now_ms());
        true
    }
    pub fn toggle_freeze(&mut self) {
        self.frozen = !self.frozen;
        if !self.frozen {
            self.send_cmd(WorkerCmd::ResyncAll);
        }
    }

    pub fn toggle_theme_mode(&mut self) {
        self.theme.dark = !self.theme.dark;
    }

    pub fn cycle_theme_variant(&mut self) {
        self.theme.variant = self.theme.variant.next();
    }

    pub fn toggle_view_mode(&mut self) {
        self.view_mode = match self.view_mode {
            ViewMode::Constellation => ViewMode::Agents,
            ViewMode::Agents => ViewMode::Constellation,
        };
    }

    pub fn toggle_filter(&mut self, target: StageFilter) {
        self.filter = if self.filter == target {
            StageFilter::All
        } else {
            target
        };
    }

    pub fn select_host_index(&mut self, idx: usize) {
        if idx < self.hosts.len() {
            self.selected_host = SelectedHost::One(idx);
            self.focused_repo = None;
        }
    }

    pub fn select_all_hosts(&mut self) {
        self.selected_host = SelectedHost::All;
        self.focused_repo = None;
    }

    pub fn set_hovered_file(&mut self, host_id: &str, path: &str, inside: bool) {
        if inside {
            self.hovered_file = Some((host_id.to_string(), path.to_string()));
        } else if self
            .hovered_file
            .as_ref()
            .is_some_and(|(h, p)| h == host_id && p == path)
        {
            self.hovered_file = None;
        }
    }

    pub fn set_hovered_agent(&mut self, host_id: &str, agent_id: &str, inside: bool) {
        self.set_hovered_agents(host_id, &[agent_id.to_string()], inside);
    }

    pub fn set_hovered_agents(&mut self, host_id: &str, agent_ids: &[String], inside: bool) {
        if inside {
            self.hovered_agents = Some((host_id.to_string(), agent_ids.to_vec()));
        } else if self
            .hovered_agents
            .as_ref()
            .is_some_and(|(h, ids)| h == host_id && ids.as_slice() == agent_ids)
        {
            self.hovered_agents = None;
        }
    }

    pub fn is_agent_hovered(&self, host_id: &str, agent_id: &str) -> bool {
        self.hovered_agents
            .as_ref()
            .is_some_and(|(h, ids)| h == host_id && ids.iter().any(|a| a == agent_id))
    }

    pub fn any_agent_hovered(&self) -> bool {
        self.hovered_agents.is_some()
    }

    pub fn focus_repo(&mut self, host_id: String, repo_root: String, tx: &mut Tx) {
        self.touch_interaction();
        if let Some(idx) = self.host_index(&host_id) {
            self.hosts[idx].camera.reset();
        }
        tx.animated();
        self.focused_repo = Some((host_id, repo_root));
    }

    pub fn clear_focused_repo(&mut self, tx: &mut Tx) {
        self.touch_interaction();
        if let Some((ref hid, _)) = self.focused_repo
            && let Some(idx) = self.host_index(hid)
        {
            self.hosts[idx].camera.reset();
        }
        tx.animated();
        self.focused_repo = None;
    }

    pub fn set_host_status(&mut self, host_id: &str, status: HostConnStatus) {
        if let Some(idx) = self.host_index(host_id) {
            self.hosts[idx].status = status;
        }
    }

    pub fn refresh_active_file(&self) -> bool {
        if let Some(fi) = self.active_file_inspector() {
            self.send_cmd(WorkerCmd::FetchFile {
                host_id: fi.host_id.clone(),
                path: fi.path.clone(),
                diff_base: fi.diff_base,
            });
            return true;
        }
        false
    }

    pub fn open_active_file_in_zed(&self) -> bool {
        if let Some(fi) = self.active_file_inspector() {
            self.send_cmd(fi.open_in_zed_cmd());
            return true;
        }
        if let Some(InspectorState::Folder(fo)) = &self.inspector {
            self.send_cmd(WorkerCmd::OpenInZed {
                host_id: fo.host_id.clone(),
                path: fo.root_path.clone(),
                line: None,
            });
            return true;
        }
        false
    }

    pub fn open_folder_repo_in_zed(&self) -> bool {
        if let Some(InspectorState::Folder(fo)) = &self.inspector {
            self.send_cmd(WorkerCmd::OpenInZed {
                host_id: fo.host_id.clone(),
                path: fo.root_path.clone(),
                line: None,
            });
            return true;
        }
        false
    }

    pub fn focus_active_agent_in_herdr(&self) -> bool {
        match &self.inspector {
            Some(InspectorState::Agent(ap)) => {
                if let Some(idx) = self.host_index(&ap.host_id)
                    && let Some(a) = self.hosts[idx].agents.iter().find(|x| x.id == ap.agent_id)
                    && (a.terminal_id.is_some() || a.pane_id.is_some())
                {
                    self.send_cmd(WorkerCmd::FocusHerdr {
                        host_id: ap.host_id.clone(),
                        terminal_id: a.terminal_id.clone(),
                        pane_id: a.pane_id.clone(),
                    });
                    return true;
                }
            }
            Some(InspectorState::File(fi)) => {
                if let Some(a) = file_owner_agent(self, &fi.host_id, &fi.path)
                    && (a.terminal_id.is_some() || a.pane_id.is_some())
                {
                    self.send_cmd(WorkerCmd::FocusHerdr {
                        host_id: fi.host_id.clone(),
                        terminal_id: a.terminal_id.clone(),
                        pane_id: a.pane_id.clone(),
                    });
                    return true;
                }
            }
            Some(InspectorState::Folder(fo)) => {
                if let Some(fi) = fo.selected_file.as_ref()
                    && let Some(a) = file_owner_agent(self, &fi.host_id, &fi.path)
                    && (a.terminal_id.is_some() || a.pane_id.is_some())
                {
                    self.send_cmd(WorkerCmd::FocusHerdr {
                        host_id: fi.host_id.clone(),
                        terminal_id: a.terminal_id.clone(),
                        pane_id: a.pane_id.clone(),
                    });
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    pub fn jump_to_next_blocked_or_error(&mut self) {
        for (i, h) in self.hosts.iter().enumerate() {
            if let Some(agent) = h.agents.iter().find(|a| {
                a.status == AgentStatus::Blocked
                    || (a.status == AgentStatus::Working
                        && a.last_exit_code.is_some_and(|c| c != 0))
            }) {
                let hid = h.config.id.clone();
                let aid = agent.id.clone();
                self.selected_host = SelectedHost::One(i);
                self.open_agent_popover(hid, aid);
                return;
            }
        }
    }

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
            self.apply_stream_event(&host_id, ev);
            changed = true;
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

    pub fn apply_stream_event(&mut self, host_id: &str, ev: StreamEvent) {
        if self.frozen {
            return;
        }
        let Some(idx) = self.host_index(host_id) else {
            return;
        };
        let mut notify_open_file: Option<(String, DiffBase)> = None;
        let mut new_milestones: Vec<ArchMilestone> = Vec::new();
        {
            let h = &mut self.hosts[idx];
            h.status = HostConnStatus::Connected;
            match ev {
                StreamEvent::Heartbeat { server_time_ms, .. } => {
                    h.last_event_ms = server_time_ms;
                }
                StreamEvent::AgentUpdate { agent, .. } => {
                    h.last_event_ms = agent.updated_at_ms;
                    let was_blocked = h
                        .agents
                        .iter()
                        .find(|a| a.id == agent.id)
                        .is_some_and(|a| a.status == AgentStatus::Blocked);
                    if agent.status == AgentStatus::Blocked && !was_blocked {
                        new_milestones.push(ArchMilestone {
                            host_id: host_id.to_string(),
                            path: agent.active_path.clone(),
                            kind: MilestoneKind::AgentBlocked,
                            ts_ms: agent.updated_at_ms,
                        });
                    }
                    if let Some(pos) = h.agents.iter().position(|a| a.id == agent.id) {
                        h.agents[pos] = agent;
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
                    if let Some(pos) = h.files.iter().position(|f| f.path == file.path) {
                        h.files[pos] = file;
                    } else {
                        h.files.push(file);
                    }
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
                    ts_ms,
                    repo_root,
                    file_count,
                    ..
                } => {
                    h.last_event_ms = ts_ms;
                    h.bulk_notices.insert(repo_root, (file_count, ts_ms));
                }
                StreamEvent::GitStats { repo, files, .. } => {
                    if let Some(pos) = h.repos.iter().position(|r| r.root == repo.root) {
                        h.repos[pos] = repo;
                    } else {
                        h.repos.push(repo);
                    }
                    for f in files {
                        if let Some(pos) = h.files.iter().position(|x| x.path == f.path) {
                            h.files[pos] = f;
                        }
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
                    h.files.retain(|f| !paths.contains(&f.path));
                    if let Some(InspectorState::Folder(ref mut fo)) = self.inspector
                        && fo.host_id == host_id
                    {
                        fo.refresh_index(&h.files);
                    }
                }
            }
        }

        for m in new_milestones {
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
    }
}
