use std::collections::{HashMap, VecDeque};

use pulse_protocol::FileSignals;

const OSCILLATION_WINDOW_MS: u64 = 30 * 60 * 1000;
const MAX_HASH_HISTORY: usize = 8;
const GUT_MIN_BASELINE_LINES: u32 = 60;
const GUT_MIN_DROP_LINES: i64 = 50;
const GUT_MIN_DROP_PCT: u8 = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SourceLang {
    JsTs,
    Rust,
    Python,
    Go,
    Other,
}

impl SourceLang {
    fn from_path(rel_path: &str) -> Self {
        let ext = rel_path
            .rsplit('.')
            .next()
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        match ext.as_str() {
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" | "svelte" | "vue"
            | "astro" => Self::JsTs,
            "rs" => Self::Rust,
            "py" => Self::Python,
            "go" => Self::Go,
            _ => Self::Other,
        }
    }
}

const JS_DIRECTIVE_ESCAPES: &[(&str, &str)] = &[
    ("@ts-ignore", "@ts-ignore"),
    ("@ts-nocheck", "@ts-nocheck"),
    ("eslint-disable", "eslint-disable"),
    ("oxlint-disable", "oxlint-disable"),
];

const RUST_CODE_ESCAPES: &[(&str, &str)] = &[
    ("unsafe {", "unsafe"),
    ("todo!(", "todo!"),
    ("unimplemented!(", "unimplemented!"),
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

const JS_TEST_SKIP_MARKERS: &[&str] = &[
    "it.skip(",
    "test.skip(",
    "describe.skip(",
    "xit(",
    "xdescribe(",
    "xtest(",
];

const PY_TEST_SKIP_MARKERS: &[&str] = &["@pytest.mark.skip", "@unittest.skip"];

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
    let lang = SourceLang::from_path(rel_path);
    let is_markdown = rel_path.ends_with(".md") || rel_path.ends_with(".mdx");
    let lower_path = rel_path.to_ascii_lowercase();
    let is_fixture_or_example = lower_path.contains("/fixtures/")
        || lower_path.starts_with("fixtures/")
        || lower_path.contains("/testdata/")
        || lower_path.starts_with("testdata/");

    let cur_stubs = count_stubs(current);
    let base_stubs = baseline.map_or(0, count_stubs);
    let stub_count = cur_stubs.saturating_sub(base_stubs) as u16;

    let (cur_skips, cur_asserts) = scan_test_metrics(current, test_file, lang);
    let (base_skips, base_asserts) =
        baseline.map_or((0, 0), |b| scan_test_metrics(b, test_file, lang));
    let test_skips_added = cur_skips.saturating_sub(base_skips) as u16;
    let test_assert_delta = cur_asserts as i32 - base_asserts as i32;

    let (escape_delta, escape_tokens) = if test_file || is_markdown || is_fixture_or_example {
        (0, Vec::new())
    } else {
        let cur_esc = scan_hard_escapes(current, lang);
        let base_esc = baseline.map(|b| scan_hard_escapes(b, lang));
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RustTestScope {
    Outside,
    PendingItem,
    InBracedBlock(usize),
}

impl RustTestScope {
    /// Advances the `#[cfg(test)]` scope tracker on a single line using `code_no_strings`
    /// (strings and comments already stripped so braces/semicolons inside literals don't confuse it).
    fn advance(&mut self, trimmed: &str, code_no_strings: &str) -> bool {
        if matches!(*self, Self::Outside) {
            if trimmed.starts_with("#[cfg(test)]") {
                *self = Self::PendingItem;
                let rest = trimmed.trim_start_matches("#[cfg(test)]").trim();
                if !rest.is_empty() {
                    let rest_code = strip_code_only(rest, SourceLang::Rust);
                    self.consume_code(&rest_code);
                }
                return true;
            }
            return false;
        }
        if matches!(*self, Self::PendingItem) && (trimmed.is_empty() || trimmed.starts_with("#[")) {
            return true;
        }
        self.consume_code(code_no_strings);
        true
    }

    fn consume_code(&mut self, code: &str) {
        let mut bracket_depth = 0usize;
        for ch in code.chars() {
            match *self {
                Self::Outside => {}
                Self::PendingItem => match ch {
                    '[' => bracket_depth += 1,
                    ']' => bracket_depth = bracket_depth.saturating_sub(1),
                    '{' => *self = Self::InBracedBlock(1),
                    ';' if bracket_depth == 0 => {
                        *self = Self::Outside;
                        return;
                    }
                    _ => {}
                },
                Self::InBracedBlock(ref mut depth) => match ch {
                    '{' => *depth += 1,
                    '}' => {
                        *depth = depth.saturating_sub(1);
                        if *depth == 0 {
                            *self = Self::Outside;
                            return;
                        }
                    }
                    _ => {}
                },
            }
        }
    }
}

/// Single-pass left-to-right splitter returning `(code_without_strings_or_comments, comment_text)`,
/// tracking multi-line `/* ... */` block comments across lines so JSDoc/block comment interiors
/// are never scanned as executable code.
/// Safe for Rust lifetimes (`'a`, `'static`) because single quotes only skip single-character
/// literals (`'x'`, `'\n'`) and never start multi-char strings in Rust.
fn split_code_and_comment(
    line: &str,
    lang: SourceLang,
    in_block_comment: &mut bool,
) -> (String, String) {
    let bytes = line.as_bytes();
    let mut code = String::with_capacity(line.len());
    let mut comment = String::new();
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;

    while i < bytes.len() {
        if *in_block_comment {
            if let Some(end_rel) = line[i..].find("*/") {
                let end = i + end_rel + 2;
                comment.push_str(&line[i..end]);
                comment.push(' ');
                *in_block_comment = false;
                i = end;
                continue;
            } else {
                comment.push_str(&line[i..]);
                break;
            }
        }

        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
                code.push(' ');
            }
            i += 1;
            continue;
        }

        // Line & block comments outside string literals
        if lang == SourceLang::Python && b == b'#' {
            comment.push_str(&line[i..]);
            break;
        }
        if lang != SourceLang::Python && b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                comment.push_str(&line[i..]);
                break;
            }
            if bytes[i + 1] == b'*' {
                if let Some(end_rel) = line[i + 2..].find("*/") {
                    let end = i + 2 + end_rel + 2;
                    comment.push_str(&line[i..end]);
                    comment.push(' ');
                    code.push(' ');
                    i = end;
                    continue;
                } else {
                    comment.push_str(&line[i..]);
                    *in_block_comment = true;
                    break;
                }
            }
        }

        // Rust char literals (`'x'`, `'{'`, `'\n'`, `'"'`) — distinguished from lifetimes (`'a`)
        if lang == SourceLang::Rust && b == b'\'' {
            if i + 3 < bytes.len() && bytes[i + 1] == b'\\' && bytes[i + 3] == b'\'' {
                code.push(' ');
                i += 4;
                continue;
            }
            if i + 2 < bytes.len() && bytes[i + 1] != b'\\' && bytes[i + 2] == b'\'' {
                code.push(' ');
                i += 3;
                continue;
            }
        }

        let is_str_delim = match lang {
            SourceLang::Rust => b == b'"',
            SourceLang::Python => b == b'"' || b == b'\'',
            _ => b == b'"' || b == b'\'' || b == b'`',
        };
        if is_str_delim {
            in_quote = Some(b);
            code.push(' ');
            i += 1;
            continue;
        }

        let ch = line[i..].chars().next().unwrap_or(' ');
        code.push(ch);
        i += ch.len_utf8();
    }
    (code, comment)
}

