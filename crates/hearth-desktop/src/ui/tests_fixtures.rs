use super::*;
use chrono::Duration;
use hearth_core::{BuildLock, Claim, ClaimOverlap, MessagePreview, RepoGroup};

// Valid 1x1 red RGBA PNG (69 bytes)
pub(crate) const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
    0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8,
    0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00,
    0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

pub(crate) fn sample_snapshot(png_path: PathBuf) -> WorkspaceSnapshot {
    let now = Utc::now();
    let g_session = SessionRecord {
        id: "agy-1111-2222-3333".into(),
        provider: Provider::Google,
        model: "Gemini 4 Neon (High) + Nano Banana".into(),
        title: "Generate Moncada tree sprites".into(),
        custom_title: None,
        live: None,
        repo: "parrots".into(),
        cwd: Some(PathBuf::from(r"D:\code\parrots")),
        branch: Some("main".into()),
        status: SessionStatus::Answering,
        last_role: "assistant".into(),
        last_message: format!("Generated {}", png_path.display()),
        recent_messages: vec![
            MessagePreview {
                role: "user".into(),
                text: "Generate tree sprite for Moncada plaza".into(),
                timestamp: Some(now - Duration::seconds(20)),
                tool_name: None,
            },
            MessagePreview {
                role: "tool".into(),
                text: "Calling image-generator for Moncada plaza".into(),
                timestamp: Some(now - Duration::seconds(12)),
                tool_name: Some("image-generator".into()),
            },
            MessagePreview {
                role: "assistant".into(),
                text: format!("Saved crisp sprite at {}", png_path.display()),
                timestamp: Some(now - Duration::seconds(4)),
                tool_name: None,
            },
        ],
        started_at: Some(now - Duration::minutes(4)),
        updated_at: Some(now - Duration::seconds(4)),
        last_turn_secs: Some(12.4),
        active_secs: 190.0,
        turn_count: 3,
        tokens: TokenUsage {
            input: 18_000,
            output: 3_200,
            thinking: 4_500,
            cache_read: 16_400,
            cache_creation: 0,
        },
        images: vec![png_path.clone()],
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
    };

    let a_session = SessionRecord {
        id: "claude-9999-8888-7777".into(),
        provider: Provider::Anthropic,
        model: "claude-opus-4-6".into(),
        title: "Wire foliage wind shader".into(),
        custom_title: None,
        live: None,
        repo: "parrots".into(),
        cwd: Some(PathBuf::from(r"D:\code\parrots")),
        branch: Some("master".into()),
        status: SessionStatus::ToolUse("Edit".into()),
        last_role: "tool".into(),
        last_message: "Calling Edit on crates/world/src/trees.rs".into(),
        recent_messages: vec![MessagePreview {
            role: "tool".into(),
            text: "Tool: Edit".into(),
            timestamp: Some(now - Duration::seconds(2)),
            tool_name: Some("Edit".into()),
        }],
        started_at: Some(now - Duration::minutes(8)),
        updated_at: Some(now - Duration::seconds(2)),
        last_turn_secs: Some(6.8),
        active_secs: 245.0,
        turn_count: 5,
        tokens: TokenUsage {
            input: 24_000,
            output: 4_100,
            thinking: 0,
            cache_read: 62_000,
            cache_creation: 1_500,
        },
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
    };

    let claim_a = Claim {
        id: "clm-100001".into(),
        repo: "parrots".into(),
        area: "crates/world".into(),
        provider: Provider::Anthropic,
        session_id: Some(a_session.id.clone()),
        purpose: "foliage wind shader".into(),
        created_at: now - Duration::minutes(10),
    };
    let claim_b = Claim {
        id: "clm-100002".into(),
        repo: "parrots".into(),
        area: "crates/world/src/trees.rs".into(),
        provider: Provider::Google,
        session_id: Some(g_session.id.clone()),
        purpose: "tree sprites".into(),
        created_at: now - Duration::minutes(3),
    };

    WorkspaceSnapshot {
        generated_at: now,
        repos: vec![RepoGroup {
            name: "parrots".into(),
            path: Some(PathBuf::from(r"D:\code\parrots")),
            google_sessions: vec![g_session.clone()],
            anthropic_sessions: vec![a_session.clone()],
            other_sessions: Vec::new(),
            claims: vec![claim_a.clone(), claim_b.clone()],
            google_tokens: g_session.tokens,
            anthropic_tokens: a_session.tokens,
            other_tokens: TokenUsage::default(),
            active_google: 1,
            active_anthropic: 1,
            active_other: 0,
        }],
        all_sessions: vec![g_session, a_session],
        quota: vec![
            QuotaBucket {
                provider: Provider::Google,
                group: "Gemini Models".into(),
                id: "gemini-5h".into(),
                name: "Five Hour Limit Remaining".into(),
                window: "5h".into(),
                remaining_fraction: 0.66,
                reset_time: Some(now + Duration::minutes(72)),
                description: None,
            },
            QuotaBucket {
                provider: Provider::Google,
                group: "Gemini Models".into(),
                id: "gemini-weekly".into(),
                name: "Weekly Limit Remaining".into(),
                window: "weekly".into(),
                remaining_fraction: 0.93,
                reset_time: Some(now + Duration::days(6)),
                description: None,
            },
        ],
        claims: vec![claim_a, claim_b],
        overlaps: vec![ClaimOverlap {
            repo: "parrots".into(),
            claim_a: "clm-100001".into(),
            area_a: "crates/world".into(),
            provider_a: Provider::Anthropic,
            claim_b: "clm-100002".into(),
            area_b: "crates/world/src/trees.rs".into(),
            provider_b: Provider::Google,
        }],
        build_lock: Some(BuildLock {
            holder: "hearth-desktop".into(),
            provider: Some(Provider::Anthropic),
            repo: "parrots".into(),
            command: "cargo test".into(),
            pid: std::process::id(),
            acquired_at: now - Duration::seconds(18),
        }),
        ledger_runs: Vec::new(),
        gallery: vec![
            GalleryImage {
                path: png_path,
                name: "p1_tree.png".into(),
                repo: "parrots".into(),
                provider: Provider::Google,
                session_id: "agy-1111-2222-3333".into(),
                prompt: "Generate Moncada tree sprites".into(),
                modified_at: Some(now - Duration::seconds(5)),
            },
            GalleryImage {
                path: PathBuf::from(r"D:\code\nonexistent_preview_missing.png"),
                name: "missing.png".into(),
                repo: "parrots".into(),
                provider: Provider::Google,
                session_id: "agy-1111-2222-3333".into(),
                prompt: "Missing fallback test".into(),
                modified_at: Some(now - Duration::minutes(2)),
            },
        ],
    }
}

