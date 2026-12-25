use rune::Tx;
use rune_kit::diff::DiffMode;

use crate::format::file_matched_id;
use crate::hosts::WorkerCmd;

use super::super::folder_explorer::{
    DEFAULT_EXPLORER_SPLIT_H, EXPLORER_ROOT_DEPTH, EXPLORER_SUBDIR_DEPTH, FolderInspectorState,
};
use super::super::{AppState, fixtures};
use super::{FileInspectorState, InspectorState, TreeInspectUpdate};

impl AppState {
    pub fn folder_preview_allows_split(&self) -> bool {
        let vp_w = self.viewport[0];
        if vp_w < 920.0 {
            return false;
        }
        let max_modal = if vp_w >= 1640.0 { 1720.0 } else { 1520.0 };
        let modal_w = (vp_w * 0.90).min(max_modal);
        let ratio = match &self.inspector {
            Some(InspectorState::Folder(fo)) => fo.split_ratio_h,
            _ => DEFAULT_EXPLORER_SPLIT_H,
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
                fixtures::build_demo_tree_response(&host_id, &root_path, &files),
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
            let resp = fixtures::build_demo_file_inspect_response(host_id, abs_path, file_node);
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

    pub fn apply_tree_inspect(&mut self, update: TreeInspectUpdate<'_>, tx: &mut Tx) {
        let TreeInspectUpdate {
            host_id,
            root_path,
            subdir_rel,
            depth,
            request_gen,
            resp,
        } = update;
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
}
