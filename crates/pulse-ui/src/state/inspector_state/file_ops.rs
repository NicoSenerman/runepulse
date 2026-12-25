use pulse_protocol::{DiffBase, FileInspectResponse};
use rune::Tx;
use rune_kit::diff::DiffMode;

use crate::format::file_matched_id;
use crate::hosts::WorkerCmd;
use crate::orbit::metrics::is_mutation_file;

use super::super::{AppState, ViewportProfile, fixtures};
use super::{AgentPopoverState, FileInspectorState, FileViewTab, InspectorState, count_str_lines};

impl AppState {
    pub fn open_file_inspector(
        &mut self,
        host_id: String,
        path: String,
        matched_id: String,
        tx: &mut Tx,
    ) {
        let will_dock = self.docked_split && self.can_dock_split();
        if !will_dock {
            tx.unclipped_flights();
        }
        let use_unified = self.file_inspector_prefers_unified(will_dock);
        let mut fi =
            FileInspectorState::new(host_id.clone(), path.clone(), matched_id, use_unified);
        let base = fi.diff_base;
        if self.cmd_tx.is_none() {
            let file_node = self
                .host_index(&host_id)
                .and_then(|idx| self.hosts[idx].files.iter().find(|f| f.path == path));
            let resp = fixtures::build_demo_file_inspect_response(&host_id, &path, file_node);
            fi.apply_response(resp, use_unified);
            self.inspector = Some(InspectorState::File(Box::new(fi)));
            return;
        }
        self.inspector = Some(InspectorState::File(Box::new(fi)));
        self.send_cmd(WorkerCmd::FetchFile {
            host_id,
            path,
            diff_base: base,
        });
    }

    pub fn file_inspector_prefers_unified(&self, docked: bool) -> bool {
        if self.preferred_diff_mode == DiffMode::Unified {
            return true;
        }
        if docked {
            return true;
        }
        let vp = ViewportProfile::from_size(self.viewport);
        if vp.is_portrait() {
            return true;
        }
        let modal_w = (vp.width * 0.88).min(1380.0);
        modal_w < 1080.0
    }

    pub fn open_agent_popover(&mut self, host_id: String, agent_id: String) {
        self.inspector = Some(InspectorState::Agent(AgentPopoverState {
            host_id,
            agent_id,
        }));
    }

    pub fn toggle_docked_split(&mut self, tx: &mut Tx) {
        if self.can_dock_split() && matches!(self.inspector, Some(InspectorState::File(_))) {
            self.docked_split = !self.docked_split;
            let docked = self.docked_split;
            if !docked {
                tx.unclipped_flights();
            }
            let use_unified = self.file_inspector_prefers_unified(docked);
            if let Some(InspectorState::File(ref mut fi)) = self.inspector
                && matches!(fi.tab, FileViewTab::SplitDiff | FileViewTab::UnifiedDiff)
            {
                fi.tab = if use_unified {
                    FileViewTab::UnifiedDiff
                } else {
                    FileViewTab::SplitDiff
                };
                fi.diff_state.set_mode(if use_unified {
                    DiffMode::Unified
                } else {
                    DiffMode::Split
                });
            }
        }
    }

    pub fn close_inspector(&mut self, tx: &mut Tx) {
        let closing_overlay = match self.inspector {
            Some(InspectorState::Folder(_)) => true,
            Some(InspectorState::File(_)) => !(self.docked_split && self.can_dock_split()),
            _ => false,
        };
        if closing_overlay {
            tx.unclipped_flights();
        }
        self.inspector = None;
    }

