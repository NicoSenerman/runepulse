use std::collections::BTreeMap;

use pulse_protocol::{FileSignals, PulseAction, TreeEntry};

use super::build_repo_explorer_index;

fn mk_entry(rel: &str) -> TreeEntry {
    TreeEntry {
        path: format!("/repo/{rel}"),
        rel_path: rel.into(),
        name: rel.rsplit('/').next().unwrap_or(rel).into(),
        is_dir: false,
        git_status: None,
        lines_added: 0,
        lines_removed: 0,
        last_touched_ms: None,
        last_action: None,
        redacted: false,
        has_children: false,
        line_count: None,
        baseline_line_count: None,
        clone_count: 0,
        signals: FileSignals::default(),
    }
}

#[test]
fn excludes_read_only_files_and_markdown_monoliths_and_dedups_in_progress_slims() {
    let mut entries = BTreeMap::new();

    let mut readonly = mk_entry("src/parser.py");
    readonly.last_action = Some(PulseAction::Read);
    readonly.last_touched_ms = Some(5_000);
    readonly.line_count = Some(200);
    entries.insert(readonly.rel_path.clone(), readonly);

    let mut doc = mk_entry("docs/architecture.md");
    doc.last_action = Some(PulseAction::Edit);
    doc.last_touched_ms = Some(5_500);
    doc.line_count = Some(620);
    entries.insert(doc.rel_path.clone(), doc);

    let mut partial = mk_entry("src/crm/big.ts");
    partial.line_count = Some(620);
    partial.baseline_line_count = Some(920);
    partial.last_action = Some(PulseAction::Edit);
    partial.last_touched_ms = Some(5_800);
    entries.insert(partial.rel_path.clone(), partial);

    let mut slimmed = mk_entry("src/crm/cleaned.ts");
    slimmed.line_count = Some(340);
    slimmed.baseline_line_count = Some(520);
    slimmed.last_action = Some(PulseAction::Edit);
    slimmed.last_touched_ms = Some(6_000);
    entries.insert(slimmed.rel_path.clone(), slimmed);

    let mut extracted = mk_entry("src/crm/helper.ts");
    extracted.line_count = Some(140);
    extracted.last_action = Some(PulseAction::Create);
    extracted.last_touched_ms = Some(6_500);
    entries.insert(extracted.rel_path.clone(), extracted);

    let idx = build_repo_explorer_index("/repo", &entries, &[]);
    assert_eq!(idx.changed.len(), 4);
    assert_eq!(idx.docs_changed_count, 1);
    assert_eq!(idx.code_changed_count, 3);
    assert_eq!(idx.candidates, vec!["src/crm/big.ts"]);
    assert_eq!(
        idx.refactored,
        vec!["src/crm/cleaned.ts", "src/crm/helper.ts"]
    );
    assert_eq!(idx.unique_refactor_count(), 3);
    assert_eq!(idx.total_slimmed_lines, 480);
}
