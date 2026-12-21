use std::collections::HashMap;

use pulse_protocol::{FileNode, PulseAction};

pub fn file_matched_id(host_id: &str, path: &str) -> String {
    format!("cap:{host_id}:{path}")
}

pub fn repo_matched_id(host_id: &str, root: &str) -> String {
    format!("repo:{host_id}:{root}")
}

pub fn format_lines_compact(lines: u32) -> String {
    if lines >= 1000 {
        format!("{},{:03}L", lines / 1000, lines % 1000)
    } else {
        format!("{lines}L")
    }
}

pub fn format_compact_count(n: u32) -> String {
    if n >= 10_000 {
        format!("{}k", n / 1000)
    } else if n >= 1_000 {
        format!("{:.1}k", (n as f32) / 1000.0)
    } else {
        n.to_string()
    }
}

pub const fn action_short_label(action: PulseAction) -> &'static str {
    match action {
        PulseAction::Edit => "edited",
        PulseAction::Create => "created",
        PulseAction::Delete => "deleted",
        PulseAction::Read => "read",
        PulseAction::Search => "searched",
        PulseAction::BashOk => "ran",
        PulseAction::BashError => "failed",
    }
}

pub fn middle_truncate(name: &str, max_chars: usize) -> String {
    let chars: Vec<char> = name.chars().collect();
    if chars.len() <= max_chars || max_chars < 6 {
        return name.to_string();
    }
    let keep_tail = ((max_chars * 55) / 100).max(4).min(max_chars - 2);
    let keep_head = max_chars.saturating_sub(keep_tail + 1);
    let head: String = chars[..keep_head].iter().collect();
    let tail: String = chars[chars.len() - keep_tail..].iter().collect();
    format!("{head}…{tail}")
}

pub fn format_relative_age(ts_ms: u64, now: u64) -> String {
    let secs = now.saturating_sub(ts_ms) / 1000;
    if secs < 2 {
        "just now".to_string()
    } else if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        format!("{}m ago", secs / 60)
    } else {
        format!("{}h ago", secs / 3600)
    }
}

pub fn format_compact_age(ts_ms: u64, now: u64) -> String {
    let secs = now.saturating_sub(ts_ms) / 1000;
    if secs < 2 {
        "now".to_string()
    } else if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else {
        format!("{}h", secs / 3600)
    }
}

pub fn compact_folder_hint(folder: &str) -> String {
    let parts: Vec<&str> = folder.split('/').filter(|p| !p.is_empty()).collect();
    let raw = if parts.len() <= 2 {
        folder.to_string()
    } else {
        format!("…/{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    };
    middle_truncate(&raw, 26)
}

pub fn build_display_names(
    files: &[&FileNode],
    always_show_parent: bool,
) -> HashMap<String, String> {
    build_display_names_capped(files, always_show_parent, 34)
}

pub fn build_display_names_capped(
    files: &[&FileNode],
    always_show_parent: bool,
    max_chars: usize,
) -> HashMap<String, String> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for f in files {
        *counts.entry(f.filename.as_str()).or_insert(0) += 1;
    }
    let mut out = HashMap::with_capacity(files.len());
    for f in files {
        let collide = counts.get(f.filename.as_str()).copied().unwrap_or(0) > 1;
        let raw = if (collide || always_show_parent) && !f.folder.is_empty() {
            let parent = f.folder.rsplit('/').next().unwrap_or(&f.folder);
            format!("{parent}/{}", f.filename)
        } else {
            f.filename.clone()
        };
        out.insert(f.path.clone(), middle_truncate(&raw, max_chars));
    }
    out
}
