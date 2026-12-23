use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use pulse_protocol::FileNode;
use rune::tok::motion;
use rune::{Drag, Phase, Spring, Tx};

use crate::orbit::layout::PlacedRepoWell;
use crate::state::{AppState, OrbDragState, OrbPlacement, now_ms};

/// Elastic pickup/rebound scale spring for individual file orbs.
pub const ORB_SCALE_SPRING: Spring = Spring::new(0.30, 0.34);

/// Base (un-offset) snapshot of a single file orb inside a repo well.
#[derive(Clone, Debug)]
pub struct OrbBaseNode {
    pub path: String,
    pub base_x: f32,
    pub base_y: f32,
    pub r: f32,
    pub is_mutation: bool,
}

/// Shared well-local physics graph captured per rendered repo well so dragging any
/// orb can run elastic rubber-band clone relaxation without recomputing layout.
#[derive(Clone, Debug)]
pub struct WellPhysicsModel {
    pub host_id: String,
    pub repo_root: String,
    pub well_cx: f32,
    pub well_cy: f32,
    pub well_radius: f32,
    /// Neighbor-aware maximum membrane radius (caps orb leash so wells never collide).
    pub max_well_radius: f32,
    pub orbs: Vec<OrbBaseNode>,
    /// Deduplicated undirected clone edges `(idx_a, idx_b, shared_lines, is_stem_twin)`.
    pub clone_edges: Vec<(usize, usize, u32, bool)>,
}

impl WellPhysicsModel {
    pub fn from_base_well(
        host_id: &str,
        well: &PlacedRepoWell,
        max_well_radius: f32,
        file_by_path: &HashMap<&str, &FileNode>,
    ) -> Arc<Self> {
        let orbs: Vec<OrbBaseNode> = well
            .orbs
            .iter()
            .map(|o| OrbBaseNode {
                path: o.path.clone(),
                base_x: o.cx,
                base_y: o.cy,
                r: o.r,
                is_mutation: o.is_mutation,
            })
            .collect();
        let idx_by_path: HashMap<&str, usize> = orbs
            .iter()
            .enumerate()
            .map(|(i, o)| (o.path.as_str(), i))
            .collect();

        let mut seen: HashSet<(usize, usize)> = HashSet::new();
        let mut clone_edges: Vec<(usize, usize, u32, bool)> = Vec::new();
        for (i, orb) in orbs.iter().enumerate() {
            let Some(file) = file_by_path.get(orb.path.as_str()) else {
                continue;
            };
            for link in &file.clones {
                let Some(&j) = idx_by_path.get(link.peer_path.as_str()) else {
                    continue;
                };
                if i == j {
                    continue;
                }
                let pair = if i < j { (i, j) } else { (j, i) };
                if seen.insert(pair) {
                    clone_edges.push((pair.0, pair.1, link.shared_lines, link.is_stem_twin));
                }
            }
        }

        Arc::new(Self {
            host_id: host_id.to_string(),
            repo_root: well.root.clone(),
            well_cx: well.cx,
            well_cy: well.cy,
            well_radius: well.radius.max(32.0),
            max_well_radius: max_well_radius.max(well.radius.max(32.0)),
            orbs,
            clone_edges,
        })
    }

    pub fn current_world_pos(&self, orb_idx: usize, st: &AppState) -> [f32; 2] {
        let o = &self.orbs[orb_idx];
        if let Some(p) = st.orb_offsets.get(&(self.host_id.clone(), o.path.clone())) {
            [
                self.well_cx + p.rel[0] * self.well_radius,
                self.well_cy + p.rel[1] * self.well_radius,
            ]
        } else {
            [o.base_x, o.base_y]
        }
    }

    pub fn world_to_rel(&self, world: [f32; 2]) -> [f32; 2] {
        let r = self.well_radius.max(32.0);
        [(world[0] - self.well_cx) / r, (world[1] - self.well_cy) / r]
    }

