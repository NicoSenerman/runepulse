use pulse_protocol::AgentStatus;
use rune::{El, ScrollSpec, Transition, Tx, col, el, row, text};

use crate::format::{file_matched_id, format_relative_age, middle_truncate};
use crate::hosts::WorkerCmd;
use crate::state::{AgentPopoverState, AppState, now_ms};
use crate::theme::{Palette, TYPE_HUD, TYPE_MONO, TYPE_REPO};
use crate::widgets::{accent_btn, action_btn, glass_panel, status_dot};

pub fn build_agent_popover_card(
    s: &AppState,
    ap: &AgentPopoverState,
    pal: &Palette,
    effective_vp: [f32; 2],
) -> El {
    let now = now_ms();
    let agent = s
        .host_index(&ap.host_id)
        .and_then(|idx| s.hosts[idx].agents.iter().find(|a| a.id == ap.agent_id));

    let Some(a) = agent else {
        let empty = col()
            .w(420.0)
            .padding(20.0)
            .child(text("Agent ended").font(TYPE_REPO).color(pal.muted));
        return glass_panel(empty, pal, pal.radii.panel);
    };

    let status_col = pal.agent_status_color(a.status);
    let hid_focus = ap.host_id.clone();
    let tid = a.terminal_id.clone();
    let pid = a.pane_id.clone();
    let can_focus = tid.is_some() || pid.is_some();

    let mut header = row()
        .items_center()
        .gap(8.0)
        .child(status_dot(9.0, status_col))
        .child(
            text(middle_truncate(&a.label, 24))
                .font(TYPE_REPO)
                .color(pal.fg),
        )
        .child(
            text(middle_truncate(&a.harness, 14))
                .font(TYPE_MONO)
                .color(pal.muted),
        )
        .child(el().grow(1.0));

    if can_focus {
        header = header.child(accent_btn(
            "agent-focus-herdr",
            "Focus Terminal (H)",
            pal.edit_amber,
            pal,
            move |st: &mut AppState| {
                st.send_cmd(WorkerCmd::FocusHerdr {
                    host_id: hid_focus.clone(),
                    terminal_id: tid.clone(),
                    pane_id: pid.clone(),
                });
            },
        ));
    }
    header = header.child(action_btn("agent-close", "✕", pal, |st, tx| {
        st.close_inspector(tx);
    }));

    let card_w = (effective_vp[0] - 32.0).clamp(320.0, 580.0);
    let mut card = col()
        .key(format!("agent-popover-{}-{}", ap.host_id, ap.agent_id))
        .w(card_w)
        .max_h(effective_vp[1] * 0.8)
        .padding(16.0)
        .gap(12.0)
        .on_press(|_: &mut AppState| {})
        .child(header);

    if let Some(ref reason) = a.blocked_reason {
        card = card.child(
            row()
                .w_full()
                .px(12.0)
                .py(8.0)
                .radius(pal.radii.card)
                .fill(pal.tint(pal.blocked_yellow, 0.16))
                .border(1.0, pal.tint(pal.blocked_yellow, 0.5))
                .child(
                    text(format!("⏸ Needs input: {}", middle_truncate(reason, 64)))
                        .font(TYPE_HUD)
                        .color(pal.blocked_yellow),
                ),
        );
    }

    if let Some(ref tool) = a.active_tool {
        let elapsed = a
            .active_since_ms
            .map(|t| format!(" · {}", format_relative_age(t, now)))
            .unwrap_or_default();
        card = card.child(
            text(format!("Active tool: {tool}{elapsed}"))
                .font(TYPE_MONO)
                .color(pal.fg_dim),
        );
    }

    if !a.subagents.is_empty() {
        let mut sub_list = col().w_full().gap(4.0);
        for sub in a.subagents.iter().take(8) {
            let sub_col = pal.agent_status_color(sub.status);
            let sub_name = sub.role.as_deref().unwrap_or(&sub.id);
            let tool_hint = sub
                .active_tool
                .as_deref()
                .map(|t| format!(" · {}", middle_truncate(t, 16)))
                .unwrap_or_default();
            sub_list = sub_list.child(
                row()
                    .key(format!("ag-pop-sub-{}-{}", a.id, sub.id))
                    .w_full()
                    .px(8.0)
                    .py(4.0)
                    .radius(pal.radii.control)
                    .fill(pal.surface_alt)
                    .items_center()
                    .gap(6.0)
                    .child(status_dot(5.5, sub_col))
                    .child(
                        text(format!("{}{}", middle_truncate(sub_name, 28), tool_hint))
                            .font(TYPE_MONO)
                            .color(pal.fg_dim),
                    ),
            );
        }
        card = card
            .child(
                text(format!("Subagents ({})", a.subagents.len()))
                    .font(TYPE_HUD)
                    .color(pal.muted),
            )
            .child(sub_list);
    }

    if let Some(ref tail) = a.output_tail {
        card = card.child(
            col()
                .w_full()
                .max_h(260.0)
                .padding(10.0)
                .radius(pal.radii.card)
                .fill(pal.stage_bg)
                .border(1.0, pal.panel_outline)
                .scroll(ScrollSpec::default())
                .child(text(tail).font(TYPE_MONO).color(pal.fg_dim)),
        );
    }

    if let Some(idx) = s.host_index(&ap.host_id) {
        let mut touched: Vec<_> = s.hosts[idx]
            .files
            .iter()
            .filter(|f| {
                f.last_agent_id.as_deref() == Some(a.id.as_str())
                    || f.touching_agents.iter().any(|x| x == &a.id)
            })
            .collect();
        touched.sort_by_key(|x| std::cmp::Reverse(x.last_touched_ms));
        touched.truncate(8);
        let rel_cap = ((card_w - 76.0) / 7.2).floor().clamp(24.0, 62.0) as usize;
        if !touched.is_empty() {
            let mut list = col().w_full().gap(4.0);
            for f in touched {
                let hid = ap.host_id.clone();
                let path = f.path.clone();
                let mid = file_matched_id(&hid, &path);
                list = list.child(
                    row()
                        .key(format!("ag-pop-file-{hid}-{path}"))
                        .w_full()
                        .px(8.0)
                        .py(5.0)
                        .radius(pal.radii.control)
                        .clip_rounded(pal.radii.control)
                        .fill(pal.surface_alt)
                        .hover_fill(pal.surface_elevated)
                        .items_center()
                        .gap(8.0)
                        .on_press(move |st: &mut AppState, tx: &mut Tx| {
                            st.open_file_inspector(hid.clone(), path.clone(), mid.clone(), tx);
                        })
                        .child(status_dot(6.0, pal.action_color(f.last_action)))
                        .child(
                            text(middle_truncate(&f.rel_path, rel_cap))
                                .font(TYPE_MONO)
                                .color(pal.fg),
                        ),
                );
            }
            card = card
                .child(text("Touched files").font(TYPE_HUD).color(pal.muted))
                .child(list);
        }
    }

    let styled = glass_panel(card, pal, pal.radii.panel)
        .clip_rounded(pal.radii.panel)
        .transition(Transition::scale(0.96).combined(Transition::opacity()));
    if a.status == AgentStatus::Blocked {
        styled.border(1.5, pal.blocked_yellow)
    } else {
        styled
    }
}
