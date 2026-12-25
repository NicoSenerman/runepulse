mod classify;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};

use pulse_protocol::{CloneLink, FileNode, FileSignals, PulseAction, TreeEntry};

use crate::orbit::metrics::{
    effective_display_action, is_generated_or_lockfile, is_test_source_path,
};

use classify::{
    classify_candidate, classify_refactored, compute_urgency, is_clean_slim, make_file_meta,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ExplorerLens {
    #[default]
    All,
    Changed,
    Refactors,
}

impl ExplorerLens {
    pub const fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Changed => 1,
            Self::Refactors => 2,
        }
    }

    pub const fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Changed,
            2 => Self::Refactors,
            _ => Self::All,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ChangedFilter {
    #[default]
    All,
    Code,
    Docs,
}

impl ChangedFilter {
    pub const fn index(self) -> usize {
        match self {
            Self::All => 0,
            Self::Code => 1,
            Self::Docs => 2,
        }
    }

    pub const fn from_index(i: usize) -> Self {
        match i {
            1 => Self::Code,
            2 => Self::Docs,
            _ => Self::All,
        }
    }
}

pub fn is_doc_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md")
        || lower.ends_with(".mdx")
        || lower.ends_with(".txt")
        || lower.ends_with(".rst")
        || lower.ends_with(".adoc")
        || matches!(
            lower.as_str(),
            "readme" | "changelog" | "license" | "contributing" | "security"
        )
}

#[derive(Clone, Debug, Default)]
pub struct FolderRollup {
    pub changed_count: usize,
    pub candidate_count: usize,
    pub refactored_count: usize,
    pub clone_count: usize,
    pub has_critical: bool,
    pub latest_ts_ms: u64,
}

#[derive(Clone, Debug)]
pub enum RefactoredKind {
    Slimmed {
        from: u32,
        to: u32,
        delta: u32,
        crossed_below: Option<u32>,
    },
    Extracted {
        lines: u32,
    },
    Retired {
        removed_lines: u32,
    },
}

#[derive(Clone, Debug)]
pub struct ExplorerFileMeta {
    pub path: String,
    pub rel_path: String,
    pub name: String,
    pub folder: String,
    pub git_status: Option<String>,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub last_touched_ms: Option<u64>,
    pub last_action: Option<PulseAction>,
    pub redacted: bool,
    pub deleted: bool,
    pub is_doc: bool,
    pub line_count: Option<u32>,
    pub baseline_line_count: Option<u32>,
    pub clone_count: u16,
    pub clones: Vec<CloneLink>,
    pub signals: FileSignals,
    pub thrash_score: u8,
    pub urgency: u32,
    pub is_changed: bool,
    pub is_candidate: bool,
    pub refactored: Option<RefactoredKind>,
}

impl ExplorerFileMeta {
    pub fn has_critical_signal(&self) -> bool {
        self.signals.secret_leak_line.is_some()
            || self.signals.test_skips_added > 0
            || self.signals.test_assertions_dropped > 0
            || self.signals.stub_count > 0
            || self.signals.gutted_pct > 0
            || (self.is_monolith() && self.line_count.is_some_and(|l| l >= 800))
    }

    pub fn is_monolith(&self) -> bool {
        !self.deleted
            && !self.redacted
            && !self.is_doc
            && !is_generated_or_lockfile(&self.name)
            && !is_test_source_path(&self.rel_path, &self.name)
            && self.line_count.is_some_and(|l| l >= 400)
    }

    /// Positive if file grew since session baseline, negative if it shrank.
    pub fn session_line_delta(&self) -> Option<i32> {
        let cur = self.line_count?;
        let base = self.baseline_line_count?;
        Some(cur as i32 - base as i32)
    }
}

#[derive(Clone, Debug, Default)]
pub struct RepoExplorerIndex {
    pub by_rel: HashMap<String, ExplorerFileMeta>,
    pub changed: Vec<String>,
    pub candidates: Vec<String>,
    /// Files cleanly refactored/slimmed that are NOT already listed in `candidates` (no duplicate cards).
    pub refactored: Vec<String>,
    pub folder_rollups: HashMap<String, FolderRollup>,
    pub code_changed_count: usize,
    pub docs_changed_count: usize,
    pub total_slimmed_lines: u32,
}

impl RepoExplorerIndex {
    pub fn unique_refactor_count(&self) -> usize {
        self.candidates.len() + self.refactored.len()
    }
}