    /// Breadth-first hop distances from `start_idx` along undirected clone bonds.
    pub fn clone_hops(&self, start_idx: usize) -> Vec<Option<u8>> {
        let mut hops = vec![None; self.orbs.len()];
        if start_idx >= self.orbs.len() {
            return hops;
        }
        let mut adj: Vec<Vec<usize>> = vec![Vec::new(); self.orbs.len()];
        for &(a, b, _, _) in &self.clone_edges {
            adj[a].push(b);
            adj[b].push(a);
        }
        let mut q = VecDeque::new();
        hops[start_idx] = Some(0);
        q.push_back(start_idx);
        while let Some(u) = q.pop_front() {
            let d = hops[u].unwrap_or(0);
            if d >= 4 {
                continue;
            }
            for &v in &adj[u] {
                if hops[v].is_none() {
                    hops[v] = Some(d + 1);
                    q.push_back(v);
                }
            }
        }
        hops
    }
}

/// Computes per-well maximum expanded radius so dragging orbs near the rim expands the
/// membrane organically without colliding into neighboring wells or crests.
pub fn compute_max_well_radii(wells: &[PlacedRepoWell]) -> Vec<f32> {
    if wells.len() <= 1 {
        return wells.iter().map(|w| w.radius * 1.38).collect();
    }
    wells
        .iter()
        .enumerate()
        .map(|(i, w)| {
            let mut min_clearance = w.radius * 0.28;
            for (j, other) in wells.iter().enumerate() {
                if i == j {
                    continue;
                }
                let dx = other.cx - w.cx;
                let dy = other.cy - w.cy;
                let dist = dx.hypot(dy);
                let vertical_crest_pad = if dy > 20.0 && dx.abs() < (w.radius + other.radius) {
                    52.0
                } else {
                    24.0
                };
                let gap = dist - w.radius - other.radius - vertical_crest_pad;
                min_clearance = min_clearance.min(gap.max(0.0));
            }
            w.radius + min_clearance.max(0.0)
        })
        .collect()
}

/// Visual/motion tuning for a single file orb during or right after an elastic orb drag.
#[derive(Clone, Copy, Debug)]
pub struct OrbDragFeel {
    pub grabbed: bool,
    pub in_cluster: bool,
    pub active_in_well: bool,
    pub z_boost: i16,
    pub lift_scale: f32,
    pub plate_tilt: f32,
    pub spring: Spring,
}

