use std::collections::{BTreeMap, HashSet};

use pulse_protocol::{AgentInfo, AgentStatus, FileNode, PulseAction};
use rune::tok::motion;
use rune::{El, Tx, col, el, row, text};

use crate::format::{
    build_display_names_capped, file_matched_id, format_compact_age, format_lines_compact,
    middle_truncate,
};
use crate::orbit::metrics::{
    action_heat_rgb, compute_heat, effective_display_action, is_contested, is_mutation_file,
};
use crate::state::selectors::is_file_dimmed;
use crate::state::{AppState, HostRuntime};
use crate::theme::{TYPE_FILE_COOL, TYPE_MICRO, TYPE_MONO, TYPE_MONO_NUM, TYPE_REPO, rgb_to_color};
use crate::views::stage::StageRenderCtx;
use crate::widgets::{hairline, status_dot};

pub fn build_agents_view(
    ctx: StageRenderCtx<'_>,
    h: &HostRuntime,
    visible_files: &[&FileNode],
) -> El {
    let pal = ctx.pal;
    let display_names = build_display_names_capped(visible_files, true, 48);
    let mut by_agent: BTreeMap<String, Vec<&FileNode>> = BTreeMap::new();
    let mut unowned: Vec<&FileNode> = Vec::new();
    for f in visible_files {
        let mut owners: Vec<&str> = Vec::new();
        if let Some(ref owner) = f.last_agent_id {
            owners.push(owner.as_str());
        }
        for mutator in &f.active_mutators {
            if !owners.contains(&mutator.as_str()) {
                owners.push(mutator.as_str());
            }
        }
        if owners.is_empty() {
            unowned.push(*f);
        } else {
            for owner in owners {
                by_agent.entry(owner.to_string()).or_default().push(*f);
            }
        }
    }

    let mut agents: Vec<&AgentInfo> = h.agents.iter().collect();
    agents.sort_by(|a, b| {
        let rank = |st: AgentStatus| match st {
            AgentStatus::Blocked => 0,
            AgentStatus::Working => 1,
            AgentStatus::Done => 2,
            AgentStatus::Idle => 3,
            AgentStatus::Unknown => 4,
        };
        rank(a.status)
            .cmp(&rank(b.status))
            .then_with(|| a.label.cmp(&b.label))
    });

    let pad = if ctx.in_all_zone { 0.0 } else { 18.0 };
    let gap = 16.0;
    let usable_w = (ctx.stage_w - pad * 2.0).max(320.0);
    let cols = if ctx.in_all_zone || usable_w < 840.0 {
        1
    } else if usable_w >= 1600.0 {
        3
    } else {
        2
    };
    let card_w = ((usable_w - gap * (cols as f32 - 1.0)) / cols as f32).max(320.0);

    let mut emitted_matches: HashSet<String> = HashSet::new();
    let mut grid = row().w_full().gap(gap).flex_wrap().items_start();
    for a in agents {
        let mut owned = by_agent.remove(&a.id).unwrap_or_default();
        if owned.is_empty() && !matches!(a.status, AgentStatus::Working | AgentStatus::Blocked) {
            continue;
        }
        owned.sort_by(|x, y| {
            is_mutation_file(y)
                .cmp(&is_mutation_file(x))
                .then_with(|| x.rel_path.cmp(&y.rel_path))
        });

        let status_col = pal.agent_status_color(a.status);
        let is_blocked = a.status == AgentStatus::Blocked;
        let hid = h.config.id.clone();
        let aid = a.id.clone();

        let (owned_muts, owned_reads): (Vec<_>, Vec<_>) =
            owned.into_iter().partition(|f| is_mutation_file(f));

        let mut card = col()
            .key(format!("agent-card-{}-{}", h.config.id, a.id))
            .w(card_w)
            .gap(10.0)
            .padding(16.0)
            .radius(pal.radii.panel)
            .clip_rounded(pal.radii.panel)
            .fill(pal.tint(pal.surface, if pal.dark { 0.88 } else { 0.96 }))
            .border(
                if is_blocked { 1.5 } else { 1.0 },
                if is_blocked {
                    pal.blocked_yellow
                } else {
                    pal.panel_outline
                },
            )
            .child(
                row()
                    .w_full()
                    .items_center()
                    .gap(8.0)
                    .on_press(move |st: &mut AppState| {
                        st.open_agent_popover(hid.clone(), aid.clone());
                    })
                    .child(status_dot(8.0, status_col))
                    .child(
                        text(middle_truncate(&a.label, 26))
                            .font(TYPE_REPO)
                            .color(pal.fg),
                    )
                    .child(
                        text(middle_truncate(&a.harness, 14))
                            .font(TYPE_MONO)
                            .color(pal.muted),
                    )
                    .child(el().grow(1.0))
                    .child(
                        text(if is_blocked {
                            "⏸ INPUT REQUIRED".to_string()
                        } else if a.status == AgentStatus::Working {
                            middle_truncate(a.active_tool.as_deref().unwrap_or("WORKING"), 18)
                        } else {
                            "DONE".to_string()
                        })
                        .font(TYPE_MICRO)
                        .color(status_col),
                    ),
            );
        if pal.radii.panel > 0.0 {
            card = card.continuous_corners();
        }

        if !a.subagents.is_empty() {
            let mut subs = row().gap(8.0).flex_wrap();
            for sub in &a.subagents {
                subs = subs.child(
                    row()
                        .px(8.0)
                        .py(3.0)
                        .radius(pal.radii.control)
                        .fill(pal.surface_alt)
                        .gap(5.0)
                        .items_center()
                        .child(status_dot(5.0, pal.agent_status_color(sub.status)))
                        .child(
                            text(middle_truncate(sub.role.as_deref().unwrap_or(&sub.id), 26))
                                .font(TYPE_MONO)
                                .color(pal.fg_dim),
                        ),
                );
            }
            card = card.child(subs);
        }

        if !owned_muts.is_empty() {
            let mut list = col().w_full().gap(6.0);
            for f in &owned_muts {
                let label = display_names
                    .get(&f.path)
                    .map(String::as_str)
                    .unwrap_or(&f.filename);
                list = list.child(build_agent_file_row(
                    ctx,
                    &h.config.id,
                    f,
                    label,
                    card_w,
                    &mut emitted_matches,
                ));
            }
            card = card.child(list);
        }

        if !owned_reads.is_empty() {
            if !owned_muts.is_empty() {
                card = card.child(hairline(pal));
            }
            let mut reads_row = row()
                .w_full()
                .gap(6.0)
                .flex_wrap()
                .items_center()
                .child(text("READING").font(TYPE_MICRO).color(pal.muted));
            for f in owned_reads {
                let label = display_names
                    .get(&f.path)
                    .map(String::as_str)
                    .unwrap_or(&f.filename);
                reads_row = reads_row.child(build_read_chip(
                    ctx,
                    &h.config.id,
                    f,
                    label,
                    card_w,
                    &mut emitted_matches,
                ));
            }
            card = card.child(reads_row);
        }
        grid = grid.child(card);
    }

    if !unowned.is_empty() {
        unowned.sort_by(|a, b| {
            is_mutation_file(b)
                .cmp(&is_mutation_file(a))
                .then_with(|| b.last_touched_ms.cmp(&a.last_touched_ms))
        });
        let mut list = col().w_full().gap(6.0);
        for f in unowned {
            let label = display_names
                .get(&f.path)
                .map(String::as_str)
                .unwrap_or(&f.filename);
            list = list.child(build_agent_file_row(
                ctx,
                &h.config.id,
                f,
                label,
                card_w,
                &mut emitted_matches,
            ));
        }
        grid = grid.child(
            col()
                .key(format!("agent-card-fs-{}", h.config.id))
                .w(card_w)
                .gap(10.0)
                .padding(16.0)
                .radius(pal.radii.panel)
                .clip_rounded(pal.radii.panel)
                .fill(pal.tint(pal.surface, 0.88))
                .border(1.0, pal.panel_outline)
                .child(text("LIVE FILESYSTEM").font(TYPE_MICRO).color(pal.muted))
                .child(list),
        );
    }

    col()
        .key(format!("agents-page-{}", h.config.id))
        .w_full()
        .padding(pad)
        .mount_whole()
        .child(grid)
}

