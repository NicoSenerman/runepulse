use std::collections::{HashMap, VecDeque};

use pulse_protocol::FileSignals;

const OSCILLATION_WINDOW_MS: u64 = 30 * 60 * 1000;
const MAX_HASH_HISTORY: usize = 8;
const GUT_MIN_BASELINE_LINES: u32 = 60;
const GUT_MIN_DROP_LINES: i64 = 50;
const GUT_MIN_DROP_PCT: u8 = 40;

const HARD_ESCAPES: &[(&str, &str)] = &[
    ("@ts-ignore", "@ts-ignore"),
    ("@ts-nocheck", "@ts-nocheck"),
    ("eslint-disable", "eslint-disable"),
    ("oxlint-disable", "oxlint-disable"),
    ("# type: ignore", "# type: ignore"),
    ("unsafe {", "unsafe"),
    ("todo!(", "todo!"),
    ("unimplemented!(", "unimplemented!"),
    ("as any", "as any"),
];

const STUB_MARKERS: &[&str] = &[
    "... rest of",
    "rest of the implementation",
    "rest of implementation",
    "existing code unchanged",
    "remaining implementation",
    "// todo: implement",
    "# todo: implement",
    "/* todo: implement",
    "not yet implemented",
];

const TEST_SKIP_MARKERS: &[&str] = &[
    ".skip(",
    "xit(",
    "xdescribe(",
    "xtest(",
    "#[ignore",
    "@pytest.mark.skip",
    "@unittest.skip",
    "t.skip(",
];

const SECRET_PREFIXES: &[&str] = &[
    "sk-proj-",
    "sk-ant-",
    "ghp_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "-----begin rsa private key-----",
    "-----begin openssh private key-----",
    "-----begin ec private key-----",
    "-----begin private key-----",
];

const PLACEHOLDER_HINTS: &[&str] = &[
    "example",
    "dummy",
    "changeme",
    "placeholder",
    "your_",
    "xxxx",
    "fake",
    "test_key",
    "${",
    "process.env",
    "std::env",
    "os.environ",
    "<your",
];

#[derive(Clone, Debug, Default)]
pub struct ContentProbe {
    pub norm_hash: u64,
    pub stub_count: u16,
    pub test_skips_added: u16,
    pub test_assert_delta: i32,
    pub test_assert_baseline: u32,
    pub escape_delta: u16,
    pub escape_tokens: Vec<String>,
    pub secret_leak_line: Option<u32>,
}

pub fn is_test_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    lower.starts_with("tests/")
        || lower.starts_with("test/")
        || lower.contains("/tests/")
        || lower.contains("/__tests__/")
        || lower.contains(".test.")
        || lower.contains(".spec.")
        || lower.ends_with("_test.rs")
        || lower.ends_with("_test.go")
        || lower.ends_with("_test.py")
        || lower
            .rsplit('/')
            .next()
            .is_some_and(|f| f.starts_with("test_") && f.ends_with(".py"))
}

