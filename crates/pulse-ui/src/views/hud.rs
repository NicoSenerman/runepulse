use rune::tok::motion;
use rune::{Color, El, col, el, row, text};

use crate::hosts::WorkerCmd;
use crate::state::selectors::compute_host_summary;
use crate::state::{AppState, HostConnStatus, SelectedHost, StageFilter, ViewMode, now_ms};
use crate::theme::{Palette, TYPE_HUD, TYPE_HUD_BOLD, TYPE_MICRO, TYPE_MONO};
use crate::widgets::{hairline, seg_btn, status_dot};

pub fn build_hud(s: &AppState, pal: &Palette, effective_vp: [f32; 2]) -> El {
    let vp = crate::state::ViewportProfile::from_size(effective_vp);
    let compact = vp.compact_hud;
    let now = now_ms();

    let brand = row()
        .key("hud-brand")
        .items_center()
        .gap(7.0)
        .child(status_dot(7.0, pal.accent))
        .child(text("RUNEPULSE").font(TYPE_MICRO).color(pal.fg_dim));

    let mut host_tabs = row().key("hud-host-tabs").gap(2.0).items_center();

    for (idx, h) in s.hosts.iter().enumerate() {
        let selected = s.selected_host == SelectedHost::One(idx);
        let summary = compute_host_summary(s, h, now);
        let dot_col = pal.host_status_color(
            h.status,
            summary.blocked,
            summary.edits,
            summary.active_agents,
        );
        let hid = h.config.id.clone();
        let offline = h.status == HostConnStatus::Offline;

        let mut tab_content = row()
            .items_center()
            .gap(6.0)
            .px(if compact { 9.0 } else { 12.0 })
            .py(6.0)
            .radius(pal.radii.control)
            .fill(if selected {
                pal.tint(pal.accent, if pal.dark { 0.14 } else { 0.12 })
            } else {
                Color::TRANSPARENT
            })
            .hover_fill(pal.tint(pal.surface_alt, 0.85))
            .press_scale(0.97)
            .motion(motion::SNAP)
            .child(status_dot(6.0, dot_col))
            .child(
                text(&h.config.label)
                    .font(if selected { TYPE_HUD_BOLD } else { TYPE_HUD })
                    .color(if selected {
                        pal.fg
                    } else if offline {
                        pal.muted
                    } else {
                        pal.fg_dim
                    }),
            );

        if summary.edits > 0 {
            tab_content = tab_content.child(
                text(format!("{}", summary.edits))
                    .font(TYPE_MONO)
                    .color(if selected { pal.fg_dim } else { pal.muted }),
            );
        } else if summary.active_agents > 0 {
            tab_content = tab_content.child(
                text(format!("{}", summary.active_agents))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
        }

        if summary.blocked > 0 {
            tab_content = tab_content.child(
                row()
                    .px(5.0)
                    .py(1.0)
                    .radius(pal.radii.micro)
                    .fill(pal.tint(pal.blocked_yellow, 0.18))
                    .child(
                        text(format!("!{}", summary.blocked))
                            .font(TYPE_MONO)
                            .color(pal.blocked_yellow),
                    ),
            );
        }

        let underline = if selected {
            el().w(22.0)
                .h(2.0)
                .radius(1.0)
                .fill(if summary.blocked > 0 {
                    pal.blocked_yellow
                } else {
                    pal.accent
                })
                .matched("hud-host-underline")
                .matched_in_place()
                .matched_motion(motion::SNAP)
        } else {
            el().w(0.0).h(2.0)
        };

        let tab = col()
            .key(format!("host-pill-{}", h.config.id))
            .items_center()
            .on_press(move |st: &mut AppState| {
                st.select_host_index(idx);
                if offline {
                    st.send_cmd(WorkerCmd::RetryHost {
                        host_id: hid.clone(),
                    });
                }
            })
            .child(tab_content)
            .child(underline);

        host_tabs = host_tabs.child(tab);
    }

    let all_selected = s.selected_host == SelectedHost::All;
    let total_blocked: usize = s.hosts.iter().map(|h| h.blocked_or_error_count()).sum();
    let mut all_row = row()
        .items_center()
        .gap(5.0)
        .px(if compact { 9.0 } else { 12.0 })
        .py(6.0)
        .radius(pal.radii.control)
        .fill(if all_selected {
            pal.tint(pal.accent, if pal.dark { 0.14 } else { 0.12 })
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(pal.tint(pal.surface_alt, 0.85))
        .press_scale(0.97)
        .motion(motion::SNAP)
        .child(
            text("All")
                .font(if all_selected {
                    TYPE_HUD_BOLD
                } else {
                    TYPE_HUD
                })
                .color(if all_selected { pal.fg } else { pal.muted }),
        );
    if total_blocked > 0 {
        all_row = all_row.child(
            text(format!("!{total_blocked}"))
                .font(TYPE_MONO)
                .color(pal.blocked_yellow),
        );
    }

    let all_underline = if all_selected {
        el().w(18.0)
            .h(2.0)
            .radius(1.0)
            .fill(pal.accent)
            .matched("hud-host-underline")
            .matched_in_place()
            .matched_motion(motion::SNAP)
    } else {
        el().w(0.0).h(2.0)
    };

    host_tabs = host_tabs.child(
        col()
            .key("host-pill-all")
            .items_center()
            .on_press(|st: &mut AppState| st.select_all_hosts())
            .child(all_row)
            .child(all_underline),
    );

    let mode_seg_group = row()
        .key("hud-mode")
        .items_center()
        .gap(2.0)
        .padding(3.0)
        .radius(pal.radii.card)
        .fill(pal.surface_alt)
        .border(1.0, pal.panel_outline)
        .child(seg_btn(
            "mode-constellation",
            "Orbit",
            s.view_mode == ViewMode::Constellation,
            pal.fg,
            false,
            pal,
            |st| st.view_mode = ViewMode::Constellation,
        ))
        .child(seg_btn(
            "mode-agents",
            "Agents",
            s.view_mode == ViewMode::Agents,
            pal.fg,
            false,
            pal,
            |st| st.view_mode = ViewMode::Agents,
        ));

    let filter_seg_group = row()
        .key("hud-filter")
        .items_center()
        .gap(2.0)
        .padding(3.0)
        .radius(pal.radii.card)
        .fill(pal.surface_alt)
        .border(1.0, pal.panel_outline)
        .child(seg_btn(
            "flt-all",
            "All",
            s.filter == StageFilter::All,
            pal.fg,
            false,
            pal,
            |st| st.filter = StageFilter::All,
        ))
        .child(seg_btn(
            "flt-edits",
            "Edits",
            s.filter == StageFilter::EditsOnly,
            pal.edit_amber,
            true,
            pal,
            |st| st.filter = StageFilter::EditsOnly,
        ))
        .child(seg_btn(
            "flt-large",
            "400L+",
            s.filter == StageFilter::LargeFiles,
            pal.delete_coral,
            true,
            pal,
            |st| st.filter = StageFilter::LargeFiles,
        ));

    let live_col = if s.frozen {
        pal.blocked_yellow
    } else {
        pal.create_green
    };
    let freeze_btn = row()
        .key("hud-freeze")
        .items_center()
        .gap(5.0)
        .px(9.0)
        .py(5.0)
        .radius(pal.radii.control)
        .fill(if s.frozen {
            pal.tint(pal.blocked_yellow, 0.14)
        } else {
            pal.surface_alt
        })
        .border(
            1.0,
            if s.frozen {
                pal.tint(pal.blocked_yellow, 0.42)
            } else {
                pal.panel_outline
            },
        )
        .hover_fill(pal.surface_elevated)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(|st: &mut AppState| st.toggle_freeze())
        .child(status_dot(6.0, live_col))
        .child(
            text(if s.frozen { "FROZEN" } else { "LIVE" })
                .font(TYPE_MICRO)
                .color(live_col),
        );

    let variant_btn = row()
        .key("hud-variant")
        .items_center()
        .gap(5.0)
        .px(8.0)
        .py(5.0)
        .radius(pal.radii.control)
        .fill(pal.surface_alt)
        .border(1.0, pal.panel_outline)
        .hover_fill(pal.surface_elevated)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_press(|st: &mut AppState| st.cycle_theme_variant())
        .child(status_dot(5.5, pal.accent))
        .child(
            text(pal.variant.short_label())
                .font(TYPE_MONO)
                .color(pal.fg_dim),
        );

    let theme_btn = row()
        .key("hud-theme")
        .items_center()
        .px(9.0)
        .py(5.0)
        .radius(pal.radii.control)
        .fill(pal.surface_alt)
        .border(1.0, pal.panel_outline)
        .hover_fill(pal.surface_elevated)
        .press_scale(0.95)
        .motion(motion::SNAP)
        .on_press(|st: &mut AppState| st.toggle_theme_mode())
        .child(
            text(if s.theme.dark { "☾" } else { "☀" })
                .font(TYPE_HUD)
                .color(pal.accent),
        );

    if vp.two_row_hud {
        return col()
            .key("top-hud-two-row")
            .w_full()
            .fill(pal.bg)
            .child(
                row()
                    .key("hud-row-1")
                    .w_full()
                    .h(42.0)
                    .items_center()
                    .px(12.0)
                    .gap(8.0)
                    .child(host_tabs)
                    .child(el().key("hud-spacer-1").grow(1.0))
                    .child(freeze_btn)
                    .child(variant_btn)
                    .child(theme_btn),
            )
            .child(hairline(pal).key("hud-line-1"))
            .child(
                row()
                    .key("hud-row-2")
                    .w_full()
                    .h(38.0)
                    .items_center()
                    .px(12.0)
                    .gap(8.0)
                    .fill(pal.surface_alt)
                    .child(mode_seg_group)
                    .child(el().key("hud-spacer-2").grow(1.0))
                    .child(filter_seg_group),
            )
            .child(hairline(pal).key("hud-line-2"));
    }

    let mut left = row()
        .key("hud-left")
        .items_center()
        .gap(if compact { 6.0 } else { 10.0 });
    if !compact {
        left = left.child(brand).child(
            el().key("hud-divider")
                .w(1.0)
                .h(16.0)
                .fill(pal.panel_outline),
        );
    }
    left = left.child(host_tabs);

    let right = row()
        .key("hud-right")
        .gap(if compact { 6.0 } else { 8.0 })
        .items_center()
        .child(mode_seg_group)
        .child(filter_seg_group)
        .child(freeze_btn)
        .child(variant_btn)
        .child(theme_btn);

    col()
        .key("top-hud-one-row")
        .w_full()
        .fill(pal.bg)
        .child(
            row()
                .key("hud-row-main")
                .w_full()
                .h(46.0)
                .items_center()
                .px(if compact { 12.0 } else { 16.0 })
                .gap(if compact { 8.0 } else { 12.0 })
                .child(left)
                .child(el().key("hud-spacer-main").grow(1.0))
                .child(right),
        )
        .child(hairline(pal).key("hud-line-main"))
}
