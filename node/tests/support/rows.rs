//! Row literals every test used to spell out in full. A builder per table
//! with sensible defaults; a test overrides the one or two fields it is about.

#![allow(dead_code)]

use tracon::store::{now_ms, NodeRow, ReviewRow, SessionRow};

/// A ready self node running the fake harness.
pub fn node_row(id: &str, name: &str) -> NodeRow {
    NodeRow {
        id: id.into(),
        name: name.into(),
        state: "ready".into(),
        failed_check: None,
        failed_detail: None,
        harness_id: "fake".into(),
        harness_pinned: "1.0.0".into(),
        harness_found: Some("1.0.0".into()),
        models_json: Some(r#"[{"value":"m/a","name":"A"}]"#.into()),
        checked_at_ms: Some(now_ms()),
        is_self: 1,
        x25519_pub: None,
        last_seen_ms: None,
        reachable: 1,
        providers_json: None,
        app_version: None,
        wire_contract: None,
        policy_identity: None,
        policy_sha256: None,
        policy_receipt_v1: None,
        harnesses_json: None,
        runtimes_json: None,
        holds_operator_key: None,
        transfer_version: None,
    }
}

/// A running session on `node` in `channel`, with nothing else set.
pub fn session_row(id: &str, node: &str, channel: &str) -> SessionRow {
    SessionRow {
        id: id.into(),
        node_id: node.into(),
        channel: channel.into(),
        work_item_id: None,
        repo_path: "/r".into(),
        worktree_path: None,
        branch: "b".into(),
        harness_id: "fake".into(),
        harness_version: "1".into(),
        harness_agent: None,
        harness_found: None,
        harness_protocol: None,
        harness_session_id: None,
        container_name: None,
        model: "m".into(),
        project_id: None,
        phase: "execute".into(),
        policy_version: None,
        review_id: None,
        budget_tokens: 1000,
        tokens_used: 0,
        cost_usd: None,
        context_used: None,
        context_size: None,
        state: "running".into(),
        end_reason: None,
        last_error: None,
        turn_active: 0,
        draft: None,
        draft_updated_ms: None,
        created_ms: now_ms(),
        started_mono_ms: None,
        ended_mono_ms: None,
        updated_ms: now_ms(),
        archived_ms: None,
        legacy_ms: None,
        parent_session: None,
        continued_from: None,
        forked_from: None,
        manifest_digest: None,
        open_turn_tokens: 0,
        runs_on: None,
        runs_on_tier: None,
        started_by: None,
        held_on: None,
        sandbox_paused_ms: None,
        paused_for: None,
        origin: None,
        request_id: None,
    }
}

/// A pull request review `session` submitted, in `state`, on `personal`.
pub fn review_row(id: &str, session: &str, state: &str) -> ReviewRow {
    ReviewRow {
        id: id.into(),
        session_id: Some(session.into()),
        node_id: "n1".into(),
        channel: "personal".into(),
        kind: "pr".into(),
        title: format!("feat: {id}"),
        body: String::new(),
        edited_title: None,
        edited_body: None,
        provider: "github".into(),
        target: "{}".into(),
        diff: "+x".into(),
        files: "[]".into(),
        head_sha: "abc1234567890".into(),
        base_ref: "main".into(),
        added: 1,
        removed: 0,
        state: state.into(),
        verdict_reason: None,
        publish_result: None,
        claimed_ms: None,
        created_ms: now_ms(),
        created_mono_ms: 0,
        resolved_mono_ms: None,
        updated_ms: now_ms(),
        checks_json: None,
        review_session_id: None,
        ai_verdict_json: None,
        revision_patch: None,
        lane: None,
        publication_failed: None,
        after: Vec::new(),
    }
}

/// A Markdown document as an older release stored it, and its hash: nothing
/// writes one now.
pub fn stored_document(
    store: &tracon::store::Store,
    channel: &str,
    slug: &str,
    body: &str,
    archived: bool,
) -> String {
    let hash = tracon::corpus::hash_body(body);
    store
        .conn()
        .execute(
            "INSERT INTO document (id, channel, slug, title, body, hash, archived, site, site_seq,
                                   hlc_ms, created_ms, updated_ms)
             VALUES ('doc-' || ?2, ?1, ?2, ?2, ?3, ?4, ?5, 'n1', 1, 1, 1, 1)
             ON CONFLICT (id) DO UPDATE SET body = excluded.body, hash = excluded.hash,
                                            archived = excluded.archived",
            rusqlite::params![channel, slug, body, hash, archived],
        )
        .unwrap();
    hash
}

/// An HTML document as an older release stored it: `files` by path, the
/// first its entry page.
pub fn stored_html_document(
    store: &tracon::store::Store,
    channel: &str,
    slug: &str,
    files: &[(&str, &str)],
    archived: bool,
) {
    let conn = store.conn();
    let (entry, body) = files[0];
    conn.execute(
        "INSERT INTO document (id, channel, slug, title, body, hash, format, entry_path, archived,
                               site, site_seq, hlc_ms, created_ms, updated_ms)
         VALUES ('doc-' || ?2, ?1, ?2, ?2, ?3, 'h', 'html', ?4, ?5, 'n1', 1, 1, 1, 1)",
        rusqlite::params![channel, slug, body, entry, archived],
    )
    .unwrap();
    for (path, bytes) in files {
        conn.execute(
            "INSERT INTO document_bundle_file (id, channel, document_id, document_hash, path,
                                               size_bytes, site, site_seq, hlc_ms)
             VALUES ('file-' || ?2 || ?3, ?1, 'doc-' || ?2, 'h', ?3, ?4, 'n1', 1, 1)",
            rusqlite::params![channel, slug, path, bytes.len() as i64],
        )
        .unwrap();
    }
}

/// A task as an older release stored it, open: nothing writes one now.
pub fn stored_task(
    store: &tracon::store::Store,
    channel: &str,
    title: &str,
    body: &str,
) -> tracon::store::tasks::StoredTask {
    let id = tracon::corpus::hash_body(&format!("{channel}\n{title}"));
    store
        .conn()
        .execute(
            "INSERT INTO work_item (id, channel, title, body, state, deps_json, priority, site,
                                    site_seq, hlc_ms, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, 'open', '[]', 0, 'n1', 1, 1, 1, 1)",
            rusqlite::params![id, channel, title, body],
        )
        .unwrap();
    store.stored_task(&id).unwrap().unwrap()
}
