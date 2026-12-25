use pulse_protocol::DiffBase;
use rune::tok::motion;
use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::diff::DiffMode;
use rune_kit::{Kit, SegmentedControl};

use crate::format::{format_lines_compact, format_relative_age, middle_truncate};
use crate::hosts::WorkerCmd;
use crate::inspector::body::build_file_body;
use crate::state::selectors::file_owner_agent;
use crate::state::{
    AppState, ExplorerFileMeta, FileViewTab, FolderInspectorState, InspectorState, RefactoredKind,
    RepoExplorerIndex, now_ms,
};
use crate::theme::{Palette, TYPE_FILE, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MONO, TYPE_MONO_NUM};
use crate::widgets::{accent_btn, action_btn, hairline, zed_btn};

use super::SPLIT_DIFF_MIN_PREVIEW_W;

pub(super) fn build_preview_pane(
    s: &AppState,
    fo: &FolderInspectorState,
    index: &RepoExplorerIndex,
    pal: &Palette,
    kit: &Kit,
    preview_w: f32,
    now: u64,
) -> El {
    let Some(ref preview) = fo.selected_file else {
        return col()
            .key("folder-preview-empty")
            .w_full()
            .h_full()
            .center()
            .gap(8.0)
            .fill(pal.surface)
            .child(
                text("Select any file from Tree, Changed, or Refactors")
                    .font(TYPE_HUD)
                    .color(pal.fg_dim),
            )
            .child(
                text("Press / to filter · 1/2/3 lenses · [ ] prev/next · D diff base · Z Zed")
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
    };

    let root_prefix = format!("{}/", fo.root_path.trim_end_matches('/'));
    let p_rel = preview
        .data
        .as_ref()
        .and_then(|d| d.rel_path.as_deref())
        .or_else(|| preview.path.strip_prefix(&root_prefix))
        .unwrap_or(&preview.path);
    let meta = index.by_rel.get(p_rel);

    let p_has_diff = preview
        .data
        .as_ref()
        .and_then(|d| d.unified_diff.as_ref())
        .is_some();
    let is_md = preview.data.as_ref().and_then(|d| d.language.as_deref()) == Some("markdown");

    let allow_split = preview_w >= SPLIT_DIFF_MIN_PREVIEW_W;
    let owner_agent = file_owner_agent(s, &preview.host_id, &preview.path)
        .filter(|o| o.terminal_id.is_some() || o.pane_id.is_some());

    // Native Rune SegmentedControl for view-mode tabs, visually distinct from action buttons.
    let mut tab_labels: Vec<&'static str> = Vec::with_capacity(4);
    let mut tab_targets: Vec<FileViewTab> = Vec::with_capacity(4);
    if p_has_diff {
        if allow_split {
            tab_labels.push("Split");
            tab_targets.push(FileViewTab::SplitDiff);
        }
        tab_labels.push("Unified");
        tab_targets.push(FileViewTab::UnifiedDiff);
    }
    tab_labels.push("Full File");
    tab_targets.push(FileViewTab::FullFile);
    if is_md {
        tab_labels.push("Markdown");
        tab_targets.push(FileViewTab::Markdown);
    }
    let active_tab_idx = tab_targets
        .iter()
        .position(|&t| t == preview.tab)
        .or_else(|| {
            if preview.tab == FileViewTab::SplitDiff {
                tab_targets
                    .iter()
                    .position(|&t| t == FileViewTab::UnifiedDiff)
            } else {
                None
            }
        })
        .unwrap_or(0);
    let targets_c = tab_targets.clone();
    let mode_seg = SegmentedControl::new(&tab_labels, Some(active_tab_idx))
        .key("folder-preview-tabs")
        .label("Preview mode")
        .as_tabs()
        .fit()
        .on_pick(move |st: &mut AppState, i: usize, _tx: &mut Tx| {
            let Some(&target) = targets_c.get(i) else {
                return;
            };
            if target == FileViewTab::SplitDiff {
                st.set_preferred_diff_mode(DiffMode::Split);
            } else if target == FileViewTab::UnifiedDiff {
                st.set_preferred_diff_mode(DiffMode::Unified);
            }
            if let Some(InspectorState::Folder(ref mut f)) = st.inspector
                && let Some(ref mut p) = f.selected_file
            {
                p.tab = target;
                p.diff_state.set_mode(if target == FileViewTab::SplitDiff {
                    DiffMode::Split
                } else {
                    DiffMode::Unified
                });
            }
        })
        .build(kit);

    // Accurate pixel budget for preview controls so Zed (Z) never clips off the right edge.
    let controls_w = (tab_labels.len() as f32) * 70.0
        + 18.0
        + 108.0 // Base: Session
        + 94.0 // Nudge (C)
        + if owner_agent.is_some() { 108.0 } else { 0.0 }
        + 76.0 // Zed (Z)
        + 52.0; // gaps + padding
    let stack_bar = preview_w < controls_w + 260.0;
    let avail_rel_w = if stack_bar {
        preview_w - 150.0
    } else {
        preview_w - controls_w - 140.0
    };
    let p_rel_cap = (avail_rel_w / 8.0).floor().clamp(14.0, 60.0) as usize;

    let mut p_left = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(8.0)
        .clip_x();
    p_left = p_left.child(
        text(middle_truncate(p_rel, p_rel_cap))
            .font(TYPE_FILE)
            .color(pal.fg),
    );
    let display_lc = preview
        .content_line_count
        .or_else(|| meta.and_then(|m| m.line_count));
    if let Some(lc) = display_lc {
        let is_doc = meta.is_some_and(|m| m.is_doc);
        p_left = p_left.child(text(format_lines_compact(lc)).font(TYPE_MONO_NUM).color(
            if is_doc {
                pal.fg_dim
            } else {
                pal.bloat_color(lc)
            },
        ));
    }
    if let Some(d) = preview.data.as_ref()
        && (d.lines_added > 0 || d.lines_removed > 0)
    {
        p_left = p_left
            .child(
                text(format!("+{}", d.lines_added))
                    .font(TYPE_MONO)
                    .color(pal.create_green),
            )
            .child(
                text(format!("-{}", d.lines_removed))
                    .font(TYPE_MONO)
                    .color(pal.delete_coral),
            );
    }

    let diff_base_label = match preview.diff_base {
        DiffBase::Session => "Base: Session",
        DiffBase::Head => "Base: HEAD",
        DiffBase::Turn => "Base: Turn",
    };

    let mut p_controls = row().items_center().gap(6.0);
    if stack_bar {
        p_controls = p_controls.flex_wrap();
    }
    p_controls = p_controls.child(mode_seg).child(action_btn(
        "fprev-base",
        diff_base_label,
        pal,
        |st, _| {
            st.cycle_inspector_diff_base();
        },
    ));

    let recently_copied = s
        .nudge_copied_ms
        .is_some_and(|ts| now.saturating_sub(ts) < 2_500);
    p_controls = p_controls.child(if recently_copied {
        row()
            .key("fprev-nudge")
            .items_center()
            .px(9.0)
            .py(3.5)
            .radius(pal.radii.control)
            .fill(pal.tint(pal.create_green, 0.18))
            .border(1.0, pal.tint(pal.create_green, 0.55))
            .on_press(|st: &mut AppState, tx: &mut Tx| {
                st.copy_active_nudge(tx);
            })
            .child(text("Copied ✓").font(TYPE_HUD_BOLD).color(pal.create_green))
    } else {
        action_btn("fprev-nudge", "Nudge (C)", pal, |st, tx| {
            st.copy_active_nudge(tx);
        })
    });

    if let Some(owner) = owner_agent {
        let hid_h = preview.host_id.clone();
        let tid_h = owner.terminal_id.clone();
        let pid_h = owner.pane_id.clone();
        p_controls = p_controls.child(accent_btn(
            "fprev-herdr",
            "Terminal (H)",
            pal.edit_amber,
            pal,
            move |st: &mut AppState| {
                st.send_cmd(WorkerCmd::FocusHerdr {
                    host_id: hid_h.clone(),
                    terminal_id: tid_h.clone(),
                    pane_id: pid_h.clone(),
                });
            },
        ));
    }

    p_controls = p_controls.child(zed_btn("folder-insp-zed", preview.open_in_zed_cmd(), pal));

    let p_bar = if stack_bar {
        col()
            .w_full()
            .px(12.0)
            .py(7.0)
            .gap(6.0)
            .fill(pal.surface_alt)
            .child(p_left)
            .child(p_controls)
    } else {
        row()
            .w_full()
            .items_center()
            .gap(8.0)
            .px(14.0)
            .py(8.0)
            .fill(pal.surface_alt)
            .child(p_left)
            .child(p_controls)
    };

    let banner = meta.and_then(|m| build_preview_arch_banner(&preview.host_id, m, pal));
    let update_banner = preview.pending_update_ms.map(|ts| {
        let age = format_relative_age(ts, now_ms());
        let hid = preview.host_id.clone();
        let path = preview.path.clone();
        let base = preview.diff_base;
        col()
            .key("folder-preview-update-banner")
            .w_full()
            .fill(pal.tint(pal.edit_amber, 0.16))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(10.0)
                    .px(14.0)
                    .py(6.0)
                    .child(
                        text(format!("Updated {age} while reading"))
                            .font(TYPE_HUD)
                            .color(pal.edit_amber),
                    )
                    .child(
                        row()
                            .px(8.0)
                            .py(3.0)
                            .radius(pal.radii.control)
                            .fill(pal.surface)
                            .on_press(move |st: &mut AppState| {
                                st.send_cmd(WorkerCmd::FetchFile {
                                    host_id: hid.clone(),
                                    path: path.clone(),
                                    diff_base: base,
                                });
                            })
                            .child(text("Refresh (R)").font(TYPE_HUD).color(pal.fg)),
                    )
                    .child(
                        row()
                            .px(8.0)
                            .py(3.0)
                            .radius(pal.radii.control)
                            .fill(pal.surface)
                            .on_press(|st: &mut AppState| {
                                if let Some(InspectorState::Folder(ref mut f)) = st.inspector
                                    && let Some(ref mut p) = f.selected_file
                                {
                                    p.auto_follow = !p.auto_follow;
                                }
                            })
                            .child(
                                text(if preview.auto_follow {
                                    "Auto-follow: ON"
                                } else {
                                    "Auto-follow"
                                })
                                .font(TYPE_HUD)
                                .color(pal.fg_dim),
                            ),
                    ),
            )
            .child(el().w_full().h(1.0).fill(pal.tint(pal.edit_amber, 0.35)))
    });

    let is_diff = matches!(
        preview.tab,
        FileViewTab::SplitDiff | FileViewTab::UnifiedDiff
    ) && p_has_diff;
    let body = if is_diff {
        // DiffView virtualizes and memoizes rows internally via DiffState::rev; skip outer memo
        // so hunk-context expansion and line selection stay live and SplitPane drags stay smooth.
        build_file_body(s, preview, kit, pal)
    } else {
        let body_ver = (
            preview.host_id.as_str(),
            preview.path.as_str(),
            preview.diff_base as u8,
            preview.tab as u8,
            preview.loading,
            preview.error.as_deref(),
            preview.data.as_ref().map(|d| {
                (
                    d.size_bytes,
                    d.deleted,
                    d.redacted,
                    d.binary,
                    d.truncated,
                    d.touches.len(),
                )
            }),
            s.theme,
        );
        rune::memo("folder-preview-body", body_ver, || {
            build_file_body(s, preview, kit, pal).mount_whole()
        })
    };

    let mut pane = col()
        .key("folder-preview-pane")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(pal.surface)
        .child(p_bar)
        .child(hairline(pal));
    if let Some(b) = banner {
        pane = pane.child(b);
    }
    if let Some(ub) = update_banner {
        pane = pane.child(ub);
    }
    pane.child(body)
}

