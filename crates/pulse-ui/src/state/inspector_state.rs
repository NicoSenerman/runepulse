use std::rc::Rc;
use std::sync::Arc;

use pulse_protocol::{DiffBase, FileInspectResponse, TreeEntry, TreeResponse};
use rune::{TextEdit, Tx};
use rune_kit::diff::{Annotation, DiffMode, DiffState, LineRef, Side, parse as parse_diff};
use rune_kit::{FileNode as KitFileNode, FileTree, TreeModel};

use crate::format::file_matched_id;
use crate::hosts::WorkerCmd;
use crate::orbit::metrics::is_mutation_file;

use super::AppState;
use super::folder_explorer::{EXPLORER_ROOT_DEPTH, EXPLORER_SUBDIR_DEPTH, FolderInspectorState};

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
            if let Some(ref content) = resp.content {
                state.attach_file_text(0, Arc::<str>::from(content.as_str()));
            }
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
    pub empty_search_edit: TextEdit,
}

impl InspectorFallbacks {
    pub fn new() -> Self {
        Self {
            empty_diff_state: DiffState::default(),
            empty_tree_model: FileTree::new()
                .key("folder-tree-empty")
                .build_entries::<&str, TreeEntry>([]),
            empty_search_edit: TextEdit::default(),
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

    pub fn active_folder_search_mut(&mut self) -> &mut TextEdit {
        match &mut self.inspector {
            Some(InspectorState::Folder(fo)) => &mut fo.search_edit,
            _ => &mut self.fallbacks.empty_search_edit,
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
        let use_unified = self.file_inspector_prefers_unified(will_dock);
        let mut fi =
            FileInspectorState::new(host_id.clone(), path.clone(), matched_id, use_unified);
        let base = fi.diff_base;
        if self.cmd_tx.is_none() {
            let file_node = self
                .host_index(&host_id)
                .and_then(|idx| self.hosts[idx].files.iter().find(|f| f.path == path));
            let resp =
                super::fixtures::build_demo_file_inspect_response(&host_id, &path, file_node);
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
        let vp = super::ViewportProfile::from_size(self.viewport);
        if vp.is_portrait() {
            return true;
        }
        let modal_w = (vp.width * 0.88).min(1380.0);
        modal_w < 1080.0
    }

    pub fn folder_preview_allows_split(&self) -> bool {
        let vp_w = self.viewport[0];
        if vp_w < 920.0 {
            return false;
        }
        let max_modal = if vp_w >= 1640.0 { 1720.0 } else { 1520.0 };
        let modal_w = (vp_w * 0.90).min(max_modal);
        let ratio = match &self.inspector {
            Some(InspectorState::Folder(fo)) => fo.split_ratio_h,
            _ => super::DEFAULT_EXPLORER_SPLIT_H,
        };
        let preview_w = modal_w * (1.0 - ratio);
        preview_w >= 1080.0
    }

    pub fn folder_preview_prefers_unified(&self) -> bool {
        self.preferred_diff_mode == DiffMode::Unified || !self.folder_preview_allows_split()
    }

    pub fn open_folder_inspector(
        &mut self,
        host_id: String,
        root_path: String,
        matched_id: String,
        tx: &mut Tx,
    ) {
        tx.unclipped_flights();
        self.next_explorer_gen = self.next_explorer_gen.wrapping_add(1);
        let req_gen = self.next_explorer_gen;
        let mut fi =
            FolderInspectorState::new(host_id.clone(), root_path.clone(), matched_id, req_gen);
        if self.cmd_tx.is_none() {
            let files: Vec<_> = self
                .host_index(&host_id)
                .map(|idx| self.hosts[idx].files.clone())
                .unwrap_or_default();
            fi.apply_tree(
                super::fixtures::build_demo_tree_response(&host_id, &root_path, &files),
                EXPLORER_ROOT_DEPTH,
                &files,
            );
            self.inspector = Some(InspectorState::Folder(Box::new(fi)));
            self.auto_select_folder_file(Some(tx));
            return;
        }
        self.inspector = Some(InspectorState::Folder(Box::new(fi)));
        self.send_cmd(WorkerCmd::FetchTree {
            host_id,
            root_path,
            subdir_rel: None,
            depth: EXPLORER_ROOT_DEPTH,
            request_gen: req_gen,
        });
    }

    pub fn retry_folder_tree(&mut self) {
        let req = match &mut self.inspector {
            Some(InspectorState::Folder(fo)) => {
                self.next_explorer_gen = self.next_explorer_gen.wrapping_add(1);
                fo.request_gen = self.next_explorer_gen;
                fo.loading = true;
                fo.error = None;
                Some((fo.host_id.clone(), fo.root_path.clone(), fo.request_gen))
            }
            _ => None,
        };
        if let Some((host_id, root_path, request_gen)) = req {
            self.send_cmd(WorkerCmd::FetchTree {
                host_id,
                root_path,
                subdir_rel: None,
                depth: EXPLORER_ROOT_DEPTH,
                request_gen,
            });
        }
    }

    pub fn request_folder_subdir(&mut self, subdir_rel: &str) {
        let rel = subdir_rel.trim_matches('/').to_string();
        if rel.is_empty() {
            return;
        }
        let (host_id, root_path, request_gen, should_fetch) = match &mut self.inspector {
            Some(InspectorState::Folder(fo)) => {
                if !fo.dir_needs_fetch(&rel) {
                    return;
                }
                if self.cmd_tx.is_none() {
                    fo.loaded_dirs.insert(rel);
                    return;
                }
                fo.loading_dirs.insert(rel.clone());
                (
                    fo.host_id.clone(),
                    fo.root_path.clone(),
                    fo.request_gen,
                    true,
                )
            }
            _ => return,
        };
        if should_fetch {
            self.send_cmd(WorkerCmd::FetchTree {
                host_id,
                root_path,
                subdir_rel: Some(rel),
                depth: EXPLORER_SUBDIR_DEPTH,
                request_gen,
            });
        }
    }

    pub fn fetch_unloaded_expanded_folder_dirs(&mut self) {
        let pending = match &self.inspector {
            Some(InspectorState::Folder(fo)) => fo.unloaded_expanded_dirs(),
            _ => return,
        };
        for dir in pending {
            self.request_folder_subdir(&dir);
        }
    }

    pub fn select_folder_file_by_rel(&mut self, rel_path: &str, tx: Option<&mut Tx>) {
        let rel = rel_path.trim_matches('/');
        let (host_id, full_path) = match &self.inspector {
            Some(InspectorState::Folder(fo)) => {
                if let Some(e) = fo.entries_by_rel.get(rel) {
                    if e.is_dir {
                        return;
                    }
                    (fo.host_id.clone(), e.path.clone())
                } else {
                    let abs = format!("{}/{}", fo.root_path.trim_end_matches('/'), rel);
                    (fo.host_id.clone(), abs)
                }
            }
            _ => return,
        };
        self.select_folder_file_by_abs(&host_id, &full_path, Some(rel), tx);
    }

    pub fn select_folder_file_by_abs(
        &mut self,
        host_id: &str,
        abs_path: &str,
        rel_hint: Option<&str>,
        tx: Option<&mut Tx>,
    ) {
        let rel = rel_hint
            .map(str::to_string)
            .or_else(|| match &self.inspector {
                Some(InspectorState::Folder(fo)) => {
                    let prefix = format!("{}/", fo.root_path.trim_end_matches('/'));
                    abs_path.strip_prefix(&prefix).map(str::to_string)
                }
                _ => None,
            });

        // Short-circuit if the exact same file is already selected (prevents double-fetch flicker)
        // or if the target rel_path is actually a directory.
        if let Some(InspectorState::Folder(ref mut fo)) = self.inspector {
            if let Some(ref r) = rel
                && fo.entries_by_rel.get(r).is_some_and(|e| e.is_dir)
            {
                return;
            }
            if fo
                .selected_file
                .as_ref()
                .is_some_and(|f| f.host_id == host_id && f.path == abs_path && f.error.is_none())
            {
                if let Some(ref r) = rel
                    && fo.tree_model.contains(r)
                {
                    if let Some(tx) = tx {
                        fo.tree_model.reveal(r, tx);
                    } else {
                        fo.tree_model.expand_to(r);
                    }
                    fo.tree_model.select(r);
                }
                return;
            }
        }

        let narrow = self.folder_preview_prefers_unified();
        let mut preview = FileInspectorState::new(
            host_id.to_string(),
            abs_path.to_string(),
            file_matched_id(host_id, abs_path),
            narrow,
        );
        let diff_base = preview.diff_base;
        if self.cmd_tx.is_none() {
            let file_node = self
                .host_index(host_id)
                .and_then(|idx| self.hosts[idx].files.iter().find(|f| f.path == abs_path));
            let resp =
                super::fixtures::build_demo_file_inspect_response(host_id, abs_path, file_node);
            preview.apply_response(resp, narrow);
            if let Some(InspectorState::Folder(ref mut fo)) = self.inspector {
                if let Some(ref r) = rel
                    && fo.tree_model.contains(r)
                {
                    if let Some(tx) = tx {
                        fo.tree_model.reveal(r, tx);
                    } else {
                        fo.tree_model.expand_to(r);
                    }
                    fo.tree_model.select(r);
                }
                fo.selected_file = Some(preview);
            }
            return;
        }
        if let Some(InspectorState::Folder(ref mut fo)) = self.inspector {
            if let Some(ref r) = rel
                && fo.tree_model.contains(r)
            {
                if let Some(tx) = tx {
                    fo.tree_model.reveal(r, tx);
                } else {
                    fo.tree_model.expand_to(r);
                }
                fo.tree_model.select(r);
            }
            fo.selected_file = Some(preview);
        }
        self.fetch_unloaded_expanded_folder_dirs();
        self.send_cmd(WorkerCmd::FetchFile {
            host_id: host_id.to_string(),
            path: abs_path.to_string(),
            diff_base,
        });
    }

    pub fn auto_select_folder_file(&mut self, tx: Option<&mut Tx>) {
        let pick: Option<String> = {
            let Some(InspectorState::Folder(ref fo)) = self.inspector else {
                return;
            };
            if fo.auto_selected || fo.selected_file.is_some() {
                return;
            }
            let index = &fo.cached_index;
            index
                .candidates
                .first()
                .or_else(|| index.refactored.first())
                .or_else(|| index.changed.first())
                .cloned()
                .or_else(|| fo.first_visible_file_rel())
        };
        if let Some(InspectorState::Folder(ref mut fo)) = self.inspector {
            fo.auto_selected = true;
        }
        if let Some(rel) = pick {
            self.select_folder_file_by_rel(&rel, tx);
        }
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

    #[allow(clippy::too_many_arguments)]
    pub fn apply_tree_inspect(
        &mut self,
        host_id: &str,
        root_path: &str,
        subdir_rel: Option<&str>,
        depth: usize,
        request_gen: u64,
        resp: Option<TreeResponse>,
        tx: &mut Tx,
    ) {
        let live_files: Vec<_> = self
            .host_index(host_id)
            .map(|idx| self.hosts[idx].files.clone())
            .unwrap_or_default();
        let mut should_auto_select = false;
        let mut should_fetch_unloaded = false;
        if let Some(InspectorState::Folder(ref mut folder)) = self.inspector
            && folder.host_id == host_id
            && folder.root_path == root_path
            && folder.request_gen == request_gen
        {
            match (subdir_rel, resp) {
                (None, Some(r)) => {
                    folder.apply_tree(r, depth, &live_files);
                    should_auto_select = true;
                    should_fetch_unloaded = true;
                }
                (None, None) => {
                    folder.loading = false;
                    folder.error = Some("Unable to load folder tree from host daemon".to_string());
                }
                (Some(sub), Some(r)) => {
                    folder.merge_subdir(sub, r, depth, &live_files);
                    should_fetch_unloaded = true;
                }
                (Some(sub), None) => {
                    folder.clear_subdir_loading(sub);
                }
            }
        }
        if should_fetch_unloaded {
            self.fetch_unloaded_expanded_folder_dirs();
        }
        if should_auto_select {
            self.auto_select_folder_file(Some(tx));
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
            let narrow = self.is_narrow();
            let file_node = self
                .host_index(&hid)
                .and_then(|idx| self.hosts[idx].files.iter().find(|f| f.path == path));
            let mut resp =
                super::fixtures::build_demo_file_inspect_response(&hid, &path, file_node);
            resp.diff_base = next;
            self.apply_file_inspect(&hid, &path, next, Some(resp));
            let _ = narrow;
            return;
        }
        self.send_cmd(WorkerCmd::FetchFile {
            host_id: hid,
            path,
            diff_base: next,
        });
    }
}