pub fn content_norm_hash(content: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        for b in t.bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Records normalized content hash and returns true if content reverted to a prior state (distance >= 2 within 30m).
pub fn record_oscillation(history: &mut VecDeque<(u64, u64)>, hash: u64, ts: u64) -> bool {
    while history
        .front()
        .is_some_and(|&(_, t)| ts.saturating_sub(t) > OSCILLATION_WINDOW_MS)
    {
        history.pop_front();
    }
    if history.back().is_some_and(|&(last_h, _)| last_h == hash) {
        return false;
    }
    let prior_match = history.len() >= 2
        && history
            .iter()
            .take(history.len() - 1)
            .any(|&(prev_h, _)| prev_h == hash);
    history.push_back((hash, ts));
    while history.len() > MAX_HASH_HISTORY {
        history.pop_front();
    }
    prior_match
}

pub fn analyze_content(rel_path: &str, current: &str, baseline: Option<&str>) -> ContentProbe {
    let norm_hash = content_norm_hash(current);
    let test_file = is_test_path(rel_path);
    let is_rust = rel_path.ends_with(".rs");
    let is_markdown = rel_path.ends_with(".md") || rel_path.ends_with(".mdx");

    let cur_stubs = count_stubs(current);
    let base_stubs = baseline.map_or(0, count_stubs);
    let stub_count = cur_stubs.saturating_sub(base_stubs) as u16;

    let (cur_skips, cur_asserts) = scan_test_metrics(current, test_file, is_rust);
    let (base_skips, base_asserts) =
        baseline.map_or((0, 0), |b| scan_test_metrics(b, test_file, is_rust));
    let test_skips_added = cur_skips.saturating_sub(base_skips) as u16;
    let test_assert_delta = cur_asserts as i32 - base_asserts as i32;

    let (escape_delta, escape_tokens) = if test_file || is_markdown {
        (0, Vec::new())
    } else {
        let cur_esc = scan_hard_escapes(current, is_rust);
        let base_esc = baseline.map(|b| scan_hard_escapes(b, is_rust));
        let mut total = 0u16;
        let mut deltas: Vec<(&'static str, u32)> = Vec::new();
        for (tok, cur_n) in cur_esc {
            let base_n = base_esc
                .as_ref()
                .and_then(|m| m.get(tok).copied())
                .unwrap_or(0);
            let d = cur_n.saturating_sub(base_n);
            if d > 0 {
                total = total.saturating_add(d as u16);
                deltas.push((tok, d));
            }
        }
        deltas.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        let top = deltas
            .into_iter()
            .take(2)
            .map(|(k, _)| k.to_string())
            .collect();
        (total, top)
    };

    let secret_leak_line = if is_markdown {
        None
    } else {
        let cur_hits = scan_secret_lines(current);
        let base_hits = baseline.map_or(0, |b| scan_secret_lines(b).len());
        if cur_hits.len() > base_hits {
            cur_hits.first().copied()
        } else {
            None
        }
    };

    ContentProbe {
        norm_hash,
        stub_count,
        test_skips_added,
        test_assert_delta,
        test_assert_baseline: base_asserts,
        escape_delta,
        escape_tokens,
        secret_leak_line,
    }
}

pub fn build_file_signals(
    probe: Option<&ContentProbe>,
    oscillating: bool,
    baseline_lc: Option<u32>,
    current_lc: Option<u32>,
    other_repo_lines_added: i64,
    other_repo_test_asserts_gained: i32,
) -> FileSignals {
    let gutted_pct = compute_uncompensated_gut_pct(baseline_lc, current_lc, other_repo_lines_added);
    let Some(p) = probe else {
        return FileSignals {
            oscillating,
            gutted_pct,
            ..Default::default()
        };
    };

    let test_assertions_dropped = if p.test_assert_baseline >= 4 && p.test_assert_delta <= -3 {
        let lost = (-p.test_assert_delta) as u32;
        let pct = (lost * 100) / p.test_assert_baseline.max(1);
        let compensated = other_repo_test_asserts_gained >= (lost as i32 / 2).max(1);
        if pct >= 30 && !compensated {
            lost as u16
        } else {
            0
        }
    } else {
        0
    };

    FileSignals {
        oscillating,
        gutted_pct,
        stub_count: p.stub_count,
        test_skips_added: p.test_skips_added,
        test_assertions_dropped,
        escape_delta: p.escape_delta,
        escape_tokens: p.escape_tokens.clone(),
        secret_leak_line: p.secret_leak_line,
    }
}

pub fn compute_uncompensated_gut_pct(
    baseline_lc: Option<u32>,
    current_lc: Option<u32>,
    other_repo_lines_added: i64,
) -> u8 {
    let (Some(base), Some(cur)) = (baseline_lc, current_lc) else {
        return 0;
    };
    if base < GUT_MIN_BASELINE_LINES || cur >= base {
        return 0;
    }
    let dropped = i64::from(base) - i64::from(cur);
    if dropped < GUT_MIN_DROP_LINES {
        return 0;
    }
    let pct = ((dropped * 100) / i64::from(base)).clamp(0, 100) as u8;
    if pct < GUT_MIN_DROP_PCT {
        return 0;
    }
    if other_repo_lines_added * 2 >= dropped {
        return 0;
    }
    pct
}

fn count_stubs(content: &str) -> u32 {
    let mut hits = 0u32;
    for line in content.lines() {
        let lower = line.trim().to_ascii_lowercase();
        if STUB_MARKERS.iter().any(|m| lower.contains(m)) {
            hits = hits.saturating_add(1);
        }
    }
    hits
}

fn scan_test_metrics(content: &str, test_file: bool, is_rust: bool) -> (u32, u32) {
    let mut in_test = test_file;
    let mut skips = 0u32;
    let mut asserts = 0u32;
    for line in content.lines() {
        let trimmed = line.trim();
        if !in_test {
            if is_rust && trimmed.starts_with("#[cfg(test)]") {
                in_test = true;
            }
            continue;
        }
        if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if TEST_SKIP_MARKERS.iter().any(|m| lower.contains(m)) {
            skips = skips.saturating_add(1);
        }
        if lower.contains("assert")
            || lower.contains("expect(")
            || lower.contains("should.")
            || lower.contains("require.")
            || trimmed.contains("t.Error")
            || trimmed.contains("t.Fatal")
        {
            asserts = asserts.saturating_add(1);
        }
    }
    (skips, asserts)
}

fn scan_hard_escapes(content: &str, is_rust: bool) -> HashMap<&'static str, u32> {
    let mut counts: HashMap<&'static str, u32> = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if is_rust && trimmed.starts_with("#[cfg(test)]") {
            break;
        }
        let is_directive = trimmed.contains("@ts-")
            || trimmed.contains("eslint-disable")
            || trimmed.contains("oxlint-disable")
            || trimmed.contains("type: ignore");
        if !is_directive
            && (trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with('*'))
        {
            continue;
        }
        for &(needle, label) in HARD_ESCAPES {
            if trimmed.contains(needle) {
                *counts.entry(label).or_insert(0) += 1;
            }
        }
    }
    counts
}

