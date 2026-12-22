use std::cell::Cell;

use rune::{Drag, MagnifyEvent, Phase, Tx, WheelEvent};

pub const MIN_SCALE: f32 = 0.45;
pub const MAX_SCALE: f32 = 3.2;
const DRAG_THRESHOLD: f32 = 3.0;
const NOTCH_STEP: f32 = 1.15;

/// Semantic spatial camera for the Orbital Constellation stage.
///
/// Unlike a flat bitmap/transform scale, `OrbitCamera` projects world-space well & orb
/// coordinates into screen space while keeping HUD nameplates, typography, borders, and
/// GPU curve hairlines crisp at native 1x resolution — unlocking more labels and breathing
/// room organically as the user zooms in.
#[derive(Clone, Debug)]
pub struct OrbitCamera {
    scale: f32,
    pan: [f32; 2],
    viewport: Cell<[f32; 2]>,
    content_h: Cell<f32>,
    dragging: bool,
    drag_moved: bool,
    drag_origin_pan: [f32; 2],
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self::new()
    }
}

impl OrbitCamera {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            pan: [0.0, 0.0],
            viewport: Cell::new([1280.0, 720.0]),
            content_h: Cell::new(720.0),
            dragging: false,
            drag_moved: false,
            drag_origin_pan: [0.0, 0.0],
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn pan(&self) -> [f32; 2] {
        self.pan
    }

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn is_default(&self) -> bool {
        (self.scale - 1.0).abs() < 0.005 && self.pan[0].abs() < 0.5 && self.pan[1].abs() < 0.5
    }

    pub fn set_viewport(&self, vp: [f32; 2]) {
        if vp[0].is_finite() && vp[1].is_finite() && vp[0] > 1.0 && vp[1] > 1.0 {
            self.viewport.set(vp);
        }
    }

    pub fn set_content_height(&self, h: f32) {
        if h.is_finite() && h > 1.0 {
            self.content_h.set(h);
        }
    }

    /// Projects a world-space point `[wx, wy]` into viewport screen coordinates.
    /// At `scale == 1.0, pan == [0.0, 0.0]` this is the exact 1:1 identity.
    pub fn project(&self, world: [f32; 2]) -> [f32; 2] {
        let vp = self.viewport.get();
        let vcx = vp[0] * 0.5;
        let vcy = vp[1] * 0.5;
        [
            vcx + self.pan[0] + (world[0] - vcx) * self.scale,
            vcy + self.pan[1] + (world[1] - vcy) * self.scale,
        ]
    }

    /// Sub-linear orb radius scale: spacing grows linearly (`scale`) while orb radii grow
    /// more gently when zooming in (`scale^0.42`) so dense clusters physically bloom open.
    pub fn orb_radius_scale(&self) -> f32 {
        if self.scale >= 1.0 {
            self.scale.powf(0.42)
        } else {
            self.scale.powf(0.75)
        }
    }

    /// Zooms to `target_scale` keeping the world point under `anchor` (viewport px) fixed.
    /// Does NOT force `tx.instant()` so Rune's spring `frame_motion` glides organically.
    pub fn zoom_at(&mut self, target_scale: f32, anchor: [f32; 2], instant: bool, tx: &mut Tx) {
        if !target_scale.is_finite() || !anchor[0].is_finite() || !anchor[1].is_finite() {
            return;
        }
        let next = target_scale.clamp(MIN_SCALE, MAX_SCALE);
        if (next - self.scale).abs() < 1e-4 {
            return;
        }
        let vp = self.viewport.get();
        let vcx = vp[0] * 0.5;
        let vcy = vp[1] * 0.5;
        let ax = anchor[0] - vcx;
        let ay = anchor[1] - vcy;
        let ratio = next / self.scale.max(0.01);
        self.pan = [
            ax - (ax - self.pan[0]) * ratio,
            ay - (ay - self.pan[1]) * ratio,
        ];
        self.scale = next;
        if instant {
            tx.instant();
        }
    }

    /// Smoothly zooms by `factor` around the viewport center.
    pub fn zoom_by(&mut self, factor: f32, tx: &mut Tx) {
        let vp = self.viewport.get();
        self.zoom_at(self.scale * factor, [vp[0] * 0.5, vp[1] * 0.5], false, tx);
    }

    /// Smoothly springs back to 100% centered overview.
    pub fn reset(&mut self) {
        self.scale = 1.0;
        self.pan = [0.0, 0.0];
        self.dragging = false;
        self.drag_moved = false;
    }

