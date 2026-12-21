use pulse_protocol::{DiffBase, TreeEntry};
use rune::tok::motion;
use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::diff::DiffMode;
use rune_kit::{FileNode as KitFileNode, Kit, Tree, TreeItem};

use crate::format::{file_matched_id, format_lines_compact, middle_truncate};
use crate::hosts::WorkerCmd;
use crate::state::{
    AppState, FileInspectorState, FileViewTab, FolderInspectorState, InspectorState,
    ViewportProfile,
};
use crate::theme::{Palette, TYPE_FILE, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MONO, TYPE_MONO_NUM};
use crate::widgets::{action_btn, glass_panel, hairline, zed_btn};

use super::body::build_file_body;

pub fn build_folder_inspector_card(
    s: &AppState,
    fo: &FolderInspectorState,
    pal: &Palette,
    kit: &Kit,
    effective_vp: [f32; 2],
) -> El {
    let vp = ViewportProfile::from_size(effective_vp);
    let stacked = vp.is_portrait() || vp.width < 880.0;
    let width = if stacked {
        vp.width * 0.96
    } else {
        (vp.width * 0.86).min(1360.0)
    };
    let height = if stacked {
        vp.height * 0.90
    } else {
        vp.height * 0.86
    };

    let header = col()
        .w_full()
        .fill(pal.surface_alt)
        .child(
            row()
                .w_full()
                .items_center()
                .px(16.0)
                .py(10.0)
                .gap(10.0)
                .child(
                    text(fo.host_id.to_uppercase())
                        .font(TYPE_MONO_NUM)
                        .color(pal.accent),
                )
                .child(
                    text(middle_truncate(
                        &fo.root_path,
                        ((width - 170.0) / 8.0).floor().clamp(24.0, 72.0) as usize,
                    ))
                    .font(TYPE_FILE)
                    .color(pal.fg),
                )
                .child(el().grow(1.0))
                .child(action_btn("folder-close", "✕ Esc", pal, |st, tx| {
                    st.close_inspector(tx);
                })),
        )
        .child(hairline(pal));

    let pal_c = *pal;
    let host_c = fo.host_id.clone();
    let tree_view = Tree::new(
        |st: &AppState| st.active_tree_model(),
        |st: &mut AppState| st.active_tree_model_mut(),
        |node: &KitFileNode<TreeEntry>| node.label(),
    )
    .row(move |node: &KitFileNode<TreeEntry>, r| {
        let mut item = TreeItem::file(node, r);
        if let Some(ref d) = node.data {
            item = item.changes(d.lines_added, d.lines_removed);
            if d.redacted {
                item = item.badge("🔒").dot(pal_c.blocked_yellow);
            } else if let Some(ref gs) = d.git_status {
                item = item.badge(gs.clone()).dot(pal_c.edit_amber);
            } else if let Some(act) = d.last_action {
                item = item.dot(pal_c.action_color(act));
            }
        }
        item
    })
    .open_on_click(true)
    .on_open(move |st: &mut AppState, id: &str, _tx: &mut Tx| {
        let full_path = match &st.inspector {
            Some(InspectorState::Folder(f)) => f
                .entries
                .iter()
                .find(|e| e.rel_path == id && !e.is_dir)
                .map(|e| e.path.clone()),
            _ => None,
        };
        if let Some(path) = full_path {
            if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                f.selected_file = Some(FileInspectorState::new(
                    host_c.clone(),
                    path.clone(),
                    file_matched_id(&host_c, &path),
                    true,
                ));
            }
            st.send_cmd(WorkerCmd::FetchFile {
                host_id: host_c.clone(),
                path,
                diff_base: DiffBase::Head,
            });
        }
    })
    .build(s, kit);

    let tree_inner = if fo.loading && fo.entries.is_empty() {
        col().grow(1.0).w_full().h_full().center().child(
            text("Loading folder tree…")
                .font(TYPE_MONO)
                .color(pal.muted),
        )
    } else {
        col()
            .grow(1.0)
            .w_full()
            .h_full()
            .min_h(0.0)
            .padding(8.0)
            .child(tree_view.w_full().grow(1.0).min_h(0.0))
    };

    let tree_pane = if stacked {
        col()
            .w_full()
            .h(((height - 54.0) * 0.34).clamp(160.0, 320.0))
            .min_h(0.0)
            .child(tree_inner)
            .child(hairline(pal))
    } else {
        row()
            .w(if vp.is_wide() { 340.0 } else { 300.0 })
            .h_full()
            .min_h(0.0)
            .child(tree_inner)
            .child(el().w(1.0).h_full().fill(pal.panel_outline))
    };

    let right = if let Some(ref preview) = fo.selected_file {
        let p_rel = preview
            .data
            .as_ref()
            .and_then(|d| d.rel_path.as_deref())
            .unwrap_or(&preview.path);
        let p_has_diff = preview
            .data
            .as_ref()
            .and_then(|d| d.unified_diff.as_ref())
            .is_some();

        let preview_w = if stacked {
            width
        } else {
            (width - 320.0).max(280.0)
        };
        let p_rel_cap = ((preview_w - 260.0) / 8.0).floor().clamp(18.0, 56.0) as usize;
        let mut p_bar = row()
            .w_full()
            .items_center()
            .gap(8.0)
            .px(14.0)
            .py(8.0)
            .fill(pal.surface_alt)
            .child(
                text(middle_truncate(p_rel, p_rel_cap))
                    .font(TYPE_FILE)
                    .color(pal.fg),
            );
        if let Some(lc) = preview.content_line_count {
            p_bar = p_bar.child(
                text(format_lines_compact(lc))
                    .font(TYPE_MONO_NUM)
                    .color(pal.bloat_color(lc)),
            );
        }
        p_bar = p_bar.child(el().grow(1.0));
        if p_has_diff {
            p_bar = p_bar.child(folder_preview_tab_btn(
                "ftab-unified",
                "Diff",
                preview.tab == FileViewTab::UnifiedDiff || preview.tab == FileViewTab::SplitDiff,
                FileViewTab::UnifiedDiff,
                pal,
            ));
        }
        p_bar = p_bar
            .child(folder_preview_tab_btn(
                "ftab-full",
                "Full File",
                preview.tab == FileViewTab::FullFile,
                FileViewTab::FullFile,
                pal,
            ))
            .child(zed_btn("folder-insp-zed", preview.open_in_zed_cmd(), pal));

        col()
            .grow(1.0)
            .h_full()
            .min_h(0.0)
            .child(p_bar)
            .child(hairline(pal))
            .child(build_file_body(s, preview, kit, pal))
    } else {
        col().grow(1.0).h_full().center().child(
            text("Click any file in the tree to inspect")
                .font(TYPE_HUD)
                .color(pal.muted),
        )
    };

    let body_split = if stacked {
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(tree_pane)
            .child(right)
    } else {
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(tree_pane)
            .child(right)
    };

    let card = col()
        .key(format!("folder-card-{}", fo.matched_id))
        .w(width)
        .h(height)
        .on_press(|_: &mut AppState| {})
        .child(header)
        .child(body_split);

    glass_panel(card, pal, pal.radii.panel)
        .clip_rounded(pal.radii.panel)
        .matched(fo.matched_id.clone())
        .matched_motion(motion::MORPH)
        .matched_crop_centered()
}

fn folder_preview_tab_btn(
    key: &'static str,
    label: &'static str,
    active: bool,
    target: FileViewTab,
    pal: &Palette,
) -> El {
    row()
        .key(key)
        .px(8.0)
        .py(3.5)
        .radius(pal.radii.control)
        .fill(if active {
            pal.surface_elevated
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(pal.surface_elevated)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(move |st: &mut AppState| {
            if let Some(InspectorState::Folder(ref mut fo)) = st.inspector
                && let Some(ref mut preview) = fo.selected_file
            {
                preview.tab = target;
                preview.diff_state.set_mode(DiffMode::Unified);
            }
        })
        .child(
            text(label)
                .font(if active { TYPE_HUD_BOLD } else { TYPE_HUD })
                .color(if active { pal.fg } else { pal.muted }),
        )
}
