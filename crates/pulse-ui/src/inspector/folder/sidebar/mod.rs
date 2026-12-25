mod file_card;
mod lenses;
mod tree_lens;

use std::rc::Rc;

use rune::tok::motion;
use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::{Kit, SegmentedControl, Spinner, TextInput};

use crate::state::{
    AppState, ChangedFilter, ExplorerLens, FolderInspectorState, InspectorState, RepoExplorerIndex,
};
use crate::theme::{Palette, TYPE_HUD, TYPE_MICRO, TYPE_MONO};
use crate::widgets::{action_btn, hairline};

use super::mini_chip;

pub(in crate::inspector::folder) fn build_explorer_sidebar(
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
            ExplorerLens::All => tree_lens::build_tree_lens(s, fo, index, &query, pal, kit),
            ExplorerLens::Changed => lenses::build_changed_lens(
                index,
                fo.changed_filter,
                &query,
                selected_path,
                pal,
                now,
            ),
            ExplorerLens::Refactors => {
                lenses::build_refactors_lens(index, &query, selected_path, pal, now)
            }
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

pub(super) fn empty_lens_notice(title: &'static str, subtitle: &'static str, pal: &Palette) -> El {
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
