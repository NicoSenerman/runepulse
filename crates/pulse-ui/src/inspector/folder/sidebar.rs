use std::rc::Rc;

use pulse_protocol::{PulseAction, TreeEntry};
use rune::tok::motion;
use rune::{Color, El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{
    FileNode as KitFileNode, Kit, SegmentedControl, Spinner, TextInput, Tree, TreeItem, TreeStyle,
};

use crate::format::{format_compact_age, format_lines_compact, middle_truncate};
use crate::state::{
    AppState, ChangedFilter, ExplorerFileMeta, ExplorerLens, FolderInspectorState, InspectorState,
    RefactoredKind, RepoExplorerIndex,
};
use crate::theme::{Palette, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM};
use crate::widgets::{action_btn, hairline, status_dot};

use super::mini_chip;

pub(super) fn build_explorer_sidebar(
    s: &AppState,
    fo: &FolderInspectorState,
    index: &Rc<RepoExplorerIndex>,
    pal: &Palette,
    kit: &Kit,
    now: u64,
) -> El {
    let ref_total = index.unique_refactor_count();
    let changed_lbl = if index.changed.is_empty() {
        "Changed".to_string()
    } else {
        format!("Changed {}", index.changed.len())
    };
    let ref_lbl = if ref_total == 0 {
        "Refactors".to_string()
    } else {
        format!("Refactors {ref_total}")
    };

    let lens_control = SegmentedControl::new(
        &["Tree".to_string(), changed_lbl, ref_lbl],
        Some(fo.lens.index()),
    )
    .key("folder-lens-seg")
    .label("Explorer lens")
    .as_tabs()
    .width(None)
    .segment_active_tint(0, pal.tint(pal.accent, 0.20), pal.accent)
    .segment_active_tint(1, pal.tint(pal.edit_amber, 0.22), pal.edit_amber)
    .segment_active_tint(
        2,
        pal.tint(
            if !index.candidates.is_empty() {
                pal.delete_coral
            } else {
                pal.create_green
            },
            0.22,
        ),
        if !index.candidates.is_empty() {
            pal.delete_coral
        } else {
            pal.create_green
        },
    )
    .on_pick(|st: &mut AppState, i: usize, _tx: &mut Tx| {
        if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
            f.lens = ExplorerLens::from_index(i);
        }
    })
    .build(kit);

    let has_query = !fo.search_edit.text.is_empty();
    let mut search_input = TextInput::new(&fo.search_edit)
        .placeholder("Filter files & paths…  (/)")
        .label("Filter repository files")
        .leading_icon(kit.glyph.search)
        .width(None)
        .on_edit(|st: &mut AppState| st.active_folder_search_mut())
        .on_change(|st: &mut AppState, _tx: &mut Tx| {
            if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                f.apply_search_filter();
            }
        })
        .on_key_preview(|st: &mut AppState, ev: &KeyEvent, tx: &mut Tx| {
            if ev.key == Key::Enter {
                let first_match = match &st.inspector {
                    Some(InspectorState::Folder(f)) => f.first_visible_file_rel(),
                    _ => None,
                };
                if let Some(rel) = first_match {
                    st.select_folder_file_by_rel(&rel, Some(tx));
                    return true;
                }
            }
            false
        });
    if has_query {
        search_input = search_input
            .clear_button()
            .clear_button_label("Clear filter")
            .on_action(|st: &mut AppState, _tx: &mut Tx| {
                if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                    f.clear_search();
                }
            });
    }

    let search_bar = row()
        .key("folder-search-wrap")
        .w_full()
        .child(search_input.build(kit));

    let mut top_controls = col()
        .w_full()
        .px(10.0)
        .pt(10.0)
        .pb(8.0)
        .gap(7.0)
        .fill(pal.surface_alt)
        .child(lens_control)
        .child(search_bar);

    match fo.lens {
        ExplorerLens::All => {
            let dir_count = fo.entries_by_rel.values().filter(|e| e.is_dir).count();
            let file_count = fo.entries_by_rel.len().saturating_sub(dir_count);
            let unloaded = fo.unloaded_dir_count();
            let summary = if unloaded > 0 {
                format!("{file_count} files · {dir_count} dirs (+{unloaded} deeper)")
            } else {
                format!("{file_count} files · {dir_count} dirs")
            };
            top_controls = top_controls.child(
                row()
                    .w_full()
                    .items_center()
                    .gap(6.0)
                    .child(text(summary).font(TYPE_MICRO).color(pal.muted))
                    .child(el().grow(1.0))
                    .child(micro_action_btn("tree-expand-hot", "Hot", pal, |st| {
                        if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                            f.expand_hot_paths();
                        }
                        st.fetch_unloaded_expanded_folder_dirs();
                    }))
                    .child(micro_action_btn(
                        "tree-collapse-all",
                        "Collapse",
                        pal,
                        |st| {
                            if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                                f.tree_model.collapse_all();
                            }
                        },
                    )),
            );
        }
        ExplorerLens::Changed => {
            let all_lbl = format!("All {}", index.changed.len());
            let code_lbl = format!("Code {}", index.code_changed_count);
            let docs_lbl = format!("Docs {}", index.docs_changed_count);
            let sub_seg = SegmentedControl::new(
                &[all_lbl, code_lbl, docs_lbl],
                Some(fo.changed_filter.index()),
            )
            .key("folder-changed-filter")
            .label("Filter changed files by type")
            .as_tabs()
            .width(None)
            .on_pick(|st: &mut AppState, i: usize, _tx: &mut Tx| {
                if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                    f.changed_filter = ChangedFilter::from_index(i);
                }
            })
            .build(kit);
            top_controls = top_controls.child(sub_seg);
        }
        ExplorerLens::Refactors => {
            let mut stats = row().w_full().items_center().gap(6.0).flex_wrap();
            stats = stats
                .child(mini_chip(
                    format!("▲ {} candidates", index.candidates.len()),
                    pal.delete_coral,
                    pal,
                ))
                .child(mini_chip(
                    format!("↓ {} refactored", index.refactored.len()),
                    pal.create_green,
                    pal,
                ));
            if index.total_slimmed_lines > 0 {
                stats = stats.child(
                    text(format!("−{}L net", index.total_slimmed_lines))
                        .font(TYPE_MICRO)
                        .color(pal.create_green),
                );
            }
            top_controls = top_controls.child(stats);
        }
    }

    let query = fo.search_edit.text.trim().to_string();
    let selected_path = fo.selected_file.as_ref().map(|f| f.path.as_str());

    let body = if fo.loading && fo.entries_by_rel.is_empty() {
        col()
            .grow(1.0)
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .child(Spinner::new().size(18.0).color(pal.accent).build(kit))
            .child(
                text("Loading repository tree…")
                    .font(TYPE_MONO)
                    .color(pal.muted),
            )
    } else if let Some(ref err) = fo.error {
        col()
            .grow(1.0)
            .w_full()
            .h_full()
            .center()
            .gap(10.0)
            .padding(20.0)
            .child(text(err).font(TYPE_HUD).color(pal.delete_coral))
            .child(action_btn("folder-tree-retry", "Retry", pal, |st, _| {
                st.retry_folder_tree();
            }))
    } else {
        match fo.lens {
            ExplorerLens::All => build_tree_lens(s, fo, index, &query, pal, kit),
            ExplorerLens::Changed => {
                build_changed_lens(index, fo.changed_filter, &query, selected_path, pal, now)
            }
            ExplorerLens::Refactors => build_refactors_lens(index, &query, selected_path, pal, now),
        }
    };

    col()
        .key("folder-sidebar-pane")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(pal.surface)
        .child(top_controls)
        .child(hairline(pal))
        .child(body)
}