pub(crate) fn make_session(
    id: &str,
    provider: Provider,
    repo: &str,
    model: &str,
    title: &str,
    last_message: &str,
    status: SessionStatus,
    age_secs: i64,
) -> SessionRecord {
    let now = Utc::now();
    SessionRecord {
        id: id.into(),
        provider,
        model: model.into(),
        title: title.into(),
        custom_title: None,
        live: None,
        repo: repo.into(),
        cwd: Some(PathBuf::from(format!(r"D:\code\{repo}"))),
        branch: Some("main".into()),
        status,
        last_role: "assistant".into(),
        last_message: last_message.into(),
        recent_messages: vec![MessagePreview {
            role: "assistant".into(),
            text: last_message.into(),
            timestamp: Some(now - Duration::seconds(age_secs)),
            tool_name: None,
        }],
        started_at: Some(now - Duration::minutes(10)),
        updated_at: Some(now - Duration::seconds(age_secs)),
        last_turn_secs: Some(4.2),
        active_secs: 60.0,
        turn_count: 2,
        tokens: TokenUsage {
            input: 4_000,
            output: 1_200,
            thinking: 0,
            cache_read: 8_000,
            cache_creation: 500,
        },
        images: Vec::new(),
        source_path: None,
        is_subagent: false,
        pending_questions: Vec::new(),
        work: Default::default(),
        archived: false,
        pinned: false,
        notes: String::new(),
        parent_session_id: None,
    }
}