    pub fn apply_file_inspect(
        &mut self,
        host_id: &str,
        path: &str,
        diff_base: DiffBase,
        resp: Option<FileInspectResponse>,
    ) {
        let use_unified_file =
            self.file_inspector_prefers_unified(self.docked_split && self.can_dock_split());
        let preview_narrow = self.folder_preview_prefers_unified();
        let mut upgrade_to_session = false;
        let reconciled: Option<(bool, Option<u32>)> = resp.as_ref().and_then(|r| {
            if r.deleted {
                Some((true, None))
            } else if !r.redacted && !r.binary && !r.truncated {
                r.content
                    .as_deref()
                    .map(|c| (false, Some(count_str_lines(c))))
            } else {
                None
            }
        });
        match self.inspector {
            Some(InspectorState::File(ref mut fi))
                if fi.host_id == host_id && fi.path == path && fi.diff_base == diff_base =>
            {
                if let Some(r) = resp {
                    if diff_base == DiffBase::Head && r.has_preexisting_dirty && fi.data.is_none() {
                        upgrade_to_session = true;
                    }
                    fi.apply_response(r, use_unified_file);
                } else {
                    fi.loading = false;
                    if fi.data.is_none() {
                        fi.error = Some("Unable to fetch file from daemon".to_string());
                    }
                }
            }
            Some(InspectorState::Folder(ref mut folder)) if folder.host_id == host_id => {
                if let Some(ref mut preview) = folder.selected_file
                    && preview.path == path
                    && preview.diff_base == diff_base
                {
                    if let Some(r) = resp {
                        if diff_base == DiffBase::Head
                            && r.has_preexisting_dirty
                            && preview.data.is_none()
                        {
                            upgrade_to_session = true;
                        }
                        preview.apply_response(r, preview_narrow);
                    } else {
                        preview.loading = false;
                        if preview.data.is_none() {
                            preview.error = Some("Unable to fetch file".to_string());
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some((deleted, line_count)) = reconciled
            && let Some(idx) = self.host_index(host_id)
            && let Some(node) = self.hosts[idx].files.iter_mut().find(|f| f.path == path)
        {
            node.deleted = deleted;
            if line_count.is_some() || deleted {
                node.line_count = line_count;
            }
        }
        if upgrade_to_session {
            match &mut self.inspector {
                Some(InspectorState::File(fi)) => fi.diff_base = DiffBase::Session,
                Some(InspectorState::Folder(fo)) => {
                    if let Some(ref mut preview) = fo.selected_file {
                        preview.diff_base = DiffBase::Session;
                    }
                }
                _ => {}
            }
            self.send_cmd(WorkerCmd::FetchFile {
                host_id: host_id.to_string(),
                path: path.to_string(),
                diff_base: DiffBase::Session,
            });
        }
    }

    pub fn step_inspector_file(&mut self, delta: isize, tx: &mut Tx) {
        if let Some(InspectorState::Folder(ref fo)) = self.inspector {
            let list = fo.visible_lens_files();
            if list.is_empty() {
                return;
            }
            let prefix = format!("{}/", fo.root_path.trim_end_matches('/'));
            let cur_rel = fo
                .selected_file
                .as_ref()
                .and_then(|f| f.path.strip_prefix(&prefix));
            let pos = cur_rel
                .and_then(|r| list.iter().position(|x| x == r))
                .unwrap_or(0);
            let next = ((pos as isize + delta).rem_euclid(list.len() as isize)) as usize;
            let next_rel = list[next].clone();
            self.select_folder_file_by_rel(&next_rel, Some(tx));
            return;
        }
        let Some(InspectorState::File(ref fi)) = self.inspector else {
            return;
        };
        let host_id = fi.host_id.clone();
        let cur_path = fi.path.clone();
        let Some(idx) = self.host_index(&host_id) else {
            return;
        };
        let list: Vec<(String, String)> = self.hosts[idx]
            .files
            .iter()
            .filter(|f| is_mutation_file(f))
            .map(|f| (f.path.clone(), file_matched_id(&host_id, &f.path)))
            .collect();
        if list.is_empty() {
            return;
        }
        let pos = list.iter().position(|(p, _)| p == &cur_path).unwrap_or(0);
        let next = ((pos as isize + delta).rem_euclid(list.len() as isize)) as usize;
        let (next_path, next_mid) = list[next].clone();
        self.open_file_inspector(host_id, next_path, next_mid, tx);
    }

    pub fn cycle_inspector_diff_base(&mut self) {
        let target = match &mut self.inspector {
            Some(InspectorState::File(fi)) => Some(fi.as_mut()),
            Some(InspectorState::Folder(fo)) => fo.selected_file.as_mut(),
            _ => None,
        };
        let Some(fi) = target else {
            return;
        };
        let next = match fi.diff_base {
            DiffBase::Session => DiffBase::Head,
            DiffBase::Head => DiffBase::Turn,
            DiffBase::Turn => DiffBase::Session,
        };
        fi.diff_base = next;
        fi.loading = true;
        let hid = fi.host_id.clone();
        let path = fi.path.clone();
        if self.cmd_tx.is_none() {
            let file_node = self
                .host_index(&hid)
                .and_then(|idx| self.hosts[idx].files.iter().find(|f| f.path == path));
            let mut resp = fixtures::build_demo_file_inspect_response(&hid, &path, file_node);
            resp.diff_base = next;
            self.apply_file_inspect(&hid, &path, next, Some(resp));
            return;
        }
        self.send_cmd(WorkerCmd::FetchFile {
            host_id: hid,
            path,
            diff_base: next,
        });
    }
}