fn build_tree_lens(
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
        // Double-click or Enter on a file opens it straight in Zed.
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

fn build_changed_lens(
    index: &RepoExplorerIndex,
    filter: ChangedFilter,
    query: &str,
    selected_path: Option<&str>,
    pal: &Palette,
    now: u64,
) -> El {
    let q = query.to_ascii_lowercase();
    let items: Vec<&ExplorerFileMeta> = index
        .changed
        .iter()
        .filter_map(|rel| index.by_rel.get(rel))
        .filter(|m| {
            let kind_ok = match filter {
                ChangedFilter::All => true,
                ChangedFilter::Code => !m.is_doc,
                ChangedFilter::Docs => m.is_doc,
            };
            kind_ok && (q.is_empty() || m.rel_path.to_ascii_lowercase().contains(&q))
        })
        .collect();

    if items.is_empty() {
        let title = match (q.is_empty(), filter) {
            (false, _) => "No changed files match the filter",
            (true, ChangedFilter::Docs) => "No changed docs in this repo yet",
            (true, ChangedFilter::Code) => "No changed code files in this repo yet",
            (true, ChangedFilter::All) => "No changed files in this repo yet",
        };
        return empty_lens_notice(
            title,
            "Switch to Tree to browse every folder in the repository.",
            pal,
        );
    }

    let mut list = col()
        .key("folder-changed-list")
        .w_full()
        .gap(4.0)
        .padding(8.0);
    for m in items {
        list = list.child(explorer_file_card(
            "chg",
            m,
            selected_path.is_some_and(|sp| sp == m.path),
            pal,
            now,
        ));
    }

    col()
        .grow(1.0)
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list)
}

