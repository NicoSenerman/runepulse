use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

use pulse_protocol::{FileNode, FileSignals, TreeEntry, TreeResponse};
use rune::TextEdit;
use rune_kit::{FileNode as KitFileNode, FileTree, TreeModel};

use crate::orbit::metrics::effective_display_action;

use super::FileInspectorState;
use super::folder_index::{
    ChangedFilter, ExplorerLens, RepoExplorerIndex, build_repo_explorer_index,
};

pub const EXPLORER_ROOT_DEPTH: usize = 3;
pub const EXPLORER_SUBDIR_DEPTH: usize = 2;
pub const DEFAULT_EXPLORER_SPLIT_H: f32 = 0.28;
pub const DEFAULT_EXPLORER_SPLIT_V: f32 = 0.38;

pub struct FolderInspectorState {
    pub host_id: String,
    pub root_path: String,
    pub matched_id: String,
    pub loading: bool,
    pub error: Option<String>,
    pub request_gen: u64,
    pub entries: Vec<TreeEntry>,
    pub entries_by_rel: BTreeMap<String, TreeEntry>,
    pub loaded_dirs: HashSet<String>,
    pub loading_dirs: HashSet<String>,
    pub tree_model: TreeModel<KitFileNode<TreeEntry>>,
    pub cached_index: Rc<RepoExplorerIndex>,
    pub selected_file: Option<FileInspectorState>,
    pub lens: ExplorerLens,
    pub changed_filter: ChangedFilter,
    pub search_edit: TextEdit,
    pub split_ratio_h: f32,
    pub split_ratio_v: f32,
    pub auto_selected: bool,
}

impl FolderInspectorState {
    pub fn new(host_id: String, root_path: String, matched_id: String, request_gen: u64) -> Self {
        Self {
            host_id,
            root_path,
            matched_id,
            loading: true,
            error: None,
            request_gen,
            entries: Vec::new(),
            entries_by_rel: BTreeMap::new(),
            loaded_dirs: HashSet::new(),
            loading_dirs: HashSet::new(),
            tree_model: FileTree::new()
                .key("folder-tree")
                .build_entries::<&str, TreeEntry>([]),
            cached_index: Rc::new(RepoExplorerIndex::default()),
            selected_file: None,
            lens: ExplorerLens::All,
            changed_filter: ChangedFilter::All,
            search_edit: TextEdit::default(),
            split_ratio_h: DEFAULT_EXPLORER_SPLIT_H,
            split_ratio_v: DEFAULT_EXPLORER_SPLIT_V,
            auto_selected: false,
        }
    }

    pub fn is_dir_loaded(&self, rel: &str) -> bool {
        self.loaded_dirs.contains(rel)
    }

    pub fn dir_needs_fetch(&self, rel: &str) -> bool {
        if self.loaded_dirs.contains(rel) || self.loading_dirs.contains(rel) {
            return false;
        }
        self.entries_by_rel
            .get(rel)
            .is_some_and(|e| e.is_dir && e.has_children)
    }

    pub fn unloaded_dir_count(&self) -> usize {
        self.entries_by_rel
            .values()
            .filter(|e| e.is_dir && e.has_children && !self.loaded_dirs.contains(&e.rel_path))
            .count()
    }

    /// Directories that are currently expanded in `tree_model` yet haven't loaded all siblings.
    pub fn unloaded_expanded_dirs(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (rel, e) in &self.entries_by_rel {
            if e.is_dir
                && e.has_children
                && !self.loaded_dirs.contains(rel)
                && !self.loading_dirs.contains(rel)
                && self.tree_model.is_expanded(rel)
            {
                out.push(rel.clone());
            }
        }
        out
    }

