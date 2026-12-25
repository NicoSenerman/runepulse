use pulse_protocol::{AgentInfo, FileNode};
use rune::tok::motion;
use rune::{Color, El, Tx, col, el, row, text};

use crate::format::{file_matched_id, format_compact_age, format_lines_compact, middle_truncate};
use crate::state::selectors::QuietRepoSummary;
use crate::state::{AppState, HostRuntime, StageFilter};
use crate::theme::{Palette, TYPE_HUD, TYPE_MICRO, TYPE_MONO, TYPE_REPO};
use crate::views::agent_chip::build_agent_chip;
use crate::views::stage::StageRenderCtx;
use crate::widgets::status_dot;

#[derive(Clone, Copy)]
pub(super) struct QuietDockBudget {
    pub max_dock_repos: usize,
    pub max_dock_reads: usize,
    pub bottom_dock_h: f32,
}

pub(super) fn compute_quiet_dock_budget(
    stage_w: f32,
    in_all_zone: bool,
    quiet_repos_len: usize,
    quiet_reads_len: usize,
) -> QuietDockBudget {
    let dock_inner_w = (stage_w - if in_all_zone { 36.0 } else { 64.0 }).max(260.0);
    let max_dock_repos = if quiet_repos_len == 0 {
        0
    } else {
        ((dock_inner_w / 195.0).floor() as usize).clamp(2, 10)
    };
    let max_dock_reads = if quiet_reads_len == 0 {
        0
    } else if quiet_repos_len == 0 {
        ((dock_inner_w / 260.0).floor() as usize).clamp(2, 10)
    } else {
        ((dock_inner_w / 270.0).floor() as usize).clamp(1, 5)
    };
    let est_dock_w = 80.0
        + quiet_repos_len.min(max_dock_repos) as f32 * 188.0
        + quiet_reads_len.min(max_dock_reads) as f32 * 252.0
        + if quiet_repos_len > 0 && quiet_reads_len > 0 {
            72.0
        } else {
            0.0
        };
    let est_dock_rows = if quiet_repos_len == 0 && quiet_reads_len == 0 {
        0
    } else if est_dock_w > dock_inner_w {
        2
    } else {
        1
    };
    let bottom_dock_h = match est_dock_rows {
        0 => 0.0,
        1 => 56.0,
        _ => 92.0,
    };
    QuietDockBudget {
        max_dock_repos,
        max_dock_reads,
        bottom_dock_h,
    }
}

pub(super) fn build_empty_filter_state(stage_h: f32, pal: &Palette) -> El {
    el().w_full().h(stage_h.max(320.0)).center().child(
        col()
            .items_center()
            .gap(10.0)
            .child(
                text("No files match the current filter")
                    .font(TYPE_REPO)
                    .color(pal.muted),
            )
            .child(
                row()
                    .px(10.0)
                    .py(5.0)
                    .radius(pal.radii.control)
                    .fill(pal.surface)
                    .border(1.0, pal.border)
                    .hover_fill(pal.surface_alt)
                    .on_press(|st: &mut AppState, tx: &mut Tx| {
                        st.clear_focused_repo(tx);
                        st.filter = StageFilter::All;
                    })
                    .child(text("Reset View").font(TYPE_HUD).color(pal.fg_dim)),
            ),
    )
}