fn build_refactors_lens(
    index: &RepoExplorerIndex,
    query: &str,
    selected_path: Option<&str>,
    pal: &Palette,
    now: u64,
) -> El {
    let q = query.to_ascii_lowercase();
    let matches_q =
        |m: &ExplorerFileMeta| q.is_empty() || m.rel_path.to_ascii_lowercase().contains(&q);

    let candidates: Vec<&ExplorerFileMeta> = index
        .candidates
        .iter()
        .filter_map(|rel| index.by_rel.get(rel))
        .filter(|m| matches_q(m))
        .collect();
    let refactored: Vec<&ExplorerFileMeta> = index
        .refactored
        .iter()
        .filter_map(|rel| index.by_rel.get(rel))
        .filter(|m| matches_q(m))
        .collect();

    if candidates.is_empty() && refactored.is_empty() {
        return empty_lens_notice(
            if q.is_empty() {
                "Architecture looks clean — no refactor candidates yet"
            } else {
                "No refactor items match the filter"
            },
            "Monoliths (400L+), clone twins (≈), alarms, and slimmed files appear here live.",
            pal,
        );
    }

    let mut list = col()
        .key("folder-refactors-list")
        .w_full()
        .gap(6.0)
        .padding(8.0);

    if !candidates.is_empty() {
        list = list.child(section_header(
            format!("REFACTOR CANDIDATES · {}", candidates.len()),
            pal.delete_coral,
            pal,
        ));
        for m in &candidates {
            list = list.child(explorer_file_card(
                "cand",
                m,
                selected_path.is_some_and(|sp| sp == m.path),
                pal,
                now,
            ));
        }
    }

    if !refactored.is_empty() {
        list = list.child(
            col()
                .pt(if candidates.is_empty() { 0.0 } else { 8.0 })
                .child(section_header(
                    format!("REFACTORED & SLIMMED · {}", refactored.len()),
                    pal.create_green,
                    pal,
                )),
        );
        for m in &refactored {
            list = list.child(explorer_file_card(
                "ref",
                m,
                selected_path.is_some_and(|sp| sp == m.path),
                pal,
                now,
            ));
        }
    }

    col()
        .grow(1.0)
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(list)
}

fn section_header(title: String, accent: Color, pal: &Palette) -> El {
    row()
        .w_full()
        .items_center()
        .gap(6.0)
        .px(4.0)
        .py(3.0)
        .child(status_dot(5.5, accent))
        .child(text(title).font(TYPE_MICRO).color(accent))
        .child(el().grow(1.0).h(1.0).fill(pal.tint(accent, 0.25)))
}

