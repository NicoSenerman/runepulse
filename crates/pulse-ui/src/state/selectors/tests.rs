use pulse_protocol::{AgentInfo, AgentStatus, FileNode, PulseAction};

use crate::state::{HostConfig, HostRuntime, StageFilter};

use super::partition::{COOLED_REPO_DOCK_MS, partition_host_repos};

fn make_file(repo: &str, name: &str, action: PulseAction, touched_ms: u64) -> FileNode {
    let root = format!("/tmp/{repo}");
    FileNode {
        path: format!("{root}/src/{name}"),
        repo_root: root,
        rel_path: format!("src/{name}"),
        folder: "src".into(),
        filename: name.into(),
        last_action: action,
        last_agent_id: None,
        last_agent_label: None,
        touching_agents: vec![],
        git_status: if action.is_mutation() {
            Some("M".into())
        } else {
            None
        },
        lines_added: if action.is_mutation() { 10 } else { 0 },
        lines_removed: 0,
        redacted: false,
        deleted: false,
        first_seen_ms: touched_ms,
        last_touched_ms: touched_ms,
        last_mutated_ms: action.is_mutation().then_some(touched_ms),
        touch_count: 1,
        last_line: None,
        line_count: Some(180),
        baseline_line_count: Some(170),
        recent_mutations_3m: 0,
        thrash_score: 0,
        active_mutators: vec![],
        clones: vec![],
        signals: Default::default(),
    }
}

#[test]
fn cooled_peripheral_repos_dock_and_drifted_agents_follow_target_repo() {
    let now = 1_000_000u64;
    let cool_ts = now - COOLED_REPO_DOCK_MS - 60_000;
    let hot_ts = now - 15_000;

    let mut host = HostRuntime::new(HostConfig {
        id: "local".into(),
        label: "LOCAL".into(),
        url: "ws://127.0.0.1:0".into(),
        zed_ssh: None,
        bearer_token: None,
        bearer_token_env: None,
    });

    for i in 0..4 {
        host.files.push(make_file(
            "hot-alpha",
            &format!("a{i}.rs"),
            PulseAction::Edit,
            hot_ts,
        ));
        host.files.push(make_file(
            "hot-beta",
            &format!("b{i}.rs"),
            PulseAction::Edit,
            hot_ts,
        ));
    }
    let mut alarmed = make_file("alarmed-repo", "keys.rs", PulseAction::Edit, cool_ts);
    alarmed.signals.secret_leak_line = Some(12);
    host.files.push(alarmed);

    host.files
        .push(make_file("quiet-one", "q1.rs", PulseAction::Edit, cool_ts));
    host.files
        .push(make_file("quiet-two", "q2.rs", PulseAction::Edit, cool_ts));
    host.files.push(make_file(
        "quiet-three",
        "q3.rs",
        PulseAction::Edit,
        cool_ts,
    ));
    host.files
        .push(make_file("dotfiles", "cfg.md", PulseAction::Read, hot_ts));

    host.agents.push(AgentInfo {
        id: "ag-drift".into(),
        terminal_id: None,
        pane_id: None,
        session_id: None,
        harness: "pi".into(),
        label: "worker-1".into(),
        workspace: None,
        repo_root: Some("/tmp/dotfiles".into()),
        status: AgentStatus::Working,
        blocked_reason: None,
        active_tool: None,
        active_path: None,
        active_since_ms: None,
        last_exit_code: None,
        output_tail: None,
        subagents: vec![],
        updated_at_ms: hot_ts,
        fg_pid: None,
        bash_error_streak: 0,
        mutated_folders: 1,
        drifted_repo: Some("hot-beta".into()),
    });

    let visible: Vec<&FileNode> = host.files.iter().collect();
    let part = partition_host_repos(&host, &visible, None, StageFilter::All, now);

    let primary_roots: Vec<&str> = part.primary.iter().map(|b| b.root).collect();
    assert!(primary_roots.contains(&"/tmp/hot-alpha"));
    assert!(primary_roots.contains(&"/tmp/hot-beta"));
    assert!(primary_roots.contains(&"/tmp/alarmed-repo"));
    assert!(!primary_roots.contains(&"/tmp/dotfiles"));
    assert_eq!(part.primary.len(), 4);
    assert_eq!(part.quiet_repos.len(), 2);
    assert_eq!(part.quiet_reads.len(), 1);

    let beta = part
        .primary
        .iter()
        .find(|b| b.root == "/tmp/hot-beta")
        .unwrap();
    assert_eq!(beta.agents.len(), 1);
    assert_eq!(beta.agents[0].id, "ag-drift");

    let filtered = partition_host_repos(&host, &visible, None, StageFilter::LargeFiles, now);
    assert!(filtered.quiet_repos.is_empty());
    assert!(filtered.quiet_reads.is_empty());
}
