mod preview;
mod sidebar;

use rune::tok::motion;
use rune::{Color, El, col, row, text};
use rune_kit::diff::DiffMode;
use rune_kit::{Kit, SplitAxis, SplitPane};

use crate::format::middle_truncate;
use crate::state::{
    AppState, DEFAULT_EXPLORER_SPLIT_H, DEFAULT_EXPLORER_SPLIT_V, FileViewTab,
    FolderInspectorState, InspectorState, ViewportProfile, now_ms,
};
use crate::theme::{Palette, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM, TYPE_REPO};
use crate::widgets::{accent_btn, action_btn, glass_panel, hairline};

pub(super) const SPLIT_DIFF_MIN_PREVIEW_W: f32 = 1080.0;

pub fn build_folder_inspector_card(
    s: &AppState,
    fo: &FolderInspectorState,
    pal: &Palette,
    kit: &Kit,
    effective_vp: [f32; 2],
) -> El {
    let vp = ViewportProfile::from_size(effective_vp);
    let stacked = vp.is_portrait() || vp.width < 920.0;
    let max_modal = if vp.width >= 1640.0 { 1720.0 } else { 1520.0 };
    let width = if stacked {
        vp.width * 0.96
    } else {
        (vp.width * 0.90).min(max_modal)
    };
    let height = if stacked {
        vp.height * 0.92
    } else {
        vp.height * 0.88
    };

    let host = s.host_index(&fo.host_id).map(|idx| &s.hosts[idx]);
    let repo_info = host.and_then(|h| {
        h.repos
            .iter()
            .find(|r| r.root.trim_end_matches('/') == fo.root_path.trim_end_matches('/'))
    });
    let repo_name = repo_info
        .map(|r| r.name.as_str())
        .unwrap_or_else(|| fo.root_path.rsplit('/').next().unwrap_or(&fo.root_path));
    let branch = repo_info.and_then(|r| r.branch.as_deref());

    let index = &fo.cached_index;
    let now = now_ms();

    let (min_first, min_second) = if stacked {
        (170.0, 220.0)
    } else {
        (260.0, 380.0)
    };
    let preview_w = if stacked {
        width
    } else {
        let first_w =
            (width * fo.split_ratio_h).clamp(min_first, (width - min_second).max(min_first));
        (width - first_w).max(min_second)
    };

    let header = build_folder_header(fo, repo_name, branch, width, stacked, pal);
    let sidebar_el = sidebar::build_explorer_sidebar(s, fo, index, pal, kit, now);
    let preview_el = preview::build_preview_pane(s, fo, index, pal, kit, preview_w, now);

    let (split_axis, split_key, ratio, default_ratio) = if stacked {
        (
            SplitAxis::Vertical,
            "folder-explorer-split-v",
            fo.split_ratio_v,
            DEFAULT_EXPLORER_SPLIT_V,
        )
    } else {
        (
            SplitAxis::Horizontal,
            "folder-explorer-split-h",
            fo.split_ratio_h,
            DEFAULT_EXPLORER_SPLIT_H,
        )
    };

    let split = SplitPane::new(split_axis, ratio, sidebar_el, preview_el)
        .key(split_key)
        .min_sizes(min_first, min_second)
        .divider_color(pal.panel_outline)
        .hover_color(pal.tint(pal.accent, 0.55))
        .active_color(pal.accent)
        .label("Resize file explorer and preview")
        .help("Drag to resize · double-click to reset")
        .tab_stop(true)
        .on_change(move |st: &mut AppState, r| {
            if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                if stacked {
                    f.split_ratio_v = r;
                } else {
                    f.split_ratio_h = r;
                    let first_w = (width * r).clamp(min_first, (width - min_second).max(min_first));
                    let next_preview_w = (width - first_w).max(min_second);
                    if next_preview_w < SPLIT_DIFF_MIN_PREVIEW_W
                        && let Some(ref mut p) = f.selected_file
                        && p.tab == FileViewTab::SplitDiff
                    {
                        p.tab = FileViewTab::UnifiedDiff;
                        p.diff_state.set_mode(DiffMode::Unified);
                    }
                }
            }
        })
        .on_double_press(move |st: &mut AppState| {
            if let Some(InspectorState::Folder(ref mut f)) = st.inspector {
                if stacked {
                    f.split_ratio_v = default_ratio;
                } else {
                    f.split_ratio_h = default_ratio;
                }
            }
        })
        .build(kit)
        .w_full()
        .grow(1.0)
        .min_h(0.0);

    let card = col()
        .key(format!("folder-card-{}", fo.matched_id))
        .w(width)
        .h(height)
        .on_press(|_: &mut AppState| {})
        .child(header)
        .child(split);

    glass_panel(card, pal, pal.radii.panel)
        .clip_rounded(pal.radii.panel)
        .matched(fo.matched_id.clone())
        .matched_motion(motion::MORPH)
        .matched_crop_centered()
}

fn build_folder_header(
    fo: &FolderInspectorState,
    repo_name: &str,
    branch: Option<&str>,
    width: f32,
    stacked: bool,
    pal: &Palette,
) -> El {
    let zed_label = if stacked {
        "Zed ↗"
    } else {
        "Open Repo in Zed ↗"
    };
    let right_w = if stacked { 145.0 } else { 240.0 };
    let avail_left = (width - right_w - 48.0).max(160.0);
    let name_cap = ((avail_left * 0.45) / 8.8).floor().clamp(12.0, 28.0) as usize;
    let branch_cap = ((avail_left * 0.25) / 7.5).floor().clamp(8.0, 22.0) as usize;

    let mut left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .clip_x();
    left = left
        .child(
            text(fo.host_id.to_uppercase())
                .font(TYPE_MONO_NUM)
                .color(pal.accent),
        )
        .child(
            text(middle_truncate(repo_name, name_cap))
                .font(TYPE_REPO)
                .color(pal.fg),
        );
    if let Some(br) = branch
        && avail_left >= 240.0
    {
        left = left.child(
            row()
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .fill(pal.surface_elevated)
                .child(
                    text(format!("⎇ {}", middle_truncate(br, branch_cap)))
                        .font(TYPE_MONO)
                        .color(pal.fg_dim),
                ),
        );
    }
    if width >= 1120.0 {
        let path_cap = ((avail_left - 340.0) / 7.2).floor().clamp(16.0, 48.0) as usize;
        left = left.child(
            text(middle_truncate(&fo.root_path, path_cap))
                .font(TYPE_MONO)
                .color(pal.muted),
        );
    }

    let zed_repo_btn = accent_btn(
        "folder-open-repo-zed",
        zed_label,
        pal.accent,
        pal,
        |st: &mut AppState| {
            st.open_folder_repo_in_zed();
        },
    );

    col()
        .w_full()
        .fill(pal.surface_alt)
        .child(
            row()
                .w_full()
                .items_center()
                .px(14.0)
                .py(9.0)
                .gap(10.0)
                .child(left)
                .child(zed_repo_btn)
                .child(action_btn("folder-close", "✕ Esc", pal, |st, tx| {
                    st.close_inspector(tx);
                })),
        )
        .child(hairline(pal))
}

pub(super) fn mini_chip(label: String, col_s: Color, pal: &Palette) -> El {
    row()
        .px(5.0)
        .py(1.0)
        .radius(4.0)
        .fill(pal.tint(col_s, 0.16))
        .border(1.0, pal.tint(col_s, 0.42))
        .child(text(label).font(TYPE_MICRO).color(col_s))
}