fn build_agent_file_row(
    ctx: StageRenderCtx<'_>,
    host_id: &str,
    file: &FileNode,
    display_label: &str,
    card_w: f32,
    emitted_matches: &mut HashSet<String>,
) -> El {
    let pal = ctx.pal;
    let matched_id = file_matched_id(host_id, &file.path);
    let is_inspected = ctx.inspected_id == Some(matched_id.as_str());
    let hm = compute_heat(file, ctx.now);
    let col_a = rgb_to_color(action_heat_rgb(file, hm.heat, pal));
    let eff = effective_display_action(file);
    let contested = is_contested(file);

    // Budget label chars strictly inside `card_w` so metadata & timestamps never overflow
    let mut reserved_px = 96.0; // padding + dot + age + gaps
    if matches!(eff, PulseAction::Create | PulseAction::Delete) {
        reserved_px += 38.0;
    }
    if contested {
        reserved_px += 68.0;
    }
    if file.lines_added > 0 {
        reserved_px += 42.0;
    }
    if file.lines_removed > 0 {
        reserved_px += 42.0;
    }
    if file.line_count.is_some_and(|n| n > 0) {
        reserved_px += 48.0;
    }
    let max_label_chars = ((card_w - 32.0 - reserved_px) / 7.8)
        .floor()
        .clamp(14.0, 44.0) as usize;
    let fitted_label = middle_truncate(display_label, max_label_chars);

    let hid = host_id.to_string();
    let path = file.path.clone();
    let mid = matched_id.clone();

    let mut r = row()
        .key(format!("ag-file-{host_id}-{}", file.path))
        .w_full()
        .items_center()
        .gap(8.0)
        .px(10.0)
        .py(7.0)
        .radius(pal.radii.card)
        .clip_rounded(pal.radii.card)
        .fill(pal.tint(
            pal.surface_alt,
            if hm.freshness > 0.01 { 0.92 } else { 0.65 },
        ))
        .border(
            1.0,
            if is_inspected && ctx.is_docked {
                pal.accent
            } else if hm.freshness > 0.01 {
                pal.tint(col_a, 0.65)
            } else {
                pal.panel_outline
            },
        )
        .hover_fill(pal.surface_elevated)
        .press_scale(0.985)
        .motion(motion::SNAP)
        .on_press(move |st: &mut AppState, tx: &mut Tx| {
            st.open_file_inspector(hid.clone(), path.clone(), mid.clone(), tx);
        })
        .child(status_dot(7.0, col_a))
        .child(text(fitted_label).font(TYPE_FILE_COOL).color(pal.fg));

    if eff == PulseAction::Create {
        r = r.child(text("NEW").font(TYPE_MICRO).color(pal.create_green));
    } else if eff == PulseAction::Delete {
        r = r.child(text("DEL").font(TYPE_MICRO).color(pal.delete_coral));
    }
    if contested {
        r = r.child(text("⚡ shared").font(TYPE_MICRO).color(pal.delete_coral));
    }
    r = r.child(el().grow(1.0));
    if file.lines_added > 0 {
        r = r.child(
            text(format!("+{}", file.lines_added))
                .font(TYPE_MONO)
                .color(pal.create_green),
        );
    }
    if file.lines_removed > 0 {
        r = r.child(
            text(format!("-{}", file.lines_removed))
                .font(TYPE_MONO)
                .color(pal.delete_coral),
        );
    }
    if let Some(lc) = file.line_count
        && lc > 0
    {
        r = r.child(
            text(format_lines_compact(lc))
                .font(TYPE_MONO_NUM)
                .color(pal.bloat_color(lc)),
        );
    }
    let r = r.child(
        text(format_compact_age(file.last_touched_ms, ctx.now))
            .font(TYPE_MONO)
            .color(pal.muted),
    );
    if !is_inspected && emitted_matches.insert(matched_id.clone()) {
        r.matched(matched_id)
            .matched_in_place()
            .matched_motion(motion::MORPH)
            .matched_crop_centered()
    } else {
        r
    }
}