    pub fn apply_tree(&mut self, resp: TreeResponse, depth: usize, live_files: &[FileNode]) {
        self.loading = false;
        self.error = None;
        self.entries_by_rel.clear();
        self.loaded_dirs.clear();
        self.loading_dirs.clear();

        let truncated = resp.truncated;
        if !truncated {
            self.loaded_dirs.insert(String::new());
        }

        for e in resp.entries {
            if e.is_dir && !truncated {
                let rel_depth = e.rel_path.matches('/').count() + 1;
                if rel_depth < depth {
                    self.loaded_dirs.insert(e.rel_path.clone());
                }
            }
            self.entries_by_rel.insert(e.rel_path.clone(), e);
        }

        self.inject_live_files(live_files);
        self.sync_entries_vec();
        self.refresh_index(live_files);
        self.rebuild_tree_model(&[], true);
    }

    pub fn merge_subdir(
        &mut self,
        subdir_rel: &str,
        resp: TreeResponse,
        depth: usize,
        live_files: &[FileNode],
    ) {
        let prefix = subdir_rel.trim_matches('/');
        self.loading_dirs.remove(prefix);
        self.loaded_dirs.insert(prefix.to_string());

        let truncated = resp.truncated;
        for mut e in resp.entries {
            let child_rel = e.rel_path.trim_matches('/');
            if child_rel.is_empty() {
                continue;
            }
            let full_rel = if prefix.is_empty() {
                child_rel.to_string()
            } else {
                format!("{prefix}/{child_rel}")
            };
            if e.is_dir && !truncated {
                let sub_depth = child_rel.matches('/').count() + 1;
                if sub_depth < depth {
                    self.loaded_dirs.insert(full_rel.clone());
                }
            }
            e.rel_path = full_rel.clone();
            self.entries_by_rel.insert(full_rel, e);
        }

        let prefix_slash = format!("{prefix}/");
        let has_any = self
            .entries_by_rel
            .keys()
            .any(|k| k.starts_with(&prefix_slash));
        if let Some(dir_entry) = self.entries_by_rel.get_mut(prefix) {
            dir_entry.has_children = has_any;
        }

        self.inject_live_files(live_files);
        self.sync_entries_vec();
        self.refresh_index(live_files);
        self.rebuild_tree_model(&[prefix.to_string()], false);
    }

    pub fn sync_live_update(&mut self, live_files: &[FileNode]) {
        let before = self.entries_by_rel.len();
        self.inject_live_files(live_files);
        self.refresh_index(live_files);
        if self.entries_by_rel.len() != before {
            self.sync_entries_vec();
            self.rebuild_tree_model(&[], false);
        }
    }

    pub fn refresh_index(&mut self, live_files: &[FileNode]) {
        self.cached_index = Rc::new(build_repo_explorer_index(
            &self.root_path,
            &self.entries_by_rel,
            live_files,
        ));
    }

    pub fn clear_subdir_loading(&mut self, subdir_rel: &str) {
        self.loading_dirs.remove(subdir_rel.trim_matches('/'));
    }

    fn inject_live_files(&mut self, live_files: &[FileNode]) {
        let root_trim = self.root_path.trim_end_matches('/');
        for f in live_files {
            if f.repo_root.trim_end_matches('/') != root_trim {
                continue;
            }
            let rel = f.rel_path.trim_matches('/');
            if rel.is_empty() {
                continue;
            }
            let mut acc = String::new();
            let parts: Vec<&str> = rel.split('/').collect();
            for part in &parts[..parts.len().saturating_sub(1)] {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(part);
                self.entries_by_rel
                    .entry(acc.clone())
                    .or_insert_with(|| TreeEntry {
                        path: format!("{root_trim}/{acc}"),
                        rel_path: acc.clone(),
                        name: (*part).to_string(),
                        is_dir: true,
                        git_status: None,
                        lines_added: 0,
                        lines_removed: 0,
                        last_touched_ms: None,
                        last_action: None,
                        redacted: false,
                        has_children: true,
                        line_count: None,
                        baseline_line_count: None,
                        clone_count: 0,
                        signals: FileSignals::default(),
                    });
            }
            self.entries_by_rel.insert(
                rel.to_string(),
                TreeEntry {
                    path: f.path.clone(),
                    rel_path: rel.to_string(),
                    name: f.filename.clone(),
                    is_dir: false,
                    git_status: f.git_status.clone(),
                    lines_added: f.lines_added,
                    lines_removed: f.lines_removed,
                    last_touched_ms: Some(f.last_touched_ms),
                    last_action: Some(effective_display_action(f)),
                    redacted: f.redacted,
                    has_children: false,
                    line_count: f.line_count,
                    baseline_line_count: f.baseline_line_count,
                    clone_count: f.clones.len() as u16,
                    signals: f.signals.clone(),
                },
            );
        }
    }

