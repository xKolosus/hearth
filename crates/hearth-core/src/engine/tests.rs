use super::*;
use crate::model::Provider;
use chrono::{Duration, Utc};
use tempfile::TempDir;

#[test]
fn demo_snapshot_and_formatters_work() {
    let snap = HearthEngine::demo_snapshot(Vec::new());
    assert_eq!(snap.sessions.len(), 4);
    assert_eq!(snap.stats.total_sessions, 4);
    assert_eq!(snap.sessions[0].short_id().len(), 8);

    assert_eq!(fmt_bytes(512), "512 B");
    assert_eq!(fmt_bytes(2048), "2 KB");
    assert_eq!(fmt_bytes(2 * 1_048_576), "2.0 MB");
    assert_eq!(fmt_turn_secs(None), "—");
    assert!(!fmt_tokens(12_500).is_empty());
    assert!(!fmt_duration(42.0).is_empty());

    let now = Utc::now();
    assert!(fmt_relative(now + Duration::minutes(15), now).starts_with("in "));
    assert!(fmt_relative(now - Duration::seconds(20), now).ends_with("ago"));
}

#[test]
fn coordination_claims_locks_and_pqc_self_test() {
    let tmp = TempDir::new().unwrap();
    let engine = HearthEngine::from_paths(HearthPaths {
        agy_brain_dir: tmp.path().join("agy"),
        claude_projects_dir: tmp.path().join("claude"),
        hearth_state_dir: tmp.path().join("hearth"),
        code_roots: Vec::new(),
    });

    let (pub_id, init, env) = engine.pqc_self_test().expect("pqc self-test");
    assert_eq!(pub_id.suite, SUITE_NAME);
    assert!(!init.mlkem768_ct_b64.is_empty());
    assert_eq!(env.seq, 1);

    let claim = engine
        .claim_area("hearth", "crates/hearth-core", Provider::Anthropic, None, None, "refactor")
        .expect("claim");
    assert_eq!(claim.repo, "hearth");
    assert!(engine
        .claim_area("hearth", "crates/hearth-core/src", Provider::Google, None, None, "overlap")
        .is_err());
    assert_eq!(engine.release_claim("hearth", "crates/hearth-core").unwrap(), 1);

    assert!(engine.current_lock().is_none());
    let lock = engine
        .acquire_lock("hearth", Provider::Anthropic, "cargo test")
        .expect("lock");
    assert_eq!(lock.repo, "hearth");
    assert!(engine.current_lock().is_some());
    assert!(engine.release_lock().unwrap());
    assert!(engine.current_lock().is_none());
}