fn build_read_chip(
    ctx: StageRenderCtx<'_>,
    host_id: &str,
    file: &FileNode,
    display_label: &str,
    card_w: f32,
    emitted_matches: &mut HashSet<String>,
) -> El {
    let pal = ctx.pal;
    let matched_id = file_matched_id(host_id, &file.path);
    let is_inspected = ctx.inspected_id == Some(matched_id.as_str());
    let hm = compute_heat(file, ctx.now);
    let col_r = rgb_to_color(action_heat_rgb(file, hm.heat, pal));
    let dimmed = is_file_dimmed(ctx.s, host_id, file);
    let max_chars = ((card_w - 140.0) / 7.2).floor().clamp(14.0, 30.0) as usize;
    let fitted_label = middle_truncate(display_label, max_chars);

    let hid_click = host_id.to_string();
    let path_click = file.path.clone();
    let mid_click = matched_id.clone();

    let mut chip = row()
        .key(format!("read-{host_id}-{}", file.path))
        .items_center()
        .gap(6.0)
        .px(8.0)
        .py(4.0)
        .radius(pal.radii.control)
        .fill(pal.tint(pal.surface_alt, 0.55))
        .hover_fill(pal.tint(col_r, 0.18))
        .press_scale(0.98)
        .motion(motion::SNAP)
        .opacity(if dimmed { 0.20 } else { hm.opacity })
        .on_press(move |st: &mut AppState, tx: &mut Tx| {
            st.open_file_inspector(hid_click.clone(), path_click.clone(), mid_click.clone(), tx);
        })
        .child(status_dot(5.0, col_r))
        .child(text(fitted_label).font(TYPE_MONO).color(pal.fg_dim));

    if let Some(lc) = file.line_count
        && lc > 0
    {
        chip = chip.child(
            text(format_lines_compact(lc))
                .font(TYPE_MONO)
                .color(pal.bloat_color(lc)),
        );
    }

    chip = chip.child(
        text(format_compact_age(file.last_touched_ms, ctx.now))
            .font(TYPE_MONO)
            .color(pal.muted),
    );

    if !is_inspected && emitted_matches.insert(matched_id.clone()) {
        chip = chip
            .matched(matched_id)
            .matched_in_place()
            .matched_motion(motion::MORPH)
            .matched_crop_centered();
    }
    chip
}
