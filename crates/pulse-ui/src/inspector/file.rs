use pulse_protocol::DiffBase;
use rune::tok::motion;
use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::diff::DiffMode;
use rune_kit::{Kit, SegmentedControl};

use crate::format::{format_lines_compact, format_relative_age, middle_truncate, repo_matched_id};
use crate::hosts::WorkerCmd;
use crate::state::selectors::file_owner_agent;
use crate::state::{
    AppState, DockMode, FileInspectorState, FileViewTab, InspectorState, ViewportProfile, now_ms,
};
use crate::theme::{Palette, TYPE_FILE, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MONO, TYPE_MONO_NUM};
use crate::widgets::{accent_btn, action_btn, glass_panel, hairline, zed_btn};

use super::body::build_file_body;

pub fn build_file_inspector_card(
    s: &AppState,
    fi: &FileInspectorState,
    pal: &Palette,
    kit: &Kit,
    docked: bool,
    effective_vp: [f32; 2],
) -> El {
    let vp = ViewportProfile::from_size(effective_vp);
    let now = now_ms();

    let (width, height) = if docked {
        match vp.dock_mode {
            DockMode::Right => (
                vp.docked_right_width_for_ratio(s.split_ratio_h),
                (vp.height - vp.chrome_height()).max(220.0),
            ),
            DockMode::Bottom => (vp.width, vp.docked_bottom_height_for_ratio(s.split_ratio_v)),
            DockMode::Overlay => (vp.width * 0.96, vp.height * 0.90),
        }
    } else if vp.is_portrait() {
        (vp.width * 0.96, vp.height * 0.90)
    } else {
        ((vp.width * 0.88).min(1380.0), vp.height * 0.86)
    };
    let allow_split_diff = !docked && width >= 1080.0;
    let is_md = fi.data.as_ref().and_then(|d| d.language.as_deref()) == Some("markdown");
    let has_diff = fi
        .data
        .as_ref()
        .and_then(|d| d.unified_diff.as_ref())
        .is_some();
    let owner_agent = file_owner_agent(s, &fi.host_id, &fi.path)
        .filter(|o| o.terminal_id.is_some() || o.pane_id.is_some());
    let has_dock_btn = vp.can_dock_split();

    // Build view-mode SegmentedControl (compact, consistent with Folder Explorer).
    let mut tab_labels: Vec<&'static str> = Vec::with_capacity(4);
    let mut tab_targets: Vec<FileViewTab> = Vec::with_capacity(4);
    if has_diff {
        if allow_split_diff {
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
        .position(|&t| t == fi.tab)
        .or_else(|| {
            if fi.tab == FileViewTab::SplitDiff {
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
        .key("file-insp-tabs")
        .label("File view mode")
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
            if let Some(InspectorState::File(ref mut f)) = st.inspector {
                f.tab = target;
                f.diff_state.set_mode(if target == FileViewTab::SplitDiff {
                    DiffMode::Split
                } else {
                    DiffMode::Unified
                });
            }
        })
        .build(kit);

    // Accurate pixel budget for the controls strip so `✕ Esc` NEVER clips off the right edge.
    let seg_w = (tab_labels.len() as f32) * 70.0 + 18.0;
    let controls_w = 56.0 // ‹ ›
        + 108.0 // Base: Session
        + seg_w
        + 76.0 // Zed (Z)
        + if owner_agent.is_some() { 108.0 } else { 0.0 }
        + 94.0 // Nudge (C)
        + if has_dock_btn { 92.0 } else { 0.0 }
        + 72.0 // ✕ Esc
        + 64.0; // gaps + padding
    let two_row = width < controls_w + 320.0;

    let rel = fi
        .data
        .as_ref()
        .and_then(|d| d.rel_path.as_deref())
        .unwrap_or(&fi.path);
    let repo_root = fi.data.as_ref().and_then(|d| d.repo_root.clone());

    let repo_chars = repo_root
        .as_deref()
        .map(|r| r.rsplit('/').next().unwrap_or(r).len().min(20))
        .unwrap_or(0);
    let fixed_crumbs_w = (fi.host_id.len() as f32) * 8.0 + (repo_chars as f32) * 7.6 + 150.0;
    let avail_rel_w = if two_row {
        width - 96.0 - fixed_crumbs_w
    } else {
        width - controls_w - fixed_crumbs_w
    };
    let max_rel_chars = (avail_rel_w / 8.2).floor().clamp(14.0, 60.0) as usize;

    let mut crumbs = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(7.0)
        .clip_x();
    crumbs = crumbs.child(
        text(fi.host_id.to_uppercase())
            .font(TYPE_MONO_NUM)
            .color(pal.accent),
    );
    if let Some(ref root) = repo_root {
        let rname = middle_truncate(root.rsplit('/').next().unwrap_or(root), 20);
        let hid = fi.host_id.clone();
        let rp = root.clone();
        crumbs = crumbs.child(
            row()
                .px(4.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    let mid = repo_matched_id(&hid, &rp);
                    st.open_folder_inspector(hid.clone(), rp.clone(), mid, tx);
                })
                .child(text(format!("{rname} /")).font(TYPE_MONO).color(pal.muted)),
        );
    }
    crumbs = crumbs.child(
        text(middle_truncate(rel, max_rel_chars))
            .font(TYPE_FILE)
            .color(pal.fg),
    );

    let live_file = s
        .host_index(&fi.host_id)
        .and_then(|idx| s.hosts[idx].files.iter().find(|f| f.path == fi.path));
    let live_line_count = live_file.and_then(|f| f.line_count);
    let display_line_count = fi.content_line_count.or(live_line_count);

    if let Some(ref d) = fi.data {
        if let Some(line_cnt) = display_line_count {
            crumbs = crumbs.child(
                text(format_lines_compact(line_cnt))
                    .font(TYPE_MONO_NUM)
                    .color(pal.bloat_color(line_cnt)),
            );
        }
        if d.lines_added > 0 || d.lines_removed > 0 {
            crumbs = crumbs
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
    }

    let diff_base_label = match fi.diff_base {
        DiffBase::Session => "Base: Session",
        DiffBase::Head => "Base: HEAD",
        DiffBase::Turn => "Base: Turn",
    };

    let close_btn = action_btn("insp-close", "✕ Esc", pal, |st, tx| {
        st.close_inspector(tx);
    });

    let mut controls = row().items_center().gap(6.0);
    if two_row {
        controls = controls.flex_wrap();
    }
    controls = controls
        .child(action_btn("insp-prev", "‹", pal, |st, tx| {
            st.step_inspector_file(-1, tx);
        }))
        .child(action_btn("insp-next", "›", pal, |st, tx| {
            st.step_inspector_file(1, tx);
        }))
        .child(mode_seg)
        .child(action_btn("insp-base", diff_base_label, pal, |st, _| {
            st.cycle_inspector_diff_base();
        }))
        .child(zed_btn("insp-zed", fi.open_in_zed_cmd(), pal));

    if let Some(owner) = owner_agent {
        let hid_h = fi.host_id.clone();
        let tid_h = owner.terminal_id.clone();
        let pid_h = owner.pane_id.clone();
        controls = controls.child(accent_btn(
            "insp-herdr",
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

    let recently_copied = s
        .nudge_copied_ms
        .is_some_and(|ts| now.saturating_sub(ts) < 2_500);
    controls = controls.child(if recently_copied {
        let mut b = row()
            .key("insp-nudge")
            .items_center()
            .px(10.0)
            .py(4.0)
            .radius(pal.radii.control)
            .fill(pal.tint(pal.create_green, 0.18))
            .border(1.0, pal.tint(pal.create_green, 0.55))
            .press_scale(0.96)
            .motion(motion::SNAP)
            .on_press(|st: &mut AppState, tx: &mut Tx| {
                st.copy_active_nudge(tx);
            })
            .child(text("Copied ✓").font(TYPE_HUD_BOLD).color(pal.create_green));
        if pal.radii.control > 0.0 {
            b = b.continuous_corners();
        }
        b
    } else {
        action_btn("insp-nudge", "Nudge (C)", pal, |st, tx| {
            st.copy_active_nudge(tx);
        })
    });

    if has_dock_btn {
        controls = controls.child(action_btn(
            "insp-dock",
            if docked { "Expand (F)" } else { "Dock (F)" },
            pal,
            |st, tx| st.toggle_docked_split(tx),
        ));
    }

    let header = if two_row {
        col()
            .key("insp-hdr-two-row")
            .w_full()
            .fill(pal.surface_alt)
            .child(
                col()
                    .w_full()
                    .px(14.0)
                    .py(9.0)
                    .gap(7.0)
                    .child(
                        row()
                            .w_full()
                            .items_center()
                            .gap(10.0)
                            .child(crumbs)
                            .child(close_btn),
                    )
                    .child(controls),
            )
            .child(hairline(pal))
    } else {
        col()
            .key("insp-hdr-one-row")
            .w_full()
            .fill(pal.surface_alt)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .px(16.0)
                    .py(10.0)
                    .gap(10.0)
                    .child(crumbs)
                    .child(controls.child(close_btn)),
            )
            .child(hairline(pal))
    };

    let signal_banner = live_file.and_then(|lf| {
        let mut items: Vec<(Color, String)> = Vec::new();
        let sig = &lf.signals;
        if let Some(line) = sig.secret_leak_line {
            items.push((
                pal.delete_coral,
                format!("KEY! hardcoded secret near L{line}"),
            ));
        }
        if sig.test_skips_added > 0 {
            items.push((
                pal.delete_coral,
                format!("SKIP +{} test skip(s)", sig.test_skips_added),
            ));
        }
        if sig.test_assertions_dropped > 0 {
            items.push((
                pal.delete_coral,
                format!("−TST {} assertions dropped", sig.test_assertions_dropped),
            ));
        }
        if sig.stub_count > 0 {
            items.push((
                pal.delete_coral,
                format!("STUB +{} placeholder(s)", sig.stub_count),
            ));
        }
        if sig.gutted_pct > 0 {
            items.push((
                pal.delete_coral,
                format!("GUT −{}% uncompensated", sig.gutted_pct),
            ));
        }
        if sig.oscillating {
            items.push((pal.blocked_yellow, "↺ oscillating A→B→A loop".to_string()));
        }
        if sig.escape_delta > 0 {
            let toks = if sig.escape_tokens.is_empty() {
                String::new()
            } else {
                format!(" ({})", sig.escape_tokens.join(", "))
            };
            items.push((
                pal.blocked_yellow,
                format!("ESC +{}{toks}", sig.escape_delta),
            ));
        }
        if let Some(cl) = lf.clones.first() {
            let peer = cl.peer_path.rsplit('/').next().unwrap_or(&cl.peer_path);
            let txt = if cl.shared_lines > 0 {
                format!(
                    "≈ ~{}L duplicated with {peer} (L{})",
                    cl.shared_lines, cl.peer_line_start
                )
            } else {
                format!("≈ versioned twin of {peer}")
            };
            items.push((pal.search_violet, txt));
        }
        if items.is_empty() {
            return None;
        }
        let mut strip = row()
            .key("inspector-signals-banner")
            .w_full()
            .items_center()
            .gap(8.0)
            .flex_wrap()
            .px(16.0)
            .py(6.0)
            .fill(pal.surface_alt);
        for (col_s, label) in items {
            strip = strip.child(
                row()
                    .px(7.0)
                    .py(2.0)
                    .radius(pal.radii.control)
                    .fill(pal.tint(col_s, 0.14))
                    .border(1.0, pal.tint(col_s, 0.42))
                    .child(text(label).font(TYPE_MONO).color(col_s)),
            );
        }
        Some(col().w_full().child(strip).child(hairline(pal)))
    });

    let update_banner = fi.pending_update_ms.map(|ts| {
        let age = format_relative_age(ts, now_ms());
        let hid = fi.host_id.clone();
        let path = fi.path.clone();
        let base = fi.diff_base;
        col()
            .key("inspector-update-banner")
            .w_full()
            .fill(pal.tint(pal.edit_amber, 0.16))
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(10.0)
                    .px(16.0)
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
                                if let Some(InspectorState::File(ref mut f)) = st.inspector {
                                    f.auto_follow = !f.auto_follow;
                                }
                            })
                            .child(
                                text(if fi.auto_follow {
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

    let is_diff = matches!(fi.tab, FileViewTab::SplitDiff | FileViewTab::UnifiedDiff)
        && fi
            .data
            .as_ref()
            .and_then(|d| d.unified_diff.as_ref())
            .is_some();
    let body = if is_diff {
        // DiffView virtualizes and per-row-memoizes internally via DiffState::rev; an outer
        // memo would block interactive hunk expansion and line selection.
        build_file_body(s, fi, kit, pal)
    } else {
        let body_ver = (
            fi.host_id.as_str(),
            fi.path.as_str(),
            fi.diff_base as u8,
            fi.tab as u8,
            fi.loading,
            fi.error.as_deref(),
            fi.data.as_ref().map(|d| {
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
            docked,
        );
        rune::memo("file-inspector-body", body_ver, || {
            build_file_body(s, fi, kit, pal).mount_whole()
        })
    };
    let rad = if docked { 0.0 } else { pal.radii.panel };

    let mut card = col().key(format!("inspector-card-{}", fi.matched_id));
    card = if docked {
        card.w_full().h_full().min_w(0.0).min_h(0.0)
    } else {
        card.w(width).h(height)
    };
    card = card.on_press(|_: &mut AppState| {}).child(header);
    if let Some(sb) = signal_banner {
        card = card.child(sb);
    }
    if let Some(banner) = update_banner {
        card = card.child(banner);
    }
    card = card.child(body);

    let mut card = if docked {
        card.fill(pal.surface)
    } else {
        glass_panel(card, pal, rad).clip_rounded(rad)
    };

    if !docked {
        card = card
            .matched(fi.matched_id.clone())
            .matched_motion(motion::MORPH)
            .matched_crop_centered();
    }
    card
}
