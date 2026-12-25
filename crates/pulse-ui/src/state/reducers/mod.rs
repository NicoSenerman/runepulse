mod stream;

use pulse_protocol::AgentStatus;
use rune::Tx;

use crate::hosts::WorkerCmd;
use crate::state::milestones::{build_fallback_nudge, build_steering_nudge};
use crate::state::selectors::file_owner_agent;

use super::{
    AppState, HostConnStatus, InspectorState, SelectedHost, StageFilter, ViewMode, now_ms,
};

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
}