impl OrbDragFeel {
    pub fn for_orb(
        s: &AppState,
        host_id: &str,
        repo_root: &str,
        path: &str,
        now: u64,
        reduced_motion: bool,
        fallback_spring: Spring,
    ) -> Self {
        let Some(drag) = s.orb_drag.as_ref() else {
            return Self::resting(fallback_spring);
        };
        if drag.host_id != host_id || drag.repo_root != repo_root {
            return Self::resting(fallback_spring);
        }
        let recently_released = drag
            .released_ms
            .is_some_and(|ts| now.saturating_sub(ts) < 1_100);
        if !drag.dragging && !recently_released {
            return Self::resting(fallback_spring);
        }
        let is_grabbed = !drag.path.is_empty() && drag.path == path;
        let in_cluster = drag.cluster_paths.iter().any(|p| p == path);

        if reduced_motion {
            return Self {
                grabbed: is_grabbed && drag.dragging,
                in_cluster,
                active_in_well: true,
                z_boost: if is_grabbed {
                    30
                } else if in_cluster {
                    18
                } else {
                    0
                },
                lift_scale: 1.0,
                plate_tilt: 0.0,
                spring: motion::SNAP,
            };
        }

        if drag.dragging {
            // During live 60Hz drag, `step_rubberband_momentum` already integrates full
            // spring-mass-damper momentum on every peer; use tight critically-damped Rune
            // springs purely for 60Hz->120Hz smoothing so there is zero double-bounce lag.
            if is_grabbed {
                Self {
                    grabbed: true,
                    in_cluster: true,
                    active_in_well: true,
                    z_boost: 30,
                    // Composes cleanly with `group_scale(1.06)` -> ~1.10x peak without snap.
                    lift_scale: 1.04,
                    plate_tilt: (drag.vel[0] / 3600.0).clamp(-0.028, 0.028),
                    spring: Spring::new(0.045, 0.0),
                }
            } else if in_cluster {
                let max_t = drag.max_tension_for(path);
                Self {
                    grabbed: false,
                    in_cluster: true,
                    active_in_well: true,
                    z_boost: 18,
                    lift_scale: 1.0 + max_t * 0.045,
                    plate_tilt: (drag.vel[0] / 5200.0).clamp(-0.02, 0.02) * max_t,
                    spring: Spring::new(0.055, 0.0),
                }
            } else {
                Self {
                    grabbed: false,
                    in_cluster: false,
                    active_in_well: true,
                    z_boost: 0,
                    lift_scale: 1.0,
                    plate_tilt: 0.0,
                    spring: Spring::new(0.075, 0.0),
                }
            }
        } else {
            // Post-release juicy elastic settle scaled directly to peak rubber-band tension
            // (lively slingshot rebound while staying matched with cluster chord springs).
            let rt = drag.release_tension.clamp(0.0, 1.0);
            if is_grabbed {
                Self {
                    grabbed: false,
                    in_cluster: true,
                    active_in_well: true,
                    z_boost: 24,
                    lift_scale: 1.0,
                    plate_tilt: 0.0,
                    spring: Spring::new(0.32 + rt * 0.06, 0.22 + rt * 0.14),
                }
            } else if in_cluster {
                Self {
                    grabbed: false,
                    in_cluster: true,
                    active_in_well: true,
                    z_boost: 14,
                    lift_scale: 1.0,
                    plate_tilt: 0.0,
                    spring: Spring::new(0.34 + rt * 0.08, 0.26 + rt * 0.18),
                }
            } else {
                Self {
                    grabbed: false,
                    in_cluster: false,
                    active_in_well: true,
                    z_boost: 0,
                    lift_scale: 1.0,
                    plate_tilt: 0.0,
                    spring: Spring::new(0.30, 0.20),
                }
            }
        }
    }

    fn resting(fallback_spring: Spring) -> Self {
        Self {
            grabbed: false,
            in_cluster: false,
            active_in_well: false,
            z_boost: 0,
            lift_scale: 1.0,
            plate_tilt: 0.0,
            spring: fallback_spring,
        }
    }
}

/// Ideal comfortable center-to-center spacing between two rubber-band bonded orbs so both orbs,
/// their `≈ NL` chord pill, and dual full nameplates breathe cleanly side-by-side in screenshots.
pub fn clone_band_rest_distance(r_a: f32, r_b: f32) -> f32 {
    r_a + r_b + 84.0
}

