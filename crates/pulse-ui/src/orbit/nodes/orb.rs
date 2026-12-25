use std::sync::Arc;

use pulse_protocol::FileNode;
use rune::tok::motion;
use rune::{Color, Cursor, Drag, El, MotionIntent, Transition, Tx, el};

use crate::format::file_matched_id;
use crate::orbit::layout::PlacedOrb;
use crate::orbit::metrics::{
    ORB_HALO_PAD, action_heat_rgb, compute_heat, crossed_threshold, effective_bloat_tier,
    growth_norm, is_contested, is_legacy_quiet, thrash_norm,
};
use crate::orbit::orb_drag::{ORB_SCALE_SPRING, OrbDragFeel, WellPhysicsModel, apply_orb_drag};
use crate::shaders::FileOrbUniforms;
use crate::state::AppState;
use crate::state::selectors::{is_file_dimmed, is_file_hovered, is_milestone_spotlight_file};
use crate::theme::rgb_to_color;
use crate::views::stage::StageRenderCtx;

pub struct FileOrbSpec<'a> {
    pub ctx: StageRenderCtx<'a>,
    pub host_id: &'a str,
    pub file: &'a FileNode,
    pub orb: &'a PlacedOrb,
    pub orb_feel: OrbDragFeel,
    pub drag_ctx: Option<(Arc<WellPhysicsModel>, usize)>,
    pub z_lift: i16,
}

pub fn build_file_orb_node(spec: FileOrbSpec<'_>) -> El {
    let FileOrbSpec {
        ctx,
        host_id,
        file,
        orb,
        orb_feel,
        drag_ctx,
        z_lift,
    } = spec;
    let pal = ctx.pal;
    let matched_id = file_matched_id(host_id, &file.path);
    let is_inspected = ctx.inspected_id == Some(matched_id.as_str());
    let hm = compute_heat(file, ctx.now);
    let rgb = action_heat_rgb(file, hm.heat, pal);

    let dimmed = is_file_dimmed(ctx.s, host_id, file)
        || (ctx.s.spotlight_away && !is_milestone_spotlight_file(ctx.s, host_id, file));
    let is_hovered = is_file_hovered(ctx.s, host_id, &file.path);
    let is_hovered_clone_peer = !is_hovered
        && ctx.s.hovered_file.as_ref().is_some_and(|(hid, hp)| {
            hid == host_id && file.clones.iter().any(|c| c.peer_path == *hp)
        });
    let is_live = hm.freshness > 0.01;
    let churn = thrash_norm(file);
    let growth = growth_norm(file);
    let crossed = crossed_threshold(file).is_some();
    let legacy_quiet = is_legacy_quiet(file);
    let contested = is_contested(file);

    let bt = effective_bloat_tier(file);
    // Keep clone-bearing read orbs on the shader path so highlighting a twin never pops box size.
    let use_lightweight_orb = !orb.is_mutation
        && file.clones.is_empty()
        && !is_live
        && !contested
        && bt < 0.5
        && !is_hovered
        && !orb_feel.grabbed
        && !(orb_feel.in_cluster && orb_feel.active_in_well)
        && !(is_inspected && ctx.is_docked);

    let hid_click = host_id.to_string();
    let path_click = file.path.clone();
    let mid_click = matched_id.clone();
    let hid_hover = host_id.to_string();
    let path_hover = file.path.clone();
    let hover_grp = format!("orb-grp:{host_id}:{}", file.path);
    let reduced_motion = ctx.reduced_motion;

    let orb_opacity = if dimmed && !orb_feel.in_cluster {
        0.15
    } else if is_inspected && !ctx.is_docked {
        0.22
    } else {
        hm.opacity
    };

    let mut node = if use_lightweight_orb {
        let dia = orb.r * 2.0;
        let tint_col = rgb_to_color(rgb);
        el().key(format!("orb-{host_id}-{}", file.path))
            .absolute(orb.cx - orb.r, orb.cy - orb.r)
            .size(dia, dia)
            .radius(orb.r)
            .paint_order(z_lift + orb_feel.z_boost)
            .fill(pal.tint(tint_col, if pal.dark { 0.16 } else { 0.12 }))
            .border(1.4, pal.tint(tint_col, 0.58))
            .opacity(orb_opacity)
            .hover_group_shared(hover_grp)
            .group_scale(1.06)
            .motion(motion::SNAP)
            .frame_motion(orb_feel.spring)
            .transition(Transition::scale(0.35).combined(Transition::opacity()))
            .on_hover_change(move |st: &mut AppState, inside: bool, _tx: &mut Tx| {
                st.set_hovered_file(&hid_hover, &path_hover, inside);
            })
    } else {
        let box_sz = (orb.r + ORB_HALO_PAD) * 2.0;
        let shader = FileOrbUniforms {
            heat: hm.heat,
            freshness: hm.freshness,
            hovered: is_hovered || orb_feel.grabbed,
            tint_rgb: rgb,
            bloat_tier: bt,
            churn_norm: churn,
            selected: (is_inspected && ctx.is_docked)
                || is_hovered_clone_peer
                || (orb_feel.in_cluster && orb_feel.active_in_well),
            growth_norm: growth,
            threshold_crossed: crossed,
            legacy_quiet,
            contested,
            animate: ctx.animate_gpu && is_live,
        }
        .build(pal);

        el().key(format!("orb-{host_id}-{}", file.path))
            .absolute(orb.cx - orb.r - ORB_HALO_PAD, orb.cy - orb.r - ORB_HALO_PAD)
            .size(box_sz, box_sz)
            .radius(box_sz * 0.5)
            .paint_order(z_lift + orb_feel.z_boost)
            .fill(Color::TRANSPARENT)
            .opacity(orb_opacity)
            .hover_group_shared(hover_grp)
            .group_scale(1.06)
            .motion(motion::SNAP)
            .frame_motion(orb_feel.spring)
            .transition(Transition::scale(0.35).combined(Transition::opacity()))
            .motion_intent(MotionIntent::PULSE)
            .shader(shader)
            .on_hover_change(move |st: &mut AppState, inside: bool, _tx: &mut Tx| {
                st.set_hovered_file(&hid_hover, &path_hover, inside);
            })
    };

    // Always attach `scale` + `scale_motion` and omit `press_scale` on draggable orbs so crossing
    // the 3px drag threshold never triggers Rune's 1-frame stale `P_PRESS_SCALE` snap.
    if let Some((physics, orb_idx)) = drag_ctx {
        node = node
            .scale(orb_feel.lift_scale)
            .scale_motion(ORB_SCALE_SPRING)
            .cursor(if orb_feel.grabbed {
                Cursor::Grabbing
            } else {
                Cursor::Grab
            })
            .on_drag(move |st: &mut AppState, d: &mut Drag, tx: &mut Tx| {
                apply_orb_drag(st, &physics, orb_idx, &mid_click, reduced_motion, d, tx);
            });
    } else {
        node = node
            .press_scale(0.95)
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

    if !(is_inspected && !ctx.is_docked) {
        node = node
            .matched(matched_id)
            .matched_in_place()
            .matched_motion(motion::MORPH)
            .matched_crop_centered();
    }
    node
}
