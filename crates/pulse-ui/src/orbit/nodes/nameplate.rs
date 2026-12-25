use std::sync::Arc;

use pulse_protocol::{FileNode, PulseAction};
use rune::tok::motion;
use rune::{Cursor, Drag, El, Spring, Transition, Tx, col, el, row, text};

use crate::format::{
    compact_folder_hint, file_matched_id, format_compact_age, format_compact_count,
    format_lines_compact,
};
use crate::orbit::layout::{LabelTier, PlacedOrb};
use crate::orbit::metrics::{
    BLOAT_HIGH_LINES, BLOAT_WARN_LINES, action_heat_rgb, compute_heat, crossed_threshold,
    effective_display_action, is_bloated_alarm, is_contested, session_line_delta,
};
use crate::orbit::orb_drag::{OrbDragFeel, WellPhysicsModel, apply_orb_drag};
use crate::orbit::well::BEACON_TILT_SPRING;
use crate::state::AppState;
use crate::state::selectors::{is_file_dimmed, is_file_hovered, is_milestone_spotlight_file};
use crate::theme::{TYPE_FILE, TYPE_FILE_COOL, TYPE_MONO, TYPE_MONO_NUM, rgb_to_color};
use crate::views::stage::StageRenderCtx;
use crate::widgets::{micro_tag, status_dot};

pub struct NameplateSpec<'a> {
    pub ctx: StageRenderCtx<'a>,
    pub host_id: &'a str,
    pub file: &'a FileNode,
    pub orb: &'a PlacedOrb,
    pub display_label: &'a str,
    pub promoted: bool,
    pub orb_feel: OrbDragFeel,
    pub drag_ctx: Option<(Arc<WellPhysicsModel>, usize)>,
    pub z_lift: i16,
}