pub fn sorted_edge_key(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_string(), b.to_string())
    } else {
        (b.to_string(), a.to_string())
    }
}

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
#[allow(clippy::too_many_arguments)]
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
            // Capture starting world position in `d.data_xy` so drag works identically across zoom/pan.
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

            // Update pointer velocity first so elastic whip transfer sees the live swipe direction.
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
                orb_idx,
                &origin_snapshot,
                drag_world_vel,
                true,
                2,
                dt_secs,
                3.4,
            );

            let mut need_repeat = false;
            if let Some(m) = st.orb_drag.as_mut() {
                m.edge_tension = edge_tension;
                // Gate repeat strictly on real peer displacement (`max_moved > 0.25`) so static
                // wall/neighbor contact can never spin a 60Hz loop while holding the pointer still.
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

            // Inject grabbed flick momentum + elastic slingshot impulse proportional to live stretch!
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
                    // Elastic slingshot impulse along every stretched clone bond proportional to stretch force.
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

            // Lively momentum coast & elastic settle (grabbed orb unpinned so the cluster slingshots
            // smoothly with follow-through while staying cleanly cushioned inside the glass membrane).
            let coast_steps = if reduced_motion { 4 } else { 11 };
            let (post_tension, post_peak, _, _) = step_rubberband_momentum(
                st,
                physics,
                orb_idx,
                &origin_snapshot,
                [0.0, 0.0],
                false,
                coast_steps,
                0.18,
                3.2,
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

fn orb_mass(r: f32) -> f32 {
    (r / 28.0).clamp(0.72, 1.85)
}

fn edge_stiffness(shared_lines: u32, is_stem_twin: bool, stretch: f32) -> f32 {
    // Lively underdamped harmonic spring constant (ω_n ≈ 8.5–12 rad/s with damping ≈ 3.4 -> ζ ≈ 0.18)
    // so bonded twins whip and slingshot responsively proportional to elastic stretch.
    let base_k = if shared_lines >= 20 {
        92.0
    } else if shared_lines >= 8 {
        74.0
    } else if is_stem_twin {
        60.0
    } else {
        66.0
    };
    // Nonlinear rubber band: accelerates noticeably harder as elastic stretch increases.
    base_k * (1.0 + (stretch / 180.0).min(1.1))
}

/// Steps spring-mass-damper rubber-band momentum physics over the clone graph inside `physics`.
///
/// Bonded peers accumulate real velocity proportional to elastic stretch force (and inverse orb
/// mass), inherit subtle swipe whip from the dragged orb, impart collision momentum when parting
/// bystanders, and cushion off the glass well membrane.
/// Returns `(edge_tension_map, max_tension, max_peer_movement_px, max_peer_speed_px_s)`.
#[allow(clippy::too_many_arguments)]
pub fn step_rubberband_momentum(
    st: &mut AppState,
    physics: &WellPhysicsModel,
    grab_idx: usize,
    origin_placements: &HashMap<String, OrbPlacement>,
    drag_world_vel: [f32; 2],
    grab_pinned: bool,
    substeps: usize,
    total_dt: f32,
    damping: f32,
) -> (HashMap<(String, String), f32>, f32, f32, f32) {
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
                // Elastic whip coupling: fast pointer sweeps impart pulling + tangential momentum,
                // never rigid push-rod repulsion when reversing back toward the peer.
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
                // Soft anti-collapse spring keeps bonded twins fanned out cleanly instead of stacking.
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

                    // Apply restitution momentum impulse ONLY on approaching collisions (`v_rel < 0`)
                    // so static resting contact never pumps artificial energy into a 60Hz loop.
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

    // Persist updated normalized placements and live velocities back into AppState.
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

    // Compute live normalized rubber-band tension along every clone edge in the pulled cluster.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_physics() -> WellPhysicsModel {
        WellPhysicsModel {
            host_id: "dev".into(),
            repo_root: "/repo".into(),
            well_cx: 400.0,
            well_cy: 400.0,
            well_radius: 260.0,
            max_well_radius: 340.0,
            orbs: vec![
                OrbBaseNode {
                    path: "a.ts".into(),
                    base_x: 320.0,
                    base_y: 360.0,
                    r: 26.0,
                    is_mutation: true,
                },
                OrbBaseNode {
                    path: "b.ts".into(),
                    base_x: 540.0,
                    base_y: 440.0,
                    r: 24.0,
                    is_mutation: true,
                },
                OrbBaseNode {
                    path: "c.ts".into(),
                    base_x: 360.0,
                    base_y: 420.0,
                    r: 22.0,
                    is_mutation: true,
                },
            ],
            // a.ts <-> b.ts share 28 duplicate lines; c.ts is an unbonded bystander
            clone_edges: vec![(0, 1, 28, false)],
        }
    }

    #[test]
    fn pulling_cloned_orb_reels_twin_closer_like_rubberband() {
        let mut st = AppState::new_live();
        let physics = test_physics();
        // Pull a.ts to (230, 290)
        st.orb_offsets.insert(
            ("dev".into(), "a.ts".into()),
            OrbPlacement {
                rel: physics.world_to_rel([230.0, 290.0]),
                organized: true,
            },
        );
        let origins = HashMap::new();

        let initial_dist = (540.0f32 - 230.0).hypot(440.0 - 290.0);
        let (tensions, max_t, max_moved, max_spd) = step_rubberband_momentum(
            &mut st,
            &physics,
            0,
            &origins,
            [-400.0, -200.0],
            true,
            6,
            0.12,
            5.6,
        );
        assert!(
            max_t > 0.1,
            "stretched clone band should report live tension"
        );
        assert!(max_moved > 5.0, "twin should actively reel in");
        assert!(max_spd > 40.0, "twin should carry real elastic velocity");
        assert!(tensions.contains_key(&sorted_edge_key("a.ts", "b.ts")));

        let b_pos = physics.current_world_pos(1, &st);
        let new_dist = (b_pos[0] - 230.0).hypot(b_pos[1] - 290.0);
        assert!(
            new_dist < initial_dist - 20.0,
            "bonded twin b.ts should be reeled toward pulled a.ts"
        );
        assert!(
            st.orb_offsets
                .get(&("dev".into(), "b.ts".into()))
                .is_some_and(|p| p.organized),
            "reeled twin should be marked organized for screenshot clarity"
        );

        // Repeated ticks reel b.ts cleanly to comfortable rest spacing
        for _ in 0..16 {
            let _ = step_rubberband_momentum(
                &mut st,
                &physics,
                0,
                &origins,
                [0.0, 0.0],
                true,
                2,
                0.04,
                5.6,
            );
        }
        let b_final = physics.current_world_pos(1, &st);
        let final_dist = (b_final[0] - 230.0).hypot(b_final[1] - 290.0);
        let rest = clone_band_rest_distance(26.0, 24.0);
        assert!(
            final_dist <= rest + 22.0,
            "twin should settle near rest distance ({rest}), got {final_dist}"
        );
    }

    #[test]
    fn hard_elastic_pull_imparts_stronger_momentum_than_gentle_pull() {
        let physics = test_physics();
        let origins = HashMap::new();

        // Gentle pull: a.ts stretched slightly past rest
        let mut st_gentle = AppState::new_live();
        st_gentle.orb_offsets.insert(
            ("dev".into(), "a.ts".into()),
            OrbPlacement {
                rel: physics.world_to_rel([360.0, 390.0]),
                organized: true,
            },
        );
        let (_, _, _, spd_gentle) = step_rubberband_momentum(
            &mut st_gentle,
            &physics,
            0,
            &origins,
            [0.0, 0.0],
            true,
            3,
            0.05,
            5.6,
        );

        // Hard pull: a.ts yanked far across the well
        let mut st_hard = AppState::new_live();
        st_hard.orb_offsets.insert(
            ("dev".into(), "a.ts".into()),
            OrbPlacement {
                rel: physics.world_to_rel([170.0, 250.0]),
                organized: true,
            },
        );
        let (_, _, _, spd_hard) = step_rubberband_momentum(
            &mut st_hard,
            &physics,
            0,
            &origins,
            [-500.0, -300.0],
            true,
            3,
            0.05,
            5.6,
        );

        assert!(
            spd_hard > spd_gentle * 2.5,
            "hard elastic stretch must impart much stronger peer momentum: hard={spd_hard:.1} vs gentle={spd_gentle:.1}"
        );
    }

    #[test]
    fn dragging_orb_into_bystander_parts_bystander_without_overlap() {
        let mut st = AppState::new_live();
        let physics = test_physics();
        // Move a.ts directly onto bystander c.ts (360, 420)
        st.orb_offsets.insert(
            ("dev".into(), "a.ts".into()),
            OrbPlacement {
                rel: physics.world_to_rel([360.0, 420.0]),
                organized: true,
            },
        );
        let origins = HashMap::new();
        let _ = step_rubberband_momentum(
            &mut st,
            &physics,
            0,
            &origins,
            [0.0, 0.0],
            true,
            8,
            0.14,
            5.6,
        );
        let c_pos = physics.current_world_pos(2, &st);
        let sep = (c_pos[0] - 360.0).hypot(c_pos[1] - 420.0);
        assert!(
            sep > 25.0,
            "bystander c.ts should glide aside when orb a.ts is pulled onto it, sep={sep}"
        );
        assert!(
            st.orb_offsets
                .get(&("dev".into(), "c.ts".into()))
                .is_some_and(|p| !p.organized),
            "bumped bystander should NOT be marked organized"
        );
    }
}
