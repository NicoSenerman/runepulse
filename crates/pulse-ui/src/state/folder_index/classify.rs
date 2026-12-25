use pulse_protocol::{FileNode, PulseAction, TreeEntry};

use crate::orbit::metrics::{effective_display_action, is_generated_or_lockfile, is_mutation_file};

use super::{ExplorerFileMeta, RefactoredKind, is_doc_file};

pub(super) fn make_file_meta(e: &TreeEntry, live: Option<&FileNode>) -> ExplorerFileMeta {
    let folder = e
        .rel_path
        .rsplit_once('/')
        .map(|(f, _)| f.to_string())
        .unwrap_or_default();
    let is_doc = is_doc_file(&e.name);

    let (
        git_status,
        lines_added,
        lines_removed,
        last_touched_ms,
        last_action,
        line_count,
        baseline_line_count,
        clones,
        clone_count,
        signals,
        thrash_score,
        deleted,
        redacted,
        is_changed,
    ) = if let Some(l) = live {
        let eff_act = effective_display_action(l);
        let changed = is_mutation_file(l) || l.lines_added > 0 || l.lines_removed > 0;
        (
            l.git_status.clone(),
            l.lines_added,
            l.lines_removed,
            Some(l.last_touched_ms),
            Some(eff_act),
            l.line_count,
            l.baseline_line_count,
            l.clones.clone(),
            l.clones.len() as u16,
            l.signals.clone(),
            l.thrash_score,
            l.deleted,
            l.redacted || e.redacted,
            changed,
        )
    } else {
        let changed = e.last_action.is_some_and(PulseAction::is_mutation)
            || e.git_status.is_some()
            || e.lines_added > 0
            || e.lines_removed > 0;
        (
            e.git_status.clone(),
            e.lines_added,
            e.lines_removed,
            e.last_touched_ms,
            e.last_action,
            e.line_count,
            e.baseline_line_count,
            Vec::new(),
            e.clone_count,
            e.signals.clone(),
            0,
            false,
            e.redacted,
            changed,
        )
    };

    ExplorerFileMeta {
        path: e.path.clone(),
        rel_path: e.rel_path.clone(),
        name: e.name.clone(),
        folder,
        git_status,
        lines_added,
        lines_removed,
        last_touched_ms,
        last_action,
        redacted,
        deleted,
        is_doc,
        line_count,
        baseline_line_count,
        clone_count,
        clones,
        signals,
        thrash_score,
        urgency: 0,
        is_changed,
        is_candidate: false,
        refactored: None,
    }
}

pub(super) fn is_clean_slim(m: &ExplorerFileMeta) -> bool {
    if m.redacted || m.is_doc || m.signals.gutted_pct > 0 || is_generated_or_lockfile(&m.name) {
        return false;
    }
    if m.deleted {
        let removed = m.lines_removed.max(m.baseline_line_count.unwrap_or(0));
        return removed >= 20;
    }
    let (Some(cur), Some(base)) = (m.line_count, m.baseline_line_count) else {
        return false;
    };
    base >= cur.saturating_add(20) || (base >= 800 && cur < 800) || (base >= 400 && cur < 400)
}

pub(super) fn classify_refactored(
    m: &ExplorerFileMeta,
    has_repo_slim: bool,
) -> Option<RefactoredKind> {
    if m.redacted || m.is_doc || m.signals.gutted_pct > 0 || is_generated_or_lockfile(&m.name) {
        return None;
    }
    if m.deleted {
        let removed_lines = m.lines_removed.max(m.baseline_line_count.unwrap_or(0));
        if removed_lines >= 20 {
            return Some(RefactoredKind::Retired { removed_lines });
        }
        return None;
    }
    if let (Some(cur), Some(base)) = (m.line_count, m.baseline_line_count)
        && base > cur
    {
        let delta = base - cur;
        let crossed_below = if base >= 800 && cur < 800 {
            Some(800)
        } else if base >= 400 && cur < 400 {
            Some(400)
        } else {
            None
        };
        if delta >= 20 || crossed_below.is_some() {
            return Some(RefactoredKind::Slimmed {
                from: base,
                to: cur,
                delta,
                crossed_below,
            });
        }
    }
    let is_new_module = m.last_action == Some(PulseAction::Create)
        || matches!(m.git_status.as_deref(), Some("??" | "A" | "AM"));
    if has_repo_slim
        && is_new_module
        && m.clone_count == 0
        && m.signals.is_empty()
        && let Some(lines) = m.line_count
        && (15..=399).contains(&lines)
    {
        return Some(RefactoredKind::Extracted { lines });
    }
    None
}

pub(super) fn classify_candidate(m: &ExplorerFileMeta) -> bool {
    if m.deleted || m.redacted || is_generated_or_lockfile(&m.name) {
        return false;
    }
    m.is_monolith() || m.clone_count > 0 || !m.signals.is_empty() || m.thrash_score >= 50
}

pub(super) fn compute_urgency(m: &ExplorerFileMeta) -> u32 {
    let mut u = 0u32;
    if m.signals.secret_leak_line.is_some() {
        u += 10_000;
    }
    if m.signals.test_skips_added > 0 || m.signals.test_assertions_dropped > 0 {
        u += 6_000;
    }
    if m.signals.gutted_pct > 0 || m.signals.stub_count > 0 {
        u += 5_500;
    }
    if m.signals.oscillating {
        u += 4_500;
    }
    if m.clone_count > 0 {
        u += 3_500 + u32::from(m.clone_count) * 300;
    }
    if m.is_monolith()
        && let Some(lc) = m.line_count
    {
        if lc >= 800 {
            u += 3_000 + lc.min(5_000);
        } else if lc >= 400 {
            u += 1_500 + lc;
        }
    }
    if m.signals.escape_delta > 0 {
        u += 1_200 + u32::from(m.signals.escape_delta) * 100;
    }
    if m.thrash_score >= 50 {
        u += 1_000 + u32::from(m.thrash_score) * 10;
    }
    u
}
