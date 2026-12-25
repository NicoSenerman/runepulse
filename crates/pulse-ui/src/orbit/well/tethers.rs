use rune::{Color, El, Spring, Transition, el, row, text};

use crate::orbit::layout::{PlacedAgentBeacon, PlacedOrb, PlacedRepoWell};
use crate::shaders::{AgentTetherUniforms, CurveMode};
use crate::theme::{Palette, TYPE_MICRO};

pub struct AgentTetherSpec<'a> {
    pub host_id: &'a str,
    pub agent_id: &'a str,
    pub beacon: &'a PlacedAgentBeacon,
    pub target: &'a PlacedOrb,
    pub well: &'a PlacedRepoWell,
    pub rgb: [f32; 3],
    pub intensity: f32,
    pub animated: bool,
    pub mode: CurveMode,
    pub frame_spring: Spring,
    pub z_lift: i16,
}

pub fn build_agent_tether(spec: AgentTetherSpec<'_>) -> El {
    let AgentTetherSpec {
        host_id,
        agent_id,
        beacon,
        target,
        well,
        rgb,
        intensity,
        animated,
        mode,
        frame_spring,
        z_lift,
    } = spec;

    let mid_x = (beacon.x + target.cx) * 0.5;
    let mid_y = (beacon.y + target.cy) * 0.5;
    let ctrl_x = mid_x + (well.cx - mid_x) * 0.28;
    let ctrl_y = mid_y + (well.cy - mid_y) * 0.28;

    let pad = 16.0;
    let min_x = beacon.x.min(target.cx).min(ctrl_x) - pad;
    let min_y = beacon.y.min(target.cy).min(ctrl_y) - pad;
    let max_x = beacon.x.max(target.cx).max(ctrl_x) + pad;
    let max_y = beacon.y.max(target.cy).max(ctrl_y) + pad;
    let w = (max_x - min_x).max(16.0);
    let h = (max_y - min_y).max(16.0);

    el().key(format!("tether-{host_id}-{agent_id}-{}", target.path))
        .absolute(min_x, min_y)
        .size(w, h)
        .paint_order(-2 + z_lift)
        .frame_motion(frame_spring)
        .fill(Color::TRANSPARENT)
        .shader(
            AgentTetherUniforms {
                p0: [(beacon.x - min_x) / w, (beacon.y - min_y) / h],
                p1: [(ctrl_x - min_x) / w, (ctrl_y - min_y) / h],
                p2: [(target.cx - min_x) / w, (target.cy - min_y) / h],
                tint_rgb: rgb,
                intensity,
                animated,
                mode,
                tension: 0.0,
                release_t: -1.0,
            }
            .build(),
        )
}

/// Computes quadratic Bézier control point for a clone chord (shared by chord shader and pill).
pub fn clone_chord_ctrl(
    a: &PlacedOrb,
    b: &PlacedOrb,
    well: &PlacedRepoWell,
    tension: f32,
    drag_vel: [f32; 2],
) -> (f32, f32) {
    let t_clamped = tension.clamp(0.0, 1.0);
    let mid_x = (a.cx + b.cx) * 0.5;
    let mid_y = (a.cy + b.cy) * 0.5;
    let sag = 0.22 * (1.0 - t_clamped * 0.86);
    let bow_x = (-drag_vel[0] * 0.012 * t_clamped).clamp(-14.0, 14.0);
    let bow_y = (-drag_vel[1] * 0.012 * t_clamped).clamp(-14.0, 14.0);
    (
        mid_x + (well.cx - mid_x) * sag + bow_x,
        mid_y + (well.cy - mid_y) * sag + bow_y,
    )
}

pub struct CloneChordSpec<'a> {
    pub host_id: &'a str,
    pub a: &'a PlacedOrb,
    pub b: &'a PlacedOrb,
    pub well: &'a PlacedRepoWell,
    pub rgb: [f32; 3],
    pub intensity: f32,
    pub tension: f32,
    pub release_t: f32,
    pub drag_vel: [f32; 2],
    pub animate_gpu: bool,
    pub frame_spring: Spring,
    pub z_lift: i16,
}

