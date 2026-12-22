use super::*;

#[test]
fn status_human_label_and_clean_title_work() {
    assert_eq!(SessionStatus::Answering.human_label(), "Responding");
    assert_eq!(
        SessionStatus::ToolUse("run_command".into()).human_label(),
        "Running command"
    );
    assert_eq!(
        SessionStatus::ToolUse("read_file".into()).human_label(),
        "Reading files"
    );
    assert_eq!(
        SessionStatus::ToolUse("edit_file".into()).human_label(),
        "Editing code"
    );
    assert_eq!(
        SessionStatus::ToolUse("grep_search".into()).human_label(),
        "Searching codebase"
    );
    assert_eq!(
        SessionStatus::ToolUse("generate_image".into()).human_label(),
        "Generating image"
    );
    assert_eq!(
        SessionStatus::ToolUse("search_web".into()).human_label(),
        "Searching web"
    );
    assert_eq!(
        SessionStatus::ToolUse("invoke_subagent".into()).human_label(),
        "Running subagent"
    );
    assert_eq!(
        SessionStatus::ToolUse("custom_tool".into()).human_label(),
        "Running custom tool"
    );
    assert_eq!(SessionStatus::ToolUse(" ".into()).human_label(), "Working");
    assert_eq!(SessionStatus::Waiting.human_label(), "Needs input");
    assert_eq!(SessionStatus::Error("x".into()).human_label(), "Error");
    assert_eq!(SessionStatus::Idle.human_label(), "");

    assert_eq!(
        clean_session_title("<USER_REQUEST>\n/plan Fix\tbugs\nnow\n</USER_REQUEST>"),
        "Fix bugs now"
    );
    assert_eq!(clean_session_title("/goal Ship v2"), "Ship v2");
    assert_eq!(clean_session_title("<task-notification> <task-id>b1</task-id> <tool-use-id>toolu_1…"), "Untitled session");
    assert_eq!(
        clean_session_title("   <USER_REQUEST></USER_REQUEST>  "),
        "Untitled session"
    );
    assert!(clean_session_title(&"a".repeat(120)).chars().count() <= 97);

    let rec = SessionRecord {
        id: "1".into(),
        provider: Provider::Google,
        model: "m".into(),
        title: "/boost Clean me".into(),
        repo: "r".into(),
        cwd: None,
        branch: None,
        status: SessionStatus::Idle,
        last_role: String::new(),
        last_message: String::new(),
        recent_messages: Vec::new(),
        started_at: None,
        updated_at: None,
        last_turn_secs: None,
        active_secs: 0.0,
        turn_count: 0,
        tokens: TokenUsage::default(),
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
        custom_title: None,
        live: None,
    };
    assert_eq!(rec.display_title(), "Clean me");
    let mut renamed = rec.clone();
    renamed.custom_title = Some("  My Name  ".into());
    assert_eq!(renamed.display_title(), "My Name");

    // Ids with non-ASCII text never slice inside a character.
    let mut odd = rec.clone();
    odd.id = "\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}-tail".into();
    assert_eq!(odd.short_id(), "\u{e9}".repeat(8));
    odd.id = "\u{e9}\u{e9}".into();
    assert_eq!(odd.short_id(), "\u{e9}\u{e9}");
}

#[test]
fn every_claude_family_reads_as_a_display_name() {
    assert_eq!(normalize_model_name("claude-opus-5-5-high"), "Claude Opus 5.5");
    assert_eq!(normalize_model_name("claude-sonnet-5-5"), "Claude Sonnet 5.5");
    assert_eq!(normalize_model_name("claude-haiku-4-5"), "Claude Haiku 4.5");
    assert_eq!(normalize_model_name("claude-fable-5"), "Claude Fable 5");
    assert_eq!(normalize_model_name("claude-fable"), "Claude Fable");
}