pub fn build_equatorial_nameplate(spec: NameplateSpec<'_>) -> El {
    let NameplateSpec {
        ctx,
        host_id,
        file,
        orb,
        display_label,
        promoted,
        orb_feel,
        drag_ctx,
        z_lift,
    } = spec;
    let pal = ctx.pal;
    let matched_id = file_matched_id(host_id, &file.path);
    let is_inspected = ctx.inspected_id == Some(matched_id.as_str());
    let hm = compute_heat(file, ctx.now);
    let tint_col = rgb_to_color(action_heat_rgb(file, hm.heat, pal));
    let eff_act = effective_display_action(file);

    let dimmed = is_file_dimmed(ctx.s, host_id, file)
        || (ctx.s.spotlight_away && !is_milestone_spotlight_file(ctx.s, host_id, file));
    let is_hovered = is_file_hovered(ctx.s, host_id, &file.path);
    let is_hovered_clone_peer = !is_hovered
        && ctx.s.hovered_file.as_ref().is_some_and(|(hid, hp)| {
            hid == host_id && file.clones.iter().any(|c| c.peer_path == *hp)
        });
    let is_live = hm.freshness > 0.01;
    let show_subline =
        orb.is_mutation && (orb.label_tier == LabelTier::Full || promoted || is_hovered);
    let contested = is_contested(file);
    let crossed = crossed_threshold(file);
    let session_delta = session_line_delta(file);

    let mut row1 = row().items_center().gap(6.0);
    row1 = row1.child(status_dot(
        5.5,
        if is_live {
            tint_col
        } else {
            pal.tint(tint_col, 0.72)
        },
    ));
    row1 = row1.child(
        text(display_label)
            .font(if !orb.is_mutation {
                TYPE_MONO
            } else if hm.heat >= 0.42 || is_hovered {
                TYPE_FILE
            } else {
                TYPE_FILE_COOL
            })
            .color(if orb.is_mutation { pal.fg } else { pal.fg_dim }),
    );
    if file.redacted {
        row1 = row1.child(text("🔒").font(TYPE_MONO).color(pal.blocked_yellow));
    } else if eff_act == PulseAction::Create {
        row1 = row1.child(micro_tag("NEW", pal.create_green, pal));
    } else if eff_act == PulseAction::Delete {
        row1 = row1.child(micro_tag("DEL", pal.delete_coral, pal));
    }

    let sig = &file.signals;
    let has_critical_alarm = sig.secret_leak_line.is_some()
        || contested
        || sig.test_skips_added > 0
        || sig.test_assertions_dropped > 0
        || sig.gutted_pct > 0
        || sig.stub_count > 0;
    if sig.secret_leak_line.is_some() {
        row1 = row1.child(micro_tag("KEY!", pal.delete_coral, pal));
    } else if contested {
        row1 = row1.child(micro_tag("⚡2", pal.delete_coral, pal));
    } else if sig.test_skips_added > 0 {
        row1 = row1.child(micro_tag("SKIP", pal.delete_coral, pal));
    } else if sig.test_assertions_dropped > 0 {
        row1 = row1.child(micro_tag("−TST", pal.delete_coral, pal));
    } else if sig.stub_count > 0 {
        row1 = row1.child(micro_tag("STUB", pal.delete_coral, pal));
    } else if sig.gutted_pct > 0 {
        row1 = row1.child(micro_tag("GUT", pal.delete_coral, pal));
    } else if sig.escape_delta > 0 {
        row1 = row1.child(micro_tag("ESC", pal.blocked_yellow, pal));
    } else if !file.clones.is_empty() {
        row1 = row1.child(micro_tag("≈", pal.search_violet, pal));
    }

    if let Some(lc) = file.line_count
        && lc > 0
    {
        let bloated_alarm = is_bloated_alarm(file);
        let lc_txt = if crossed.is_some() {
            format!("↑ {}", format_lines_compact(lc))
        } else if bloated_alarm && lc >= BLOAT_HIGH_LINES {
            format!("▲ {}", format_lines_compact(lc))
        } else {
            format_lines_compact(lc)
        };
        row1 = row1.child(
            text(lc_txt)
                .font(if bloated_alarm && lc >= BLOAT_WARN_LINES {
                    TYPE_MONO_NUM
                } else {
                    TYPE_MONO
                })
                .color(if bloated_alarm {
                    pal.bloat_color(lc)
                } else {
                    pal.muted
                }),
        );
        if eff_act != PulseAction::Create
            && let Some(d) = session_delta
            && d.abs() >= 30
        {
            let d_col = if d > 0 {
                pal.edit_amber
            } else if sig.gutted_pct > 0 {
                pal.delete_coral
            } else {
                pal.create_green
            };
            let d_txt = if d > 0 {
                format!("(+{d})")
            } else {
                format!("({d})")
            };
            row1 = row1.child(text(d_txt).font(TYPE_MONO).color(d_col));
        }
    } else if file.deleted
        && let Some(d) = session_delta
        && d < 0
    {
        row1 = row1.child(
            text(format!("({d}L)"))
                .font(TYPE_MONO)
                .color(pal.create_green),
        );
    }

    let mut plate_inner = col()
        .px(if orb.is_mutation { 9.0 } else { 7.5 })
        .py(if show_subline { 4.5 } else { 3.0 })
        .gap(2.0)
        .child(row1);

    if show_subline {
        let mut row2 = row().items_center().gap(6.0);
        if !file.folder.is_empty() && !display_label.contains('/') {
            row2 = row2.child(
                text(compact_folder_hint(&file.folder))
                    .font(TYPE_MONO)
                    .color(pal.muted),
            );
        }
        if file.lines_added > 0 {
            row2 = row2.child(
                text(format!("+{}", file.lines_added))
                    .font(TYPE_MONO)
                    .color(pal.create_green),
            );
        }
        if file.lines_removed > 0 {
            row2 = row2.child(
                text(format!("-{}", file.lines_removed))
                    .font(TYPE_MONO)
                    .color(pal.delete_coral),
            );
        }
        if file.touch_count > 1 || sig.oscillating {
            let churn_col = if sig.oscillating || file.touch_count >= 5 {
                pal.blocked_yellow
            } else {
                pal.fg_dim
            };
            let txt = if sig.oscillating {
                format!("↺ ×{}", format_compact_count(file.touch_count))
            } else {
                format!("×{}", format_compact_count(file.touch_count))
            };
            row2 = row2.child(text(txt).font(TYPE_MONO).color(churn_col));
        }
        row2 = row2.child(
            text(format_compact_age(file.last_touched_ms, ctx.now))
                .font(TYPE_MONO)
                .color(if is_live { tint_col } else { pal.muted }),
        );
        plate_inner = plate_inner.child(row2);
    }

    let highlight_clone_peer =
        is_hovered_clone_peer || (orb_feel.in_cluster && orb_feel.active_in_well);
    let border_col = if orb_feel.grabbed || (is_inspected && ctx.is_docked) {
        pal.accent
    } else if highlight_clone_peer {
        pal.tint(pal.search_violet, 0.90)
    } else if is_hovered || is_live {
        pal.tint(tint_col, 0.78)
    } else if orb.is_mutation {
        pal.tint(tint_col, 0.30)
    } else {
        pal.border_subtle
    };

    let hid_click = host_id.to_string();
    let path_click = file.path.clone();
    let mid_click = matched_id;
    let hid_hover = host_id.to_string();
    let path_hover = file.path.clone();
    let reduced_motion = ctx.reduced_motion;

    let max_plate_w = (ctx.stage_w - 16.0).clamp(140.0, 360.0);
    let hover_grp = format!("orb-grp:{host_id}:{}", file.path);
    let mut plate = el()
        .max_w(max_plate_w)
        .radius(pal.radii.card)
        .clip_rounded(pal.radii.card)
        .fill(pal.tint(
            pal.bg,
            if pal.dark {
                if is_hovered || orb_feel.grabbed {
                    0.97
                } else {
                    0.92
                }
            } else {
                0.96
            },
        ))
        .border(
            if orb_feel.grabbed || (is_inspected && ctx.is_docked) {
                1.5
            } else if highlight_clone_peer {
                1.3
            } else {
                1.0
            },
            if has_critical_alarm && !orb_feel.grabbed && !highlight_clone_peer {
                pal.delete_coral
            } else {
                border_col
            },
        )
        .hover_group_shared(hover_grp)
        .group_scale(1.03)
        .motion(motion::SNAP)
        .on_hover_change(move |st: &mut AppState, inside: bool, _tx: &mut Tx| {
            st.set_hovered_file(&hid_hover, &path_hover, inside);
        })
        .child(plate_inner);
    if let Some((physics, orb_idx)) = drag_ctx {
        plate = plate
            .cursor(if orb_feel.grabbed {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_orb_drag(st, &physics, orb_idx, &mid_click, reduced_motion, d, tx);
            });
    } else {
        plate = plate
            .press_scale(0.97)
            .on_press(move |st: &mut AppState, tx: &mut Tx| {
                st.touch_interaction();
                st.open_file_inspector(
                    hid_click.clone(),
                    path_click.clone(),
                    mid_click.clone(),
                    tx,
                );
            });
    }
    if pal.radii.card > 0.0 {
        plate = plate.continuous_corners();
    }

    let box_w = orb.label_w.clamp(120.0, max_plate_w);
    let box_h = if show_subline {
        orb.label_h.max(42.0)
    } else {
        orb.label_h.max(26.0)
    };
    let (lx, ly) = if promoted && orb.label_tier == LabelTier::HoverOnly {
        let below_y = orb.cy + orb.r + box_h * 0.5 + 4.0;
        (orb.cx, below_y)
    } else {
        (orb.label_x, orb.label_y)
    };
    let plate_order = if promoted || orb_feel.grabbed {
        60
    } else if orb_feel.in_cluster && orb_feel.active_in_well {
        52
    } else {
        10 + z_lift + orb_feel.z_boost
    };
    el().key(format!("plate-{host_id}-{}", file.path))
        .absolute(lx - box_w * 0.5, ly - box_h * 0.5)
        .w(box_w)
        .paint_order(plate_order)
        .frame_motion(orb_feel.spring)
        .rotate(orb_feel.plate_tilt)
        .rotate_motion(BEACON_TILT_SPRING)
        .transition(Transition::scale(0.95).combined(Transition::opacity()))
        .center()
        .opacity(if dimmed && !promoted && !orb_feel.in_cluster {
            0.15
        } else if is_inspected && !ctx.is_docked {
            0.25
        } else {
            1.0
        })
        .child(plate)
}