    /// Handles mouse wheel / trackpad scroll:
    /// - Two-finger touch pan or Shift/Alt+wheel pans 1:1.
    /// - On overflowing portrait/vertical stacks at 100% zoom, plain wheel scrolls vertically
    ///   through the stack (while Ctrl/Cmd+wheel or trackpad pinch zooms anytime).
    /// - Otherwise, plain wheel or Ctrl/Cmd+wheel zooms around cursor.
    pub fn handle_wheel(&mut self, ev: WheelEvent, tx: &mut Tx) -> bool {
        let pan_gesture = ev.touch || ev.mods.shift || ev.mods.alt;
        if pan_gesture {
            let dx = if ev.dx.is_finite() { ev.dx } else { 0.0 };
            let dy = if ev.dy.is_finite() { ev.dy } else { 0.0 };
            if dx == 0.0 && dy == 0.0 {
                return false;
            }
            self.pan[0] += dx;
            self.pan[1] += dy;
            tx.instant();
            return true;
        }

        let dy = ev.unrouted_dy.unwrap_or(ev.dy);
        if !dy.is_finite() || dy.abs() < 1e-4 {
            return false;
        }

        let overflow_y = (self.content_h.get() - self.viewport.get()[1]).max(0.0);
        if overflow_y > 4.0
            && (self.scale - 1.0).abs() < 0.01
            && !ev.mods.ctrl
            && !ev.mods.cmd
            && !ev.mods.logo
        {
            let step = if ev.precise {
                dy
            } else if let Some(ticks) = ev.ticks.filter(|t| t.is_finite() && t.abs() > 1e-3) {
                ticks * 68.0
            } else {
                dy
            };
            self.pan[1] = (self.pan[1] + step).clamp(-overflow_y, 0.0);
            if ev.precise {
                tx.instant();
            }
            return true;
        }

        let (factor, instant) = if ev.precise {
            let f = (dy.clamp(-36.0, 36.0) * 0.0065).exp();
            (f, true)
        } else if let Some(ticks) = ev.ticks.filter(|t| t.is_finite() && t.abs() > 1e-3) {
            (NOTCH_STEP.powf(ticks.clamp(-2.5, 2.5)), false)
        } else {
            let steps = (dy / 40.0).clamp(-1.5, 1.5);
            let f = if steps.abs() < 0.35 {
                NOTCH_STEP.powf(dy.signum())
            } else {
                NOTCH_STEP.powf(steps)
            };
            (f, false)
        };

        self.zoom_at(self.scale * factor, [ev.x, ev.y], instant, tx);
        true
    }

    /// Handles native trackpad pinch magnification around the pointer.
    pub fn handle_magnify(&mut self, ev: MagnifyEvent, tx: &mut Tx) -> bool {
        if !ev.delta.is_finite() {
            return false;
        }
        let factor = if let Some(ticks) = ev.ticks.filter(|t| t.is_finite() && *t != 0.0) {
            NOTCH_STEP.powf(ticks.clamp(-2.5, 2.5))
        } else {
            (1.0 + ev.delta).clamp(0.5, 2.0)
        };
        self.zoom_at(self.scale * factor, [ev.x, ev.y], !ev.wheel, tx);
        true
    }

    /// Handles pointer drag on the stage background to pan 1:1 (and double-click to reset).
    /// Returns `true` when a double-click reset was triggered.
    pub fn handle_drag(&mut self, d: &Drag, tx: &mut Tx) -> bool {
        match d.phase {
            Phase::Down => {
                self.drag_origin_pan = self.pan;
                self.drag_moved = false;
                self.dragging = false;
                false
            }
            Phase::Move => {
                if !d.dx.is_finite() || !d.dy.is_finite() {
                    return false;
                }
                if !self.drag_moved && d.dx.hypot(d.dy) < DRAG_THRESHOLD {
                    return false;
                }
                self.drag_moved = true;
                self.dragging = true;
                self.pan = [
                    self.drag_origin_pan[0] + d.dx,
                    self.drag_origin_pan[1] + d.dy,
                ];
                tx.instant();
                false
            }
            Phase::Up => {
                let was_moved = self.drag_moved;
                self.dragging = false;
                self.drag_moved = false;
                if d.cancelled() && was_moved {
                    self.pan = self.drag_origin_pan;
                    tx.instant();
                    return false;
                }
                if !was_moved && d.clicks == 2 {
                    self.reset();
                    return true;
                }
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_at_keeps_world_point_under_cursor_pinned() {
        let mut cam = OrbitCamera::new();
        cam.set_viewport([1200.0, 800.0]);
        let cursor = [820.0, 290.0];
        let world_pt = cursor; // at scale=1, pan=[0,0], world == screen
        let mut tx = Tx::default();

        cam.zoom_at(2.0, cursor, false, &mut tx);
        let projected = cam.project(world_pt);
        assert!((projected[0] - cursor[0]).abs() < 0.01);
        assert!((projected[1] - cursor[1]).abs() < 0.01);
        assert!(cam.orb_radius_scale() < cam.scale());
    }
}
