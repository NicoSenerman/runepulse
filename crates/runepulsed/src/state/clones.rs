use std::collections::HashMap;

use pulse_protocol::CloneLink;

const WINDOW_LINES: usize = 8;
const MIN_SHARED_LINES: u32 = 9;
const MAX_NORMALIZED_LINES: usize = 1200;
const MAX_PEERS_PER_REPO: usize = 60;

#[derive(Clone, Debug)]
pub(in crate::state) struct FileFingerprint {
    pub filename: String,
    /// Sliding 8-line FNV-1a hash -> earliest 1-based original line number.
    pub windows: HashMap<u64, u32>,
}

#[derive(Default)]
pub(in crate::state) struct CloneIndex {
    /// repo_root -> (file_path -> FileFingerprint)
    by_repo: HashMap<String, HashMap<String, FileFingerprint>>,
}

impl CloneIndex {
    pub(in crate::state) fn remove_file(&mut self, repo_root: &str, path: &str) {
        if let Some(repo) = self.by_repo.get_mut(repo_root) {
            repo.remove(path);
            if repo.is_empty() {
                self.by_repo.remove(repo_root);
            }
        }
    }

    /// Updates the fingerprint for `path` and returns `(links_for_path, updated_peers)` where
    /// `updated_peers` maps peer paths whose clone list also changed.
    pub(in crate::state) fn upsert_and_match(
        &mut self,
        repo_root: &str,
        path: &str,
        fp: FileFingerprint,
    ) -> (Vec<CloneLink>, Vec<(String, CloneLink)>) {
        let repo = self.by_repo.entry(repo_root.to_string()).or_default();
        if repo.len() >= MAX_PEERS_PER_REPO
            && !repo.contains_key(path)
            && let Some(evict_key) = repo.keys().next().cloned()
        {
            repo.remove(&evict_key);
        }
        repo.insert(path.to_string(), fp);

        let Some(target) = repo.get(path) else {
            return (Vec::new(), Vec::new());
        };

        let mut links: Vec<CloneLink> = Vec::new();
        let mut reverse: Vec<(String, CloneLink)> = Vec::new();

        for (peer_path, peer) in repo.iter() {
            if peer_path == path {
                continue;
            }
            let block_match = compare_fingerprints(target, peer);
            let stem_twin = are_filename_stem_twins(&target.filename, &peer.filename);

            if let Some((shared, line_a, line_b)) = block_match {
                links.push(CloneLink {
                    peer_path: peer_path.clone(),
                    shared_lines: shared,
                    line_start: line_a,
                    peer_line_start: line_b,
                    is_stem_twin: stem_twin,
                });
                reverse.push((
                    peer_path.clone(),
                    CloneLink {
                        peer_path: path.to_string(),
                        shared_lines: shared,
                        line_start: line_b,
                        peer_line_start: line_a,
                        is_stem_twin: stem_twin,
                    },
                ));
            } else if stem_twin {
                links.push(CloneLink {
                    peer_path: peer_path.clone(),
                    shared_lines: 0,
                    line_start: 1,
                    peer_line_start: 1,
                    is_stem_twin: true,
                });
                reverse.push((
                    peer_path.clone(),
                    CloneLink {
                        peer_path: path.to_string(),
                        shared_lines: 0,
                        line_start: 1,
                        peer_line_start: 1,
                        is_stem_twin: true,
                    },
                ));
            }
        }

        links.sort_by(|a, b| {
            b.shared_lines
                .cmp(&a.shared_lines)
                .then_with(|| b.is_stem_twin.cmp(&a.is_stem_twin))
                .then_with(|| a.peer_path.cmp(&b.peer_path))
        });
        links.truncate(2);
        (links, reverse)
    }
}

/// Pure function (safe to run inside `spawn_blocking`): normalizes source lines into compact
/// per-line FNV-1a hashes (zero per-line heap allocation) and hashes 8-line sliding windows.
pub(in crate::state) fn build_fingerprint(filename: String, content: &str) -> FileFingerprint {
    let mut norm: Vec<(u32, u64)> = Vec::new();
    for (idx, raw) in content.lines().enumerate() {
        if norm.len() >= MAX_NORMALIZED_LINES {
            break;
        }
        let t = raw.trim();
        if is_trivial_line(t) {
            continue;
        }
        let mut line_h: u64 = 0xcbf29ce484222325;
        let mut collapsed_len = 0usize;
        let mut first = true;
        for tok in t.split_whitespace() {
            if !first {
                line_h ^= u64::from(b' ');
                line_h = line_h.wrapping_mul(0x100000001b3);
                collapsed_len += 1;
            }
            first = false;
            for b in tok.as_bytes() {
                line_h ^= u64::from(*b);
                line_h = line_h.wrapping_mul(0x100000001b3);
            }
            collapsed_len += tok.len();
        }
        if collapsed_len < 4 {
            continue;
        }
        norm.push(((idx + 1) as u32, line_h));
    }

    let mut windows = HashMap::new();
    if norm.len() >= WINDOW_LINES {
        for i in 0..=(norm.len() - WINDOW_LINES) {
            let mut h: u64 = 0xcbf29ce484222325;
            for &(_, lh) in &norm[i..i + WINDOW_LINES] {
                for b in lh.to_le_bytes() {
                    h ^= u64::from(b);
                    h = h.wrapping_mul(0x100000001b3);
                }
            }
            windows.entry(h).or_insert(norm[i].0);
        }
    }

    FileFingerprint { filename, windows }
}

