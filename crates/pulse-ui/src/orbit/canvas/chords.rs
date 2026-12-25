use std::collections::{HashMap, HashSet};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode};
use rune::{El, Spring};

use crate::orbit::layout::{LabelTier, PlacedOrb, PlacedRepoWell};
use crate::orbit::metrics::{action_heat_rgb, compute_heat, is_contested};
use crate::orbit::orb_drag::OrbDragFeel;
use crate::orbit::well::{
    AgentTetherSpec, CloneChordSpec, ClonePillSpec, WellDragFeel, build_agent_tether,
    build_clone_chord, build_clone_midpoint_pill, clone_chord_ctrl,
};
use crate::shaders::CurveMode;
use crate::state::selectors::{RepoBucket, resolve_tether_target};
use crate::views::stage::StageRenderCtx;

use super::ViewCull;

const CULL_PAD: f32 = 160.0;

struct PillObstacles<'a> {
    plate_rects: &'a [[f32; 4]],
    orb_circles: &'a [[f32; 3]],
    placed_pills: &'a [[f32; 4]],
}

pub(super) fn add_clone_chords_layer(
    mut canvas: El,
    ctx: StageRenderCtx<'_>,
    host_id: &str,
    placed_wells: &[PlacedRepoWell],
    file_by_path: &HashMap<&str, &FileNode>,
    zoom_scale: f32,
    cull: &ViewCull,
) -> El {
    let pal = ctx.pal;
    let mut plate_rects: Vec<[f32; 4]> = Vec::new();
    let mut orb_circles: Vec<[f32; 3]> = Vec::new();
    for well in placed_wells {
        for orb in &well.orbs {
            orb_circles.push([orb.cx, orb.cy, orb.r]);
            if orb.label_tier != LabelTier::HoverOnly {
                let lh = if orb.is_mutation && orb.label_tier == LabelTier::Full {
                    orb.label_h.max(42.0)
                } else {
                    orb.label_h.max(26.0)
                };
                plate_rects.push([
                    orb.label_x - orb.label_w * 0.5,
                    orb.label_y - lh * 0.5,
                    orb.label_x + orb.label_w * 0.5,
                    orb.label_y + lh * 0.5,
                ]);
            }
        }
    }
    let mut placed_pill_rects: Vec<[f32; 4]> = Vec::new();
    let mut drawn_clones: HashSet<(&str, &str)> = HashSet::new();

    for well in placed_wells {
        let feel = WellDragFeel::for_repo(ctx.s, host_id, &well.root, ctx.now, ctx.reduced_motion);
        let orb_drag_in_well = ctx.s.orb_drag.as_ref().filter(|d| {
            d.host_id == host_id
                && d.repo_root == well.root
                && (d.dragging
                    || d.released_ms
                        .is_some_and(|ts| ctx.now.saturating_sub(ts) < 1_100))
        });
        let orb_by_path: HashMap<&str, &PlacedOrb> =
            well.orbs.iter().map(|o| (o.path.as_str(), o)).collect();
        for orb in &well.orbs {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            for link in &file.clones {
                let Some(peer_orb) = orb_by_path.get(link.peer_path.as_str()) else {
                    continue;
                };
                if !cull.in_view(orb.cx, orb.cy, CULL_PAD)
                    && !cull.in_view(peer_orb.cx, peer_orb.cy, CULL_PAD)
                {
                    continue;
                }
                let (a, b) = if orb.path <= peer_orb.path {
                    (orb, *peer_orb)
                } else {
                    (*peer_orb, orb)
                };
                if !drawn_clones.insert((a.path.as_str(), b.path.as_str())) {
                    continue;
                }
                let hovered_pair = ctx
                    .s
                    .hovered_file
                    .as_ref()
                    .is_some_and(|(hid, p)| hid == host_id && (p == &a.path || p == &b.path));
                let in_drag_cluster = orb_drag_in_well.is_some_and(|d| {
                    d.cluster_paths.iter().any(|p| p == &a.path)
                        && d.cluster_paths.iter().any(|p| p == &b.path)
                });
                let organized_pair = ctx
                    .s
                    .orb_offsets
                    .get(&(host_id.to_string(), a.path.clone()))
                    .is_some_and(|p| p.organized)
                    || ctx
                        .s
                        .orb_offsets
                        .get(&(host_id.to_string(), b.path.clone()))
                        .is_some_and(|p| p.organized);
                let tension = orb_drag_in_well
                    .map(|d| d.tension_for_pair(&a.path, &b.path))
                    .unwrap_or(0.0);
                let release_t = orb_drag_in_well
                    .filter(|d| !d.dragging && in_drag_cluster)
                    .and_then(|d| d.released_t)
                    .unwrap_or(-1.0);
                let drag_vel = orb_drag_in_well
                    .filter(|d| d.dragging && in_drag_cluster)
                    .map(|d| d.vel)
                    .unwrap_or([0.0, 0.0]);
                let chord_spring = if let Some(d) = orb_drag_in_well
                    && !ctx.reduced_motion
                {
                    if d.dragging {
                        if in_drag_cluster {
                            Spring::new(0.05, 0.0)
                        } else {
                            Spring::new(0.075, 0.0)
                        }
                    } else if in_drag_cluster {
                        let rt = d.release_tension.clamp(0.0, 1.0);
                        Spring::new(0.34 + rt * 0.08, 0.26 + rt * 0.18)
                    } else {
                        Spring::new(0.30, 0.20)
                    }
                } else {
                    feel.tether_spring
                };
                let intensity = if in_drag_cluster || hovered_pair {
                    1.0
                } else if orb_drag_in_well.is_some_and(|d| d.dragging) {
                    0.22
                } else if organized_pair || ctx.s.spotlight_away || zoom_scale >= 1.25 {
                    0.86
                } else {
                    0.58
                };
                let chord_z = feel.z_lift + if in_drag_cluster { 10 } else { 0 };
                canvas = canvas.child(build_clone_chord(CloneChordSpec {
                    host_id,
                    a,
                    b,
                    well,
                    rgb: pal.purple_rgb,
                    intensity,
                    tension,
                    release_t,
                    drag_vel,
                    animate_gpu: ctx.animate_gpu,
                    frame_spring: chord_spring,
                    z_lift: chord_z,
                }));
                let promoted_pill = hovered_pair || (in_drag_cluster && orb_drag_in_well.is_some());
                if zoom_scale >= 1.30 || organized_pair || promoted_pill {
                    let sag_tension = if release_t >= 0.0 { 0.0 } else { tension };
                    let (ctrl_x, ctrl_y) = clone_chord_ctrl(a, b, well, sag_tension, drag_vel);
                    let obstacles = PillObstacles {
                        plate_rects: &plate_rects,
                        orb_circles: &orb_circles,
                        placed_pills: &placed_pill_rects,
                    };
                    if let Some((bx, by, rect)) =
                        find_clean_clone_pill_pos(a, b, [ctrl_x, ctrl_y], &obstacles, promoted_pill)
                    {
                        placed_pill_rects.push(rect);
                        canvas = canvas.child(build_clone_midpoint_pill(ClonePillSpec {
                            host_id,
                            a,
                            b,
                            bx,
                            by,
                            shared_lines: link.shared_lines,
                            is_stem_twin: link.is_stem_twin,
                            promoted: promoted_pill,
                            frame_spring: chord_spring,
                            z_lift: chord_z,
                            pal,
                        }));
                    }
                }
            }
        }
    }
    canvas
}