pub(crate) fn multi_repo_snapshot() -> WorkspaceSnapshot {
    let now = Utc::now();
    let g1 = make_session(
        "agy-parrots-0001",
        Provider::Google,
        "parrots",
        "Gemini 4 Neon",
        "Paint plaza foliage",
        "Rendered Moncada trees",
        SessionStatus::Answering,
        5,
    );
    let g2 = make_session(
        "agy-lore-0002",
        Provider::Google,
        "lore",
        "Gemini 3 Pro",
        "Audit search ranking",
        "Updated BM25 weights",
        SessionStatus::Idle,
        120,
    );
    let a1 = make_session(
        "claude-parrots-0003",
        Provider::Anthropic,
        "parrots",
        "claude-opus-4-6",
        "Fix wind shader",
        "Edited crates/world/src/wind.rs",
        SessionStatus::ToolUse("Edit".into()),
        3,
    );
    let a2 = make_session(
        "claude-scratch-0004",
        Provider::Anthropic,
        "scratch-tmp",
        "claude-sonnet-4-6",
        "Quick regex test",
        "Verified capture group",
        SessionStatus::Idle,
        300,
    );

    WorkspaceSnapshot {
        generated_at: now,
        repos: vec![
            RepoGroup {
                name: "parrots".into(),
                path: Some(PathBuf::from(r"D:\code\parrots")),
                google_sessions: vec![g1.clone()],
                anthropic_sessions: vec![a1.clone()],
                other_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: g1.tokens,
                anthropic_tokens: a1.tokens,
                other_tokens: TokenUsage::default(),
                active_google: 1,
                active_anthropic: 1,
                active_other: 0,
            },
            RepoGroup {
                name: "lore".into(),
                path: Some(PathBuf::from(r"D:\code\lore")),
                google_sessions: vec![g2.clone()],
                anthropic_sessions: Vec::new(),
                other_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: g2.tokens,
                anthropic_tokens: TokenUsage::default(),
                other_tokens: TokenUsage::default(),
                active_google: 0,
                active_anthropic: 0,
                active_other: 0,
            },
            RepoGroup {
                name: "scratch-tmp".into(),
                path: None,
                google_sessions: Vec::new(),
                anthropic_sessions: vec![a2.clone()],
                other_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: TokenUsage::default(),
                anthropic_tokens: a2.tokens,
                other_tokens: TokenUsage::default(),
                active_google: 0,
                active_anthropic: 0,
                active_other: 0,
            },
            RepoGroup {
                name: "downloads".into(),
                path: None,
                google_sessions: Vec::new(),
                anthropic_sessions: Vec::new(),
                other_sessions: Vec::new(),
                claims: Vec::new(),
                google_tokens: TokenUsage::default(),
                anthropic_tokens: TokenUsage::default(),
                other_tokens: TokenUsage::default(),
                active_google: 0,
                active_anthropic: 0,
                active_other: 0,
            },
        ],
        all_sessions: vec![g1, g2, a1, a2],
        quota: Vec::new(),
        claims: Vec::new(),
        overlaps: Vec::new(),
        build_lock: None,
        ledger_runs: Vec::new(),
        gallery: Vec::new(),
    }
}

/// Every assistant installed, one key found and Lore linked.
pub(crate) fn sample_diagnostics() -> SystemDiagnostics {
    SystemDiagnostics {
        google: hearth_core::ProviderHealth {
            provider_name: "Google (Antigravity)".into(),
            binary_found: true,
            resolved_binary: Some(r"D:\tools\agy\agy.exe".into()),
            version_line: Some("agy 2.4.0".into()),
            data_dir_exists: true,
            data_dir: PathBuf::from(r"C:\Users\dev\.gemini\antigravity\brain"),
            mcp_registered: Some(true),
            login: None,
        },
        anthropic: hearth_core::ProviderHealth {
            provider_name: "Anthropic (Claude Code)".into(),
            binary_found: true,
            resolved_binary: Some(r"C:\Users\dev\.local\bin\claude.exe".into()),
            version_line: Some("2.1.40 (Claude Code)".into()),
            data_dir_exists: true,
            data_dir: PathBuf::from(r"C:\Users\dev\.claude\projects"),
            mcp_registered: None,
            login: None,
        },
        opencode: hearth_core::ProviderHealth {
            provider_name: "OpenCode".into(),
            binary_found: true,
            resolved_binary: Some(r"C:\Users\dev\.local\bin\opencode.exe".into()),
            version_line: Some("opencode 0.5.0".into()),
            ..hearth_core::ProviderHealth::default()
        },
        key_statuses: vec![
            hearth_core::KeyFileStatus {
                provider: Provider::OpenRouter,
                env_file: "openrouter.env".into(),
                path: PathBuf::from(r"D:\tools\keys\openrouter.env"),
                found: true,
                env_var_hint: "OPENROUTER_API_KEY".into(),
                in_vault: true,
            },
            hearth_core::KeyFileStatus {
                provider: Provider::Groq,
                env_file: "groq.env".into(),
                path: PathBuf::from(r"D:\tools\keys\groq.env"),
                found: false,
                env_var_hint: "GROQ_API_KEY".into(),
                in_vault: false,
            },
        ],
        lore_status: hearth_core::LoreStatus {
            binary_path: Some(PathBuf::from("lore.exe")),
            claude_mcp_linked: true,
            skills_installed: 3,
            ..hearth_core::LoreStatus::default()
        },
        wezterm_found: true,
        hearth_mcp_bin: Some(PathBuf::from(r"D:\tools\hearth\bin\hearth-mcp.exe")),
        config_path: PathBuf::from(r"C:\Users\dev\.hearth\config.json"),
        config_exists: true,
    }
}

/// The texts under `id` that do not have the room to show whole.
pub(crate) fn cut_texts(ui: &Ui, id: Id, out: &mut Vec<String>) {
    let node = &ui.nodes[id];
    if !node.visible {
        return;
    }
    let cut = match &node.kind {
        Kind::Paragraph(text) => text.height_at(node.rect.w) > node.rect.h + 1.0,
        Kind::Text(l) => text::shape(l.font, l.size, &l.text()).width > node.rect.w + 1.0,
        _ => false,
    };
    if cut {
        out.push(format!("{} in {:?}", node.text(), node.rect));
    }
    node.children.iter().for_each(|&k| cut_texts(ui, k, out));
}