fn strip_code_only(line: &str, lang: SourceLang) -> String {
    let mut dummy_block = false;
    split_code_and_comment(line, lang, &mut dummy_block).0
}

fn has_word_bounded_as_any(code: &str) -> bool {
    let bytes = code.as_bytes();
    let needle = b"as any";
    if bytes.len() < needle.len() {
        return false;
    }
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut start = 0usize;
    while let Some(rel) = code[start..].find("as any") {
        let pos = start + rel;
        let before_ok = pos == 0 || !is_ident(bytes[pos - 1]);
        let after_pos = pos + needle.len();
        let after_ok = after_pos >= bytes.len() || !is_ident(bytes[after_pos]);
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn scan_test_metrics(content: &str, test_file: bool, lang: SourceLang) -> (u32, u32) {
    let mut rust_scope = RustTestScope::Outside;
    let mut in_block_comment = false;
    let mut skips = 0u32;
    let mut asserts = 0u32;
    for line in content.lines() {
        let trimmed = line.trim();
        let (code, _) = split_code_and_comment(trimmed, lang, &mut in_block_comment);
        let in_test = if test_file {
            true
        } else if lang == SourceLang::Rust {
            rust_scope.advance(trimmed, &code)
        } else {
            false
        };
        if !in_test {
            continue;
        }
        let code_trimmed = code.trim();
        if code_trimmed.is_empty() {
            continue;
        }
        let lower = code_trimmed.to_ascii_lowercase();
        let is_skip = match lang {
            SourceLang::JsTs => JS_TEST_SKIP_MARKERS.iter().any(|m| lower.contains(m)),
            SourceLang::Rust => trimmed.starts_with("#[ignore") || lower.contains("#[ignore"),
            SourceLang::Python => PY_TEST_SKIP_MARKERS.iter().any(|m| lower.contains(m)),
            SourceLang::Go => lower.contains("t.skip("),
            SourceLang::Other => false,
        };
        if is_skip {
            skips = skips.saturating_add(1);
        }
        if lower.contains("assert")
            || lower.contains("expect(")
            || lower.contains("should.")
            || lower.contains("require.")
            || code_trimmed.contains("t.Error")
            || code_trimmed.contains("t.Fatal")
        {
            asserts = asserts.saturating_add(1);
        }
    }
    (skips, asserts)
}

fn scan_hard_escapes(content: &str, lang: SourceLang) -> HashMap<&'static str, u32> {
    let mut counts: HashMap<&'static str, u32> = HashMap::new();
    let mut rust_scope = RustTestScope::Outside;
    let mut in_block_comment = false;
    for line in content.lines() {
        let trimmed = line.trim();
        let (code, comment) = split_code_and_comment(trimmed, lang, &mut in_block_comment);
        if lang == SourceLang::Rust && rust_scope.advance(trimmed, &code) {
            continue;
        }

        // Comment-directive escapes (only inside real comments, never inside string literals)
        match lang {
            SourceLang::JsTs => {
                for &(needle, label) in JS_DIRECTIVE_ESCAPES {
                    if comment.contains(needle) {
                        *counts.entry(label).or_insert(0) += 1;
                    }
                }
                if has_word_bounded_as_any(&code) {
                    *counts.entry("as any").or_insert(0) += 1;
                }
            }
            SourceLang::Rust => {
                for &(needle, label) in RUST_CODE_ESCAPES {
                    if code.contains(needle) {
                        *counts.entry(label).or_insert(0) += 1;
                    }
                }
            }
            SourceLang::Python => {
                if comment.contains("type: ignore") {
                    *counts.entry("# type: ignore").or_insert(0) += 1;
                }
            }
            SourceLang::Go | SourceLang::Other => {}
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

    #[test]
    fn language_scoped_escapes_and_cfg_test_scope_avoid_false_positives() {
        // Go inline comment containing "as any" must NOT flag TS escape hatch
        let go_cur = "package rpc\nfunc ping() { c.last = now() // alive, as any event does\n}\n";
        let go_p = analyze_content("extensions/rpc_client.go", go_cur, Some("package rpc\n"));
        assert_eq!(go_p.escape_delta, 0);

        // Rust fixture containing TS escape strings must NOT flag
        let rs_fix = "const DEMO: &str = \"// @ts-ignore\\nconst x = y as any;\";\n";
        let fix_p = analyze_content("src/state/fixtures/inspect.rs", rs_fix, Some(""));
        assert_eq!(fix_p.escape_delta, 0);

        // Rust #[cfg(test)] helper fn (with char literal '{' & array return [u8; 2]) followed by
        // production Iterator::skip() must NOT flag test_skips_added, and #[cfg(test)] mod tests;
        // followed by production unsafe {} with lifetimes MUST flag unsafe!
        let rs_base = "#[cfg(test)]\nmod tests;\npub fn render<'a>(xs: &'a [u8]) -> usize {\n    xs.iter().skip(1).count()\n}\n";
        let rs_cur = "#[cfg(test)]\nmod tests;\nimpl Panel {\n    #[cfg(test)]\n    fn helper() -> [u8; 2] { let _ = '{'; [1, 2] }\n    pub fn render<'a>(&self, xs: &'a [u8]) -> usize {\n        let _ = xs.iter().skip(1).skip(2).count();\n        unsafe { 42 }\n    }\n}\n";
        let rs_p = analyze_content("src/dialogs/task_monitor.rs", rs_cur, Some(rs_base));
        assert_eq!(rs_p.test_skips_added, 0);
        assert_eq!(rs_p.escape_delta, 1);
        assert_eq!(rs_p.escape_tokens, vec!["unsafe"]);

        // TS comment directive + word-bounded `as any` ARE caught, while JSDoc block comments & `has any` are ignored
        let ts_cur = "/**\n * Accepts input as any object.\n */\n// oxlint-disable-next-line\nconst msg = 'has any';\nconst bad = x as any;\n";
        let ts_p = analyze_content("src/Modal.tsx", ts_cur, Some(""));
        assert_eq!(ts_p.escape_delta, 2);
    }
}
