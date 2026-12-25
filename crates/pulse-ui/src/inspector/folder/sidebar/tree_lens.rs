use std::rc::Rc;

use pulse_protocol::{PulseAction, TreeEntry};
use rune::{El, Tx, col, text};
use rune_kit::{FileNode as KitFileNode, Kit, Spinner, Tree, TreeItem, TreeStyle};

use crate::format::format_lines_compact;
use crate::state::{
    AppState, ExplorerFileMeta, FolderInspectorState, InspectorState, RefactoredKind,
    RepoExplorerIndex,
};
use crate::theme::{Palette, TYPE_MICRO};

use super::super::mini_chip;
use super::empty_lens_notice;

pub(super) fn build_tree_lens(
    s: &AppState,
    fo: &FolderInspectorState,
    index: &Rc<RepoExplorerIndex>,
    query: &str,
    pal: &Palette,
    kit: &Kit,
) -> El {
    if !query.is_empty() && fo.tree_model.visible_len() == 0 {
        let unloaded = fo.unloaded_dir_count();
        let hint = if unloaded > 0 {
            "No matches in loaded folders. Clear filter to expand deeper folders."
        } else {
            "No files or folders match the current filter."
        };
        return empty_lens_notice("No matching files", hint, pal);
    }

    let pal_c = *pal;
    let idx_row = Rc::clone(index);
    let q_row = query.to_string();
    let loading_dirs = fo.loading_dirs.clone();
    let kit_row = kit.clone();

    let style = TreeStyle::from_kit(kit)
        .guides_on_hover(0.42)
        .fade_long_labels(26.0);

    let tree_view = Tree::new(
        |st: &AppState| st.active_tree_model(),
        |st: &mut AppState| st.active_tree_model_mut(),
        |node: &KitFileNode<TreeEntry>| node.label(),
    )
    .name("Repository files")
    .scroll_bar(true)
    .style(style)
    .row(move |node: &KitFileNode<TreeEntry>, r| {
        let mut item = TreeItem::file(node, r);
        if !q_row.is_empty() {
            item = item.highlight(q_row.clone());
        }
        if node.dir {
            if loading_dirs.contains(&node.path) {
                item = item.trailing(
                    Spinner::new()
                        .size(12.0)
                        .color(pal_c.accent)
                        .build(&kit_row),
                );
            }
            if let Some(rollup) = idx_row.folder_rollups.get(&node.path) {
                if rollup.has_critical {
                    item = item.icon_color(pal_c.delete_coral);
                } else if rollup.clone_count > 0 {
                    item = item.icon_color(pal_c.search_violet);
                } else if rollup.candidate_count > 0 || rollup.changed_count > 0 {
                    item = item.icon_color(pal_c.edit_amber);
                } else if rollup.refactored_count > 0 {
                    item = item.icon_color(pal_c.create_green);
                }

                if rollup.candidate_count > 0 {
                    item = item.trailing(mini_chip(
                        format!("▲{}", rollup.candidate_count),
                        if rollup.has_critical {
                            pal_c.delete_coral
                        } else {
                            pal_c.edit_amber
                        },
                        &pal_c,
                    ));
                } else if rollup.refactored_count > 0 {
                    item = item.trailing(mini_chip(
                        format!("↓{}", rollup.refactored_count),
                        pal_c.create_green,
                        &pal_c,
                    ));
                }
                if rollup.changed_count > 0 {
                    item = item.trailing(
                        text(format!("●{}", rollup.changed_count))
                            .font(TYPE_MICRO)
                            .color(pal_c.edit_amber),
                    );
                }
            }
            return item;
        }

        if let Some(meta) = idx_row.by_rel.get(&node.path) {
            item = decorate_file_tree_item(item, meta, &pal_c);
        } else if let Some(ref d) = node.data {
            item = item.changes(d.lines_added, d.lines_removed);
            if d.redacted {
                item = item
                    .label_color(pal_c.muted)
                    .badge("🔒")
                    .dot(pal_c.blocked_yellow);
            } else if let Some(ref gs) = d.git_status {
                item = item.badge(gs.clone()).dot(pal_c.edit_amber);
            } else if let Some(act) = d.last_action {
                item = item.dot(pal_c.action_color(act));
            } else {
                item = item.label_color(pal_c.fg_dim);
            }
        }
        item
    })
    .on_toggle(|st: &mut AppState, id: &str, open: bool, _tx: &mut Tx| {
        if open {
            st.request_folder_subdir(id);
        }
    })
    .on_select(|st: &mut AppState, id: &str, tx: &mut Tx| {
        let is_file = matches!(
            &st.inspector,
            Some(InspectorState::Folder(f))
                if f.entries_by_rel.get(id).is_some_and(|e| !e.is_dir)
        );
        if is_file {
            st.select_folder_file_by_rel(id, Some(tx));
        }
    })
    .on_open(|st: &mut AppState, id: &str, _tx: &mut Tx| {
        let is_file = matches!(
            &st.inspector,
            Some(InspectorState::Folder(f))
                if f.entries_by_rel.get(id).is_some_and(|e| !e.is_dir)
        );
        if is_file {
            st.open_active_file_in_zed();
        }
    })
    .build(s, kit);

    col()
        .grow(1.0)
        .w_full()
        .h_full()
        .min_h(0.0)
        .padding(6.0)
        .child(tree_view.w_full().grow(1.0).min_h(0.0))
}