    fn sync_entries_vec(&mut self) {
        self.entries = self.entries_by_rel.values().cloned().collect();
        self.entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    }

    pub fn rebuild_tree_model(&mut self, force_expand: &[String], initial_auto_expand: bool) {
        // Clear any active search filter BEFORE reading `is_expanded`, because while filtering
        // `TreeModel::is_expanded` returns true for every node and would explode the tree open.
        let was_filtering = self.tree_model.is_filtering();
        if was_filtering {
            self.tree_model.clear_filter();
        }
        let mut prev_expanded: Vec<String> = Vec::new();
        for rel in self.entries_by_rel.keys() {
            if self.tree_model.is_expanded(rel) {
                prev_expanded.push(rel.clone());
            }
        }
        let prev_cursor = self.tree_model.cursor().map(str::to_string);
        let prev_selected: Vec<String> = self.tree_model.selected().map(str::to_string).collect();

        let mut builder = FileTree::new().key("folder-tree").compact_folders(false);
        let mut files: Vec<(String, Option<TreeEntry>)> = Vec::new();
        let mut empty_dirs: Vec<String> = Vec::new();

        for e in self.entries_by_rel.values() {
            if e.is_dir {
                builder = builder.dir(&e.rel_path);
                if !e.has_children {
                    empty_dirs.push(e.rel_path.clone());
                }
            } else {
                files.push((e.rel_path.clone(), Some(e.clone())));
            }
        }

        let mut model = builder.build_entries(files);
        for dir in &empty_dirs {
            model.set_branch(dir, false);
        }

        if initial_auto_expand {
            let hot: Vec<&String> = self
                .cached_index
                .candidates
                .iter()
                .chain(self.cached_index.refactored.iter())
                .chain(self.cached_index.changed.iter())
                .take(6)
                .collect();
            if hot.is_empty() {
                for (rel, e) in &self.entries_by_rel {
                    if !e.is_dir {
                        model.expand_to(rel);
                        break;
                    }
                }
            } else {
                for rel in hot {
                    model.expand_to(rel);
                }
            }
        } else {
            for id in &prev_expanded {
                if model.contains(id) {
                    model.set_expanded(id, true);
                }
            }
        }

        for id in force_expand {
            if model.contains(id) {
                model.set_expanded(id, true);
            }
        }

        if let Some(cur) = prev_cursor
            && model.contains(&cur)
        {
            model.select(&cur);
        } else if let Some(first_sel) = prev_selected.first()
            && model.contains(first_sel)
        {
            model.select(first_sel);
        }

        self.tree_model = model;
        self.apply_search_filter();
    }

    pub fn clear_search(&mut self) {
        self.search_edit.clear();
        self.apply_search_filter();
    }

    pub fn apply_search_filter(&mut self) {
        let q = self.search_edit.text.trim().to_ascii_lowercase();
        if q.is_empty() {
            self.tree_model.clear_filter();
        } else {
            // Match both files and directory names so unloaded deeper folders stay discoverable.
            self.tree_model
                .filter(|node| node.path.to_ascii_lowercase().contains(&q));
        }
    }

    pub fn expand_hot_paths(&mut self) {
        self.tree_model.collapse_all();
        for rel in self
            .cached_index
            .candidates
            .iter()
            .chain(self.cached_index.refactored.iter())
            .chain(self.cached_index.changed.iter())
            .take(12)
        {
            if self.tree_model.contains(rel) {
                self.tree_model.expand_to(rel);
            }
        }
    }

