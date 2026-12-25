use pulse_protocol::{FileNode, PulseAction};

use crate::state::is_doc_file;
use crate::theme::{Palette, lerp_rgb};

pub const FILE_TTL_MS: u64 = 30 * 60 * 1000;
pub const DELETED_TTL_MS: u64 = 5 * 60 * 1000;
pub const RETIRED_DELETED_TTL_MS: u64 = 15 * 60 * 1000;
pub const READ_TTL_MS: u64 = 3 * 60 * 1000;
pub const BLOAT_WARN_LINES: u32 = 400;
pub const BLOAT_HIGH_LINES: u32 = 800;
pub const ORB_HALO_PAD: f32 = 16.0;

#[derive(Clone, Copy, Debug)]
pub struct HeatMetrics {
    pub heat: f32,
    pub freshness: f32,
    pub age_secs: f32,
    pub opacity: f32,
}

pub fn is_mutation_file(file: &FileNode) -> bool {
    file.last_action.is_mutation() || file.last_mutated_ms.is_some() || file.git_status.is_some()
}

pub fn file_ttl_ms(file: &FileNode) -> u64 {
    if file.deleted {
        let removed = file
            .lines_removed
            .max(file.baseline_line_count.unwrap_or(0));
        if removed >= 50 {
            RETIRED_DELETED_TTL_MS
        } else {
            DELETED_TTL_MS
        }
    } else if is_mutation_file(file) {
        FILE_TTL_MS
    } else {
        READ_TTL_MS
    }
}

/// Effective semantic action for display: mutated files retain their mutation hue even if subsequently read.
pub fn effective_display_action(file: &FileNode) -> PulseAction {
    if file.deleted {
        return PulseAction::Delete;
    }
    if file.last_action == PulseAction::Delete {
        return PulseAction::Edit;
    }
    if (file.last_action == PulseAction::Create && file.baseline_line_count.is_none_or(|b| b == 0))
        || file.git_status.as_deref() == Some("??")
    {
        return PulseAction::Create;
    }
    if is_mutation_file(file) {
        return PulseAction::Edit;
    }
    file.last_action
}

/// True for dependency lockfiles and generated/minified artifacts that should never trigger
/// monolith bloat alarms or giant mass orbs.
pub fn is_generated_or_lockfile(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "uv.lock"
            | "cargo.lock"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "bun.lock"
            | "bun.lockb"
            | "poetry.lock"
            | "pdm.lock"
            | "pipfile.lock"
            | "composer.lock"
            | "gemfile.lock"
            | "mix.lock"
            | "flake.lock"
            | "go.sum"
            | "pubspec.lock"
            | "packages.lock.json"
            | "podfile.lock"
            | "package.resolved"
    ) || lower.ends_with(".lock")
        || lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".bundle.js")
        || lower.ends_with(".snap")
        || lower.ends_with(".pb.go")
        || lower.ends_with(".generated.ts")
        || lower.ends_with(".g.dart")
}

/// Orb radius logarithmically scaled from `line_count` (architectural mass):
/// `<=80L` ~ 26px, `250L` ~ 34px, `400L` ~ 39px, `800L` ~ 46px, `3700L` ~ 58px.
/// Lockfiles and generated artifacts stay capped at a calm compact radius.
pub fn orb_mass_radius(file: &FileNode) -> f32 {
    if is_generated_or_lockfile(&file.filename) {
        return 24.0;
    }
    let lc = file
        .line_count
        .or_else(|| {
            file.deleted
                .then(|| file.baseline_line_count.unwrap_or(file.lines_removed))
                .filter(|&n| n > 0)
        })
        .unwrap_or(120)
        .max(40) as f32;
    let r = 25.0 + 16.5 * (lc.log10() - 1.60).max(0.0);
    r.clamp(25.0, 60.0)
}

pub fn bloat_tier(line_count: Option<u32>) -> f32 {
    match line_count {
        Some(lc) if lc >= BLOAT_HIGH_LINES => 2.0,
        Some(lc) if lc >= BLOAT_WARN_LINES => 1.0,
        _ => 0.0,
    }
}

/// True for unit/integration/characterization test files so healthy test suites do not
/// trigger production monolith (400L+/800L+) bloat alarms. Test sabotage (`SKIP` / dropped
/// assertions), stubs, secrets, and clones remain active on test files.
pub fn is_test_source_path(rel_path: &str, filename: &str) -> bool {
    let f = filename.to_ascii_lowercase();
    if f.contains(".test.")
        || f.contains(".spec.")
        || f.starts_with("test_")
        || f.ends_with("_test.rs")
        || f.ends_with("_test.go")
        || f.ends_with("_test.py")
        || f.ends_with("_spec.rb")
    {
        return true;
    }
    let p = rel_path.to_ascii_lowercase();
    p.starts_with("tests/")
        || p.starts_with("test/")
        || p.starts_with("__tests__/")
        || p.contains("/tests/")
        || p.contains("/test/")
        || p.contains("/__tests__/")
}

