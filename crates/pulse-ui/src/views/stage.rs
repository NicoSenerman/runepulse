use pulse_protocol::AgentStatus;
use rune::{El, ScrollSpec, col, el, row, text};

use crate::orbit::canvas::build_orbital_constellation;
use crate::shaders::radar_orb_shader;
use crate::state::selectors::{
    compute_host_summary, current_inspected_matched_id, filter_live_files,
};
use crate::state::{
    AppState, HostConnStatus, HostRuntime, InspectorState, SelectedHost, ViewMode, now_ms,
};
use crate::theme::{Palette, TYPE_HERO, TYPE_HUD, TYPE_MICRO, TYPE_MONO, TYPE_REPO};
use crate::views::agent_chip::build_agent_chip;
use crate::views::agents::build_agents_view;
use crate::widgets::status_dot;

#[derive(Clone, Copy)]
pub struct StageRenderCtx<'a> {
    pub s: &'a AppState,
    pub pal: &'a Palette,
    pub now: u64,
    pub stage_w: f32,
    pub stage_h: f32,
    pub inspected_id: Option<&'a str>,
    pub is_docked: bool,
    pub in_all_zone: bool,
    pub animate_gpu: bool,
}

pub fn build_stage(
    s: &AppState,
    pal: &Palette,
    effective_vp: [f32; 2],
    reduced_motion: bool,
) -> El {
    let now = now_ms();
    let vp = crate::state::ViewportProfile::from_size(effective_vp);
    let inspected_id = current_inspected_matched_id(s);
    let is_docked = s.docked_split
        && vp.can_dock_split()
        && matches!(s.inspector, Some(InspectorState::File(_)));
    let (expected_w, expected_h) =
        vp.expected_stage_size_with_ratios(is_docked, s.split_ratio_h, s.split_ratio_v);
    let stage_w = if s.stage_size[0] > 0.0 && (s.stage_size[0] - expected_w).abs() < 24.0 {
        s.stage_size[0]
    } else {
        expected_w
    };
    let stage_h = if s.stage_size[1] > 0.0 && (s.stage_size[1] - expected_h).abs() < 24.0 {
        s.stage_size[1]
    } else {
        expected_h
    };

    let ctx = StageRenderCtx {
        s,
        pal,
        now,
        stage_w,
        stage_h,
        inspected_id,
        is_docked,
        in_all_zone: false,
        animate_gpu: !reduced_motion && !s.frozen,
    };

    let inner = match s.selected_host {
        SelectedHost::All => build_all_hosts_stage(ctx),
        SelectedHost::One(idx) => match s.hosts.get(idx) {
            Some(h) => build_single_host_stage(ctx, h),
            None => el()
                .w_full()
                .h_full()
                .center()
                .child(text("No hosts configured").font(TYPE_REPO).color(pal.muted)),
        },
    };

    let top_tint = pal.tint(pal.accent_cyan, if pal.dark { 0.025 } else { 0.03 });
    let backdrop = el()
        .key("stage-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(pal.stage_bg)
        .gradient(top_tint, pal.stage_bg);

    let is_single_orbital =
        matches!(s.selected_host, SelectedHost::One(_)) && s.view_mode == ViewMode::Constellation;
    let body = if is_single_orbital {
        col()
            .key("stage-orbit-body")
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(inner)
    } else {
        col()
            .key("stage-scroll")
            .w_full()
            .h_full()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(inner)
    };

    el().key("stage-host")
        .w_full()
        .min_w(0.0)
        .grow(1.0)
        .min_h(0.0)
        .clip_soft(0.0)
        .fill(pal.stage_bg)
        .on_layout(|st: &mut AppState, r: [f32; 4]| {
            if r[2] > 0.0 && r[3] > 0.0 {
                st.stage_size = [r[2], r[3]];
            }
        })
        .child(backdrop)
        .child(body)
}

fn build_all_hosts_stage(ctx: StageRenderCtx<'_>) -> El {
    let pal = ctx.pal;
    let mut active_hosts: Vec<&HostRuntime> = Vec::new();
    let mut sleeping: Vec<String> = Vec::new();

    for h in &ctx.s.hosts {
        let live = filter_live_files(ctx.s, h, ctx.now);
        if h.status == HostConnStatus::Offline && live.is_empty() && h.agents.is_empty() {
            sleeping.push(h.config.label.clone());
        } else {
            active_hosts.push(h);
        }
    }

    if active_hosts.is_empty() {
        return el()
            .w_full()
            .h(ctx.stage_h.max(360.0))
            .center()
            .child(text("All hosts offline").font(TYPE_REPO).color(pal.muted));
    }

    let cols = if ctx.stage_w >= 1640.0 && active_hosts.len() >= 3 {
        3
    } else if ctx.stage_w >= 1040.0 && active_hosts.len() > 1 {
        active_hosts.len().min(2)
    } else {
        1
    };
    let gap = 14.0;
    let zone_w = ((ctx.stage_w - 28.0 - gap * (cols as f32 - 1.0)) / cols as f32).max(340.0);
    let zone_h = (ctx.stage_h - if sleeping.is_empty() { 42.0 } else { 80.0 }).max(360.0);

    let mut zones_row = row().w_full().gap(gap).flex_wrap().items_start();
    for h in active_hosts {
        let summary = compute_host_summary(ctx.s, h, ctx.now);
        let dot_col = pal.host_status_color(
            h.status,
            summary.blocked,
            summary.edits,
            summary.active_agents,
        );

        let zone_ctx = StageRenderCtx {
            stage_w: zone_w - 20.0,
            stage_h: (zone_h - 44.0).max(300.0),
            in_all_zone: true,
            ..ctx
        };
        let body = build_single_host_stage(zone_ctx, h);
        let mut zone = col()
            .key(format!("zone-{}", h.config.id))
            .w(zone_w)
            .gap(8.0)
            .padding(10.0)
            .radius(pal.radii.panel)
            .clip_rounded(pal.radii.panel)
            .fill(pal.tint(pal.surface, if pal.dark { 0.42 } else { 0.60 }))
            .border(1.0, pal.panel_outline)
            .child(
                row()
                    .w_full()
                    .items_center()
                    .px(6.0)
                    .gap(8.0)
                    .child(status_dot(7.0, dot_col))
                    .child(
                        text(h.config.label.to_uppercase())
                            .font(TYPE_MICRO)
                            .color(pal.fg),
                    )
                    .child(
                        text(format!(
                            "{} edited · {} read · {} working",
                            summary.edits, summary.reads, summary.active_agents
                        ))
                        .font(TYPE_MONO)
                        .color(pal.muted),
                    ),
            )
            .child(body);
        if pal.radii.panel > 0.0 {
            zone = zone.continuous_corners();
        }
        zones_row = zones_row.child(zone);
    }

    let mut page = col().w_full().padding(14.0).gap(10.0).child(zones_row);
    if !sleeping.is_empty() {
        page = page.child(
            row()
                .key("sleeping-hosts-strip")
                .items_center()
                .gap(8.0)
                .px(12.0)
                .py(5.0)
                .radius(pal.radii.card)
                .fill(pal.tint(pal.surface, 0.65))
                .border(1.0, pal.panel_outline)
                .child(
                    text(format!("SLEEPING · {}", sleeping.join(", ")))
                        .font(TYPE_MICRO)
                        .color(pal.muted),
                ),
        );
    }
    page
}

fn build_single_host_stage(ctx: StageRenderCtx<'_>, h: &HostRuntime) -> El {
    let visible_files = filter_live_files(ctx.s, h, ctx.now);
    if visible_files.is_empty() {
        return build_empty_live_stage(ctx, h);
    }
    if ctx.s.view_mode == ViewMode::Agents {
        return build_agents_view(ctx, h, &visible_files);
    }
    build_orbital_constellation(ctx, h, &visible_files)
}

fn build_empty_live_stage(ctx: StageRenderCtx<'_>, h: &HostRuntime) -> El {
    let pal = ctx.pal;
    let active = h.active_agent_count();
    let (headline, subline, accent) = match h.status {
        HostConnStatus::Connected => (
            format!("Listening live on {}", h.config.label),
            if active > 0 {
                format!(
                    "{active} active agents · file orbs materialize here with line mass & live tethers"
                )
            } else {
                "Orbit is calm · file orbs materialize here the instant agents edit or read"
                    .to_string()
            },
            pal.accent_cyan,
        ),
        HostConnStatus::Connecting | HostConnStatus::Reconnecting => (
            format!("Connecting to {}…", h.config.label),
            h.config.url.clone(),
            pal.edit_amber,
        ),
        HostConnStatus::Offline => (
            format!("{} is offline", h.config.label),
            "Click the host tab in the top bar to reconnect".to_string(),
            pal.muted,
        ),
    };

    let radar_d = if ctx.in_all_zone { 116.0 } else { 156.0 };
    let connected = h.status == HostConnStatus::Connected;
    let animate_radar = connected && ctx.animate_gpu;
    let radar_bg = el()
        .absolute(0.0, 0.0)
        .size(radar_d, radar_d)
        .radius(radar_d * 0.5)
        .fill(pal.tint(accent, 0.06))
        .shader(radar_orb_shader(pal, animate_radar, animate_radar));

    let radar = el().size(radar_d, radar_d).center().child(radar_bg).child(
        text(if connected { "LIVE" } else { "IDLE" })
            .font(TYPE_MICRO)
            .color(accent),
    );

    let mut active_strip = row().gap(8.0).flex_wrap().justify_center();
    let mut has_active = false;
    for a in &h.agents {
        if matches!(a.status, AgentStatus::Working | AgentStatus::Blocked) {
            active_strip = active_strip.child(build_agent_chip(ctx.s, h, a, pal, true));
            has_active = true;
        }
    }

    let mut stack = col()
        .items_center()
        .gap(14.0)
        .child(radar)
        .child(text(headline).font(TYPE_HERO).color(pal.fg))
        .child(text(subline).font(TYPE_HUD).color(pal.muted));
    if has_active {
        stack = stack.child(active_strip);
    }

    el().key(format!("empty-stage-{}", h.config.id))
        .w_full()
        .h((ctx.stage_h - 16.0).max(300.0))
        .center()
        .child(stack)
}