pub(super) struct AgentTethersInput<'a> {
    pub ctx: StageRenderCtx<'a>,
    pub host_id: &'a str,
    pub placed_wells: &'a [PlacedRepoWell],
    pub primary_repos: &'a [RepoBucket<'a>],
    pub file_by_path: &'a HashMap<&'a str, &'a FileNode>,
    pub agent_by_id: &'a HashMap<&'a str, &'a AgentInfo>,
    pub has_active_orb_drag: bool,
    pub cull: &'a ViewCull,
}

pub(super) fn add_agent_tethers_layer(mut canvas: El, input: AgentTethersInput<'_>) -> El {
    let AgentTethersInput {
        ctx,
        host_id,
        placed_wells,
        primary_repos,
        file_by_path,
        agent_by_id,
        has_active_orb_drag,
        cull,
    } = input;
    let pal = ctx.pal;
    for (well, bucket) in placed_wells.iter().zip(primary_repos.iter()) {
        let feel = WellDragFeel::for_repo(ctx.s, host_id, &well.root, ctx.now, ctx.reduced_motion);
        for beacon in &well.beacons {
            for aid in std::iter::once(&beacon.agent_id).chain(beacon.extra_agent_ids.iter()) {
                let Some(agent) = agent_by_id.get(aid.as_str()) else {
                    continue;
                };
                let mut targets = Vec::new();
                if let Some(primary) = resolve_tether_target(agent, well, bucket, file_by_path) {
                    targets.push(primary);
                }
                for orb in &well.orbs {
                    if targets.iter().any(|t| t.path == orb.path) {
                        continue;
                    }
                    if let Some(f) = file_by_path.get(orb.path.as_str())
                        && is_contested(f)
                        && f.active_mutators.iter().any(|a| a == &agent.id)
                    {
                        targets.push(orb);
                    }
                }

                for target in targets {
                    if !cull.in_view(beacon.x, beacon.y, CULL_PAD)
                        && !cull.in_view(target.cx, target.cy, CULL_PAD)
                    {
                        continue;
                    }
                    let is_active_target =
                        agent.active_path.as_deref() == Some(target.path.as_str());
                    let ag_hovered = ctx.s.is_agent_hovered(host_id, &agent.id);
                    let file_hovered = ctx
                        .s
                        .hovered_file
                        .as_ref()
                        .is_some_and(|(hid, p)| hid == host_id && p == &target.path);
                    let dimmed = ctx.s.any_agent_hovered() && !ag_hovered;
                    let target_file = file_by_path.get(target.path.as_str()).copied();
                    let is_thrash = target_file.is_some_and(|f| f.thrash_score >= 50)
                        || agent.bash_error_streak >= 2;
                    let tether_rgb = if agent.status == AgentStatus::Blocked {
                        pal.yellow_rgb
                    } else if is_thrash {
                        pal.coral_rgb
                    } else if let Some(f) = target_file {
                        let hm = compute_heat(f, ctx.now);
                        action_heat_rgb(f, hm.heat.max(0.65), pal)
                    } else {
                        pal.amber_rgb
                    };
                    let base_intensity = if dimmed {
                        0.12
                    } else if ag_hovered || file_hovered || is_thrash {
                        1.0
                    } else if is_active_target {
                        0.88
                    } else {
                        0.46
                    };
                    let target_orb_feel = OrbDragFeel::for_orb(
                        ctx.s,
                        host_id,
                        &well.root,
                        &target.path,
                        ctx.now,
                        ctx.reduced_motion,
                        feel.tether_spring,
                    );
                    let intensity = if has_active_orb_drag && !target_orb_feel.in_cluster {
                        base_intensity * 0.35
                    } else if feel.grabbed {
                        base_intensity * 0.78
                    } else {
                        base_intensity
                    };
                    let target_is_fresh =
                        target_file.is_some_and(|f| compute_heat(f, ctx.now).freshness > 0.01);
                    canvas = canvas.child(build_agent_tether(AgentTetherSpec {
                        host_id,
                        agent_id: &agent.id,
                        beacon,
                        target,
                        well,
                        rgb: tether_rgb,
                        intensity,
                        animated: ctx.animate_gpu
                            && (target_is_fresh || ag_hovered || (is_active_target && is_thrash)),
                        mode: if is_thrash {
                            CurveMode::ThrashTether
                        } else {
                            CurveMode::Tether
                        },
                        frame_spring: target_orb_feel.spring,
                        z_lift: feel.z_lift + target_orb_feel.z_boost,
                    }));
                }
            }
        }
    }
    canvas
}