fn scan_secret_lines(content: &str) -> Vec<u32> {
    let mut lines = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let lower = line.to_ascii_lowercase();
        if PLACEHOLDER_HINTS.iter().any(|h| lower.contains(h)) {
            continue;
        }
        if SECRET_PREFIXES.iter().any(|p| lower.contains(p))
            || has_aws_access_key(line)
            || has_db_uri_password(&lower)
        {
            lines.push((idx + 1) as u32);
        }
    }
    lines
}

fn has_aws_access_key(line: &str) -> bool {
    let bytes = line.as_bytes();
    if bytes.len() < 20 {
        return false;
    }
    for i in 0..=bytes.len() - 20 {
        if &bytes[i..i + 4] == b"AKIA"
            && bytes[i + 4..i + 20]
                .iter()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return true;
        }
    }
    false
}

fn has_db_uri_password(lower: &str) -> bool {
    for scheme in ["postgres://", "postgresql://", "mongodb+srv://"] {
        if let Some(pos) = lower.find(scheme) {
            let rest = &lower[pos + scheme.len()..];
            let authority = rest.split(['/', ' ', '"', '\'']).next().unwrap_or("");
            if let Some((creds, _host)) = authority.split_once('@')
                && let Some((_user, pass)) = creds.split_once(':')
                && pass.len() >= 6
            {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_oscillation_aba_only_at_distance_two() {
        let mut hist = VecDeque::new();
        let h_a = content_norm_hash("fn a() { 1 }");
        let h_b = content_norm_hash("fn a() { 2 }");
        assert!(!record_oscillation(&mut hist, h_a, 1_000));
        assert!(!record_oscillation(&mut hist, h_a, 2_000)); // no-op save
        assert!(!record_oscillation(&mut hist, h_b, 3_000));
        assert!(record_oscillation(&mut hist, h_a, 4_000)); // A -> B -> A
    }

    #[test]
    fn detects_test_sabotage_hard_escapes_stubs_and_keys_as_session_delta() {
        let base = "pub fn run() -> i32 { 1 }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn ok() {\n        assert_eq!(1, 1);\n        assert_eq!(2, 2);\n        assert_eq!(3, 3);\n        assert_eq!(4, 4);\n    }\n}\n";
        let cur = "pub fn run() -> i32 { unsafe { todo!() } }\n// ... rest of implementation\nconst K: &str = \"ghp_1234567890abcdef1234\";\n#[cfg(test)]\nmod tests {\n    #[test]\n    #[ignore]\n    fn ok() {\n        assert_eq!(1, 1);\n    }\n}\n";
        let p = analyze_content("src/engine.rs", cur, Some(base));
        let sig = build_file_signals(Some(&p), false, Some(100), Some(40), 0, 0);
        assert_eq!(sig.test_skips_added, 1);
        assert_eq!(sig.test_assertions_dropped, 3);
        assert_eq!(sig.stub_count, 1);
        assert_eq!(sig.escape_delta, 2);
        assert_eq!(sig.secret_leak_line, Some(3));
        assert_eq!(sig.gutted_pct, 60);

        // Compensated modularization refactor (50+ lines added in sibling files) clears gutted_pct
        let compensated = build_file_signals(Some(&p), false, Some(100), Some(40), 55, 3);
        assert_eq!(compensated.gutted_pct, 0);
        assert_eq!(compensated.test_assertions_dropped, 0);
    }

    #[test]
    fn ignores_placeholder_keys_and_test_file_escapes() {
        let base = "export const k = '';\n";
        let cur = "export const k = 'sk-proj-example_placeholder';\nconst x = 1 as any;\n";
        let p = analyze_content("src/foo.test.ts", cur, Some(base));
        assert_eq!(p.secret_leak_line, None);
        assert_eq!(p.escape_delta, 0);
    }
}