fn build_preview_arch_banner(host_id: &str, m: &ExplorerFileMeta, pal: &Palette) -> Option<El> {
    let mut chips: Vec<El> = Vec::new();

    if let Some(ref rf) = m.refactored {
        let lbl = match rf {
            RefactoredKind::Slimmed {
                from,
                to,
                delta,
                crossed_below,
            } => {
                if let Some(th) = crossed_below {
                    format!("✓ Refactored below {th}L: {from}L → {to}L (−{delta}L)")
                } else {
                    format!("✓ Slimmed this session: {from}L → {to}L (−{delta}L)")
                }
            }
            RefactoredKind::Extracted { lines } => {
                format!("✓ Newly extracted focused module ({lines}L)")
            }
            RefactoredKind::Retired { removed_lines } => {
                format!("✓ Dead code retired (−{removed_lines}L)")
            }
        };
        chips.push(banner_chip(lbl, pal.create_green, pal));
    }

    if m.is_monolith()
        && let Some(lc) = m.line_count
    {
        let col_m = pal.bloat_color(lc);
        let delta_str = match m.session_line_delta() {
            Some(d) if d > 0 => format!(" (+{d}L this session)"),
            Some(d) if d < 0 => format!(" ({d}L this session)"),
            _ => String::new(),
        };
        chips.push(banner_chip(
            format!("▲ {lc}L refactor candidate{delta_str}"),
            col_m,
            pal,
        ));
    }

    let sig = &m.signals;
    if let Some(line) = sig.secret_leak_line {
        chips.push(banner_chip(
            format!("KEY! hardcoded secret near L{line}"),
            pal.delete_coral,
            pal,
        ));
    }
    if sig.test_skips_added > 0 {
        chips.push(banner_chip(
            format!("SKIP +{} test skip(s)", sig.test_skips_added),
            pal.delete_coral,
            pal,
        ));
    }
    if sig.test_assertions_dropped > 0 {
        chips.push(banner_chip(
            format!("−TST {} assertions dropped", sig.test_assertions_dropped),
            pal.delete_coral,
            pal,
        ));
    }
    if sig.stub_count > 0 {
        chips.push(banner_chip(
            format!("STUB +{} placeholder(s)", sig.stub_count),
            pal.delete_coral,
            pal,
        ));
    }
    if sig.gutted_pct > 0 {
        chips.push(banner_chip(
            format!("GUT −{}% uncompensated", sig.gutted_pct),
            pal.delete_coral,
            pal,
        ));
    }
    if sig.oscillating {
        chips.push(banner_chip(
            "↺ oscillating A→B→A loop".into(),
            pal.blocked_yellow,
            pal,
        ));
    }
    if m.thrash_score >= 50 {
        chips.push(banner_chip(
            format!("⚡ high edit thrash (score {})", m.thrash_score),
            pal.blocked_yellow,
            pal,
        ));
    }
    if sig.escape_delta > 0 {
        chips.push(banner_chip(
            format!("ESC +{}", sig.escape_delta),
            pal.blocked_yellow,
            pal,
        ));
    }

    for cl in m.clones.iter().take(2) {
        let peer_name = cl.peer_path.rsplit('/').next().unwrap_or(&cl.peer_path);
        let txt = if cl.shared_lines > 0 {
            format!(
                "≈ ~{}L shared with {} (L{}) ↗",
                cl.shared_lines, peer_name, cl.peer_line_start
            )
        } else {
            format!("≈ versioned twin of {} ↗", peer_name)
        };
        let hid = host_id.to_string();
        let peer_abs = cl.peer_path.clone();
        chips.push(
            row()
                .px(8.0)
                .py(2.5)
                .radius(pal.radii.control)
                .fill(pal.tint(pal.search_violet, 0.16))
                .border(1.0, pal.tint(pal.search_violet, 0.52))
                .hover_fill(pal.tint(pal.search_violet, 0.26))
                .press_scale(0.97)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    st.select_folder_file_by_abs(&hid, &peer_abs, None, Some(tx));
                })
                .child(text(txt).font(TYPE_MONO).color(pal.search_violet)),
        );
    }

    if chips.is_empty() {
        return None;
    }

    let mut strip = row()
        .key("folder-preview-arch-banner")
        .w_full()
        .items_center()
        .gap(6.0)
        .flex_wrap()
        .px(14.0)
        .py(6.0)
        .fill(pal.surface_alt);
    for ch in chips {
        strip = strip.child(ch);
    }
    Some(col().w_full().child(strip).child(hairline(pal)))
}

fn banner_chip(label: String, col_s: Color, pal: &Palette) -> El {
    row()
        .px(7.5)
        .py(2.5)
        .radius(pal.radii.control)
        .fill(pal.tint(col_s, 0.14))
        .border(1.0, pal.tint(col_s, 0.44))
        .child(text(label).font(TYPE_MONO).color(col_s))
}
