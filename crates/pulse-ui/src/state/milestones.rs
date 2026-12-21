use pulse_protocol::{AgentInfo, FileNode};

use crate::orbit::metrics::{
    BLOAT_HIGH_LINES, BLOAT_WARN_LINES, crossed_threshold, is_contested, session_line_delta,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MilestoneKind {
    SecretLeak,
    TestSabotage,
    CodeGutted,
    SafetyEscape,
    ThresholdCrossed(u32),
    ThrashLoop,
    Contention,
    CloneDetected,
    AgentBlocked,
}

#[derive(Clone, Debug)]
pub struct ArchMilestone {
    pub host_id: String,
    pub path: Option<String>,
    pub kind: MilestoneKind,
    pub ts_ms: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AwaySummary {
    pub away_mins: u64,
    pub secrets: usize,
    pub test_sabotage: usize,
    pub gutted: usize,
    pub escapes: usize,
    pub crossed: usize,
    pub thrash: usize,
    pub contention: usize,
    pub clones: usize,
    pub blocked: usize,
}

impl AwaySummary {
    pub fn total(self) -> usize {
        self.secrets
            + self.test_sabotage
            + self.gutted
            + self.escapes
            + self.crossed
            + self.thrash
            + self.contention
            + self.clones
            + self.blocked
    }

    pub fn format_inline(self) -> String {
        let mut parts = Vec::new();
        if self.secrets > 0 {
            parts.push(format!("{} key leak", self.secrets));
        }
        if self.test_sabotage > 0 {
            parts.push(format!("{} test gutted", self.test_sabotage));
        }
        if self.gutted > 0 {
            parts.push(format!("{} code gutted", self.gutted));
        }
        if self.escapes > 0 {
            parts.push(format!("{} escape hatch", self.escapes));
        }
        if self.crossed > 0 {
            parts.push(format!("{} crossed 400L+", self.crossed));
        }
        if self.thrash > 0 {
            parts.push(format!("{} thrash", self.thrash));
        }
        if self.contention > 0 {
            parts.push(format!("{} collision", self.contention));
        }
        if self.clones > 0 {
            parts.push(format!("{} clone", self.clones));
        }
        if self.blocked > 0 {
            parts.push(format!("{} blocked", self.blocked));
        }
        format!("Away {}m · {}", self.away_mins.max(1), parts.join(" · "))
    }
}

/// Builds a concise, telemetry-grounded steering prompt for clipboard copy (`Nudge (C)`).
pub fn build_steering_nudge(file: &FileNode, owner: Option<&AgentInfo>) -> String {
    let rel = &file.rel_path;
    let lc = file.line_count.unwrap_or(0);
    let delta = session_line_delta(file);
    let sig = &file.signals;

    if let Some(line) = sig.secret_leak_line {
        return format!(
            "URGENT security check: `{rel}` (around L{line}) appears to contain a newly hardcoded credential or key. Remove it immediately and load it from environment/secrets config instead."
        );
    }

    if is_contested(file) {
        return format!(
            "Coordinate before editing further: `{rel}` is being mutated concurrently by {} active agents ({}). Align ownership before continuing.",
            file.active_mutators.len(),
            file.active_mutators.join(", ")
        );
    }

    if sig.test_skips_added > 0 || sig.test_assertions_dropped > 0 {
        let detail = if sig.test_skips_added > 0 && sig.test_assertions_dropped > 0 {
            format!(
                "added {} skipped test(s) and dropped {} assertions",
                sig.test_skips_added, sig.test_assertions_dropped
            )
        } else if sig.test_skips_added > 0 {
            format!("added {} skipped/ignored test(s)", sig.test_skips_added)
        } else {
            format!("dropped {} assertions", sig.test_assertions_dropped)
        };
        return format!(
            "Test integrity check: `{rel}` {detail} this session. Restore real assertions and fix the underlying code instead of bypassing tests."
        );
    }

    if sig.oscillating {
        return format!(
            "Stop oscillating on `{rel}`: content reverted to an earlier state (A→B→A loop). Pause, compare both failed attempts, and choose a different root-cause strategy."
        );
    }

    if file.thrash_score >= 50 {
        let streak_note = owner
            .filter(|a| a.bash_error_streak > 0)
            .map(|a| format!(" with {} consecutive bash failures", a.bash_error_streak))
            .unwrap_or_default();
        return format!(
            "Step back before editing again: `{rel}` was mutated ×{} in the last 3m{streak_note}. Diagnose the root cause before making another edit.",
            file.recent_mutations_3m.max(file.touch_count as u16)
        );
    }

    if sig.gutted_pct > 0 || sig.stub_count > 0 {
        if sig.stub_count > 0 {
            return format!(
                "Placeholder stub check: `{rel}` gained {} truncation/placeholder stub(s) this session. Write the complete implementation without eliding existing code.",
                sig.stub_count
            );
        }
        return format!(
            "Verify deletion in `{rel}`: file shrank by {}% to {lc}L without matching extraction elsewhere in the repo. Confirm no edge-case logic was silently dropped.",
            sig.gutted_pct
        );
    }

    if sig.escape_delta > 0 {
        let toks = if sig.escape_tokens.is_empty() {
            String::new()
        } else {
            format!(" ({})", sig.escape_tokens.join(", "))
        };
        return format!(
            "Remove type/lint escape hatches in `{rel}` (+{} added this session{toks}). Fix the root type or error handling instead of silencing checks.",
            sig.escape_delta
        );
    }

    if let Some(cl) = file.clones.first() {
        let peer_name = cl.peer_path.rsplit('/').next().unwrap_or(&cl.peer_path);
        if cl.shared_lines > 0 {
            return format!(
                "Deduplicate before continuing: `{rel}` (L{}) shares ~{} duplicated lines with `{peer_name}` (L{}). Extract a shared helper instead of repeating logic.",
                cl.line_start, cl.shared_lines, cl.peer_line_start
            );
        }
        return format!(
            "Check duplication: `{rel}` looks like a versioned twin of `{peer_name}`. Consolidate instead of keeping parallel copies."
        );
    }

    if let Some(thr) = crossed_threshold(file) {
        let delta_s = delta
            .map(|d| format!(" (+{d}L this session)"))
            .unwrap_or_default();
        return format!(
            "Pause and refactor: `{rel}` just crossed {thr}L to {lc}L{delta_s}. Extract cohesive submodules before adding more code."
        );
    }

    if lc >= BLOAT_HIGH_LINES {
        let delta_s = delta
            .filter(|&d| d > 0)
            .map(|d| format!(" (+{d}L this session)"))
            .unwrap_or_default();
        return format!(
            "Refactor checkpoint: `{rel}` is at {lc}L{delta_s} (×{} touches). Split responsibilities into smaller modules (<400L) before expanding it further.",
            file.touch_count
        );
    }

    if lc >= BLOAT_WARN_LINES {
        return format!(
            "Watch module size: `{rel}` is at {lc}L (+{} -{}). Keep new logic extracted cleanly so it stays maintainable.",
            file.lines_added, file.lines_removed
        );
    }

    format!(
        "Quick architecture check on `{rel}` ({lc}L, +{} -{}, ×{} touches): verify clean boundaries and no duplicated helpers before proceeding.",
        file.lines_added, file.lines_removed, file.touch_count
    )
}

/// Fallback steering prompt when inspecting a file outside the active live-orbs set (e.g., from Folder Tree).
pub fn build_fallback_nudge(
    rel: &str,
    line_count: Option<u32>,
    lines_added: u32,
    lines_removed: u32,
) -> String {
    let lc = line_count.unwrap_or(0);
    if lc >= BLOAT_HIGH_LINES {
        return format!(
            "Refactor checkpoint: `{rel}` is at {lc}L (+{lines_added} -{lines_removed}). Split responsibilities into smaller modules (<400L) before expanding it further."
        );
    }
    if lc >= BLOAT_WARN_LINES {
        return format!(
            "Watch module size: `{rel}` is at {lc}L (+{lines_added} -{lines_removed}). Keep new logic extracted cleanly so it stays maintainable."
        );
    }
    if lc > 0 {
        format!(
            "Quick architecture check on `{rel}` ({lc}L, +{lines_added} -{lines_removed}): verify clean boundaries and no duplicated helpers before proceeding."
        )
    } else {
        format!(
            "Quick architecture check on `{rel}` (+{lines_added} -{lines_removed}): verify clean boundaries and no duplicated helpers before proceeding."
        )
    }
}
