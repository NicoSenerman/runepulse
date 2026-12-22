use pulse_protocol::{AgentInfo, AgentStatus};
use rune::tok::motion;
use rune::{El, Tx, row, text};

use crate::format::middle_truncate;
use crate::state::{AppState, HostRuntime};
use crate::theme::{Palette, TYPE_MONO};
use crate::widgets::status_dot;

pub fn build_agent_chip(
    s: &AppState,
    h: &HostRuntime,
    a: &AgentInfo,
    pal: &Palette,
    show_repo_hint: bool,
) -> El {
    let status_col = pal.agent_status_color(a.status);
    let is_blocked = a.status == AgentStatus::Blocked;
    let has_err = a.bash_error_streak > 0
        || (a.status == AgentStatus::Working && a.last_exit_code.is_some_and(|c| c != 0));
    let badge_col = if is_blocked {
        pal.blocked_yellow
    } else if has_err {
        pal.delete_coral
    } else {
        status_col
    };

    let sub_count = a.subagents.len();
    let repo_hint = if show_repo_hint {
        a.repo_root
            .as_deref()
            .and_then(|r| r.rsplit('/').next())
            .map(|n| format!(" @{}", middle_truncate(n, 16)))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let drift_str = if let Some(ref dr) = a.drifted_repo {
        format!(" · ↗ {}", middle_truncate(dr, 14))
    } else if a.mutated_folders >= 6 {
        format!(" · ↗ {} dirs", a.mutated_folders)
    } else {
        String::new()
    };
    let state_str = if is_blocked {
        " · ⏸ input".to_string()
    } else if a.bash_error_streak >= 2 {
        format!(" · ✗{}", a.bash_error_streak)
    } else if has_err {
        format!(" · ✗ {}", a.last_exit_code.unwrap_or(1))
    } else if let Some(ref tool) = a.active_tool {
        format!(" · {}", middle_truncate(tool, 14))
    } else {
        String::new()
    };
    let label_cap = if show_repo_hint { 24 } else { 18 };
    let fitted_label = middle_truncate(&a.label, label_cap);

    let hid = h.config.id.clone();
    let aid = a.id.clone();
    let hid_hover = h.config.id.clone();
    let aid_hover = a.id.clone();
    let hovered = s
        .hovered_agent
        .as_ref()
        .is_some_and(|(hh, aa)| hh == &h.config.id && aa == &a.id);

    // Full capsule silhouette + terminal prompt glyph distinguishes orbiting agent sessions
    // immediately from squared file nameplates and repo header crests.
    let mut chip = row()
        .key(format!("agent-chip-{}-{}", h.config.id, a.id))
        .items_center()
        .gap(5.0)
        .px(10.0)
        .py(3.5)
        .radius(999.0)
        .fill(if is_blocked {
            pal.tint(pal.blocked_yellow, if pal.dark { 0.18 } else { 0.22 })
        } else if has_err {
            pal.tint(pal.delete_coral, if pal.dark { 0.18 } else { 0.20 })
        } else if hovered {
            pal.surface_elevated
        } else {
            pal.tint(badge_col, if pal.dark { 0.11 } else { 0.13 })
        })
        .border(
            1.0,
            if is_blocked || has_err {
                pal.tint(badge_col, 0.78)
            } else if hovered {
                pal.accent
            } else {
                pal.tint(badge_col, 0.50)
            },
        )
        .hover_scale(1.04)
        .press_scale(0.96)
        .motion(motion::SNAP)
        .on_hover_change(move |st: &mut AppState, inside: bool, _tx: &mut Tx| {
            st.set_hovered_agent(&hid_hover, &aid_hover, inside);
        })
        .on_press(move |st: &mut AppState| {
            st.open_agent_popover(hid.clone(), aid.clone());
        })
        .child(status_dot(5.5, badge_col))
        .child(text("❯").font(TYPE_MONO).color(pal.tint(badge_col, 0.88)))
        .child(
            text(format!("{fitted_label}{repo_hint}{state_str}{drift_str}"))
                .font(TYPE_MONO)
                .color(if is_blocked {
                    if pal.dark { pal.blocked_yellow } else { pal.fg }
                } else if has_err {
                    pal.delete_coral
                } else {
                    pal.fg
                }),
        );
    if sub_count > 0 {
        chip = chip.child(
            text(format!("⑂{sub_count}"))
                .font(TYPE_MONO)
                .color(pal.muted),
        );
    }
    chip
}
