use pulse_protocol::{AgentInfo, AgentStatus};
use rune::tok::motion;
use rune::{El, Tx, row, text};

use crate::format::middle_truncate;
use crate::state::{AppState, HostRuntime};
use crate::theme::{Palette, TYPE_MONO};
use crate::widgets::status_dot;

pub struct AgentChipLodSpec<'a> {
    pub state: &'a AppState,
    pub host: &'a HostRuntime,
    pub agent: &'a AgentInfo,
    pub folded_ids: &'a [String],
    pub pal: &'a Palette,
    pub show_repo_hint: bool,
    pub compact: bool,
    pub blocked_total: usize,
    pub any_err: bool,
    pub focus_repo_on_click: Option<String>,
}

pub fn build_agent_chip(
    s: &AppState,
    h: &HostRuntime,
    a: &AgentInfo,
    pal: &Palette,
    show_repo_hint: bool,
) -> El {
    let ids = [a.id.clone()];
    build_agent_chip_lod(AgentChipLodSpec {
        state: s,
        host: h,
        agent: a,
        folded_ids: &ids,
        pal,
        show_repo_hint,
        compact: false,
        blocked_total: 0,
        any_err: false,
        focus_repo_on_click: None,
    })
}

/// Renders an agent session capsule with optional zoomed-out overview folding (`compact = true`,
/// `folded_ids.len() > 1` collapses multiple beacons on a well into one crisp radar badge whose
/// hover highlights all folded agents and whose click focuses the repo to bloom them open).
pub fn build_agent_chip_lod(spec: AgentChipLodSpec<'_>) -> El {
    let AgentChipLodSpec {
        state: s,
        host: h,
        agent: a,
        folded_ids,
        pal,
        show_repo_hint,
        compact,
        blocked_total,
        any_err,
        focus_repo_on_click,
    } = spec;
    let status_col = pal.agent_status_color(a.status);
    let is_blocked = a.status == AgentStatus::Blocked || blocked_total > 0;
    let has_err = any_err
        || a.bash_error_streak > 0
        || (a.status == AgentStatus::Working && a.last_exit_code.is_some_and(|c| c != 0));
    let badge_col = if is_blocked {
        pal.blocked_yellow
    } else if has_err {
        pal.delete_coral
    } else {
        status_col
    };

    let folded_total = folded_ids.len().max(1);
    let is_folded = folded_total > 1;
    let sub_count = a
        .subagents
        .iter()
        .filter(|s| matches!(s.status, AgentStatus::Working | AgentStatus::Blocked))
        .count();
    let label_text = if is_folded {
        if blocked_total > 0 {
            format!("⏸ {blocked_total} · {folded_total} agents")
        } else {
            format!("{folded_total} agents")
        }
    } else if compact {
        let fitted = middle_truncate(&a.label, 12);
        if is_blocked {
            format!("{fitted} · ⏸")
        } else if a.bash_error_streak >= 2 {
            format!("{fitted} · ✗{}", a.bash_error_streak)
        } else {
            fitted
        }
    } else {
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
        format!("{fitted_label}{repo_hint}{state_str}{drift_str}")
    };

    let hid = h.config.id.clone();
    let aid = a.id.clone();
    let hid_hover = h.config.id.clone();
    let hover_ids: Vec<String> = if folded_ids.is_empty() {
        vec![a.id.clone()]
    } else {
        folded_ids.to_vec()
    };
    let hovered = hover_ids
        .iter()
        .any(|id| s.is_agent_hovered(&h.config.id, id));

    // Full capsule silhouette + terminal prompt glyph distinguishes orbiting agent sessions
    // immediately from squared file nameplates and repo header crests.
    let mut chip = row()
        .key(format!("agent-chip-{}-{}", h.config.id, a.id))
        .items_center()
        .gap(5.0)
        .px(if compact { 8.0 } else { 10.0 })
        .py(if compact { 3.0 } else { 3.5 })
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
            st.set_hovered_agents(&hid_hover, &hover_ids, inside);
        })
        .on_press(move |st: &mut AppState, tx: &mut Tx| {
            if is_folded && let Some(ref root) = focus_repo_on_click {
                st.focus_repo(hid.clone(), root.clone(), tx);
            } else {
                st.open_agent_popover(hid.clone(), aid.clone());
            }
        })
        .child(status_dot(5.5, badge_col))
        .child(text("❯").font(TYPE_MONO).color(pal.tint(badge_col, 0.88)))
        .child(text(label_text).font(TYPE_MONO).color(if is_blocked {
            if pal.dark { pal.blocked_yellow } else { pal.fg }
        } else if has_err {
            pal.delete_coral
        } else {
            pal.fg
        }));
    if !compact && !is_folded && sub_count > 0 {
        chip = chip.child(
            text(format!("⑂{sub_count}"))
                .font(TYPE_MONO)
                .color(pal.muted),
        );
    }
    chip
}