    /// Ordered visible file `rel_path`s for the currently active lens & search filter.
    pub fn visible_lens_files(&self) -> Vec<String> {
        let q = self.search_edit.text.trim().to_ascii_lowercase();
        let matches_q = |rel: &str| q.is_empty() || rel.to_ascii_lowercase().contains(&q);
        match self.lens {
            ExplorerLens::All => {
                let mut out = Vec::new();
                for i in 0..self.tree_model.visible_len() {
                    if let Some((node, _)) = self.tree_model.row(i)
                        && !node.dir
                    {
                        out.push(node.path.clone());
                    }
                }
                out
            }
            ExplorerLens::Changed => self
                .cached_index
                .changed
                .iter()
                .filter(|rel| {
                    matches_q(rel)
                        && self.cached_index.by_rel.get(*rel).is_some_and(|m| {
                            match self.changed_filter {
                                ChangedFilter::All => true,
                                ChangedFilter::Code => !m.is_doc,
                                ChangedFilter::Docs => m.is_doc,
                            }
                        })
                })
                .cloned()
                .collect(),
            ExplorerLens::Refactors => self
                .cached_index
                .candidates
                .iter()
                .chain(self.cached_index.refactored.iter())
                .filter(|rel| matches_q(rel))
                .cloned()
                .collect(),
        }
    }

    pub fn first_visible_file_rel(&self) -> Option<String> {
        self.visible_lens_files().into_iter().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_entry(rel: &str, is_dir: bool, has_children: bool) -> TreeEntry {
        TreeEntry {
            path: format!("/repo/{rel}"),
            rel_path: rel.into(),
            name: rel.rsplit('/').next().unwrap_or(rel).into(),
            is_dir,
            git_status: None,
            lines_added: 0,
            lines_removed: 0,
            last_touched_ms: None,
            last_action: None,
            redacted: false,
            has_children,
            line_count: None,
            baseline_line_count: None,
            clone_count: 0,
            signals: FileSignals::default(),
        }
    }

    #[test]
    fn lazy_subdir_merge_tracks_loaded_depth_and_hides_empty_dir_chevrons() {
        let mut fo = FolderInspectorState::new("local".into(), "/repo".into(), "m".into(), 1);
        fo.apply_tree(
            TreeResponse {
                host: "local".into(),
                root: "/repo".into(),
                entries: vec![
                    mk_entry("packages", true, true),
                    mk_entry("packages/dashboard", true, true),
                    mk_entry("packages/dashboard/guest-kit", true, true),
                    mk_entry("packages/dashboard/empty", true, false),
                ],
                truncated: false,
            },
            3,
            &[],
        );

        assert!(fo.is_dir_loaded("packages"));
        assert!(fo.is_dir_loaded("packages/dashboard"));
        assert!(fo.dir_needs_fetch("packages/dashboard/guest-kit"));
        assert!(!fo.dir_needs_fetch("packages/dashboard/empty"));
        assert!(fo.tree_model.is_branch("packages/dashboard/guest-kit"));
        assert!(!fo.tree_model.is_branch("packages/dashboard/empty"));

        fo.merge_subdir(
            "packages/dashboard/guest-kit",
            TreeResponse {
                host: "local".into(),
                root: "/repo/packages/dashboard/guest-kit".into(),
                entries: vec![
                    mk_entry("src", true, true),
                    mk_entry("src/index.ts", false, false),
                    mk_entry("src/nested", true, true),
                ],
                truncated: false,
            },
            2,
            &[],
        );

        assert!(fo.is_dir_loaded("packages/dashboard/guest-kit"));
        assert!(fo.is_dir_loaded("packages/dashboard/guest-kit/src"));
        assert!(fo.dir_needs_fetch("packages/dashboard/guest-kit/src/nested"));
        assert!(
            fo.tree_model
                .contains("packages/dashboard/guest-kit/src/index.ts")
        );
        assert!(fo.tree_model.is_expanded("packages/dashboard/guest-kit"));
    }
}
