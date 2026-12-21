use std::rc::Rc;

use pulse_protocol::{DiffBase, FileInspectResponse, TreeEntry, TreeResponse};
use rune::Tx;
use rune_kit::diff::{Annotation, DiffMode, DiffState, LineRef, Side, parse as parse_diff};
use rune_kit::{FileNode as KitFileNode, FileTree, TreeModel};

use crate::format::file_matched_id;
use crate::hosts::WorkerCmd;
use crate::orbit::metrics::is_mutation_file;

use super::AppState;

pub fn count_str_lines(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    let bytes = text.as_bytes();
    let newlines = bytes.iter().filter(|&&b| b == b'\n').count();
    let total = if bytes.last() == Some(&b'\n') {
        newlines
    } else {
        newlines + 1
    };
    total as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileViewTab {
    SplitDiff,
    UnifiedDiff,
    FullFile,
    Markdown,
}

pub struct FileInspectorState {
    pub host_id: String,
    pub path: String,
    pub matched_id: String,
    pub diff_base: DiffBase,
    pub tab: FileViewTab,
    pub loading: bool,
    pub data: Option<FileInspectResponse>,
    pub content_rc: Option<Rc<str>>,
    pub content_line_count: Option<u32>,
    pub diff_state: DiffState,
    pub pending_update_ms: Option<u64>,
    pub auto_follow: bool,
    pub error: Option<String>,
}

impl FileInspectorState {
    pub fn new(host_id: String, path: String, matched_id: String, narrow: bool) -> Self {
        Self {
            host_id,
            path,
            matched_id,
            diff_base: DiffBase::Head,
            tab: if narrow {
                FileViewTab::UnifiedDiff
            } else {
                FileViewTab::SplitDiff
            },
            loading: true,
            data: None,
            content_rc: None,
            content_line_count: None,
            diff_state: DiffState::default(),
            pending_update_ms: None,
            auto_follow: false,
            error: None,
        }
    }

    pub fn apply_response(&mut self, resp: FileInspectResponse, narrow: bool) {
        self.loading = false;
        self.pending_update_ms = None;
        self.error = None;
        self.diff_base = resp.diff_base;

        let mut ds = if let Some(ref patch) = resp.unified_diff {
            let parsed = parse_diff(patch);
            let mut state = DiffState::new(parsed);
            let mode = match self.tab {
                FileViewTab::SplitDiff if !narrow => DiffMode::Split,
                _ => DiffMode::Unified,
            };
            state.set_mode(mode);
            let annos: Vec<Annotation> = resp
                .touches
                .iter()
                .enumerate()
                .map(|(idx, t)| {
                    Annotation::new(
                        0,
                        LineRef::new(Side::New, t.line_start.max(1)),
                        format!("touch-{idx}"),
                    )
                })
                .collect();
            if !annos.is_empty() {
                state.set_annotations(annos);
            }
            state
        } else {
            DiffState::default()
        };

        if self.data.is_none() {
            if resp.unified_diff.is_some() {
                self.tab = if narrow || resp.deleted {
                    FileViewTab::UnifiedDiff
                } else {
                    FileViewTab::SplitDiff
                };
            } else if resp.language.as_deref() == Some("markdown") {
                self.tab = FileViewTab::Markdown;
            } else {
                self.tab = FileViewTab::FullFile;
            }
            ds.set_mode(if self.tab == FileViewTab::SplitDiff {
                DiffMode::Split
            } else {
                DiffMode::Unified
            });
        }

        self.diff_state = ds;
        self.content_line_count = resp.content.as_deref().map(count_str_lines);
        self.content_rc = resp.content.as_ref().map(|c| Rc::from(c.as_str()));
        self.data = Some(resp);
    }

    /// Single source of truth for opening a file (or its parent folder if deleted) in Zed.
    pub fn open_in_zed_cmd(&self) -> WorkerCmd {
        let is_deleted = self.data.as_ref().is_some_and(|d| d.deleted);
        let target_path = if is_deleted {
            std::path::Path::new(&self.path)
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.clone())
        } else {
            self.path.clone()
        };
        let line = if is_deleted {
            None
        } else {
            self.data
                .as_ref()
                .and_then(|d| d.touches.last().map(|t| t.line_start))
        };
        WorkerCmd::OpenInZed {
            host_id: self.host_id.clone(),
            path: target_path,
            line,
        }
    }
}

pub struct FolderInspectorState {
    pub host_id: String,
    pub root_path: String,
    pub matched_id: String,
    pub loading: bool,
    pub entries: Vec<TreeEntry>,
    pub tree_model: TreeModel<KitFileNode<TreeEntry>>,
    pub selected_file: Option<FileInspectorState>,
}

impl FolderInspectorState {
    pub fn new(host_id: String, root_path: String, matched_id: String) -> Self {
        Self {
            host_id,
            root_path,
            matched_id,
            loading: true,
            entries: Vec::new(),
            tree_model: FileTree::new()
                .key("folder-tree")
                .build_entries::<&str, TreeEntry>([]),
            selected_file: None,
        }
    }

    pub fn apply_tree(&mut self, resp: TreeResponse) {
        self.loading = false;
        self.entries = resp.entries.clone();
        let mut builder = FileTree::new().key("folder-tree").compact_folders(true);
        let mut files: Vec<(String, Option<TreeEntry>)> = Vec::new();
        let mut first_files: Vec<String> = Vec::new();
        for e in resp.entries {
            if e.is_dir {
                builder = builder.dir(&e.rel_path);
            } else {
                if first_files.len() < 3 {
                    first_files.push(e.rel_path.clone());
                }
                files.push((e.rel_path.clone(), Some(e)));
            }
        }
        let mut model = builder.build_entries(files);
        for id in &first_files {
            model.expand_to(id);
        }
        self.tree_model = model;
    }
}