pub(super) fn build_top_strip(
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    focused_root: Option<&str>,
    unattached_agents: &[&AgentInfo],
) -> El {
    let pal = ctx.pal;
    let host_id = &h.config.id;
    let mut strip = row()
        .key(format!("stage-strip-{host_id}"))
        .w_full()
        .items_center()
        .gap(10.0)
        .px(if ctx.in_all_zone { 4.0 } else { 18.0 })
        .pt(10.0)
        .flex_wrap();
    if let Some(fr) = focused_root {
        let rname = fr.rsplit('/').next().unwrap_or(fr);
        strip = strip
            .child(
                row()
                    .key("focused-repo-bar")
                    .px(10.0)
                    .py(5.0)
                    .radius(pal.radii.control)
                    .fill(pal.surface)
                    .border(1.0, pal.border)
                    .hover_fill(pal.surface_alt)
                    .press_scale(0.97)
                    .motion(motion::SNAP)
                    .on_press(|st: &mut AppState, tx: &mut Tx| st.clear_focused_repo(tx))
                    .child(text("← All orbits (Esc)").font(TYPE_HUD).color(pal.fg_dim)),
            )
            .child(
                text(format!("FOCUSED · {rname}"))
                    .font(TYPE_MICRO)
                    .color(pal.accent),
            );
    }
    if !unattached_agents.is_empty() {
        strip = strip.child(text("OTHER AGENTS").font(TYPE_MICRO).color(pal.muted));
    }
    for &a in unattached_agents.iter().take(6) {
        strip = strip.child(build_agent_chip(ctx.s, h, a, pal, true));
    }
    strip
}