/// Renders a subtle 4px leader dot midway between an orb and its displaced nameplate.
pub fn build_plate_leader_tick(
    ctx: StageRenderCtx<'_>,
    host_id: &str,
    file: &FileNode,
    orb: &PlacedOrb,
    frame_spring: Spring,
    z_lift: i16,
) -> Option<El> {
    if orb.label_tier == LabelTier::HoverOnly {
        return None;
    }
    let dx = orb.label_x - orb.cx;
    let dy = orb.label_y - orb.cy;
    let dist = dx.hypot(dy);
    if dist < orb.r + orb.label_h * 0.5 + 16.0 {
        return None;
    }
    let nx = dx / dist.max(1.0);
    let ny = dy / dist.max(1.0);
    let px = orb.cx + nx * (orb.r + 7.0);
    let py = orb.cy + ny * (orb.r + 7.0);
    let hm = compute_heat(file, ctx.now);
    let tint = rgb_to_color(action_heat_rgb(file, hm.heat, ctx.pal));
    Some(
        el().key(format!("ldr-{host_id}-{}", file.path))
            .absolute(px - 2.0, py - 2.0)
            .size(4.0, 4.0)
            .radius(2.0)
            .paint_order(1 + z_lift)
            .frame_motion(frame_spring)
            .fill(ctx.pal.tint(tint, 0.55)),
    )
}
