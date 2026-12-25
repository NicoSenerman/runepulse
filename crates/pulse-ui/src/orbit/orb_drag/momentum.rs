use std::collections::HashMap;

use crate::state::{AppState, OrbPlacement};

use super::{WellPhysicsModel, clone_band_rest_distance, sorted_edge_key};

pub(super) struct MomentumStepParams<'a> {
    pub grab_idx: usize,
    pub origin_placements: &'a HashMap<String, OrbPlacement>,
    pub drag_world_vel: [f32; 2],
    pub grab_pinned: bool,
    pub substeps: usize,
    pub total_dt: f32,
    pub damping: f32,
}

pub(super) fn orb_mass(r: f32) -> f32 {
    (r / 28.0).clamp(0.72, 1.85)
}

pub(super) fn edge_stiffness(shared_lines: u32, is_stem_twin: bool, stretch: f32) -> f32 {
    let base_k = if shared_lines >= 20 {
        92.0
    } else if shared_lines >= 8 {
        74.0
    } else if is_stem_twin {
        60.0
    } else {
        66.0
    };
    base_k * (1.0 + (stretch / 180.0).min(1.1))
}

/// Steps spring-mass-damper rubber-band momentum physics over the clone graph inside `physics`.
///
/// Bonded peers accumulate real velocity proportional to elastic stretch force (and inverse orb
/// mass), inherit subtle swipe whip from the dragged orb, impart collision momentum when parting
/// bystanders, and cushion off the glass well membrane.
/// Returns `(edge_tension_map, max_tension, max_peer_movement_px, max_peer_speed_px_s)`.
pub(super) fn step_rubberband_momentum(
    st: &mut AppState,
    physics: &WellPhysicsModel,
    params: MomentumStepParams<'_>,
) -> (HashMap<(String, String), f32>, f32, f32, f32) {
    let MomentumStepParams {
        grab_idx,
        origin_placements,
        drag_world_vel,
        grab_pinned,
        substeps,
        total_dt,
        damping,
    } = params;

    let n = physics.orbs.len();
    if n == 0 || grab_idx >= n {
        return (HashMap::new(), 0.0, 0.0, 0.0);
    }

    let hops = physics.clone_hops(grab_idx);
    let initial_pos: Vec<[f32; 2]> = (0..n).map(|i| physics.current_world_pos(i, st)).collect();
    let mut pos = initial_pos.clone();
    let mut vel: Vec<[f32; 2]> = (0..n)
        .map(|i| {
            st.orb_drag
                .as_ref()
                .and_then(|m| m.orb_vel.get(&physics.orbs[i].path).copied())
                .unwrap_or([0.0, 0.0])
        })
        .collect();
    let masses: Vec<f32> = physics.orbs.iter().map(|o| orb_mass(o.r)).collect();

    let steps = substeps.max(1);
    let sub_dt = (total_dt / steps as f32).clamp(0.004, 0.022);
    let damp_factor = (-damping * sub_dt).exp();

    for _ in 0..steps {
        let mut acc = vec![[0.0_f32; 2]; n];

        // 1. Nonlinear Hooke's-law elastic band forces along clone chords + swipe whip coupling.
        for &(u, v, shared_lines, is_stem_twin) in &physics.clone_edges {
            let (Some(hu), Some(hv)) = (hops[u], hops[v]) else {
                continue;
            };
            let dx = pos[v][0] - pos[u][0];
            let dy = pos[v][1] - pos[u][1];
            let dist = dx.hypot(dy).max(0.001);
            let nx = dx / dist;
            let ny = dy / dist;
            let rest = clone_band_rest_distance(physics.orbs[u].r, physics.orbs[v].r);

            if dist > rest {
                let stretch = dist - rest;
                let k = edge_stiffness(shared_lines, is_stem_twin, stretch);
                let force = (stretch * k).min(18_000.0);
                let tension = (stretch / 130.0).clamp(0.0, 1.0);
                let (dir_gx, dir_gy) = if u == grab_idx || hu < hv {
                    (nx, ny)
                } else {
                    (-nx, -ny)
                };
                let v_ax = drag_world_vel[0] * dir_gx + drag_world_vel[1] * dir_gy;
                let (eff_vx, eff_vy) = if v_ax > 0.0 {
                    (
                        drag_world_vel[0] - dir_gx * v_ax,
                        drag_world_vel[1] - dir_gy * v_ax,
                    )
                } else {
                    (drag_world_vel[0], drag_world_vel[1])
                };
                let whip_x = eff_vx * 2.4 * tension;
                let whip_y = eff_vy * 2.4 * tension;

                if grab_pinned && u == grab_idx {
                    acc[v][0] += (-nx * force + whip_x) / masses[v];
                    acc[v][1] += (-ny * force + whip_y) / masses[v];
                } else if grab_pinned && v == grab_idx {
                    acc[u][0] += (nx * force + whip_x) / masses[u];
                    acc[u][1] += (ny * force + whip_y) / masses[u];
                } else if hu < hv {
                    acc[v][0] += (-nx * force * 0.80 + whip_x * 0.5) / masses[v];
                    acc[v][1] += (-ny * force * 0.80 + whip_y * 0.5) / masses[v];
                    acc[u][0] += (nx * force * 0.20) / masses[u];
                    acc[u][1] += (ny * force * 0.20) / masses[u];
                } else if hv < hu {
                    acc[u][0] += (nx * force * 0.80 + whip_x * 0.5) / masses[u];
                    acc[u][1] += (ny * force * 0.80 + whip_y * 0.5) / masses[u];
                    acc[v][0] += (-nx * force * 0.20) / masses[v];
                    acc[v][1] += (-ny * force * 0.20) / masses[v];
                } else {
                    acc[u][0] += (nx * force * 0.5) / masses[u];
                    acc[u][1] += (ny * force * 0.5) / masses[u];
                    acc[v][0] += (-nx * force * 0.5) / masses[v];
                    acc[v][1] += (-ny * force * 0.5) / masses[v];
                }
            } else if dist < rest * 0.68 {
                let push = (rest * 0.68 - dist) * 34.0;
                if grab_pinned && u == grab_idx {
                    acc[v][0] += (nx * push) / masses[v];
                    acc[v][1] += (ny * push) / masses[v];
                } else if grab_pinned && v == grab_idx {
                    acc[u][0] -= (nx * push) / masses[u];
                    acc[u][1] -= (ny * push) / masses[u];
                } else {
                    acc[u][0] -= (nx * push * 0.5) / masses[u];
                    acc[u][1] -= (ny * push * 0.5) / masses[u];
                    acc[v][0] += (nx * push * 0.5) / masses[v];
                    acc[v][1] += (ny * push * 0.5) / masses[v];
                }
            }
        }

        // 2. Soft restoring spring for unbonded bystanders so parted bubbles drift organically.
        for i in 0..n {
            if (grab_pinned && i == grab_idx) || hops[i].is_some() {
                continue;
            }
            let (home_x, home_y) = if let Some(pl) = origin_placements.get(&physics.orbs[i].path) {
                (
                    physics.well_cx + pl.rel[0] * physics.well_radius,
                    physics.well_cy + pl.rel[1] * physics.well_radius,
                )
            } else {
                (physics.orbs[i].base_x, physics.orbs[i].base_y)
            };
            acc[i][0] += (home_x - pos[i][0]) * 14.0;
            acc[i][1] += (home_y - pos[i][1]) * 14.0;
        }

        // 3. Semi-implicit Euler integration with exponential damping and speed safety cap.
        for i in 0..n {
            if grab_pinned && i == grab_idx {
                vel[i] = [0.0, 0.0];
                continue;
            }
            vel[i][0] = (vel[i][0] + acc[i][0] * sub_dt) * damp_factor;
            vel[i][1] = (vel[i][1] + acc[i][1] * sub_dt) * damp_factor;
            let spd = vel[i][0].hypot(vel[i][1]);
            if spd > 1600.0 {
                let s = 1600.0 / spd;
                vel[i][0] *= s;
                vel[i][1] *= s;
            }
            pos[i][0] += vel[i][0] * sub_dt;
            pos[i][1] += vel[i][1] * sub_dt;
        }

        // 4. Soft orb-to-orb collision parting with tangential slip + momentum impulse transfer.
        for i in 0..n {
            for j in (i + 1)..n {
                let both_mut = physics.orbs[i].is_mutation && physics.orbs[j].is_mutation;
                let min_dist =
                    physics.orbs[i].r + physics.orbs[j].r + if both_mut { 36.0 } else { 24.0 };
                let dx = pos[j][0] - pos[i][0];
                let dy = pos[j][1] - pos[i][1];
                let dist = dx.hypot(dy);
                if dist < min_dist {
                    let (nx, ny) = if dist > 0.01 {
                        (dx / dist, dy / dist)
                    } else {
                        let ang = ((i * 7 + j * 13) as f32) * 1.13;
                        (ang.cos(), ang.sin())
                    };
                    let overlap = min_dist - dist;
                    let pen = overlap * 0.44;
                    let wi: f32 = if grab_pinned && i == grab_idx {
                        0.0
                    } else if hops[i].is_some() {
                        0.24
                    } else {
                        0.85
                    };
                    let wj: f32 = if grab_pinned && j == grab_idx {
                        0.0
                    } else if hops[j].is_some() {
                        0.24
                    } else {
                        0.85
                    };
                    let wsum = (wi + wj).max(0.001);
                    let slip_sign = if (i + j).is_multiple_of(2) { 1.0 } else { -1.0 };
                    let slip = if hops[i].is_some() != hops[j].is_some() {
                        pen * 0.24 * slip_sign
                    } else {
                        0.0
                    };
                    let tx = -ny * slip;
                    let ty = nx * slip;
                    pos[i][0] -= (nx * pen - tx) * (wi / wsum);
                    pos[i][1] -= (ny * pen - ty) * (wi / wsum);
                    pos[j][0] += (nx * pen + tx) * (wj / wsum);
                    pos[j][1] += (ny * pen + ty) * (wj / wsum);

                    let v_rel = (vel[j][0] - vel[i][0]) * nx + (vel[j][1] - vel[i][1]) * ny;
                    if v_rel < -4.0 {
                        let imp = (-v_rel * 0.42).min(180.0);
                        vel[i][0] -= (nx * imp - ny * imp * 0.18 * slip_sign) * (wi / wsum);
                        vel[i][1] -= (ny * imp + nx * imp * 0.18 * slip_sign) * (wi / wsum);
                        vel[j][0] += (nx * imp + ny * imp * 0.18 * slip_sign) * (wj / wsum);
                        vel[j][1] += (ny * imp - nx * imp * 0.18 * slip_sign) * (wj / wsum);
                    }
                }
            }
        }

        // 5. Glass membrane containment with soft radial cushion bounce.
        for i in 0..n {
            if grab_pinned && i == grab_idx {
                continue;
            }
            let max_r = (physics.max_well_radius - physics.orbs[i].r - 18.0).max(48.0);
            let rx = pos[i][0] - physics.well_cx;
            let ry = pos[i][1] - physics.well_cy;
            let rd = rx.hypot(ry);
            if rd > max_r && rd > 1e-3 {
                let nx = rx / rd;
                let ny = ry / rd;
                pos[i][0] = physics.well_cx + nx * max_r;
                pos[i][1] = physics.well_cy + ny * max_r;
                let v_rad = vel[i][0] * nx + vel[i][1] * ny;
                if v_rad > 0.0 {
                    vel[i][0] -= 1.28 * v_rad * nx;
                    vel[i][1] -= 1.28 * v_rad * ny;
                }
            }
        }
    }

    let mut max_moved: f32 = 0.0;
    let mut max_peer_speed: f32 = 0.0;
    for (i, p) in pos.iter().enumerate() {
        let moved_this_step = (p[0] - initial_pos[i][0]).hypot(p[1] - initial_pos[i][1]);
        let spd = vel[i][0].hypot(vel[i][1]);
        if i != grab_idx && hops[i].is_some() {
            max_moved = max_moved.max(moved_this_step);
            max_peer_speed = max_peer_speed.max(spd);
        }
        let drift_from_base = (p[0] - physics.orbs[i].base_x).hypot(p[1] - physics.orbs[i].base_y);
        let key = (physics.host_id.clone(), physics.orbs[i].path.clone());
        let was_organized = origin_placements
            .get(&physics.orbs[i].path)
            .is_some_and(|o| o.organized);
        let in_cluster = hops[i].is_some();
        if drift_from_base < 0.8 && !in_cluster {
            st.orb_offsets.remove(&key);
        } else {
            st.orb_offsets.insert(
                key,
                OrbPlacement {
                    rel: physics.world_to_rel(*p),
                    organized: in_cluster || was_organized,
                },
            );
        }
        if let Some(m) = st.orb_drag.as_mut() {
            if spd > 1.5 {
                m.orb_vel.insert(physics.orbs[i].path.clone(), vel[i]);
            } else {
                m.orb_vel.remove(&physics.orbs[i].path);
            }
        }
    }

    let mut edge_tension = HashMap::new();
    let mut max_tension: f32 = 0.0;
    for &(u, v, _, _) in &physics.clone_edges {
        if hops[u].is_none() || hops[v].is_none() {
            continue;
        }
        let dist = (pos[v][0] - pos[u][0]).hypot(pos[v][1] - pos[u][1]);
        let rest = clone_band_rest_distance(physics.orbs[u].r, physics.orbs[v].r);
        let t = ((dist - rest) / 130.0).clamp(0.0, 1.0);
        if t > 0.01 {
            max_tension = max_tension.max(t);
            edge_tension.insert(
                sorted_edge_key(&physics.orbs[u].path, &physics.orbs[v].path),
                t,
            );
        }
    }

    (edge_tension, max_tension, max_moved, max_peer_speed)
}
