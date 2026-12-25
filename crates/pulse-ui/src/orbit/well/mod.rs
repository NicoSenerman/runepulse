mod drag;
mod layer;
#[cfg(test)]
mod tests;
mod tethers;

use rune::Spring;
use rune::tok::motion;

use crate::state::AppState;

pub use layer::add_repo_well_layer;
pub use tethers::{
    AgentTetherSpec, CloneChordSpec, ClonePillSpec, build_agent_tether, build_clone_chord,
    build_clone_midpoint_pill, clone_chord_ctrl,
};

/// Taut magnetic-glass spring for pickup scale lift & settle rebound.
pub(super) const JELLY_SCALE_SPRING: Spring = Spring::new(0.36, 0.30);
/// Crisp damped swing spring for repo crest tilt.
pub(super) const CREST_TILT_SPRING: Spring = Spring::new(0.28, 0.22);
/// Slightly livelier swing spring for orbiting agent satellites (shared with `nodes.rs`).
pub const BEACON_TILT_SPRING: Spring = Spring::new(0.32, 0.28);

/// Per-repo live drag feel: hand-locked membrane + GPU 360° liquid ellipse stretch +
/// mass-weighted gravitational orb slosh + Z-elevation above neighboring wells.
#[derive(Clone, Copy, Debug)]
pub struct WellDragFeel {
    pub grabbed: bool,
    pub wobble_active: bool,
    pub z_lift: i16,
    pub well_spring: Spring,
    pub lift_scale: f32,
    pub stretch: [f32; 2],
    pub crest_tilt: f32,
    pub beacon_spring: Spring,
    pub beacon_tilt: f32,
    pub tether_spring: Spring,
}

impl WellDragFeel {
    pub fn resting() -> Self {
        Self {
            grabbed: false,
            wobble_active: false,
            z_lift: 0,
            well_spring: motion::SNAP,
            lift_scale: 1.0,
            stretch: [0.0, 0.0],
            crest_tilt: 0.0,
            beacon_spring: motion::SNAP,
            beacon_tilt: 0.0,
            tether_spring: motion::SNAP,
        }
    }

    pub fn for_repo(
        s: &AppState,
        host_id: &str,
        repo_root: &str,
        now: u64,
        reduced_motion: bool,
    ) -> Self {
        let Some(m) = s
            .repo_drag_motion
            .get(&(host_id.to_string(), repo_root.to_string()))
        else {
            return Self::resting();
        };
        if reduced_motion {
            return Self {
                grabbed: m.dragging,
                z_lift: if m.dragging { 25 } else { 0 },
                ..Self::resting()
            };
        }
        let recently_released = m
            .released_ms
            .is_some_and(|ts| now.saturating_sub(ts) < 1_100);
        if !m.dragging && !recently_released {
            return Self::resting();
        }
        if m.dragging {
            let mut sx = m.vel[0] / 1250.0;
            let mut sy = m.vel[1] / 1250.0;
            let mag = sx.hypot(sy);
            if mag > 1.0 {
                sx /= mag;
                sy /= mag;
            }
            Self {
                grabbed: true,
                wobble_active: true,
                z_lift: 25,
                well_spring: Spring::new(0.05, 0.0),
                lift_scale: 1.022,
                stretch: [sx, sy],
                crest_tilt: (m.vel[0] / 3200.0).clamp(-0.035, 0.035),
                beacon_spring: Spring::new(0.16, 0.28),
                beacon_tilt: (m.vel[0] / 2500.0).clamp(-0.045, 0.045),
                tether_spring: Spring::new(0.16, 0.24),
            }
        } else {
            Self {
                grabbed: false,
                wobble_active: true,
                z_lift: 25,
                well_spring: Spring::new(0.32, 0.14),
                lift_scale: 1.0,
                stretch: [0.0, 0.0],
                crest_tilt: 0.0,
                beacon_spring: Spring::new(0.30, 0.32),
                beacon_tilt: 0.0,
                tether_spring: Spring::new(0.28, 0.26),
            }
        }
    }

    /// Zoom-invariant mass-weighted orbital spring: light files bob nimbly while 800L+ monoliths
    /// carry heavier inertia without escaping the membrane perimeter.
    pub fn orb_spring(&self, line_count: Option<u32>, is_lockfile: bool) -> Spring {
        if !self.wobble_active {
            return motion::SNAP;
        }
        let mass = if is_lockfile {
            0.10
        } else {
            let lc = line_count.unwrap_or(120) as f32;
            ((lc - 80.0) / 720.0).clamp(0.0, 1.0)
        };
        Spring::new(0.12 + mass * 0.10, 0.20 + mass * 0.12)
    }
}
