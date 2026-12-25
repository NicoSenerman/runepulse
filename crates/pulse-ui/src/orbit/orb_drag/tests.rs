use std::collections::HashMap;

use crate::state::{AppState, OrbPlacement};

use super::momentum::{MomentumStepParams, step_rubberband_momentum};
use super::{OrbBaseNode, WellPhysicsModel, clone_band_rest_distance, sorted_edge_key};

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
        clone_edges: vec![(0, 1, 28, false)],
    }
}

#[test]
fn pulling_cloned_orb_reels_twin_closer_like_rubberband() {
    let mut st = AppState::new_live();
    let physics = test_physics();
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
        MomentumStepParams {
            grab_idx: 0,
            origin_placements: &origins,
            drag_world_vel: [-400.0, -200.0],
            grab_pinned: true,
            substeps: 6,
            total_dt: 0.12,
            damping: 5.6,
        },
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

    for _ in 0..16 {
        let _ = step_rubberband_momentum(
            &mut st,
            &physics,
            MomentumStepParams {
                grab_idx: 0,
                origin_placements: &origins,
                drag_world_vel: [0.0, 0.0],
                grab_pinned: true,
                substeps: 2,
                total_dt: 0.04,
                damping: 5.6,
            },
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
        MomentumStepParams {
            grab_idx: 0,
            origin_placements: &origins,
            drag_world_vel: [0.0, 0.0],
            grab_pinned: true,
            substeps: 3,
            total_dt: 0.05,
            damping: 5.6,
        },
    );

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
        MomentumStepParams {
            grab_idx: 0,
            origin_placements: &origins,
            drag_world_vel: [-500.0, -300.0],
            grab_pinned: true,
            substeps: 3,
            total_dt: 0.05,
            damping: 5.6,
        },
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
        MomentumStepParams {
            grab_idx: 0,
            origin_placements: &origins,
            drag_world_vel: [0.0, 0.0],
            grab_pinned: true,
            substeps: 8,
            total_dt: 0.14,
            damping: 5.6,
        },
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
