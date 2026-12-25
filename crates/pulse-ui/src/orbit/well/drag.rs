use std::time::Duration;

use rune::{Drag, Phase, Tx};

use crate::state::{AppState, RepoDragMotion, now_ms};

pub(super) fn apply_repo_drag(
    st: &mut AppState,
    host_id: &str,
    repo_root: &str,
    reduced_motion: bool,
    d: &mut Drag,
    tx: &mut Tx,
) {
    let key = (host_id.to_string(), repo_root.to_string());
    let now = now_ms();
    match d.phase {
        Phase::Down => {
            d.data_xy = st.repo_offsets.get(&key).copied().unwrap_or([0.0, 0.0]);
        }
        Phase::Move => {
            let already_moved = st.repo_drag_motion.get(&key).is_some_and(|m| m.moved);
            if !already_moved && d.dx.hypot(d.dy) < 3.0 {
                return;
            }
            let scale = st.active_camera().scale().max(0.25);
            let next = [d.data_xy[0] + d.dx / scale, d.data_xy[1] + d.dy / scale];
            let entry = st
                .repo_drag_motion
                .entry(key.clone())
                .or_insert_with(|| RepoDragMotion {
                    dragging: true,
                    moved: true,
                    vel: [0.0, 0.0],
                    released_ms: None,
                });
            entry.dragging = true;
            entry.moved = true;
            entry.released_ms = None;

            if tx.drag_repeat() {
                entry.vel = [entry.vel[0] * 0.55, entry.vel[1] * 0.55];
                if entry.vel[0].hypot(entry.vel[1]) < 14.0 {
                    entry.vel = [0.0, 0.0];
                } else if !reduced_motion {
                    tx.drag_repeat_after(Duration::from_millis(24));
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
                entry.vel = [
                    entry.vel[0] * 0.52 + vx * 0.48,
                    entry.vel[1] * 0.52 + vy * 0.48,
                ];
                if !reduced_motion && entry.vel[0].hypot(entry.vel[1]) >= 14.0 {
                    tx.drag_repeat_after(Duration::from_millis(24));
                }
            }

            st.repo_offsets.insert(key, next);
            if reduced_motion {
                tx.instant();
            } else {
                tx.animated();
            }
        }
        Phase::Up => {
            if d.cancelled {
                if d.data_xy == [0.0, 0.0] {
                    st.repo_offsets.remove(&key);
                } else {
                    st.repo_offsets.insert(key.clone(), d.data_xy);
                }
                st.repo_drag_motion.remove(&key);
                tx.instant();
                return;
            }
            let was_moved = st.repo_drag_motion.get(&key).is_some_and(|m| m.moved);
            if !was_moved {
                if d.clicks == 2 {
                    st.reset_active_zoom(tx);
                }
                return;
            }
            let raw_v = d.velocity();
            let speed = if raw_v[0].is_finite() && raw_v[1].is_finite() {
                raw_v[0].hypot(raw_v[1])
            } else {
                0.0
            };
            if !reduced_motion && speed > 90.0 {
                let scale = st.active_camera().scale().max(0.25);
                let carry_sx = (raw_v[0] * 0.036).clamp(-24.0, 24.0);
                let carry_sy = (raw_v[1] * 0.036).clamp(-24.0, 24.0);
                let cur = st.repo_offsets.get(&key).copied().unwrap_or(d.data_xy);
                st.repo_offsets.insert(
                    key.clone(),
                    [cur[0] + carry_sx / scale, cur[1] + carry_sy / scale],
                );
            }
            if let Some(m) = st.repo_drag_motion.get_mut(&key) {
                m.dragging = false;
                m.moved = false;
                m.vel = [0.0, 0.0];
                m.released_ms = Some(now);
            }
            if reduced_motion {
                tx.instant();
            } else {
                tx.animated();
            }
        }
    }
}