fn find_clean_clone_pill_pos(
    a: &PlacedOrb,
    b: &PlacedOrb,
    ctrl: [f32; 2],
    obstacles: &PillObstacles<'_>,
    promoted: bool,
) -> Option<(f32, f32, [f32; 4])> {
    const PILL_HW: f32 = 30.0;
    const PILL_HH: f32 = 10.0;
    let candidates = [0.50_f32, 0.42, 0.58, 0.34, 0.66];
    let mut fallback: Option<(f32, f32, [f32; 4])> = None;

    for &t in &candidates {
        let inv = 1.0 - t;
        let bx = inv * inv * a.cx + 2.0 * inv * t * ctrl[0] + t * t * b.cx;
        let by = inv * inv * a.cy + 2.0 * inv * t * ctrl[1] + t * t * b.cy;
        let rect = [bx - PILL_HW, by - PILL_HH, bx + PILL_HW, by + PILL_HH];
        if fallback.is_none() {
            fallback = Some((bx, by, rect));
        }

        let hits_pill = obstacles.placed_pills.iter().any(|p| {
            rect[0] < p[2] + 4.0
                && rect[2] + 4.0 > p[0]
                && rect[1] < p[3] + 3.0
                && rect[3] + 3.0 > p[1]
        });
        if hits_pill {
            continue;
        }
        let hits_plate = obstacles.plate_rects.iter().any(|p| {
            rect[0] < p[2] + 3.0
                && rect[2] + 3.0 > p[0]
                && rect[1] < p[3] + 2.0
                && rect[3] + 2.0 > p[1]
        });
        if hits_plate {
            continue;
        }
        let hits_orb = obstacles.orb_circles.iter().any(|c| {
            let cx = c[0].clamp(rect[0], rect[2]);
            let cy = c[1].clamp(rect[1], rect[3]);
            (c[0] - cx).hypot(c[1] - cy) < c[2] - 2.0
        });
        if !hits_orb {
            return Some((bx, by, rect));
        }
    }

    if promoted { fallback } else { None }
}
