mod handler;
mod momentum;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use pulse_protocol::FileNode;
use rune::Spring;
use rune::tok::motion;

use crate::orbit::layout::PlacedRepoWell;
use crate::state::AppState;

pub use handler::apply_orb_drag;
pub use momentum::{MomentumStepParams, step_rubberband_momentum};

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
            if is_grabbed {
                Self {
                    grabbed: true,
                    in_cluster: true,
                    active_in_well: true,
                    z_boost: 30,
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