/// Cap Tree rows to at most ONE priority signal badge + compact line count + status dot
/// so filenames stay readable in a 270–340px sidebar.
fn decorate_file_tree_item(mut item: TreeItem, meta: &ExplorerFileMeta, pal: &Palette) -> TreeItem {
    if meta.redacted {
        return item
            .label_color(pal.muted)
            .badge("🔒")
            .dot(pal.blocked_yellow);
    }

    let mut tinted = false;
    if meta.signals.secret_leak_line.is_some() {
        item = item.label_color(pal.delete_coral).trailing(mini_chip(
            "KEY!".into(),
            pal.delete_coral,
            pal,
        ));
        tinted = true;
    } else if meta.signals.test_skips_added > 0 || meta.signals.test_assertions_dropped > 0 {
        item = item.label_color(pal.delete_coral).trailing(mini_chip(
            "SKIP".into(),
            pal.delete_coral,
            pal,
        ));
        tinted = true;
    } else if meta.signals.gutted_pct > 0 {
        item = item.label_color(pal.delete_coral).trailing(mini_chip(
            format!("GUT-{}%", meta.signals.gutted_pct),
            pal.delete_coral,
            pal,
        ));
        tinted = true;
    } else if meta.signals.stub_count > 0 {
        item = item.label_color(pal.delete_coral).trailing(mini_chip(
            "STUB".into(),
            pal.delete_coral,
            pal,
        ));
        tinted = true;
    } else if meta.signals.oscillating {
        item = item.label_color(pal.blocked_yellow).trailing(mini_chip(
            "↺".into(),
            pal.blocked_yellow,
            pal,
        ));
        tinted = true;
    } else if meta.thrash_score >= 50 {
        item = item.label_color(pal.blocked_yellow).trailing(mini_chip(
            "⚡".into(),
            pal.blocked_yellow,
            pal,
        ));
        tinted = true;
    } else if meta.signals.escape_delta > 0 {
        item = item.label_color(pal.blocked_yellow).trailing(mini_chip(
            format!("ESC+{}", meta.signals.escape_delta),
            pal.blocked_yellow,
            pal,
        ));
        tinted = true;
    } else if meta.clone_count > 0 {
        item = item.label_color(pal.search_violet).trailing(mini_chip(
            "≈".into(),
            pal.search_violet,
            pal,
        ));
        tinted = true;
    } else if let Some(ref rf) = meta.refactored {
        match rf {
            RefactoredKind::Slimmed { delta, .. } => {
                item = item.trailing(mini_chip(format!("↓-{delta}L"), pal.create_green, pal));
                if !meta.is_candidate {
                    item = item.label_color(pal.create_green);
                    tinted = true;
                }
            }
            RefactoredKind::Extracted { .. } => {
                item = item.label_color(pal.create_green).trailing(mini_chip(
                    "SPLIT".into(),
                    pal.create_green,
                    pal,
                ));
                tinted = true;
            }
            RefactoredKind::Retired { removed_lines } => {
                item = item.label_color(pal.create_green).trailing(mini_chip(
                    format!("RET −{removed_lines}L"),
                    pal.create_green,
                    pal,
                ));
                tinted = true;
            }
        }
    } else if meta.is_doc && meta.is_changed {
        item = item.trailing(mini_chip("DOC".into(), pal.read_cyan, pal));
    }

    if let Some(lc) = meta.line_count
        && (meta.is_monolith() || meta.is_changed)
    {
        item = item.trailing(text(format_lines_compact(lc)).font(TYPE_MICRO).color(
            if meta.is_doc {
                pal.fg_dim
            } else {
                pal.bloat_color(lc)
            },
        ));
    }

    if let Some(act) = meta.last_action {
        item = item.dot(pal.action_color(act));
        if !tinted && act == PulseAction::Read {
            item = item.label_color(pal.fg_dim);
        }
    } else if meta.git_status.is_some() {
        item = item.dot(pal.edit_amber);
    } else if !tinted {
        item = item.label_color(pal.fg_dim);
    }

    item
}