fn explorer_file_card(
    prefix: &'static str,
    m: &ExplorerFileMeta,
    selected: bool,
    pal: &Palette,
    now: u64,
) -> El {
    let accent = if m.has_critical_signal() {
        pal.delete_coral
    } else if m.clone_count > 0 {
        pal.search_violet
    } else if m.refactored.is_some() && !m.is_candidate {
        pal.create_green
    } else if m.is_doc {
        pal.read_cyan
    } else if let Some(act) = m.last_action {
        pal.action_color(act)
    } else {
        pal.edit_amber
    };

    let mut top = row().w_full().items_center().gap(6.0).min_w(0.0);
    top = top
        .child(status_dot(6.0, accent))
        .child(
            text(middle_truncate(&m.name, 26))
                .font(TYPE_HUD_BOLD)
                .color(pal.fg),
        )
        .child(el().grow(1.0));

    if let Some(lc) = m.line_count {
        top = top.child(
            text(format_lines_compact(lc))
                .font(TYPE_MONO_NUM)
                .color(if m.is_doc {
                    pal.fg_dim
                } else {
                    pal.bloat_color(lc)
                }),
        );
    }
    if let Some(ts) = m.last_touched_ms {
        top = top.child(
            text(format_compact_age(ts, now))
                .font(TYPE_MICRO)
                .color(pal.muted),
        );
    }

    let mut sub = row().w_full().items_center().gap(6.0).min_w(0.0);
    let folder_lbl = if m.folder.is_empty() {
        "./".to_string()
    } else {
        middle_truncate(&m.folder, 26)
    };
    sub = sub
        .child(text(folder_lbl).font(TYPE_MICRO).color(pal.muted))
        .child(el().grow(1.0));

    if m.lines_added > 0 {
        sub = sub.child(
            text(format!("+{}", m.lines_added))
                .font(TYPE_MICRO)
                .color(pal.create_green),
        );
    }
    if m.lines_removed > 0 {
        sub = sub.child(
            text(format!("-{}", m.lines_removed))
                .font(TYPE_MICRO)
                .color(pal.delete_coral),
        );
    }

    let mut badges = row().w_full().items_center().gap(4.0).flex_wrap();
    let mut has_badge = false;
    if m.is_doc {
        has_badge = true;
        badges = badges.child(mini_chip("DOC".into(), pal.read_cyan, pal));
    }
    if let Some(ref rf) = m.refactored {
        has_badge = true;
        match rf {
            RefactoredKind::Slimmed {
                from,
                to,
                delta,
                crossed_below,
            } => {
                let txt = if let Some(th) = crossed_below {
                    format!("✓ <{th}L  {from}L→{to}L (-{delta}L)")
                } else {
                    format!("↓ {from}L→{to}L (-{delta}L)")
                };
                badges = badges.child(mini_chip(txt, pal.create_green, pal));
            }
            RefactoredKind::Extracted { lines } => {
                badges = badges.child(mini_chip(
                    format!("✓ extracted module ({lines}L)"),
                    pal.create_green,
                    pal,
                ));
            }
        }
    }
    if let Some(cl) = m.clones.first() {
        has_badge = true;
        let peer = cl.peer_path.rsplit('/').next().unwrap_or(&cl.peer_path);
        let txt = if cl.shared_lines > 0 {
            format!("≈ ~{}L w/ {}", cl.shared_lines, middle_truncate(peer, 18))
        } else {
            format!("≈ twin {}", middle_truncate(peer, 18))
        };
        badges = badges.child(mini_chip(txt, pal.search_violet, pal));
    } else if m.clone_count > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("≈ {} clone(s)", m.clone_count),
            pal.search_violet,
            pal,
        ));
    }
    if m.signals.secret_leak_line.is_some() {
        has_badge = true;
        badges = badges.child(mini_chip("KEY!".into(), pal.delete_coral, pal));
    }
    if m.signals.test_skips_added > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("SKIP +{}", m.signals.test_skips_added),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.test_assertions_dropped > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("−TST {}", m.signals.test_assertions_dropped),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.stub_count > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("STUB +{}", m.signals.stub_count),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.gutted_pct > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("GUT -{}%", m.signals.gutted_pct),
            pal.delete_coral,
            pal,
        ));
    }
    if m.signals.oscillating {
        has_badge = true;
        badges = badges.child(mini_chip("↺ A→B→A".into(), pal.blocked_yellow, pal));
    }
    if m.thrash_score >= 50 {
        has_badge = true;
        badges = badges.child(mini_chip("⚡ thrash".into(), pal.blocked_yellow, pal));
    }
    if m.signals.escape_delta > 0 {
        has_badge = true;
        badges = badges.child(mini_chip(
            format!("ESC +{}", m.signals.escape_delta),
            pal.blocked_yellow,
            pal,
        ));
    }

    let rel_click = m.rel_path.clone();
    let mut card = col()
        .key(format!("exp-card-{prefix}-{}", m.rel_path))
        .w_full()
        .px(9.0)
        .py(7.0)
        .gap(3.0)
        .radius(pal.radii.control)
        .fill(if selected {
            pal.tint(accent, 0.16)
        } else {
            pal.surface_alt
        })
        .border(
            1.0,
            if selected {
                pal.tint(accent, 0.62)
            } else {
                pal.panel_outline
            },
        )
        .hover_fill(pal.surface_elevated)
        .press_scale(0.99)
        .motion(motion::SNAP)
        .on_press(move |st: &mut AppState, tx: &mut Tx| {
            st.select_folder_file_by_rel(&rel_click, Some(tx));
        })
        .child(top)
        .child(sub);

    if has_badge {
        card = card.child(badges);
    }
    card
}

fn micro_action_btn(
    key: &'static str,
    label: &'static str,
    pal: &Palette,
    on_press: impl Fn(&mut AppState) + 'static,
) -> El {
    row()
        .key(key)
        .px(6.0)
        .py(2.0)
        .radius(pal.radii.control)
        .fill(pal.surface)
        .border(1.0, pal.panel_outline)
        .hover_fill(pal.surface_elevated)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(on_press)
        .child(text(label).font(TYPE_MICRO).color(pal.fg_dim))
}

fn empty_lens_notice(title: &'static str, subtitle: &'static str, pal: &Palette) -> El {
    col()
        .grow(1.0)
        .w_full()
        .h_full()
        .center()
        .gap(6.0)
        .padding(20.0)
        .child(text(title).font(TYPE_HUD).color(pal.fg_dim))
        .child(text(subtitle).font(TYPE_MICRO).color(pal.muted))
}
