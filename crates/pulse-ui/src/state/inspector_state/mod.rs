mod file_ops;
mod folder_ops;

use std::rc::Rc;
use std::sync::Arc;

use pulse_protocol::{DiffBase, FileInspectResponse, TreeEntry, TreeResponse};
use rune::TextEdit;
use rune_kit::diff::{Annotation, DiffMode, DiffState, LineRef, Side, parse as parse_diff};
use rune_kit::{FileNode as KitFileNode, FileTree, TreeModel};

use crate::hosts::WorkerCmd;

use super::AppState;
use super::folder_explorer::FolderInspectorState;

pub struct TreeInspectUpdate<'a> {
    pub host_id: &'a str,
    pub root_path: &'a str,
    pub subdir_rel: Option<&'a str>,
    pub depth: usize,
    pub request_gen: u64,
    pub resp: Option<TreeResponse>,
}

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
}