pub struct AgentPopoverState {
    pub host_id: String,
    pub agent_id: String,
}

pub enum InspectorState {
    File(Box<FileInspectorState>),
    Folder(Box<FolderInspectorState>),
    Agent(AgentPopoverState),
}

pub struct InspectorFallbacks {
    pub empty_diff_state: DiffState,
    pub empty_tree_model: TreeModel<KitFileNode<TreeEntry>>,
}

impl InspectorFallbacks {
    pub fn new() -> Self {
        Self {
            empty_diff_state: DiffState::default(),
            empty_tree_model: FileTree::new()
                .key("folder-tree-empty")
                .build_entries::<&str, TreeEntry>([]),
        }
    }
}

impl Default for InspectorFallbacks {
    fn default() -> Self {
        Self::new()
    }
}

impl AppState {
    pub fn active_file_inspector(&self) -> Option<&FileInspectorState> {
        match &self.inspector {
            Some(InspectorState::File(f)) => Some(f),
            Some(InspectorState::Folder(fo)) => fo.selected_file.as_ref(),
            _ => None,
        }
    }

    pub fn active_diff_state(&self) -> &DiffState {
        match &self.inspector {
            Some(InspectorState::File(f)) => &f.diff_state,
            Some(InspectorState::Folder(fo)) => fo
                .selected_file
                .as_ref()
                .map(|f| &f.diff_state)
                .unwrap_or(&self.fallbacks.empty_diff_state),
            _ => &self.fallbacks.empty_diff_state,
        }
    }

    pub fn active_diff_state_mut(&mut self) -> &mut DiffState {
        match &mut self.inspector {
            Some(InspectorState::File(f)) => &mut f.diff_state,
            Some(InspectorState::Folder(fo)) => fo
                .selected_file
                .as_mut()
                .map(|f| &mut f.diff_state)
                .unwrap_or(&mut self.fallbacks.empty_diff_state),
            _ => &mut self.fallbacks.empty_diff_state,
        }
    }

    pub fn active_tree_model(&self) -> &TreeModel<KitFileNode<TreeEntry>> {
        match &self.inspector {
            Some(InspectorState::Folder(fo)) => &fo.tree_model,
            _ => &self.fallbacks.empty_tree_model,
        }
    }

    pub fn active_tree_model_mut(&mut self) -> &mut TreeModel<KitFileNode<TreeEntry>> {
        match &mut self.inspector {
            Some(InspectorState::Folder(fo)) => &mut fo.tree_model,
            _ => &mut self.fallbacks.empty_tree_model,
        }
    }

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
        let narrow = self.is_narrow() || will_dock;
        let mut fi = FileInspectorState::new(host_id.clone(), path.clone(), matched_id, narrow);
        let base = fi.diff_base;
        if self.cmd_tx.is_none() {
            let file_node = self
                .host_index(&host_id)
                .and_then(|idx| self.hosts[idx].files.iter().find(|f| f.path == path));
            let resp =
                super::fixtures::build_demo_file_inspect_response(&host_id, &path, file_node);
            fi.apply_response(resp, narrow);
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

    pub fn open_folder_inspector(
        &mut self,
        host_id: String,
        root_path: String,
        matched_id: String,
        tx: &mut Tx,
    ) {
        tx.unclipped_flights();
        let mut fi = FolderInspectorState::new(host_id.clone(), root_path.clone(), matched_id);
        if self.cmd_tx.is_none() {
            let files = self
                .host_index(&host_id)
                .map(|idx| self.hosts[idx].files.as_slice())
                .unwrap_or(&[]);
            fi.apply_tree(super::fixtures::build_demo_tree_response(
                &host_id, &root_path, files,
            ));
            self.inspector = Some(InspectorState::Folder(Box::new(fi)));
            return;
        }
        self.inspector = Some(InspectorState::Folder(Box::new(fi)));
        self.send_cmd(WorkerCmd::FetchTree {
            host_id,
            path: root_path,
        });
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
            if !self.docked_split {
                tx.unclipped_flights();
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
        let narrow = self.is_narrow() || (self.docked_split && self.can_dock_split());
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
                    fi.apply_response(r, narrow);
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
                        preview.apply_response(r, true);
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
            if let Some(InspectorState::File(ref mut fi)) = self.inspector {
                fi.diff_base = DiffBase::Session;
            }
            self.send_cmd(WorkerCmd::FetchFile {
                host_id: host_id.to_string(),
                path: path.to_string(),
                diff_base: DiffBase::Session,
            });
        }
    }

    pub fn apply_tree_inspect(
        &mut self,
        host_id: &str,
        root_path: &str,
        resp: Option<TreeResponse>,
    ) {
        if let Some(InspectorState::Folder(ref mut folder)) = self.inspector
            && folder.host_id == host_id
            && folder.root_path == root_path
        {
            if let Some(r) = resp {
                folder.apply_tree(r);
            } else {
                folder.loading = false;
            }
        }
    }

    pub fn step_inspector_file(&mut self, delta: isize, tx: &mut Tx) {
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
        let Some(InspectorState::File(ref mut fi)) = self.inspector else {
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
        self.send_cmd(WorkerCmd::FetchFile {
            host_id: hid,
            path,
            diff_base: next,
        });
    }
}
