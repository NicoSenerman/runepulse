use pulse_protocol::AgentInfo;
use rune::{El, Spring, Transition, el};

use crate::orbit::layout::PlacedAgentBeacon;
use crate::orbit::well::BEACON_TILT_SPRING;
use crate::state::HostRuntime;
use crate::views::agent_chip::{AgentChipLodSpec, build_agent_chip_lod};
use crate::views::stage::StageRenderCtx;

pub struct OrbitBeaconSpec<'a> {
    pub ctx: StageRenderCtx<'a>,
    pub host: &'a HostRuntime,
    pub agent: &'a AgentInfo,
    pub beacon: &'a PlacedAgentBeacon,
    pub blocked_total: usize,
    pub any_err: bool,
    pub focus_repo_on_click: Option<String>,
    pub frame_spring: Spring,
    pub tilt: f32,
    pub z_lift: i16,
}

pub fn build_orbit_agent_beacon(spec: OrbitBeaconSpec<'_>) -> El {
    let OrbitBeaconSpec {
        ctx,
        host: h,
        agent: a,
        beacon,
        blocked_total,
        any_err,
        focus_repo_on_click,
        frame_spring,
        tilt,
        z_lift,
    } = spec;
    let mut folded_ids = Vec::with_capacity(1 + beacon.extra_agent_ids.len());
    folded_ids.push(beacon.agent_id.clone());
    folded_ids.extend(beacon.extra_agent_ids.iter().cloned());
    let chip = build_agent_chip_lod(AgentChipLodSpec {
        state: ctx.s,
        host: h,
        agent: a,
        folded_ids: &folded_ids,
        pal: ctx.pal,
        show_repo_hint: false,
        compact: beacon.compact,
        blocked_total,
        any_err,
        focus_repo_on_click,
    });
    let bw = beacon.w.clamp(96.0, (ctx.stage_w - 16.0).max(96.0));
    let left = beacon.x - bw * 0.5;
    el().key(format!("orbit-beacon-{}-{}", h.config.id, a.id))
        .absolute(left, beacon.y - 14.0)
        .w(bw)
        .paint_order(20 + z_lift)
        .frame_motion(frame_spring)
        .rotate(tilt)
        .rotate_motion(BEACON_TILT_SPRING)
        .transition(Transition::scale(0.88).combined(Transition::opacity()))
        .center()
        .child(chip)
}