pub fn build_clone_chord(spec: CloneChordSpec<'_>) -> El {
    let CloneChordSpec {
        host_id,
        a,
        b,
        well,
        rgb,
        intensity,
        tension,
        release_t,
        drag_vel,
        animate_gpu,
        frame_spring,
        z_lift,
    } = spec;

    let t_clamped = tension.clamp(0.0, 1.0);
    let sag_tension = if release_t >= 0.0 { 0.0 } else { t_clamped };
    let (ctrl_x, ctrl_y) = clone_chord_ctrl(a, b, well, sag_tension, drag_vel);

    let pad = 16.0;
    let min_x = a.cx.min(b.cx).min(ctrl_x) - pad;
    let min_y = a.cy.min(b.cy).min(ctrl_y) - pad;
    let max_x = a.cx.max(b.cx).max(ctrl_x) + pad;
    let max_y = a.cy.max(b.cy).max(ctrl_y) + pad;
    let w = (max_x - min_x).max(14.0);
    let h = (max_y - min_y).max(14.0);

    el().key(format!("clone-{host_id}-{}-{}", a.path, b.path))
        .absolute(min_x, min_y)
        .size(w, h)
        .paint_order(if t_clamped > 0.02 {
            6 + z_lift
        } else {
            2 + z_lift
        })
        .frame_motion(frame_spring)
        .transition(Transition::opacity())
        .fill(Color::TRANSPARENT)
        .shader(
            AgentTetherUniforms {
                p0: [(a.cx - min_x) / w, (a.cy - min_y) / h],
                p1: [(ctrl_x - min_x) / w, (ctrl_y - min_y) / h],
                p2: [(b.cx - min_x) / w, (b.cy - min_y) / h],
                tint_rgb: rgb,
                intensity,
                animated: animate_gpu && (t_clamped > 0.02 || release_t >= 0.0),
                mode: CurveMode::CloneChord,
                tension: t_clamped,
                release_t,
            }
            .build(),
        )
}

pub struct ClonePillSpec<'a> {
    pub host_id: &'a str,
    pub a: &'a PlacedOrb,
    pub b: &'a PlacedOrb,
    pub bx: f32,
    pub by: f32,
    pub shared_lines: u32,
    pub is_stem_twin: bool,
    pub promoted: bool,
    pub frame_spring: Spring,
    pub z_lift: i16,
    pub pal: &'a Palette,
}

/// Compact midpoint violet badge on a clone chord at a collision-checked position `(bx, by)`.
pub fn build_clone_midpoint_pill(spec: ClonePillSpec<'_>) -> El {
    let ClonePillSpec {
        host_id,
        a,
        b,
        bx,
        by,
        shared_lines,
        is_stem_twin,
        promoted,
        frame_spring,
        z_lift,
        pal,
    } = spec;

    let label = if shared_lines > 0 {
        format!("≈ {shared_lines}L")
    } else if is_stem_twin {
        "≈ twin".to_string()
    } else {
        "≈ dup".to_string()
    };
    let pill_w = 60.0;
    let pill_h = 20.0;
    let order = if promoted { 48 } else { 9 + z_lift };
    el().key(format!("clone-pill-{host_id}-{}-{}", a.path, b.path))
        .absolute(bx - pill_w * 0.5, by - pill_h * 0.5)
        .size(pill_w, pill_h)
        .paint_order(order)
        .frame_motion(frame_spring)
        .transition(Transition::opacity())
        .center()
        .child(
            row()
                .px(5.0)
                .py(1.5)
                .radius(pal.radii.pill)
                .fill(pal.tint(
                    pal.bg,
                    if pal.dark {
                        if promoted { 0.96 } else { 0.92 }
                    } else {
                        0.98
                    },
                ))
                .border(
                    if promoted { 1.2 } else { 1.0 },
                    pal.tint(pal.search_violet, if promoted { 0.92 } else { 0.68 }),
                )
                .child(text(label).font(TYPE_MICRO).color(pal.search_violet)),
        )
}
