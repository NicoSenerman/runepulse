use rune::tok::motion;
use rune::{Color, El, col, el, row, text};

use crate::format::{
    action_short_label, format_compact_age, format_compact_count, format_lines_compact,
    format_relative_age, middle_truncate,
};
use crate::orbit::metrics::{action_heat_rgb, compute_heat, is_contested};
use crate::state::selectors::{
    compute_away_summary, compute_stage_summary, hovered_file_node, latest_timeline_event,
};
use crate::state::{AppState, ViewportProfile, now_ms};
use crate::theme::{Palette, TYPE_MONO, TYPE_MONO_NUM, rgb_to_color};
use crate::widgets::{hairline, legend_dot, status_dot};

pub fn build_bottom_bar(s: &AppState, pal: &Palette, effective_vp: [f32; 2]) -> El {
    let now = now_ms();
    let vp = ViewportProfile::from_size(effective_vp);
    let summary = compute_stage_summary(s, now);

    let right_chrome_px = if vp.show_bottom_legend { 460.0 } else { 230.0 };
    let avail_center_chars = ((vp.width - right_chrome_px) / 7.2)
        .floor()
        .clamp(22.0, 92.0) as usize;

    let center_content = if let Some((hid, f)) = hovered_file_node(s) {
        let hm = compute_heat(f, now);
        let hcol = rgb_to_color(action_heat_rgb(f, hm.heat, pal));
        let agent = middle_truncate(f.last_agent_label.as_deref().unwrap_or("fs"), 16);
        let age = format_relative_age(f.last_touched_ms, now);
        let lc = f
            .line_count
            .filter(|&n| n > 0)
            .map(|n| format!(" · {}", format_lines_compact(n)))
            .unwrap_or_default();
        let diff = if f.lines_added > 0 || f.lines_removed > 0 {
            format!(" · +{} -{}", f.lines_added, f.lines_removed)
        } else {
            String::new()
        };
        let extra_smell = if is_contested(f) {
            format!(" · ⚡ {} agents", f.active_mutators.len())
        } else if f.thrash_score >= 50 {
            format!(" · thrash ×{} (3m)", f.recent_mutations_3m)
        } else if let Some(cl) = f.clones.first() {
            let peer =
                middle_truncate(cl.peer_path.rsplit('/').next().unwrap_or(&cl.peer_path), 20);
            if cl.shared_lines > 0 {
                format!(
                    " · clone {}L w/ {peer} (L{}↔L{})",
                    cl.shared_lines, cl.line_start, cl.peer_line_start
                )
            } else {
                format!(" · twin of {peer}")
            }
        } else {
            String::new()
        };
        let rel_cap = avail_center_chars.saturating_sub(34).clamp(16, 48);
        let rel_fit = middle_truncate(&f.rel_path, rel_cap);
        let mut r = row()
            .items_center()
            .gap(8.0)
            .grow(1.0)
            .min_w(0.0)
            .clip_x()
            .child(status_dot(7.0, hcol))
            .child(
                text(format!(
                    "[{hid}] {rel_fit}{lc} · {agent} {} {age} · ×{}{diff}",
                    action_short_label(f.last_action),
                    format_compact_count(f.touch_count),
                ))
                .font(TYPE_MONO)
                .color(pal.fg),
            );
        if !extra_smell.is_empty() {
            r = r.child(text(extra_smell).font(TYPE_MONO_NUM).color(
                if !f.clones.is_empty() && !is_contested(f) && f.thrash_score < 50 {
                    pal.search_violet
                } else {
                    pal.delete_coral
                },
            ));
        }
        r
    } else if let Some(away) = compute_away_summary(s, now) {
        row()
            .items_center()
            .gap(8.0)
            .grow(1.0)
            .min_w(0.0)
            .clip_x()
            .child(status_dot(6.0, pal.accent))
            .child(text(away.format_inline()).font(TYPE_MONO).color(pal.fg_dim))
            .child(
                row()
                    .key("away-spotlight-btn")
                    .px(7.0)
                    .py(1.5)
                    .radius(pal.radii.control)
                    .fill(if s.spotlight_away {
                        pal.tint(pal.accent, 0.22)
                    } else {
                        pal.surface_alt
                    })
                    .border(1.0, pal.tint(pal.accent, 0.45))
                    .hover_fill(pal.surface_elevated)
                    .on_press(|st: &mut AppState| st.toggle_away_spotlight())
                    .child(
                        text(if s.spotlight_away {
                            "Spotlight ON (W)"
                        } else {
                            "Spotlight (W)"
                        })
                        .font(TYPE_MONO)
                        .color(pal.accent),
                    ),
            )
            .child(
                row()
                    .key("away-dismiss-btn")
                    .px(5.0)
                    .py(1.5)
                    .radius(pal.radii.control)
                    .hover_fill(pal.surface_alt)
                    .on_press(|st: &mut AppState| st.mark_caught_up())
                    .child(text("×").font(TYPE_MONO).color(pal.muted)),
            )
    } else if let Some((host_label, ev)) = latest_timeline_event(s) {
        let act_col = pal.action_color(ev.action);
        let age = format_compact_age(ev.ts_ms, now);
        let summary_fit = middle_truncate(
            &ev.summary,
            avail_center_chars.saturating_sub(14).clamp(18, 72),
        );
        row()
            .items_center()
            .gap(8.0)
            .grow(1.0)
            .min_w(0.0)
            .clip_x()
            .child(status_dot(6.0, act_col))
            .child(
                text(format!("{host_label} · {summary_fit} · {age}"))
                    .font(TYPE_MONO)
                    .color(pal.fg_dim),
            )
    } else {
        row().items_center().grow(1.0).min_w(0.0).clip_x().child(
            text("Click any orb to inspect · click repo crest to focus")
                .font(TYPE_MONO)
                .color(pal.muted),
        )
    };

    let mut stats_row = row().items_center().gap(10.0);
    if summary.edits > 0 || summary.reads > 0 {
        stats_row = stats_row.child(
            text(format!("{} edited · {} read", summary.edits, summary.reads))
                .font(TYPE_MONO)
                .color(pal.fg_dim),
        );
    }
    if summary.bloated > 0 {
        stats_row = stats_row.child(
            text(format!("▲ {} >400L", summary.bloated))
                .font(TYPE_MONO_NUM)
                .color(pal.edit_amber),
        );
    }

    let mut legend = row()
        .items_center()
        .gap(if vp.compact_legend { 7.0 } else { 9.0 })
        .child(legend_dot(pal.edit_amber, "Edit", pal))
        .child(legend_dot(pal.create_green, "New", pal))
        .child(legend_dot(pal.read_cyan, "Read", pal))
        .child(text("◎ 400L+").font(TYPE_MONO).color(pal.edit_amber));
    if !vp.compact_legend {
        legend = legend.child(text("◎ 800L+").font(TYPE_MONO).color(pal.delete_coral));
    }

    let help_btn = row()
        .key("hud-help-btn")
        .items_center()
        .px(7.0)
        .py(2.0)
        .radius(pal.radii.control)
        .fill(if s.help_open {
            pal.surface_elevated
        } else {
            Color::TRANSPARENT
        })
        .border(1.0, pal.panel_outline)
        .hover_fill(pal.surface_alt)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(|st: &mut AppState| st.help_open = !st.help_open)
        .child(text("? Guide").font(TYPE_MONO).color(pal.fg_dim));

    let mut bar = row()
        .w_full()
        .h(32.0)
        .items_center()
        .px(if vp.is_portrait() { 12.0 } else { 16.0 })
        .gap(if vp.is_portrait() { 8.0 } else { 12.0 })
        .child(center_content)
        .child(stats_row);

    if vp.show_bottom_legend {
        bar = bar
            .child(el().w(1.0).h(12.0).fill(pal.panel_outline))
            .child(legend);
    }
    bar = bar.child(help_btn);

    col()
        .key("bottom-bar")
        .w_full()
        .fill(pal.bg)
        .child(hairline(pal))
        .child(bar)
}