pub fn build_repo_explorer_index(
    root_path: &str,
    entries_by_rel: &BTreeMap<String, TreeEntry>,
    live_files: &[FileNode],
) -> RepoExplorerIndex {
    let root_trim = root_path.trim_end_matches('/');
    let mut live_by_rel: HashMap<&str, &FileNode> = HashMap::new();
    for f in live_files {
        if f.repo_root.trim_end_matches('/') == root_trim {
            live_by_rel.insert(f.rel_path.trim_matches('/'), f);
        }
    }

    let mut metas: HashMap<String, ExplorerFileMeta> = HashMap::new();
    let mut has_repo_slim = false;

    for (rel, e) in entries_by_rel {
        if e.is_dir {
            continue;
        }
        let live = live_by_rel.get(rel.as_str()).copied();
        let meta = make_file_meta(e, live);
        if is_clean_slim(&meta) {
            has_repo_slim = true;
        }
        metas.insert(rel.clone(), meta);
    }

    for (&rel, &f) in &live_by_rel {
        if metas.contains_key(rel) {
            continue;
        }
        let synth = TreeEntry {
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
        };
        let meta = make_file_meta(&synth, Some(f));
        if is_clean_slim(&meta) {
            has_repo_slim = true;
        }
        metas.insert(rel.to_string(), meta);
    }

    let mut changed: Vec<String> = Vec::new();
    let mut candidates: Vec<String> = Vec::new();
    let mut refactored: Vec<String> = Vec::new();
    let mut folder_rollups: HashMap<String, FolderRollup> = HashMap::new();
    let mut code_changed_count = 0usize;
    let mut docs_changed_count = 0usize;
    let mut total_slimmed_lines = 0u32;

    for meta in metas.values_mut() {
        meta.refactored = classify_refactored(meta, has_repo_slim);
        meta.is_candidate = classify_candidate(meta);
        meta.urgency = compute_urgency(meta);

        match meta.refactored {
            Some(RefactoredKind::Slimmed { delta, .. }) => {
                total_slimmed_lines = total_slimmed_lines.saturating_add(delta);
            }
            Some(RefactoredKind::Retired { removed_lines }) => {
                total_slimmed_lines = total_slimmed_lines.saturating_add(removed_lines);
            }
            _ => {}
        }

        if meta.is_changed {
            changed.push(meta.rel_path.clone());
            if meta.is_doc {
                docs_changed_count += 1;
            } else {
                code_changed_count += 1;
            }
        }
        if meta.is_candidate {
            candidates.push(meta.rel_path.clone());
        } else if meta.refactored.is_some() {
            refactored.push(meta.rel_path.clone());
        }

        if meta.is_changed || meta.is_candidate || meta.refactored.is_some() {
            let mut cur = meta.folder.as_str();
            while !cur.is_empty() {
                let r = folder_rollups.entry(cur.to_string()).or_default();
                if meta.is_changed {
                    r.changed_count += 1;
                }
                if meta.is_candidate {
                    r.candidate_count += 1;
                } else if meta.refactored.is_some() {
                    r.refactored_count += 1;
                }
                if meta.clone_count > 0 {
                    r.clone_count += 1;
                }
                if meta.has_critical_signal() {
                    r.has_critical = true;
                }
                r.latest_ts_ms = r.latest_ts_ms.max(meta.last_touched_ms.unwrap_or(0));
                cur = cur.rsplit_once('/').map_or("", |(p, _)| p);
            }
        }
    }

    changed.sort_by(|a, b| {
        let ma = &metas[a];
        let mb = &metas[b];
        mb.last_touched_ms
            .cmp(&ma.last_touched_ms)
            .then_with(|| {
                (mb.lines_added + mb.lines_removed).cmp(&(ma.lines_added + ma.lines_removed))
            })
            .then_with(|| a.cmp(b))
    });

    candidates.sort_by(|a, b| {
        let ma = &metas[a];
        let mb = &metas[b];
        mb.urgency
            .cmp(&ma.urgency)
            .then_with(|| mb.line_count.cmp(&ma.line_count))
            .then_with(|| a.cmp(b))
    });

    refactored.sort_by(|a, b| {
        let ma = &metas[a];
        let mb = &metas[b];
        let score = |m: &ExplorerFileMeta| match m.refactored {
            Some(RefactoredKind::Slimmed {
                delta,
                crossed_below,
                ..
            }) => 10_000 + crossed_below.map_or(0, |_| 5_000) + delta,
            Some(RefactoredKind::Retired { removed_lines }) => 8_000 + removed_lines.min(5_000),
            Some(RefactoredKind::Extracted { lines }) => 1_000 + lines.min(400),
            None => 0,
        };
        score(mb)
            .cmp(&score(ma))
            .then_with(|| mb.last_touched_ms.cmp(&ma.last_touched_ms))
            .then_with(|| a.cmp(b))
    });

    RepoExplorerIndex {
        by_rel: metas,
        changed,
        candidates,
        refactored,
        folder_rollups,
        code_changed_count,
        docs_changed_count,
        total_slimmed_lines,
    }
}