/// Architectural bloat tier for UI alarms: only mutated, non-generated/non-lockfile, non-test
/// source files fire 400L+/800L+ monolith rings and crest counters.
pub fn effective_bloat_tier(file: &FileNode) -> f32 {
    if !is_mutation_file(file)
        || is_generated_or_lockfile(&file.filename)
        || is_test_source_path(&file.rel_path, &file.filename)
        || is_doc_file(&file.filename)
    {
        return 0.0;
    }
    bloat_tier(file.line_count)
}

pub fn is_bloated_alarm(file: &FileNode) -> bool {
    effective_bloat_tier(file) >= 0.5
}

/// Net line change since session start (`line_count - baseline_line_count`).
pub fn session_line_delta(file: &FileNode) -> Option<i32> {
    if file.deleted {
        let removed = file.baseline_line_count.unwrap_or(file.lines_removed);
        return (removed > 0).then_some(-(removed as i32));
    }
    let cur = file.line_count? as i32;
    let base = file.baseline_line_count? as i32;
    Some(cur - base)
}

/// Normalized session growth velocity in `[-1.0, 1.0]`:
/// positive = active bloat (`+60L` or `+35%`), negative = refactor shrinkage (`-50L`+).
pub fn growth_norm(file: &FileNode) -> f32 {
    let Some(delta) = session_line_delta(file) else {
        return 0.0;
    };
    let base = file.baseline_line_count.unwrap_or(0) as f32;
    if delta >= 20 {
        let abs_ratio = (delta as f32 / 140.0).clamp(0.0, 1.0);
        let pct_ratio = if base >= 40.0 {
            ((delta as f32 / base) / 0.55).clamp(0.0, 1.0)
        } else {
            0.0
        };
        abs_ratio.max(pct_ratio)
    } else if delta <= -25 {
        -(((-delta) as f32) / 140.0).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Returns `Some(800)` or `Some(400)` if a mutated source file crossed a monolith threshold *during this session*.
pub fn crossed_threshold(file: &FileNode) -> Option<u32> {
    if !is_mutation_file(file)
        || is_generated_or_lockfile(&file.filename)
        || is_test_source_path(&file.rel_path, &file.filename)
        || is_doc_file(&file.filename)
    {
        return None;
    }
    let cur = file.line_count?;
    let base = file.baseline_line_count?;
    if base < BLOAT_HIGH_LINES && cur >= BLOAT_HIGH_LINES {
        Some(BLOAT_HIGH_LINES)
    } else if base < BLOAT_WARN_LINES && cur >= BLOAT_WARN_LINES {
        Some(BLOAT_WARN_LINES)
    } else {
        None
    }
}

/// True when a >=800L legacy monolith only received a small session touch (`|delta| < 15L`).
pub fn is_legacy_quiet(file: &FileNode) -> bool {
    let Some(cur) = file.line_count else {
        return false;
    };
    if cur < BLOAT_HIGH_LINES {
        return false;
    }
    session_line_delta(file).is_some_and(|d| d.abs() < 15)
}

/// True when >= 2 distinct active agents mutated this file within the 5-minute contention window.
pub fn is_contested(file: &FileNode) -> bool {
    file.active_mutators.len() >= 2
}

/// Normalized thrash intensity `[0.0, 1.0]` driven by daemon's true 3m mutation/locality/error score.
pub fn thrash_norm(file: &FileNode) -> f32 {
    if file.thrash_score > 0 {
        (file.thrash_score as f32 / 100.0).clamp(0.0, 1.0)
    } else if file.recent_mutations_3m >= 4 {
        ((file.recent_mutations_3m as f32 - 3.0) / 4.0).clamp(0.25, 1.0)
    } else {
        0.0
    }
}

pub fn compute_heat(file: &FileNode, now_ms: u64) -> HeatMetrics {
    let age_ms = now_ms.saturating_sub(file.last_touched_ms);
    let age_secs = (age_ms as f32) / 1000.0;
    let half_life = if is_mutation_file(file) { 110.0 } else { 55.0 };
    let recency = (-age_secs / half_life).exp();
    let freq = ((file.touch_count.max(1) as f32).ln_1p() / 2.6).clamp(0.0, 1.0);
    let heat = (recency * 0.78 + freq * 0.22 * (0.25 + 0.75 * recency)).clamp(0.08, 1.0);
    let freshness = ((20.0 - age_secs) / 20.0).clamp(0.0, 1.0);
    let opacity = if is_mutation_file(file) {
        (0.76 + 0.24 * heat.sqrt()).clamp(0.76, 1.0)
    } else {
        (0.58 + 0.38 * heat.sqrt()).clamp(0.58, 0.96)
    };
    HeatMetrics {
        heat,
        freshness,
        age_secs,
        opacity,
    }
}

/// Computes Monokai Pro heat-modulated sRGB tint for a file orb / nameplate / tether.
pub fn action_heat_rgb(file: &FileNode, heat: f32, pal: &Palette) -> [f32; 3] {
    if file.redacted {
        return pal.yellow_rgb;
    }
    let h = heat.clamp(0.0, 1.0);
    match effective_display_action(file) {
        PulseAction::Edit => lerp_rgb(pal.yellow_rgb, pal.amber_rgb, 0.35 + 0.65 * h),
        PulseAction::Create => lerp_rgb(scale_rgb(pal.green_rgb, 0.80), pal.green_rgb, h),
        PulseAction::Delete | PulseAction::BashError => {
            lerp_rgb(scale_rgb(pal.coral_rgb, 0.82), pal.coral_rgb, h)
        }
        PulseAction::Search => lerp_rgb(scale_rgb(pal.purple_rgb, 0.80), pal.purple_rgb, h),
        PulseAction::Read | PulseAction::BashOk => {
            lerp_rgb(scale_rgb(pal.cyan_rgb, 0.78), pal.cyan_rgb, h)
        }
    }
}

fn scale_rgb(c: [f32; 3], k: f32) -> [f32; 3] {
    [
        (c[0] * k).clamp(0.0, 1.0),
        (c[1] * k).clamp(0.0, 1.0),
        (c[2] * k).clamp(0.0, 1.0),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeConfig;

    #[test]
    fn mutation_and_read_have_distinct_hues_and_ttls() {
        let now = 1_000_000;
        let pal = Palette::from_config(ThemeConfig::default());
        let edit = FileNode {
            path: "/tmp/a.rs".into(),
            repo_root: "/tmp".into(),
            rel_path: "a.rs".into(),
            folder: "".into(),
            filename: "a.rs".into(),
            last_action: PulseAction::Edit,
            last_agent_id: None,
            last_agent_label: None,
            touching_agents: vec![],
            git_status: Some("M".into()),
            lines_added: 10,
            lines_removed: 2,
            redacted: false,
            deleted: false,
            first_seen_ms: now - 5_000,
            last_touched_ms: now - 2_000,
            last_mutated_ms: Some(now - 2_000),
            touch_count: 2,
            last_line: None,
            line_count: Some(520),
            baseline_line_count: Some(380),
            recent_mutations_3m: 4,
            thrash_score: 65,
            active_mutators: vec!["a1".into()],
            clones: vec![],
            signals: Default::default(),
        };
        let mut read = edit.clone();
        read.last_action = PulseAction::Read;
        read.git_status = None;
        read.last_mutated_ms = None;

        assert_eq!(file_ttl_ms(&edit), FILE_TTL_MS);
        assert_eq!(file_ttl_ms(&read), READ_TTL_MS);
        let c_edit = action_heat_rgb(&edit, 0.9, &pal);
        let c_read = action_heat_rgb(&read, 0.9, &pal);
        assert!(
            c_edit[0] > c_edit[2],
            "edit should be warm Monokai orange/yellow"
        );
        assert!(c_read[2] > c_read[0], "read should be cool Monokai cyan");

        let mut big = edit.clone();
        big.line_count = Some(3743);
        let mut small = edit.clone();
        small.line_count = Some(80);
        assert!(orb_mass_radius(&big) > orb_mass_radius(&small) + 20.0);

        let mut edited_then_read = edit.clone();
        edited_then_read.last_action = PulseAction::Read;
        assert_eq!(
            effective_display_action(&edited_then_read),
            PulseAction::Edit
        );

        let mut lockfile = edit.clone();
        lockfile.filename = "uv.lock".into();
        lockfile.line_count = Some(1625);
        assert!(is_generated_or_lockfile(&lockfile.filename));
        assert_eq!(effective_bloat_tier(&lockfile), 0.0);
        assert!(!is_bloated_alarm(&lockfile));
        assert!(orb_mass_radius(&lockfile) <= 25.0);

        assert_eq!(effective_bloat_tier(&read), 0.0);
        assert!(is_bloated_alarm(&edit));
    }
}
