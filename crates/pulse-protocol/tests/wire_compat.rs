use pulse_protocol::{
    AgentInfo, AgentStatus, FileNode, HookEvent, PulseAction, RepoInfo, StreamEvent, TimelineEvent,
};

#[test]
fn stream_events_round_trip_with_expected_tags() {
    let ev = TimelineEvent {
        seq: 7,
        ts_ms: 1_700_000_000_000,
        agent_id: Some("hc:1".into()),
        agent_label: Some("agent".into()),
        subagent_id: None,
        action: PulseAction::BashOk,
        path: None,
        repo_root: None,
        line_start: None,
        line_end: None,
        exit_code: Some(0),
        summary: "bash (exit 0)".into(),
    };
    let cases = vec![
        (
            StreamEvent::Heartbeat {
                server_time_ms: 123,
                seq: 1,
            },
            "heartbeat",
        ),
        (
            StreamEvent::AgentRemoved {
                seq: 2,
                agent_id: "hc:1".into(),
            },
            "agent_removed",
        ),
        (
            StreamEvent::TimelinePulse {
                seq: 7,
                event: ev.clone(),
            },
            "timeline_pulse",
        ),
        (
            StreamEvent::RepoAdded {
                seq: 3,
                repo: RepoInfo {
                    root: "/repo".into(),
                    name: "repo".into(),
                    branch: Some("main".into()),
                    dirty_files: 1,
                    last_activity_ms: 10,
                },
            },
            "repo_added",
        ),
        (
            StreamEvent::FilesPruned {
                seq: 4,
                paths: vec!["/repo/a.rs".into()],
            },
            "files_pruned",
        ),
    ];

    for (item, expected_tag) in cases {
        let json = serde_json::to_string(&item).unwrap();
        let val: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(val["type"].as_str(), Some(expected_tag));
        let back: StreamEvent = serde_json::from_str(&json).unwrap();
        assert_eq!(back, item);
    }
}

#[test]
fn sparse_hook_event_and_defaulted_fields_deserialize() {
    let hook: HookEvent = serde_json::from_str(r#"{"action":"edit","path":"/a/b.rs"}"#).unwrap();
    assert_eq!(hook.action, PulseAction::Edit);
    assert_eq!(hook.path.as_deref(), Some("/a/b.rs"));
    assert!(hook.terminal_id.is_none());

    // Older daemon payloads omitting fg_pid / subagents / line_count / touching_agents
    let agent: AgentInfo = serde_json::from_str(
        r#"{
            "id":"hc:1","terminal_id":"1","pane_id":null,"session_id":null,
            "harness":"pi","label":"pi","workspace":null,"repo_root":null,
            "status":"working","blocked_reason":null,"active_tool":null,
            "active_path":null,"active_since_ms":null,"last_exit_code":null,
            "output_tail":null,"updated_at_ms":100
        }"#,
    )
    .unwrap();
    assert_eq!(agent.status, AgentStatus::Working);
    assert!(agent.subagents.is_empty());
    assert!(agent.fg_pid.is_none());

    let file: FileNode = serde_json::from_str(
        r#"{
            "path":"/r/a.rs","repo_root":"/r","rel_path":"a.rs","folder":"",
            "filename":"a.rs","last_action":"edit","last_agent_id":null,
            "last_agent_label":null,"git_status":null,"lines_added":1,
            "lines_removed":0,"redacted":false,"deleted":false,
            "first_seen_ms":1,"last_touched_ms":2,"last_mutated_ms":2,
            "touch_count":1,"last_line":null
        }"#,
    )
    .unwrap();
    assert!(file.touching_agents.is_empty());
    assert!(file.line_count.is_none());
}