pub(super) fn build_zoom_controls(pal: &Palette, scale_pct: i32, dirty: bool) -> El {
    let mut bar = row()
        .key("zoom-controls")
        .items_center()
        .gap(4.0)
        .px(6.0)
        .py(3.0)
        .radius(pal.radii.pill)
        .fill(pal.tint(pal.bg, if pal.dark { 0.88 } else { 0.94 }))
        .border(1.0, pal.panel_outline)
        .child(
            row()
                .key("zoom-out-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.zoom_active_by(0.8, tx))
                .child(text("−").font(TYPE_MONO).color(pal.fg_dim)),
        )
        .child(
            text(format!("{scale_pct}%"))
                .font(TYPE_MONO)
                .color(if dirty { pal.accent } else { pal.muted }),
        )
        .child(
            row()
                .key("zoom-in-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.zoom_active_by(1.25, tx))
                .child(text("+").font(TYPE_MONO).color(pal.fg_dim)),
        )
        .child(
            row()
                .key("zoom-fit-btn")
                .px(6.0)
                .py(2.0)
                .radius(pal.radii.control)
                .hover_fill(pal.surface_elevated)
                .on_press(|st: &mut AppState, tx: &mut Tx| st.reset_active_zoom(tx))
                .child(
                    text("Fit")
                        .font(TYPE_MONO)
                        .color(if dirty { pal.fg } else { pal.muted }),
                ),
        );
    if pal.radii.pill > 0.0 {
        bar = bar.continuous_corners();
    }
    bar
}

pub(super) fn build_quiet_dock<'a>(
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    quiet_repos: &[QuietRepoSummary<'a>],
    mut quiet_read_files: Vec<(&'a str, &'a FileNode)>,
    budget: QuietDockBudget,
) -> El {
    let pal = ctx.pal;
    let host_id = &h.config.id;
    quiet_read_files.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.filename.cmp(&b.1.filename)));
    let dock_label = if !quiet_repos.is_empty() {
        "QUIET REPOS"
    } else {
        "QUIET READS"
    };
    let mut qrow = row()
        .key(format!("quiet-reads-{host_id}"))
        .w_full()
        .items_center()
        .gap(8.0)
        .flex_wrap()
        .px(14.0)
        .py(8.0)
        .radius(pal.radii.panel)
        .fill(pal.tint(pal.surface, if pal.dark { 0.72 } else { 0.86 }))
        .border(1.0, pal.panel_outline)
        .child(text(dock_label).font(TYPE_MICRO).color(pal.muted));
    for qr in quiet_repos.iter().take(budget.max_dock_repos) {
        let hid = host_id.clone();
        let root = qr.root.to_string();
        let age = format_compact_age(qr.last_touched_ms, ctx.now);
        let count_txt = if qr.edits > 0 {
            format!("{}e", qr.edits)
        } else {
            format!("{}r", qr.reads)
        };
        let dot_col = if qr.edits > 0 {
            pal.tint(pal.edit_amber, 0.72)
        } else {
            pal.tint(pal.read_cyan, 0.72)
        };
        let mut chip = row()
            .key(format!("qrepo-{hid}-{root}"))
            .items_center()
            .gap(5.5)
            .px(8.0)
            .py(3.0)
            .radius(pal.radii.control)
            .fill(pal.tint(pal.surface_alt, if pal.dark { 0.50 } else { 0.65 }))
            .border(1.0, pal.border_subtle)
            .hover_fill(pal.surface_elevated)
            .press_scale(0.98)
            .motion(motion::SNAP)
            .on_press(move |st: &mut AppState, tx: &mut Tx| {
                st.focus_repo(hid.clone(), root.clone(), tx);
            })
            .child(status_dot(5.0, dot_col))
            .child(
                text(middle_truncate(qr.repo_name, 16))
                    .font(TYPE_MONO)
                    .color(pal.fg_dim),
            )
            .child(text(count_txt).font(TYPE_MONO).color(pal.muted));
        if qr.bloated > 0 {
            chip = chip.child(
                text(format!("▲{}", qr.bloated))
                    .font(TYPE_MONO)
                    .color(pal.bloat_color(qr.max_bloated_lines)),
            );
        }
        chip = chip
            .child(text(format!("· {age}")).font(TYPE_MONO).color(pal.muted))
            .child(text("↗").font(TYPE_MICRO).color(pal.muted));
        qrow = qrow.child(chip);
    }
    if quiet_repos.len() > budget.max_dock_repos {
        qrow = qrow.child(
            text(format!(
                "+{} repos",
                quiet_repos.len() - budget.max_dock_repos
            ))
            .font(TYPE_MONO)
            .color(pal.muted),
        );
    }
    if !quiet_repos.is_empty() && !quiet_read_files.is_empty() {
        qrow = qrow
            .child(el().w(1.0).h(14.0).fill(pal.panel_outline))
            .child(text("READS").font(TYPE_MICRO).color(pal.muted));
    }
    let total_qr = quiet_read_files.len();
    for (rname, f) in quiet_read_files.into_iter().take(budget.max_dock_reads) {
        let hid = host_id.clone();
        let path = f.path.clone();
        let mid = file_matched_id(&hid, &path);
        let age = format_compact_age(f.last_touched_ms, ctx.now);
        let meta = match f.line_count.filter(|&n| n > 0) {
            Some(n) => format!("{} · {age}", format_lines_compact(n)),
            None => age,
        };
        qrow = qrow.child(
            row()
                .key(format!("qr-{hid}-{path}"))
                .items_center()
                .gap(6.0)
                .px(8.0)
                .py(3.0)
                .radius(pal.radii.control)
                .fill(Color::TRANSPARENT)
                .hover_fill(pal.tint(pal.read_cyan, 0.12))
                .press_scale(0.98)
                .motion(motion::SNAP)
                .on_press(move |st: &mut AppState, tx: &mut Tx| {
                    st.touch_interaction();
                    st.open_file_inspector(hid.clone(), path.clone(), mid.clone(), tx);
                })
                .child(status_dot(5.0, pal.tint(pal.read_cyan, 0.76)))
                .child(
                    text(middle_truncate(rname, 14))
                        .font(TYPE_MONO)
                        .color(pal.muted),
                )
                .child(
                    text(middle_truncate(&f.filename, 24))
                        .font(TYPE_MONO)
                        .color(pal.fg_dim),
                )
                .child(text(meta).font(TYPE_MONO).color(pal.muted)),
        );
    }
    if total_qr > budget.max_dock_reads {
        qrow = qrow.child(
            text(format!("+{} reads", total_qr - budget.max_dock_reads))
                .font(TYPE_MONO)
                .color(pal.muted),
        );
    }
    col()
        .key(format!("qr-wrap-{host_id}"))
        .w_full()
        .px(if ctx.in_all_zone { 4.0 } else { 18.0 })
        .pb(10.0)
        .child(qrow)
}
