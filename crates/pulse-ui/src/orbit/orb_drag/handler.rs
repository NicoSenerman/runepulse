use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use rune::{Drag, Phase, Tx};

use crate::state::{AppState, OrbDragState, OrbPlacement, now_ms};

use super::momentum::{MomentumStepParams, edge_stiffness, orb_mass, step_rubberband_momentum};
use super::{WellPhysicsModel, clone_band_rest_distance};

fn clamp_to_well(world: [f32; 2], cx: f32, cy: f32, max_reach: f32) -> [f32; 2] {
    let rx = world[0] - cx;
    let ry = world[1] - cy;
    let rd = rx.hypot(ry);
    if rd > max_reach && rd > 1e-3 {
        let s = max_reach / rd;
        [cx + rx * s, cy + ry * s]
    } else {
        world
    }
}

/// Handles drag + click-to-inspect on any file orb or nameplate.
/// - Movement `< 3px` opens the File Inspector on release (preserving click-to-inspect).
/// - Dragging pulls the orb freely and reels in clone-bonded twins like elastic rubber bands,
///   softly parting bystander bubbles so nothing overlaps.
pub fn apply_orb_drag(
    st: &mut AppState,
    physics: &Arc<WellPhysicsModel>,
    orb_idx: usize,
    matched_id: &str,
    reduced_motion: bool,
    d: &mut Drag,
    tx: &mut Tx,
) {
    let Some(orb) = physics.orbs.get(orb_idx) else {
        return;
    };
    let host_id = physics.host_id.clone();
    let repo_root = physics.repo_root.clone();
    let path = orb.path.clone();
    let key = (host_id.clone(), path.clone());
    let now = now_ms();

    match d.phase {
        Phase::Down => {
            d.data_xy = physics.current_world_pos(orb_idx, st);
            let mut origin_placements = HashMap::new();
            for o in &physics.orbs {
                if let Some(&pl) = st.orb_offsets.get(&(host_id.clone(), o.path.clone())) {
                    origin_placements.insert(o.path.clone(), pl);
                }
            }
            let hops = physics.clone_hops(orb_idx);
            let cluster_paths: Vec<String> = physics
                .orbs
                .iter()
                .enumerate()
                .filter_map(|(i, o)| hops[i].map(|_| o.path.clone()))
                .collect();
            st.orb_drag = Some(OrbDragState {
                host_id,
                repo_root,
                path,
                dragging: false,
                moved: false,
                vel: [0.0, 0.0],
                last_step_ms: now,
                origin_placements,
                cluster_paths,
                edge_tension: HashMap::new(),
                orb_vel: HashMap::new(),
                release_tension: 0.0,
                released_ms: None,
                released_t: None,
            });
        }
        Phase::Move => {
            if st.orb_drag.is_none() {
                return;
            }
            let already_moved = st
                .orb_drag
                .as_ref()
                .is_some_and(|m| m.host_id == host_id && m.path == path && m.moved);
            if !already_moved && d.dx.hypot(d.dy) < 3.0 {
                return;
            }
            let scale = st.active_camera().scale().max(0.25);
            let raw_world = [d.data_xy[0] + d.dx / scale, d.data_xy[1] + d.dy / scale];
            let max_reach = (physics.max_well_radius - orb.r - 18.0).max(52.0);
            let clamped_world =
                clamp_to_well(raw_world, physics.well_cx, physics.well_cy, max_reach);

            st.orb_offsets.insert(
                key.clone(),
                OrbPlacement {
                    rel: physics.world_to_rel(clamped_world),
                    organized: true,
                },
            );

            let (origin_snapshot, dt_secs, drag_world_vel) = {
                let Some(m) = st.orb_drag.as_mut() else {
                    return;
                };
                let dt_ms = now.saturating_sub(m.last_step_ms).max(6) as f32;
                let dt_secs = (dt_ms / 1000.0).clamp(0.008, 0.032);
                if tx.drag_repeat() {
                    m.vel = [m.vel[0] * 0.62, m.vel[1] * 0.62];
                    if m.vel[0].hypot(m.vel[1]) < 14.0 {
                        m.vel = [0.0, 0.0];
                    }
                } else {
                    let raw_v = d.velocity();
                    let vx = if raw_v[0].is_finite() {
                        raw_v[0].clamp(-2200.0, 2200.0)
                    } else {
                        0.0
                    };
                    let vy = if raw_v[1].is_finite() {
                        raw_v[1].clamp(-2200.0, 2200.0)
                    } else {
                        0.0
                    };
                    m.vel = [m.vel[0] * 0.48 + vx * 0.52, m.vel[1] * 0.48 + vy * 0.52];
                }
                m.dragging = true;
                m.moved = true;
                m.last_step_ms = now;
                m.released_ms = None;
                m.released_t = None;
                let mut wvx = m.vel[0] / scale;
                let mut wvy = m.vel[1] / scale;
                let wmag = wvx.hypot(wvy);
                if wmag > 2200.0 {
                    let s = 2200.0 / wmag;
                    wvx *= s;
                    wvy *= s;
                }
                (m.origin_placements.clone(), dt_secs, [wvx, wvy])
            };

            let (edge_tension, max_tension, max_moved, max_peer_speed) = step_rubberband_momentum(
                st,
                physics,
                MomentumStepParams {
                    grab_idx: orb_idx,
                    origin_placements: &origin_snapshot,
                    drag_world_vel,
                    grab_pinned: true,
                    substeps: 2,
                    total_dt: dt_secs,
                    damping: 3.4,
                },
            );

            let mut need_repeat = false;
            if let Some(m) = st.orb_drag.as_mut() {
                m.edge_tension = edge_tension;
                if !reduced_motion
                    && (((max_peer_speed >= 20.0 || max_tension > 0.04) && max_moved > 0.25)
                        || m.vel[0].hypot(m.vel[1]) >= 14.0)
                {
                    need_repeat = true;
                }
            }
            if need_repeat {
                tx.drag_repeat_after(Duration::from_millis(16));
            }
            if reduced_motion {
                tx.instant();
            } else {
                tx.animated();
            }
        }
        Phase::Up => {
            if d.cancelled {
                if let Some(m) = st.orb_drag.take() {
                    for o in &physics.orbs {
                        let ok = (host_id.clone(), o.path.clone());
                        if let Some(&orig) = m.origin_placements.get(&o.path) {
                            st.orb_offsets.insert(ok, orig);
                        } else {
                            st.orb_offsets.remove(&ok);
                        }
                    }
                }
                tx.instant();
                return;
            }
            let was_moved = st
                .orb_drag
                .as_ref()
                .is_some_and(|m| m.host_id == host_id && m.path == path && m.moved);
            if !was_moved {
                st.orb_drag = None;
                st.touch_interaction();
                st.open_file_inspector(host_id, path, matched_id.to_string(), tx);
                return;
            }

            let scale = st.active_camera().scale().max(0.25);
            let raw_v = d.velocity();
            let flick_world = if !reduced_motion && raw_v[0].is_finite() && raw_v[1].is_finite() {
                [
                    (raw_v[0] / scale * 0.55).clamp(-920.0, 920.0),
                    (raw_v[1] / scale * 0.55).clamp(-920.0, 920.0),
                ]
            } else {
                [0.0, 0.0]
            };

            let (origin_snapshot, pre_tension) = st
                .orb_drag
                .as_ref()
                .map(|m| (m.origin_placements.clone(), m.edge_tension.clone()))
                .unwrap_or_default();
            let pre_peak = pre_tension.values().copied().fold(0.0_f32, f32::max);

            if !reduced_motion {
                let cur_positions: Vec<[f32; 2]> = (0..physics.orbs.len())
                    .map(|i| physics.current_world_pos(i, st))
                    .collect();
                let hops = physics.clone_hops(orb_idx);
                if let Some(m) = st.orb_drag.as_mut() {
                    m.orb_vel.insert(path.clone(), flick_world);
                    for &(u, v, shared_lines, is_stem_twin) in &physics.clone_edges {
                        let (Some(hu), Some(hv)) = (hops[u], hops[v]) else {
                            continue;
                        };
                        let pu = cur_positions[u];
                        let pv = cur_positions[v];
                        let dx = pv[0] - pu[0];
                        let dy = pv[1] - pu[1];
                        let dist = dx.hypot(dy).max(0.001);
                        let rest = clone_band_rest_distance(physics.orbs[u].r, physics.orbs[v].r);
                        if dist > rest {
                            let stretch = dist - rest;
                            let k = edge_stiffness(shared_lines, is_stem_twin, stretch);
                            let impulse = (stretch * k * 0.048).min(680.0);
                            let nx = dx / dist;
                            let ny = dy / dist;
                            if u == orb_idx || hu < hv {
                                let mass_v = orb_mass(physics.orbs[v].r);
                                let e = m
                                    .orb_vel
                                    .entry(physics.orbs[v].path.clone())
                                    .or_insert([0.0, 0.0]);
                                e[0] -= nx * impulse / mass_v;
                                e[1] -= ny * impulse / mass_v;
                            } else if v == orb_idx || hv < hu {
                                let mass_u = orb_mass(physics.orbs[u].r);
                                let e = m
                                    .orb_vel
                                    .entry(physics.orbs[u].path.clone())
                                    .or_insert([0.0, 0.0]);
                                e[0] += nx * impulse / mass_u;
                                e[1] += ny * impulse / mass_u;
                            }
                        }
                    }
                }
            }

            let coast_steps = if reduced_motion { 4 } else { 11 };
            let (post_tension, post_peak, _, _) = step_rubberband_momentum(
                st,
                physics,
                MomentumStepParams {
                    grab_idx: orb_idx,
                    origin_placements: &origin_snapshot,
                    drag_world_vel: [0.0, 0.0],
                    grab_pinned: false,
                    substeps: coast_steps,
                    total_dt: 0.18,
                    damping: 3.2,
                },
            );

            if let Some(m) = st.orb_drag.as_mut() {
                m.dragging = false;
                m.moved = false;
                m.vel = [0.0, 0.0];
                m.orb_vel.clear();
                let mut merged = pre_tension;
                for (k, v) in post_tension {
                    let e = merged.entry(k).or_insert(0.0);
                    *e = e.max(v);
                }
                m.edge_tension = merged;
                m.release_tension = pre_peak.max(post_peak).clamp(0.0, 1.0);
                m.released_ms = Some(now);
                m.released_t = Some(tx.t() as f32);
            }
            st.touch_interaction();
            if reduced_motion {
                tx.instant();
            } else {
                tx.animated();
            }
        }
    }
}