fn is_trivial_line(t: &str) -> bool {
    if t.len() < 4 {
        return true;
    }
    if t.starts_with("//")
        || t.starts_with('#')
        || t.starts_with("/*")
        || t.starts_with('*')
        || t.starts_with("--")
        || t.starts_with("import ")
        || t.starts_with("from ")
        || t.starts_with("use ")
        || t.starts_with("pub use ")
    {
        return true;
    }
    t.chars()
        .all(|c| matches!(c, '{' | '}' | '(' | ')' | '[' | ']' | ';' | ',' | '.'))
}

fn compare_fingerprints(a: &FileFingerprint, b: &FileFingerprint) -> Option<(u32, u32, u32)> {
    if a.windows.is_empty() || b.windows.is_empty() {
        return None;
    }
    let (smaller, larger, swapped) = if a.windows.len() <= b.windows.len() {
        (&a.windows, &b.windows, false)
    } else {
        (&b.windows, &a.windows, true)
    };

    let mut matches: Vec<(u32, u32)> = Vec::new();
    for (hash, &line_s) in smaller {
        if let Some(&line_l) = larger.get(hash) {
            let pair = if swapped {
                (line_l, line_s)
            } else {
                (line_s, line_l)
            };
            matches.push(pair);
        }
    }

    if matches.is_empty() {
        return None;
    }
    matches.sort_unstable();
    let shared_lines = (WINDOW_LINES as u32) + matches.len().saturating_sub(1) as u32;
    if shared_lines < MIN_SHARED_LINES {
        return None;
    }
    let (line_a, line_b) = matches[0];
    Some((shared_lines, line_a, line_b))
}

/// Detects versioned copy-paste filename twins like `scraper.py` + `scraper_v2.py`,
/// `handler.ts` + `handler_new.ts`, `auth.rs` + `auth_copy.rs`.
pub(in crate::state) fn are_filename_stem_twins(a: &str, b: &str) -> bool {
    if a == b {
        return false;
    }
    let Some((stem_a, ext_a)) = a.rsplit_once('.') else {
        return false;
    };
    let Some((stem_b, ext_b)) = b.rsplit_once('.') else {
        return false;
    };
    if ext_a != ext_b {
        return false;
    }
    let base_a = strip_version_suffix(stem_a);
    let base_b = strip_version_suffix(stem_b);
    base_a.len() >= 4 && base_a == base_b && (base_a != stem_a || base_b != stem_b)
}

fn strip_version_suffix(stem: &str) -> &str {
    for suffix in [
        "_v2", "_v3", "_v4", "-v2", "-v3", "_new", "_old", "_copy", "_backup", "_bak",
    ] {
        if let Some(base) = stem.strip_suffix(suffix) {
            return base;
        }
    }
    stem
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_duplicated_code_block_and_stem_twins() {
        let shared = concat!(
            "fn normalize_payload(input: &str) -> Vec<String> {\n",
            "    let mut out = Vec::new();\n",
            "    for raw_line in input.lines() {\n",
            "        let cleaned = raw_line.trim().to_ascii_lowercase();\n",
            "        if cleaned.len() > 3 && !cleaned.starts_with('#') {\n",
            "            let normalized = cleaned.replace('\\t', \" \");\n",
            "            if !normalized.is_empty() {\n",
            "                out.push(normalized);\n",
            "            }\n",
            "        }\n",
            "    }\n",
            "    out.sort();\n",
            "    out.dedup();\n",
            "    return out;\n",
            "}\n",
        );
        let file_a =
            format!("// header a\nuse std::io;\n\n{shared}\nfn only_a() {{ println!(\"a\"); }}\n");
        let file_b = format!("// header b\nfn only_b() {{ println!(\"b\"); }}\n\n{shared}");

        let fp_a = build_fingerprint("parser.rs".into(), &file_a);
        let fp_b = build_fingerprint("parser_v2.rs".into(), &file_b);

        let mut idx = CloneIndex::default();
        let (links_a, _) = idx.upsert_and_match("/repo", "/repo/src/parser.rs", fp_a);
        assert!(links_a.is_empty());

        let (links_b, reverse) = idx.upsert_and_match("/repo", "/repo/src/parser_v2.rs", fp_b);
        assert_eq!(links_b.len(), 1);
        assert_eq!(links_b[0].peer_path, "/repo/src/parser.rs");
        assert!(links_b[0].shared_lines >= 9);
        assert!(links_b[0].is_stem_twin);
        assert_eq!(reverse.len(), 1);
        assert_eq!(reverse[0].0, "/repo/src/parser.rs");
    }

    #[test]
    fn ignores_distinct_files_and_short_boilerplate() {
        let a = "use std::fmt;\nfn alpha() {\n    let x = 100;\n    println!(\"{x}\");\n}\n";
        let b = "use std::fmt;\nfn beta() {\n    let y = 200;\n    println!(\"{y}\");\n}\n";
        let mut idx = CloneIndex::default();
        idx.upsert_and_match("/repo", "/repo/a.rs", build_fingerprint("a.rs".into(), a));
        let (links, _) =
            idx.upsert_and_match("/repo", "/repo/b.rs", build_fingerprint("b.rs".into(), b));
        assert!(links.is_empty());
        assert!(!are_filename_stem_twins("mod.rs", "lib.rs"));
    }
}
