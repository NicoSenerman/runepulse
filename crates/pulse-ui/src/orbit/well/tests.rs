use crate::state::{AppState, RepoDragMotion, now_ms};

use super::WellDragFeel;

#[test]
fn drag_feel_stretches_isotropically_lifts_z_and_weights_orbs_by_lines() {
    let mut st = AppState::new_live();
    let now = now_ms();
    st.repo_drag_motion.insert(
        ("devbox".into(), "/workspace/demo".into()),
        RepoDragMotion {
            dragging: true,
            moved: true,
            vel: [1200.0, 0.0],
            released_ms: None,
        },
    );

    let feel = WellDragFeel::for_repo(&st, "devbox", "/workspace/demo", now, false);
    assert!(feel.grabbed);
    assert!(feel.wobble_active);
    assert_eq!(feel.z_lift, 25);
    assert!(feel.lift_scale > 1.01);
    assert!(
        feel.stretch[0] > 0.8 && feel.stretch[1].abs() < 0.01,
        "horizontal drag should align shader stretch along +X"
    );
    assert!(
        feel.crest_tilt > 0.01,
        "crest should tilt with drag direction"
    );

    let light = feel.orb_spring(Some(60), false);
    let heavy = feel.orb_spring(Some(950), false);
    let lock = feel.orb_spring(Some(1625), true);
    assert!(heavy.duration > light.duration);
    assert!(heavy.bounce > light.bounce);
    assert!(lock.duration < heavy.duration);

    let reduced = WellDragFeel::for_repo(&st, "devbox", "/workspace/demo", now, true);
    assert!(reduced.grabbed);
    assert!(!reduced.wobble_active);
    assert_eq!(reduced.stretch, [0.0, 0.0]);
}
