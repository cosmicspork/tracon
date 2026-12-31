//! Inline DDL with `user_version` migrations, following review's style: no
//! migration framework, statements applied in order and idempotently.

use rusqlite::Connection;

/// Ordered, append-only. Each entry is applied once; never edit a shipped one.
const MIGRATIONS: &[&str] = &[
    // 1: the Phase 1 vertical slice.
    r#"
    CREATE TABLE node (
        id             TEXT PRIMARY KEY,
        name           TEXT NOT NULL,
        state          TEXT NOT NULL,
        failed_check   TEXT,
        failed_detail  TEXT,
        harness_id     TEXT NOT NULL,
        harness_pinned TEXT NOT NULL,
        harness_found  TEXT,
        models_json    TEXT,
        checked_at_ms  INTEGER
    );

    CREATE TABLE session (
        id                 TEXT PRIMARY KEY,
        node_id            TEXT NOT NULL REFERENCES node(id),
        channel            TEXT NOT NULL,
        work_item_id       TEXT,
        repo_path          TEXT NOT NULL,
        worktree_path      TEXT,
        branch             TEXT NOT NULL,
        harness_id         TEXT NOT NULL,
        harness_version    TEXT NOT NULL,
        harness_session_id TEXT,
        container_name     TEXT,
        model              TEXT NOT NULL,
        budget_tokens      INTEGER NOT NULL,
        tokens_used        INTEGER NOT NULL DEFAULT 0,
        cost_usd           REAL,
        context_used       INTEGER,
        context_size       INTEGER,
        state              TEXT NOT NULL,
        end_reason         TEXT,
        last_error         TEXT,
        turn_active        INTEGER NOT NULL DEFAULT 0,
        draft              TEXT,
        draft_updated_ms   INTEGER,
        created_ms         INTEGER NOT NULL,
        started_mono_ms    INTEGER,
        ended_mono_ms      INTEGER,
        updated_ms         INTEGER NOT NULL
    );
    CREATE INDEX session_state ON session(state, created_ms);

    CREATE TABLE event (
        seq          INTEGER PRIMARY KEY AUTOINCREMENT,
        session_id   TEXT NOT NULL REFERENCES session(id),
        work_item_id TEXT,
        kind         TEXT NOT NULL,
        ref_id       TEXT,
        payload      TEXT NOT NULL,
        at_ms        INTEGER NOT NULL,
        mono_ms      INTEGER NOT NULL
    );
    CREATE INDEX event_session ON event(session_id, seq);

    CREATE TABLE permission_request (
        id               TEXT PRIMARY KEY,
        session_id       TEXT NOT NULL REFERENCES session(id),
        node_id          TEXT NOT NULL,
        rpc_id           INTEGER NOT NULL,
        tool_call_id     TEXT,
        title            TEXT NOT NULL,
        kind             TEXT,
        raw_input        TEXT,
        options          TEXT NOT NULL,
        state            TEXT NOT NULL,
        answer_option_id TEXT,
        created_ms       INTEGER NOT NULL,
        created_mono_ms  INTEGER NOT NULL,
        resolved_mono_ms INTEGER,
        expires_ms       INTEGER NOT NULL
    );
    CREATE INDEX perm_open ON permission_request(state, created_ms);
    "#,
    // 2: the review contract. Reviews are the second thing that can wait on the
    // operator, and they outlive the turn that submitted them.
    r#"
    CREATE TABLE review (
        id              TEXT PRIMARY KEY,
        session_id      TEXT NOT NULL REFERENCES session(id),
        node_id         TEXT NOT NULL,
        channel         TEXT NOT NULL,
        kind            TEXT NOT NULL,
        title           TEXT NOT NULL,
        body            TEXT NOT NULL,
        edited_title    TEXT,
        edited_body     TEXT,
        provider        TEXT NOT NULL,
        target          TEXT NOT NULL,
        diff            TEXT NOT NULL,
        files           TEXT NOT NULL,
        head_sha        TEXT NOT NULL,
        base_ref        TEXT NOT NULL,
        added           INTEGER NOT NULL DEFAULT 0,
        removed         INTEGER NOT NULL DEFAULT 0,
        state           TEXT NOT NULL,
        verdict_reason  TEXT,
        publish_result  TEXT,
        claimed_ms      INTEGER,
        created_ms      INTEGER NOT NULL,
        created_mono_ms INTEGER NOT NULL,
        resolved_mono_ms INTEGER,
        updated_ms      INTEGER NOT NULL
    );
    CREATE INDEX review_open ON review(state, created_ms);
    CREATE INDEX review_session ON review(session_id);
    "#,
    // 3: the mesh. Peers share these tables; rows are scoped by node_id. The
    // one existing node row is this node.
    r#"
    ALTER TABLE node ADD COLUMN is_self      INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE node ADD COLUMN x25519_pub   TEXT;
    ALTER TABLE node ADD COLUMN last_seen_ms INTEGER;
    ALTER TABLE node ADD COLUMN reachable    INTEGER NOT NULL DEFAULT 1;
    UPDATE node SET is_self = 1;

    ALTER TABLE event ADD COLUMN node_id    TEXT;
    ALTER TABLE event ADD COLUMN origin_seq INTEGER;
    UPDATE event SET node_id = (SELECT node_id FROM session WHERE session.id = event.session_id);
    CREATE UNIQUE INDEX event_origin ON event(node_id, origin_seq) WHERE origin_seq IS NOT NULL;

    CREATE TABLE channel (
        name          TEXT PRIMARY KEY,
        keyring       BLOB NOT NULL,
        bindings_json TEXT NOT NULL DEFAULT '{}',
        created_ms    INTEGER NOT NULL,
        updated_ms    INTEGER NOT NULL
    );
    CREATE TABLE node_channel (
        node_id TEXT NOT NULL,
        channel TEXT NOT NULL,
        PRIMARY KEY (node_id, channel)
    );
    CREATE TABLE mesh_cursor (channel TEXT PRIMARY KEY, seq INTEGER NOT NULL);
    CREATE TABLE mesh_outbox (
        id         INTEGER PRIMARY KEY AUTOINCREMENT,
        channel    TEXT NOT NULL,
        envelope   TEXT NOT NULL,
        created_ms INTEGER NOT NULL
    );
    CREATE TABLE mesh_seen (frame_id TEXT PRIMARY KEY, at_ms INTEGER NOT NULL);
    CREATE INDEX mesh_seen_at ON mesh_seen(at_ms);
    "#,
    // 4: what the model gateway counted, per request.
    r#"
    CREATE TABLE model_usage (
        id            INTEGER PRIMARY KEY AUTOINCREMENT,
        channel       TEXT NOT NULL,
        node_id       TEXT NOT NULL,
        session_id    TEXT,
        provider      TEXT NOT NULL,
        model         TEXT,
        at_ms         INTEGER NOT NULL,
        input_tokens  INTEGER NOT NULL DEFAULT 0,
        output_tokens INTEGER NOT NULL DEFAULT 0,
        requests      INTEGER NOT NULL DEFAULT 1
    );
    CREATE INDEX model_usage_channel ON model_usage(channel, at_ms);
    "#,
    // 5: bank identity. The replicated corpus itself is installed by the
    // `sync` crate after these run (see `migrate`).
    r#"
    CREATE TABLE project (
        id         TEXT PRIMARY KEY,
        channel    TEXT NOT NULL,
        name       TEXT NOT NULL,
        remote_url TEXT,
        created_ms INTEGER NOT NULL
    );
    ALTER TABLE session ADD COLUMN project_id TEXT;
    "#,
    // 6: phases and provenance. A session is one phase of one item; the
    // policy version it ran under is what provenance answers with.
    r#"
    ALTER TABLE session ADD COLUMN phase TEXT NOT NULL DEFAULT 'execute';
    ALTER TABLE session ADD COLUMN policy_version INTEGER;
    "#,
    // 7: supervision and review sessions. A review records the checks that
    // passed at submit, the fresh session that read it, and that session's
    // verdict; a review session records which review it is for.
    r#"
    ALTER TABLE review ADD COLUMN checks_json TEXT;
    ALTER TABLE review ADD COLUMN review_session_id TEXT;
    ALTER TABLE review ADD COLUMN ai_verdict_json TEXT;
    ALTER TABLE session ADD COLUMN review_id TEXT;
    "#,
    // 8: operator authentication. `kv` holds the hash of the operator token
    // (never the token); `auth_session` holds one row per logged-in client,
    // keyed by the hash of its cookie, so rotating the token or logging out
    // invalidates immediately rather than waiting for a signature to expire.
    r#"
    CREATE TABLE kv (
        k          TEXT PRIMARY KEY,
        v          TEXT NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE TABLE auth_session (
        token_hash   TEXT PRIMARY KEY,
        created_ms   INTEGER NOT NULL,
        last_seen_ms INTEGER NOT NULL,
        expires_ms   INTEGER NOT NULL,
        user_agent   TEXT
    );
    "#,
    // 9: an edited diff. When the operator edits rather than describes, the
    // patch rides along with the notes; the agent applies it and resubmits,
    // so the agent is still the only writer to the worktree.
    r#"
    ALTER TABLE review ADD COLUMN revision_patch TEXT;
    "#,
    // 10: the vector index, beside FTS5 rather than instead of it.
    //
    // This is node-local on purpose, and the omission from
    // `tracon_sync::TABLES` is the enforcement: a vector is not a safe form of
    // encrypted content, because embedding inversion recovers a good deal of
    // the source text from the vector alone. Replicating one would hand the
    // hub a readable index of a channel whose contents it cannot open. So each
    // node embeds its own replica, and `apply_changes` refuses the table by
    // name if anything ever tries to send one.
    //
    // `model` and `dim` are per row, not per database: without them a stale
    // vector is undetectable and changing the embedding model means throwing
    // the whole index away rather than migrating it. `text_hash` is what makes
    // an edit re-embed exactly the chunks that changed.
    r#"
    CREATE TABLE embedding (
        id           INTEGER PRIMARY KEY,
        source_table TEXT NOT NULL,
        source_id    TEXT NOT NULL,
        chunk_ix     INTEGER NOT NULL,
        channel      TEXT NOT NULL,
        model        TEXT NOT NULL,
        dim          INTEGER NOT NULL,
        text_hash    TEXT NOT NULL,
        offset       INTEGER NOT NULL,
        len          INTEGER NOT NULL,
        updated_ms   INTEGER NOT NULL,
        UNIQUE (source_table, source_id, chunk_ix)
    );
    CREATE INDEX embedding_source ON embedding(source_table, source_id);
    CREATE INDEX embedding_channel ON embedding(channel);
    "#,
    // 11: the phones this node pushes to. A subscription is the public half
    // of a device key pair plus the push service's URL for it; the node can
    // seal to it but never read a push back. Tied to the browser session that
    // registered it, so revoking a client also silences its devices; a NULL
    // session is a browser on this machine, which never logs in.
    r#"
    CREATE TABLE push_subscription (
        id           TEXT PRIMARY KEY,
        session_hash TEXT,
        endpoint     TEXT NOT NULL UNIQUE,
        p256dh       TEXT NOT NULL,
        auth         TEXT NOT NULL,
        user_agent   TEXT,
        created_ms   INTEGER NOT NULL,
        last_ok_ms   INTEGER,
        fail_count   INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX push_subscription_session ON push_subscription(session_hash);
    "#,
    // 12: each node's provider summary, carried in the hello like its models,
    // so a peer's interface can render and drive them (contract 3). NULL on
    // rows from older builds; sender-owned, mirrored as received.
    r#"
    ALTER TABLE node ADD COLUMN providers_json TEXT;
    "#,
    // 13: when a session was put away. Ended sessions accumulate forever and
    // the home is not their museum; archiving hides one from what landed
    // recently without touching its state, which metrics and the phase
    // machinery both key on. NULL is "still on the home".
    r#"
    ALTER TABLE session ADD COLUMN archived_ms INTEGER;
    CREATE INDEX session_archived ON session(archived_ms, created_ms);
    "#,
    // 14: operator interventions are durable but node-local. Questions are
    // not permissions, and issue drafts never leave this database until a
    // separate, atomic operator approval claims their fixed bytes.
    r#"
    CREATE TABLE operator_question (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        channel TEXT NOT NULL,
        node_id TEXT NOT NULL,
        prompt TEXT NOT NULL,
        choices_json TEXT NOT NULL,
        state TEXT NOT NULL,
        answer_json TEXT,
        created_ms INTEGER NOT NULL,
        answered_ms INTEGER
    );
    CREATE INDEX operator_question_open ON operator_question(state, created_ms);
    CREATE INDEX operator_question_session ON operator_question(session_id, state, created_ms);
    CREATE TABLE operator_issue (
        id TEXT PRIMARY KEY,
        session_id TEXT NOT NULL,
        channel TEXT NOT NULL,
        title TEXT NOT NULL,
        body TEXT NOT NULL,
        attachments_json TEXT NOT NULL,
        state TEXT NOT NULL,
        published_url TEXT,
        publish_error TEXT,
        created_ms INTEGER NOT NULL,
        approved_ms INTEGER
    );
    CREATE INDEX operator_issue_state ON operator_issue(state, created_ms);
    CREATE TABLE operator_notification (
        dedup_key TEXT PRIMARY KEY,
        id TEXT NOT NULL UNIQUE,
        expires_ms INTEGER NOT NULL
    );
    CREATE TABLE operator_notification_attempt (
        id TEXT PRIMARY KEY,
        notification_id TEXT NOT NULL,
        device_id TEXT NOT NULL,
        outcome TEXT NOT NULL,
        attempted_ms INTEGER NOT NULL
    );
    CREATE INDEX operator_notification_attempt_notification ON operator_notification_attempt(notification_id, attempted_ms);
    "#,
    // 15: unique operator notices are rate-limited independently of their
    // dedup key, per sending node and channel.
    r#"
    CREATE TABLE operator_notification_rate (
        channel TEXT NOT NULL,
        origin TEXT NOT NULL,
        window_started_ms INTEGER NOT NULL,
        count INTEGER NOT NULL,
        PRIMARY KEY(channel, origin)
    );
    "#,
    // 16: a harness retry carries a caller-stable key. One question survives
    // reconnect/restart; a different body may never reuse its answer.
    r#"
    ALTER TABLE operator_question ADD COLUMN request_key TEXT;
    CREATE UNIQUE INDEX operator_question_request_key ON operator_question(session_id, request_key)
        WHERE request_key IS NOT NULL;
    "#,
    // 17: narrowly scoped, local authority decisions. Policy itself remains a
    // separately signed bundle: grants cannot alter trust roots or rules.
    r#"
    CREATE TABLE authority_grant (
        id          TEXT PRIMARY KEY,
        action      TEXT NOT NULL,
        verdict     TEXT NOT NULL CHECK (verdict IN ('allow','ask','deny')),
        target      TEXT NOT NULL,
        channel     TEXT NOT NULL,
        session_id  TEXT,
        revision    TEXT,
        expires_ms  INTEGER,
        revoked_ms  INTEGER,
        reason      TEXT NOT NULL,
        created_ms  INTEGER NOT NULL
    );
    CREATE INDEX authority_grant_live ON authority_grant(action, target, channel, revoked_ms, expires_ms);

    CREATE TABLE authority_action (
        id          TEXT PRIMARY KEY,
        grant_id    TEXT,
        action      TEXT NOT NULL,
        target      TEXT NOT NULL,
        channel     TEXT NOT NULL,
        session_id  TEXT NOT NULL,
        revision    TEXT,
        evidence    TEXT NOT NULL,
        state       TEXT NOT NULL CHECK (state IN ('pending','succeeded','failed','uncertain')),
        outcome     TEXT,
        created_ms  INTEGER NOT NULL,
        updated_ms  INTEGER NOT NULL
    );
    CREATE INDEX authority_action_pending ON authority_action(state, created_ms);
    "#,
    // 15: a remote result can be lost after the provider performs the action.
    // Keep that scope blocked rather than guessing an idempotent retry.
    r#"
    CREATE UNIQUE INDEX authority_action_unresolved_scope
        ON authority_action(action, target, channel, session_id, COALESCE(revision, ''))
        WHERE state IN ('pending', 'uncertain');
    "#,
    // 16: distinguish two honest requests to the same target by their final
    // canonical arguments while still blocking replay of an uncertain one.
    r#"
    DROP INDEX authority_action_unresolved_scope;
    ALTER TABLE authority_action ADD COLUMN request_hash TEXT NOT NULL DEFAULT '';
    CREATE UNIQUE INDEX authority_action_unresolved_scope
        ON authority_action(action, target, channel, session_id, COALESCE(revision, ''), request_hash)
        WHERE state IN ('pending', 'uncertain');
    "#,
    // 17: an acknowledged success can lose its MCP response too. The caller's
    // operation id is part of request_hash, so a replay returns its record
    // rather than performing the remote side effect again.
    r#"
    DROP INDEX authority_action_unresolved_scope;
    CREATE UNIQUE INDEX authority_action_operation
        ON authority_action(action, target, channel, session_id, COALESCE(revision, ''), request_hash)
        WHERE state IN ('pending', 'uncertain', 'succeeded');
    "#,
    // 18: operation replay protection survives a session restart.
    r#"
    DROP INDEX authority_action_operation;
    CREATE UNIQUE INDEX authority_action_operation
        ON authority_action(action, target, channel, COALESCE(revision, ''), request_hash)
        WHERE state IN ('pending', 'uncertain', 'succeeded');
    "#,
    // 19: client operation ids are the stable replay key. Payload hashes stay
    // recorded so an id cannot be reused for a changed request.
    r#"
    ALTER TABLE authority_action ADD COLUMN operation_id TEXT NOT NULL DEFAULT '';
    DROP INDEX authority_action_operation;
    CREATE UNIQUE INDEX authority_action_operation
        ON authority_action(action, target, channel, COALESCE(revision, ''), operation_id)
        WHERE operation_id <> '' AND state IN ('pending', 'uncertain', 'succeeded');
    "#,
    // 23: immutable candidates and the evidence attached to them. Legacy
    // rows retain only facts the old schema recorded: in particular, no
    // migration invents an execution image or dependency input identity.
    r#"
    CREATE TABLE candidate (
        id               TEXT PRIMARY KEY,
        head_sha         TEXT NOT NULL,
        tree_sha         TEXT,
        channel          TEXT NOT NULL,
        owner_session_id TEXT NOT NULL,
        source_kind      TEXT NOT NULL,
        captured_ms      INTEGER NOT NULL,
        capture_json     TEXT NOT NULL
    );
    CREATE TABLE candidate_file (
        candidate_id TEXT NOT NULL REFERENCES candidate(id),
        path         TEXT NOT NULL,
        mode         INTEGER NOT NULL,
        content      BLOB NOT NULL,
        size_bytes   INTEGER NOT NULL,
        PRIMARY KEY(candidate_id, path)
    );
    CREATE INDEX candidate_file_candidate ON candidate_file(candidate_id, path);
    CREATE UNIQUE INDEX candidate_commit_channel ON candidate(head_sha, channel);

    CREATE TABLE check_run (
        id               TEXT PRIMARY KEY,
        candidate_id     TEXT REFERENCES candidate(id),
        session_id       TEXT NOT NULL,
        definition_json  TEXT NOT NULL,
        definition_hash  TEXT,
        execution_image  TEXT,
        inputs_json      TEXT,
        reuse_key        TEXT,
        outcome          TEXT NOT NULL,
        source_outcome   TEXT,
        exit_code        INTEGER,
        log              TEXT NOT NULL,
        duration_ms      INTEGER,
        started_ms       INTEGER NOT NULL,
        finished_ms      INTEGER,
        rerun_of         TEXT REFERENCES check_run(id),
        reused_from_id   TEXT REFERENCES check_run(id),
        metadata_json    TEXT NOT NULL
    );
    CREATE INDEX check_run_candidate_started ON check_run(candidate_id, started_ms);
    CREATE INDEX check_run_reuse ON check_run(candidate_id, reuse_key, finished_ms);

    CREATE TABLE review_revision (
        id                        TEXT PRIMARY KEY,
        review_id                 TEXT NOT NULL REFERENCES review(id),
        candidate_id              TEXT NOT NULL REFERENCES candidate(id),
        title                     TEXT NOT NULL,
        body                      TEXT NOT NULL,
        diff                      TEXT NOT NULL,
        files                     TEXT NOT NULL,
        head_sha                  TEXT NOT NULL,
        context_json              TEXT NOT NULL,
        -- What the review screen must show as "Requirements": the linked work
        -- item's title/body as they stood at submit time, plus a hash of them.
        -- NULL when no work item was linked, or for a legacy backfilled row.
        -- Never re-read from the (mutable) work item at display time.
        requirements_work_item_id TEXT,
        requirements_title        TEXT,
        requirements_body         TEXT,
        requirements_hash         TEXT,
        created_ms                INTEGER NOT NULL
    );
    CREATE INDEX review_revision_review ON review_revision(review_id, created_ms);
    CREATE INDEX review_revision_candidate ON review_revision(candidate_id, created_ms);

    CREATE TABLE review_decision (
        id          TEXT PRIMARY KEY,
        review_id   TEXT NOT NULL REFERENCES review(id),
        revision_id TEXT NOT NULL REFERENCES review_revision(id),
        source      TEXT NOT NULL,
        decision    TEXT NOT NULL,
        reason      TEXT,
        title       TEXT,
        body        TEXT,
        patch       TEXT,
        decided_ms  INTEGER NOT NULL
    );
    CREATE INDEX review_decision_review ON review_decision(review_id, decided_ms);

    CREATE TABLE demonstration (
        id            TEXT PRIMARY KEY,
        candidate_id  TEXT NOT NULL REFERENCES candidate(id),
        channel       TEXT NOT NULL,
        document_id   TEXT NOT NULL,
        document_slug TEXT NOT NULL,
        document_hash TEXT NOT NULL,
        label         TEXT NOT NULL,
        created_ms    INTEGER NOT NULL
    );
    CREATE INDEX demonstration_candidate ON demonstration(candidate_id, created_ms);

    INSERT OR IGNORE INTO candidate
        (id, head_sha, tree_sha, channel, owner_session_id, source_kind, captured_ms, capture_json)
    SELECT head_sha || ':' || channel, head_sha, NULL, channel, session_id, 'legacy',
           created_ms, json_object('legacy_review_id', id, 'provenance', 'not_recorded')
    FROM review WHERE head_sha <> '';

    INSERT OR IGNORE INTO review_revision
        (id, review_id, candidate_id, title, body, diff, files, head_sha, context_json, created_ms)
    SELECT 'legacy:' || id, id, head_sha || ':' || channel, title, body, diff, files, head_sha,
           '[]', created_ms
    FROM review WHERE head_sha <> '';

    INSERT OR IGNORE INTO review_decision
        (id, review_id, revision_id, decision, source, reason, title, body, patch, decided_ms)
    SELECT 'legacy:' || id, id, 'legacy:' || id,
           CASE WHEN state = 'revising' THEN 'revise' ELSE state END,
           'legacy_unknown', verdict_reason,
           edited_title, edited_body, revision_patch, updated_ms
    FROM review WHERE state IN ('approved', 'rejected', 'revising') AND head_sha <> '';

    INSERT OR IGNORE INTO check_run
        (id, candidate_id, session_id, definition_json, definition_hash, execution_image, inputs_json,
         reuse_key, outcome, source_outcome, exit_code, log, duration_ms, started_ms, finished_ms,
         rerun_of, reused_from_id, metadata_json)
    SELECT 'legacy:review:' || r.id || ':' || j.key, r.head_sha || ':' || r.channel, r.session_id,
           json_object('command', json_extract(j.value, '$.command'), 'legacy', 1),
           NULL, NULL, NULL, NULL,
           CASE WHEN json_extract(j.value, '$.ok') THEN 'passed' ELSE 'failed' END,
           NULL, json_extract(j.value, '$.exit'), COALESCE(json_extract(j.value, '$.tail'), ''),
           json_extract(j.value, '$.ms'), r.created_ms, r.created_ms, NULL, NULL,
           json_object('legacy_source', 'review.checks_json', 'provenance', 'not_recorded')
    FROM review r, json_each(r.checks_json) j
    WHERE r.head_sha <> '' AND json_valid(r.checks_json) AND json_type(r.checks_json) = 'array';

    INSERT OR IGNORE INTO check_run
        (id, candidate_id, session_id, definition_json, definition_hash, execution_image, inputs_json,
         reuse_key, outcome, source_outcome, exit_code, log, duration_ms, started_ms, finished_ms,
         rerun_of, reused_from_id, metadata_json)
    SELECT 'legacy:event:' || seq, NULL, session_id,
           json_object('command', json_extract(payload, '$.command'), 'legacy', 1),
           NULL, NULL, NULL, NULL,
           CASE WHEN json_extract(payload, '$.ok') THEN 'passed' ELSE 'failed' END,
           NULL, json_extract(payload, '$.exit'), COALESCE(json_extract(payload, '$.tail'), ''),
           json_extract(payload, '$.ms'), at_ms, at_ms, NULL, NULL,
           json_object('legacy_source', 'event.check_result', 'candidate_provenance', 'unknown')
    FROM event
    WHERE kind = 'check_result' AND json_valid(payload);
    "#,
    // 24: the monotonic sequence for bounded channel rollups sent only to a
    // hub replica that has explicitly been handed that channel's key.
    r#"
    CREATE TABLE mesh_rollup_seq (
        channel TEXT PRIMARY KEY,
        seq     INTEGER NOT NULL
    );
    "#,
    // 25: signed candidate/context transfer packages and an append-only
    // receiver-side outcome history. Package bytes never mutate in place.
    r#"
    CREATE TABLE transfer (
        id             TEXT PRIMARY KEY,
        candidate_id   TEXT NOT NULL,
        channel        TEXT NOT NULL,
        origin_node    TEXT NOT NULL,
        target_node    TEXT,
        payload_sha256 TEXT NOT NULL,
        package_json   TEXT NOT NULL,
        created_ms     INTEGER NOT NULL
    );
    CREATE INDEX transfer_channel ON transfer(channel, created_ms DESC);
    CREATE TABLE transfer_event (
        seq         INTEGER PRIMARY KEY AUTOINCREMENT,
        transfer_id TEXT NOT NULL REFERENCES transfer(id),
        kind        TEXT NOT NULL,
        detail      TEXT,
        session_id  TEXT,
        at_ms       INTEGER NOT NULL
    );
    CREATE INDEX transfer_event_transfer ON transfer_event(transfer_id, seq);
    "#,
    // 26: only one operator-confirmed session may emerge from a package.
    // `preparing` survives a crash as an explicit uncertain outcome rather
    // than silently materializing a second workspace on retry.
    r#"
    CREATE TABLE transfer_import (
        transfer_id  TEXT PRIMARY KEY REFERENCES transfer(id),
        state        TEXT NOT NULL CHECK(state IN ('preparing', 'imported', 'failed')),
        workspace_id TEXT,
        session_id   TEXT,
        detail       TEXT,
        updated_ms   INTEGER NOT NULL
    );
    "#,
    // 27: the inbox can render a package's operator-visible manifest without
    // loading its (potentially 64 MiB) immutable JSON body.
    r#"
    ALTER TABLE transfer ADD COLUMN file_count INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE transfer ADD COLUMN document_count INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE transfer ADD COLUMN memory_count INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE transfer ADD COLUMN handoff_note TEXT NOT NULL DEFAULT '';
    "#,
    // 28: append-only QA observations and repository-derived prototypes. These
    // are node-owned execution evidence, not replicated demonstrations: an
    // offline peer cannot truthfully inherit a runtime observation. The QA
    // tools that wrote them are retired; the tables stay so nothing a node
    // recorded is dropped by an upgrade.
    r#"
    CREATE TABLE qa_deployment (
        id                   TEXT PRIMARY KEY,
        candidate_id         TEXT NOT NULL,
        channel              TEXT NOT NULL,
        target_id            TEXT NOT NULL,
        build_id             TEXT NOT NULL,
        execution_image      TEXT NOT NULL,
        origin               TEXT NOT NULL,
        environment_identity TEXT,
        identity_state       TEXT NOT NULL CHECK(identity_state IN ('fresh','unknown','failed')),
        observed_ms          INTEGER NOT NULL,
        started_ms           INTEGER NOT NULL,
        finished_ms          INTEGER NOT NULL,
        outcome              TEXT NOT NULL CHECK(outcome IN ('succeeded','failed','unknown')),
        detail_json          TEXT NOT NULL
    );
    CREATE INDEX qa_deployment_candidate ON qa_deployment(candidate_id, observed_ms DESC);
    CREATE INDEX qa_deployment_target ON qa_deployment(channel, target_id, observed_ms DESC);
    CREATE INDEX qa_deployment_target_global ON qa_deployment(target_id, observed_ms DESC);

    CREATE TABLE qa_browser_run (
        id                       TEXT PRIMARY KEY,
        deployment_id            TEXT NOT NULL REFERENCES qa_deployment(id),
        candidate_id             TEXT NOT NULL,
        channel                  TEXT NOT NULL,
        target_id                TEXT NOT NULL,
        authorized_origins_json  TEXT NOT NULL,
        test_credential          TEXT,
        assertions_json          TEXT NOT NULL,
        outcome                  TEXT NOT NULL CHECK(outcome IN ('passed','failed','unknown')),
        environment_before       TEXT,
        environment_after        TEXT,
        evidence_state           TEXT NOT NULL CHECK(evidence_state IN ('fresh','stale','unknown')),
        log_tail                 TEXT NOT NULL,
        started_ms               INTEGER NOT NULL,
        finished_ms               INTEGER NOT NULL
    );
    CREATE INDEX qa_browser_run_candidate ON qa_browser_run(candidate_id, started_ms DESC);
    CREATE INDEX qa_browser_run_deployment ON qa_browser_run(deployment_id);

    CREATE TABLE qa_asset (
        id            TEXT PRIMARY KEY,
        browser_run_id TEXT NOT NULL REFERENCES qa_browser_run(id),
        candidate_id  TEXT NOT NULL,
        channel       TEXT NOT NULL,
        kind          TEXT NOT NULL CHECK(kind IN ('screenshots','browser-log','demonstration')),
        document_id   TEXT NOT NULL,
        document_hash TEXT NOT NULL,
        slug          TEXT NOT NULL,
        created_ms    INTEGER NOT NULL
    );
    CREATE INDEX qa_asset_run ON qa_asset(browser_run_id, created_ms);

    CREATE TABLE prototype (
        id                   TEXT PRIMARY KEY,
        candidate_id         TEXT NOT NULL,
        channel              TEXT NOT NULL,
        source_revision      TEXT NOT NULL,
        source_identity_json TEXT NOT NULL,
        build_image          TEXT NOT NULL,
        build_inputs_json    TEXT NOT NULL,
        document_id          TEXT,
        document_hash        TEXT,
        slug                 TEXT NOT NULL,
        entry_path           TEXT NOT NULL,
        outcome              TEXT NOT NULL CHECK(outcome IN ('succeeded','failed','unknown')),
        detail               TEXT NOT NULL,
        created_ms           INTEGER NOT NULL,
        finished_ms          INTEGER NOT NULL
    );
    CREATE INDEX prototype_candidate ON prototype(candidate_id, created_ms DESC);
    "#,
    // 29: the operator command a check ran, as its own column. It was only
    // ever inside `definition_json`, so the review API could show the image
    // and outcome of a check without naming what was run. The backfill reads
    // the same recorded definition, never a command reconstructed from
    // today's configuration.
    r#"
    ALTER TABLE check_run ADD COLUMN command TEXT;
    UPDATE check_run
       SET command = json_extract(definition_json, '$.command')
     WHERE command IS NULL AND json_valid(definition_json);
    "#,
    // 30: frames that arrived before their channel key. The cursor has to move
    // past them or the channel stalls, so the verified ciphertext is parked
    // here instead and replayed when the key lands.
    r#"
    CREATE TABLE mesh_held (
        frame_id TEXT PRIMARY KEY,
        channel  TEXT NOT NULL,
        envelope TEXT NOT NULL,
        at_ms    INTEGER NOT NULL
    );
    CREATE INDEX mesh_held_channel ON mesh_held(channel, at_ms);
    "#,
    // 31: what a publication did outside this node, written before each
    // external side effect so an interrupted one can be recovered from what
    // the forge actually holds rather than repeated or denied. `id` is
    // derived from the review, revision, target and commit, so the same
    // publication retried is the same row and a resubmission is a new one.
    // `instance` is the process that owns an in-flight attempt: a row still
    // in flight under another instance was interrupted by a crash.
    r#"
    CREATE TABLE publication (
        id           TEXT PRIMARY KEY,
        review_id    TEXT NOT NULL,
        revision_id  TEXT,
        candidate_id TEXT NOT NULL,
        channel      TEXT NOT NULL,
        node_id      TEXT NOT NULL,
        provider     TEXT NOT NULL,
        project      TEXT NOT NULL,
        base         TEXT NOT NULL,
        branch       TEXT NOT NULL,
        head_sha     TEXT NOT NULL,
        state        TEXT NOT NULL CHECK(state IN
            ('pending','pushed','opening','opened','failed','uncertain')),
        pushed_sha   TEXT,
        result       TEXT,
        note         TEXT,
        attempts     INTEGER NOT NULL DEFAULT 0,
        instance     TEXT NOT NULL,
        created_ms   INTEGER NOT NULL,
        updated_ms   INTEGER NOT NULL
    );
    CREATE INDEX publication_review ON publication(review_id, created_ms);
    CREATE INDEX publication_state ON publication(state, updated_ms);
    "#,
    // 32: what the harness actually was, per session, as against
    // `harness_version`, which is what the node expected of it. A transcript
    // read later is only interpretable against the agent, build and protocol
    // revision that produced it, and a compatibility failure is only
    // diagnosable from the row if the row holds both sides. NULL on rows
    // written before the column, and on a session whose handshake never
    // landed.
    r#"
    ALTER TABLE session ADD COLUMN harness_agent TEXT;
    ALTER TABLE session ADD COLUMN harness_found TEXT;
    ALTER TABLE session ADD COLUMN harness_protocol TEXT;
    "#,
    // 33: the OpenCode identity map. A session, message, part, permission,
    // question or PTY is named by the harness, not by the node, and the two
    // namespaces have to stay tied together across a restart: the durable
    // sequence a stream resumes from is only meaningful next to the session it
    // belongs to, and a re-delivered event is only recognisable as a duplicate
    // if what it already produced is written down.
    //
    // `opencode_session` is keyed by the harness's own `ses_` id rather than by
    // the tracon session, because a child session OpenCode makes for itself has
    // no tracon session to key on — it is recorded `untracked` and surfaced,
    // never driven.
    //
    // A tool call has no OpenCode id at all: its `callID` is provider-supplied
    // text (`api-ui.md` §3), so it is keyed by the assistant message it belongs
    // to and mapped, never adopted as an identity.
    r#"
    CREATE TABLE opencode_session (
        upstream_id      TEXT PRIMARY KEY,
        session_id       TEXT REFERENCES session(id),
        parent_id        TEXT,
        untracked        INTEGER NOT NULL DEFAULT 0,
        last_seq         INTEGER NOT NULL DEFAULT 0,
        uncertain        INTEGER NOT NULL DEFAULT 0,
        uncertain_reason TEXT,
        gone             INTEGER NOT NULL DEFAULT 0,
        created_ms       INTEGER NOT NULL,
        updated_ms       INTEGER NOT NULL
    );
    CREATE UNIQUE INDEX opencode_session_tracon
        ON opencode_session(session_id) WHERE session_id IS NOT NULL;
    CREATE INDEX opencode_session_parent ON opencode_session(parent_id);

    CREATE TABLE opencode_object (
        session_id  TEXT NOT NULL REFERENCES session(id),
        kind        TEXT NOT NULL CHECK(kind IN
            ('message','part','permission','question','pty','tool_call')),
        upstream_id TEXT NOT NULL,
        ref_id      TEXT,
        event_seq   INTEGER,
        seq         INTEGER NOT NULL DEFAULT 0,
        state       TEXT,
        created_ms  INTEGER NOT NULL,
        updated_ms  INTEGER NOT NULL,
        PRIMARY KEY (session_id, kind, upstream_id)
    );

    CREATE TABLE opencode_intent (
        id         TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES session(id),
        kind       TEXT NOT NULL CHECK(kind IN ('prompt','abort','permission_reply')),
        target     TEXT,
        detail     TEXT,
        state      TEXT NOT NULL CHECK(state IN
            ('dispatched','admitted','failed','uncertain')),
        note       TEXT,
        instance   TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX opencode_intent_session ON opencode_intent(session_id, created_ms);
    CREATE INDEX opencode_intent_state ON opencode_intent(state, updated_ms);
    "#,
    // 34: one ledger, two usage sources. The gateway counts on the wire and
    // that count is authoritative for budgets and ceilings; the harness
    // reports its own numbers and they are display until they agree. Both are
    // kept per turn so a disagreement is a fact with two sides rather than a
    // number nobody can check.
    //
    // `session.turn` is the durable turn counter — the supervisor's own is in
    // memory and does not survive a restart — and `model_usage.turn` carries
    // it so a gateway count made mid-turn is attributable to that turn
    // without guessing from timestamps. Rows written before this column
    // belong to turn 0, which no settled turn ever claims.
    r#"
    ALTER TABLE session ADD COLUMN turn INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE model_usage ADD COLUMN turn INTEGER NOT NULL DEFAULT 0;
    CREATE INDEX model_usage_turn ON model_usage(session_id, turn);

    CREATE TABLE turn_usage (
        session_id       TEXT NOT NULL REFERENCES session(id),
        turn             INTEGER NOT NULL,
        channel          TEXT NOT NULL,
        gateway_input    INTEGER NOT NULL DEFAULT 0,
        gateway_output   INTEGER NOT NULL DEFAULT 0,
        gateway_requests INTEGER NOT NULL DEFAULT 0,
        harness_tokens   INTEGER,
        harness_cost_usd REAL,
        charged_tokens   INTEGER NOT NULL DEFAULT 0,
        -- open | reconciled | mismatch | unmetered
        state            TEXT NOT NULL DEFAULT 'open',
        started_ms       INTEGER NOT NULL,
        settled_ms       INTEGER,
        PRIMARY KEY (session_id, turn)
    );
    CREATE INDEX turn_usage_channel ON turn_usage(channel, state, settled_ms);
    "#,
    // 35: the API gateway mediates mutations the session manager never sees —
    // a revert, a compact, a model switch, a terminal — and one of those whose
    // answer never comes back is exactly as uncertain as a prompt's. It needs
    // an intent row of its own, so the kind is widened. Nothing references
    // this table, so the rebuild is the plain one.
    r#"
    CREATE TABLE opencode_intent_new (
        id         TEXT PRIMARY KEY,
        session_id TEXT NOT NULL REFERENCES session(id),
        kind       TEXT NOT NULL CHECK(kind IN
            ('prompt','abort','permission_reply','api')),
        target     TEXT,
        detail     TEXT,
        state      TEXT NOT NULL CHECK(state IN
            ('dispatched','admitted','failed','uncertain')),
        note       TEXT,
        instance   TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    INSERT INTO opencode_intent_new
        SELECT id, session_id, kind, target, detail, state, note, instance,
               created_ms, updated_ms
          FROM opencode_intent;
    DROP TABLE opencode_intent;
    ALTER TABLE opencode_intent_new RENAME TO opencode_intent;
    CREATE INDEX opencode_intent_session ON opencode_intent(session_id, created_ms);
    CREATE INDEX opencode_intent_state ON opencode_intent(state, updated_ms);
    "#,
    // 36: what a session's OpenCode state *is*. The harness database carries
    // no version of its own — upstream's `migration` table is an applied-id
    // ledger with no `user_version`, no maximum-known check and no error, so
    // an older binary opening a newer database proceeds silently and can write
    // to it (`config-state.md` §7.2, §9 row 7). Nothing in the file says which
    // build made it, so the node writes that down beside the session.
    //
    // `generation_json` is the ordered list of applied migration ids read from
    // the database itself, and `generation_digest` names that list. Together
    // they are the node's substitute for the schema version upstream does not
    // keep, and they are what a restore is gated on: a backup whose generation
    // the restoring runtime does not cover is refused rather than opened.
    //
    // `manifest_digest` is nullable on purpose. Which launch manifest a session
    // ran against is recorded elsewhere and may not be known here yet; a column
    // that says "not recorded" is honest where a fabricated digest is not.
    r#"
    CREATE TABLE opencode_state (
        session_id        TEXT PRIMARY KEY REFERENCES session(id),
        build_version     TEXT NOT NULL,
        build_pinned      TEXT NOT NULL,
        generation_json   TEXT NOT NULL DEFAULT '[]',
        generation_digest TEXT NOT NULL DEFAULT '',
        manifest_digest   TEXT,
        state_volume      TEXT NOT NULL,
        state_path        TEXT NOT NULL,
        recorded_ms       INTEGER NOT NULL,
        updated_ms        INTEGER NOT NULL
    );
    CREATE INDEX opencode_state_build
        ON opencode_state(build_version, updated_ms);
    "#,
    // 37: the launch manifest. What an operator customized a channel with —
    // skills, standing instructions, agents, approved plugins, the language
    // servers and formatters they turned on — plus the two facts a launch
    // settles, the effective provider set and the policy revision.
    //
    // Two tables because they answer two questions. `manifest_item` is the
    // editable state: one row per imported thing, replaced in place, keyed by
    // channel and name so a duplicate cannot exist to be resolved later.
    // `launch_manifest` is the history: one row per *distinct* digest, with a
    // revision number counting them, so that a session's recorded
    // `manifest_digest` still resolves to what it launched with after the
    // operator has changed the manifest six times. Nothing is ever rewritten
    // there; a rebuild that digests the same mints no revision.
    r#"
    CREATE TABLE manifest_item (
        channel     TEXT NOT NULL,
        -- skill | instruction | agent
        kind        TEXT NOT NULL,
        name        TEXT NOT NULL,
        source      TEXT NOT NULL,
        digest      TEXT NOT NULL,
        body        TEXT NOT NULL,
        warnings    TEXT NOT NULL DEFAULT '[]',
        imported_ms INTEGER NOT NULL,
        PRIMARY KEY (channel, kind, name)
    );

    CREATE TABLE launch_manifest (
        channel    TEXT NOT NULL,
        revision   INTEGER NOT NULL,
        digest     TEXT NOT NULL,
        body       TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        PRIMARY KEY (channel, revision)
    );
    CREATE INDEX launch_manifest_digest ON launch_manifest(digest);

    ALTER TABLE session ADD COLUMN manifest_digest TEXT;
    "#,
    // 38: what authorises a request on the native UI's own origin.
    //
    // The operator cookie does not: it is a credential for the whole node, and
    // the origin it would have to travel to is one serving 34 MB of upstream
    // JavaScript. So that origin gets a credential of its own, scoped to one
    // session and useless anywhere else, and this table is what makes it
    // checkable on every request rather than only at issue time.
    //
    // Two kinds share one table because they are two states of one capability.
    // A `boot` row is the single-use, 60-second token the operator's interface
    // hands to the browser in a URL fragment; exchanging it is a conditional
    // UPDATE of `used_ms`, which is what makes "single use" a property of the
    // database rather than of a code path. A `cookie` row is what the exchange
    // returns, and it is looked up on every subsequent request — so ending the
    // session or logging the operator out revokes it without anything having
    // to remember to delete it.
    //
    // `audience` is the UI origin the grant was minted for. A token minted for
    // one origin is refused on another, which is what stops a grant for a
    // loopback development origin from being replayed against a published one.
    //
    // `operator` is the SHA-256 of the operator's own session cookie, or the
    // empty string when the operator was on loopback and had none. It is the
    // link that makes `tracon auth logout` revoke the UI's authority too.
    r#"
    CREATE TABLE ui_grant (
        token_hash TEXT PRIMARY KEY,
        kind       TEXT NOT NULL CHECK(kind IN ('boot','cookie')),
        session_id TEXT NOT NULL REFERENCES session(id),
        audience   TEXT NOT NULL,
        operator   TEXT NOT NULL DEFAULT '',
        created_ms INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL,
        used_ms    INTEGER
    );
    CREATE INDEX ui_grant_session ON ui_grant(session_id, kind);
    CREATE INDEX ui_grant_expiry ON ui_grant(expires_ms);
    "#,
    // 39: exact signed policy rollouts and authenticated recipient acknowledgements.
    r#"
    CREATE TABLE policy_rollout (
        id             TEXT PRIMARY KEY,
        bundle_sha256  TEXT NOT NULL,
        policy_version INTEGER NOT NULL,
        toml           TEXT NOT NULL,
        sig_hex        TEXT NOT NULL,
        pubkey_hex     TEXT NOT NULL,
        source_node    TEXT NOT NULL,
        created_ms     INTEGER NOT NULL,
        updated_ms     INTEGER NOT NULL
    );
    CREATE INDEX policy_rollout_created ON policy_rollout(created_ms DESC, id DESC);
    CREATE TABLE policy_rollout_target (
        rollout_id      TEXT NOT NULL REFERENCES policy_rollout(id) ON DELETE CASCADE,
        node_id         TEXT NOT NULL,
        status          TEXT NOT NULL CHECK(status IN ('pending','sent','offline','applied','rejected')),
        detail          TEXT,
        attempts        INTEGER NOT NULL DEFAULT 0,
        last_sent_ms    INTEGER,
        acknowledged_ms INTEGER,
        PRIMARY KEY (rollout_id, node_id)
    );
    CREATE INDEX policy_rollout_target_status ON policy_rollout_target(rollout_id, status);
    CREATE TABLE policy_installation (
        id             INTEGER PRIMARY KEY CHECK(id = 1),
        bundle_sha256  TEXT NOT NULL,
        source_node    TEXT,
        rollout_id     TEXT,
        applied_ms     INTEGER NOT NULL
    );
    "#,
    // 40: per-node compatibility facts are sender-owned hello metadata. Each
    // nullable field remains unknown for a legacy peer rather than claiming
    // current compatibility from its absence.
    r#"
    ALTER TABLE node ADD COLUMN app_version TEXT;
    ALTER TABLE node ADD COLUMN wire_contract INTEGER;
    ALTER TABLE node ADD COLUMN policy_identity TEXT;
    ALTER TABLE node ADD COLUMN policy_sha256 TEXT;
    ALTER TABLE node ADD COLUMN policy_receipt_v1 INTEGER;
    "#,
    // 41: the OpenCode cutover retired the omp harness. A session it ran can
    // never be relaunched, and that is a durable fact about the row rather
    // than something to re-derive from a harness id no adapter resolves any
    // more — the row keeps `harness_id` and `harness_version` precisely so
    // the transcript stays interpretable. `legacy_ms` is when it was put
    // away; `archived_ms` stays presentation, so an operator can un-archive a
    // legacy session to read it without making it launchable.
    //
    // Lineage is the other half: a session that carries a legacy one's work
    // forward is a new session with a new id, and these say where it came
    // from. For a reopen they name the same row; they are separate because a
    // fork has a parent and continues nothing, and a session resumed from an
    // export continues something with no parent here.
    r#"
    ALTER TABLE session ADD COLUMN legacy_ms INTEGER;
    ALTER TABLE session ADD COLUMN parent_session TEXT;
    ALTER TABLE session ADD COLUMN continued_from TEXT;
    CREATE INDEX session_legacy ON session(legacy_ms);
    CREATE INDEX session_parent ON session(parent_session);
    "#,
    // 42: what each attempt at a work item received of the context the
    // operator selected for it (`corpus::context`). One row per session,
    // never rewritten; `revision` counts distinct digests per item, so the
    // same bytes received twice are the same revision. Node-local, like a
    // launch manifest's revisions: the selection itself is a document and
    // travels with the channel, and what one node's session received is that
    // node's record.
    r#"
    CREATE TABLE context_receipt (
        session_id   TEXT PRIMARY KEY,
        work_item_id TEXT NOT NULL,
        revision     INTEGER NOT NULL,
        digest       TEXT NOT NULL,
        body         TEXT NOT NULL,
        created_ms   INTEGER NOT NULL
    );
    CREATE INDEX context_receipt_item ON context_receipt(work_item_id, created_ms);
    "#,
    // 43: the operator's verdict on one acceptance criterion of one candidate.
    // Node-local for the reason QA rows are: this node's operator judging this
    // node's candidate must not become another node's observation. Append-only;
    // a later row supersedes an earlier one rather than replacing it, and the
    // criterion's text is kept as it stood so a reworded line reads as orphaned
    // instead of quietly carrying the old verdict.
    r#"
    CREATE TABLE criterion_judgement (
        id             TEXT PRIMARY KEY,
        channel        TEXT NOT NULL,
        work_item_id   TEXT NOT NULL,
        brief_slug     TEXT NOT NULL,
        criterion_key  TEXT NOT NULL,
        criterion_text TEXT NOT NULL,
        candidate_id   TEXT,
        revision_id    TEXT,
        verdict        TEXT NOT NULL CHECK (verdict IN ('met','not_met','unclear')),
        note           TEXT,
        judged_ms      INTEGER NOT NULL
    );
    CREATE INDEX criterion_judgement_item
        ON criterion_judgement(work_item_id, judged_ms DESC);
    CREATE INDEX criterion_judgement_criterion
        ON criterion_judgement(work_item_id, criterion_key, judged_ms DESC);
    "#,
    // 44: what a revision asks the forge to show, and what was approved. A
    // revision's intent (`review::publish::Intent`) is pinned at submit: the
    // forge description and comment it proposes, and for an existing change
    // the branch head it may replace. A decision records the outputs the
    // operator approved, which may be edited. NULL is a review from before
    // this, whose only output is a new change described by its title and body.
    r#"
    ALTER TABLE review_revision ADD COLUMN intent_json TEXT;
    ALTER TABLE review_decision ADD COLUMN outputs_json TEXT;
    "#,
    // 45: idempotency for the v1 OpenCode stream, which has no sequence. What
    // the adapter translates from it is one milestone of one part — a text
    // part's final text, a tool part's call and its result, a step's usage —
    // and each is claimed here exactly once, whether it arrived on the live
    // stream, on a reconnect's overlap, or from the message list read at
    // startup (finding 23).
    r#"
    CREATE TABLE opencode_part_claim (
        session_id TEXT NOT NULL REFERENCES session(id),
        part_id    TEXT NOT NULL,
        milestone  TEXT NOT NULL,
        claimed_ms INTEGER NOT NULL,
        PRIMARY KEY (session_id, part_id, milestone)
    );
    "#,
    // 46: every harness a node runs, not only its configured one. Each node
    // builds an image per supported harness and a session runs the one its
    // model's credential allows, so the version found and the image state are
    // per harness. The `harness_*` columns keep the configured harness, which
    // is what an older peer reads. NULL is a row from before this.
    r#"
    ALTER TABLE node ADD COLUMN harnesses_json TEXT;
    "#,
    // 47: a cache read is not new work. `input_tokens` now counts the prompt
    // tokens not read from a cache (fresh input and cache writes), whatever the
    // provider's own spelling; what was read from or written to a cache is
    // kept beside it so the operator can still see it. Rows from before this
    // keep the provider's own `input_tokens` and read zero for both.
    r#"
    ALTER TABLE model_usage ADD COLUMN cache_read_tokens INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE model_usage ADD COLUMN cache_write_tokens INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE turn_usage ADD COLUMN gateway_cache_read INTEGER NOT NULL DEFAULT 0;
    "#,
    // 48: the images this node built for its repositories. A locally built
    // image has a different digest on every node, so what was built is this
    // node's state and never its configuration: `[[repo]]` carries the recipe,
    // this carries what the recipe produced here. `kind` is `base` for the
    // image checks and preparation run in.
    r#"
    CREATE TABLE repo_image (
        id TEXT PRIMARY KEY,
        repo_path TEXT NOT NULL,
        kind TEXT NOT NULL,
        recipe_hash TEXT NOT NULL,
        source_ref TEXT NOT NULL DEFAULT '',
        source_commit TEXT NOT NULL DEFAULT '',
        image TEXT NOT NULL DEFAULT '',
        parent_image TEXT NOT NULL DEFAULT '',
        status TEXT NOT NULL,
        log_tail TEXT NOT NULL DEFAULT '',
        error TEXT NOT NULL DEFAULT '',
        warnings_json TEXT NOT NULL DEFAULT '[]',
        started_ms INTEGER NOT NULL,
        finished_ms INTEGER
    );
    CREATE INDEX repo_image_latest ON repo_image(repo_path, kind, started_ms);
    "#,
    // 49: an approval outlives the call that asked for it. A consequential
    // call the operator must decide returns at once with this row's id; the
    // node runs the call itself once it is approved and keeps the outcome
    // here for `approval_status`. `request_key` is the channel-scoped identity
    // of what was asked, so asking again while one is pending is the same
    // approval. `lane` is the caller's attribution label, when it gives one.
    r#"
    CREATE TABLE approval (
        id TEXT PRIMARY KEY,
        channel TEXT NOT NULL,
        session_id TEXT NOT NULL,
        node_id TEXT NOT NULL,
        lane TEXT,
        tool TEXT NOT NULL,
        arguments TEXT NOT NULL,
        request_key TEXT NOT NULL,
        title TEXT NOT NULL,
        state TEXT NOT NULL,
        answer_option_id TEXT,
        edited_arguments TEXT,
        result TEXT,
        reason TEXT,
        created_ms INTEGER NOT NULL,
        decided_ms INTEGER,
        finished_ms INTEGER,
        expires_ms INTEGER NOT NULL
    );
    CREATE INDEX approval_request ON approval(channel, request_key, state);
    CREATE INDEX approval_open ON approval(state, created_ms);
    "#,
    // 50: a harness the operator runs themselves calls with no session. What
    // it asked for is logged per channel, labelled with the lane it gave, and
    // a review it submits carries that lane in place of a session.
    r#"
    CREATE TABLE external_event (
        seq     INTEGER PRIMARY KEY AUTOINCREMENT,
        channel TEXT NOT NULL,
        node_id TEXT NOT NULL,
        lane    TEXT,
        kind    TEXT NOT NULL,
        ref_id  TEXT,
        payload TEXT NOT NULL,
        at_ms   INTEGER NOT NULL
    );
    CREATE INDEX external_event_channel ON external_event(channel, seq);
    CREATE INDEX external_event_lane ON external_event(channel, lane, seq);
    ALTER TABLE review ADD COLUMN lane TEXT;
    CREATE UNIQUE INDEX operator_question_channel_request_key
        ON operator_question(channel, request_key)
        WHERE session_id IS NULL AND request_key IS NOT NULL;
    "#,
    // 51: the rows such a caller writes have no session to name. The columns
    // that named one become nullable; see `relax_session_columns`.
    "",
    // 52: a drafted issue reports back. `issue_report_status` tells the agent
    // the number it was published as, or that the operator discarded it and
    // why; `node_id` is whose agent drafted it. Rows published before this
    // keep their URL, so the number is read back off its last path segment.
    r#"
    ALTER TABLE operator_issue ADD COLUMN published_number INTEGER;
    ALTER TABLE operator_issue ADD COLUMN decided_ms INTEGER;
    ALTER TABLE operator_issue ADD COLUMN discard_reason TEXT;
    ALTER TABLE operator_issue ADD COLUMN node_id TEXT;
    UPDATE operator_issue
       SET published_number = CAST(substr(published_url, length(rtrim(published_url, '0123456789')) + 1) AS INTEGER)
     WHERE state = 'published'
       AND rtrim(published_url, '0123456789') LIKE '%/issues/'
       AND length(rtrim(published_url, '0123456789')) < length(published_url);
    "#,
    // 53: what the operator said back to the caller, kept apart from
    // `reason` so running the call does not overwrite it, and when an
    // approval was last opened, so two tabs can see each other.
    r#"
    ALTER TABLE approval ADD COLUMN operator_note TEXT;
    ALTER TABLE approval ADD COLUMN claimed_ms INTEGER;
    "#,
    // 54: what an agent shows the operator of its work (`show_work`). The
    // account is the agent's; the node records only what it knows itself —
    // the commit the work was shown at and the bundle's hash — so the review
    // can mark it stale once the candidate moves. Node-local, like checks: a
    // peer mirroring the review never saw the workspace it was read from.
    r#"
    CREATE TABLE shown_work (
        id            TEXT PRIMARY KEY,
        channel       TEXT NOT NULL,
        session_id    TEXT,
        lane          TEXT,
        review_id     TEXT,
        head_sha      TEXT NOT NULL,
        title         TEXT NOT NULL,
        format        TEXT NOT NULL CHECK(format IN ('markdown','html','files')),
        markdown      TEXT NOT NULL,
        document_id   TEXT,
        document_slug TEXT,
        document_hash TEXT,
        files_json    TEXT NOT NULL,
        created_ms    INTEGER NOT NULL
    );
    CREATE INDEX shown_work_session ON shown_work(session_id, created_ms);
    CREATE INDEX shown_work_review ON shown_work(review_id, created_ms);
    "#,
    // 55: what a publication was authorized to say, and whether any attempt
    // at it got as far as the forge. Recovery retries exactly the authorized
    // title, body and outputs from here — a retry is not a fresh approval, so
    // it must not carry new prose — and an attempt refused before it spoke
    // to the forge is told apart from one the forge refused. Rows from before
    // this have neither: their prose is unknown, so they need a fresh
    // approval, and whether they reached the forge is assumed.
    r#"
    ALTER TABLE publication ADD COLUMN title TEXT;
    ALTER TABLE publication ADD COLUMN body TEXT;
    ALTER TABLE publication ADD COLUMN outputs_json TEXT;
    ALTER TABLE publication ADD COLUMN forge_contacted INTEGER NOT NULL DEFAULT 1;
    "#,
    // 56: what a session does when its provider is exhausted, and what it
    // did. The policy is chosen once, when the session is made; the rest is
    // the latest exhaustion, written when it is decided and again at the
    // safe boundary, the wake and the outcome. Node-local: the node that runs
    // the session is the one that wakes it.
    r#"
    CREATE TABLE exhaustion (
        session_id    TEXT PRIMARY KEY,
        policy        TEXT NOT NULL,
        fallback      TEXT,
        provider      TEXT,
        model         TEXT,
        status        INTEGER,
        reason        TEXT,
        reset_ms      INTEGER,
        next_wake_ms  INTEGER,
        decided_ms    INTEGER,
        boundary_seq  INTEGER,
        outcome       TEXT,
        note          TEXT,
        continued_by  TEXT,
        updated_ms    INTEGER NOT NULL
    );
    CREATE INDEX exhaustion_outcome ON exhaustion(outcome);
    "#,
    // 57: pipelines an agent started, followed until they finish. A row is the
    // subscription: who started it (a session, or an external lane on its
    // channel), which pipeline, and what the node saw of it last. Node-local:
    // the node that brokered the call is the one holding the credential.
    r#"
    CREATE TABLE pipeline_follow (
        id           TEXT PRIMARY KEY,
        node_id      TEXT NOT NULL,
        channel      TEXT NOT NULL,
        session_id   TEXT,
        lane         TEXT,
        provider     TEXT NOT NULL,
        project      TEXT NOT NULL,
        pipeline_id  INTEGER NOT NULL,
        started_by   TEXT NOT NULL,
        web_url      TEXT,
        snapshot     TEXT,
        done         INTEGER NOT NULL DEFAULT 0,
        created_ms   INTEGER NOT NULL,
        changed_ms   INTEGER NOT NULL
    );
    CREATE INDEX pipeline_follow_open ON pipeline_follow(node_id, done);
    "#,
    // 58: what the operator has written on a review and not yet sent — the
    // reason, the edited prose — held by the node so it survives a reload, a
    // reconnect and a change of device. `version` is the compare-and-set two
    // devices write against; `revision_id` is what it was written against.
    r#"
    CREATE TABLE review_draft (
        review_id   TEXT PRIMARY KEY,
        revision_id TEXT,
        body_json   TEXT NOT NULL,
        version     INTEGER NOT NULL,
        updated_ms  INTEGER NOT NULL
    );
    "#,
    // 59: what the operator sent a session while its turn was running. Held
    // until it reaches the agent, in a node tool's result or as the next
    // prompt; `delivered_ms` is set once, by whichever gets there first.
    r#"
    CREATE TABLE queued_prompt (
        id            TEXT PRIMARY KEY,
        session_id    TEXT NOT NULL,
        text          TEXT NOT NULL,
        created_ms    INTEGER NOT NULL,
        delivered_ms  INTEGER,
        delivered_via TEXT
    );
    CREATE INDEX queued_prompt_pending ON queued_prompt(session_id, delivered_ms);
    "#,
    // 60: why a device's last push did not land, as the push service said it,
    // so Settings can show a refusal instead of a bare count. And the items a
    // push service has accepted a push about, so a restart announces what
    // never got through and stays quiet about what did. Node-local, like the
    // devices themselves.
    r#"
    ALTER TABLE push_subscription ADD COLUMN last_error TEXT;
    ALTER TABLE push_subscription ADD COLUMN last_error_ms INTEGER;
    CREATE TABLE push_announced (
        tag          TEXT PRIMARY KEY,
        announced_ms INTEGER NOT NULL
    );
    "#,
    // 61: every write of node.toml, by whom, and what it changed. The hashes
    // are of the file's bytes before and after; `changes_json` names each
    // key with its old and new value, a secret's values redacted. `state` is
    // `pending` from just before the file is replaced until just after, then
    // `landed`; a start settles a pending row as `landed` or `lost`.
    r#"
    CREATE TABLE config_audit (
        id           TEXT PRIMARY KEY,
        at_ms        INTEGER NOT NULL,
        actor        TEXT NOT NULL,
        old_hash     TEXT NOT NULL,
        new_hash     TEXT NOT NULL,
        changes_json TEXT NOT NULL,
        state        TEXT NOT NULL DEFAULT 'pending'
    );
    CREATE INDEX config_audit_at ON config_audit(at_ms);
    "#,
    // 62: passkeys, which confirm an admin action made from off the node's
    // machine (`http::passkey`). Node-local, and never in
    // `tracon_sync::TABLES`: a passkey is enrolled with one node's relying
    // party and confirms actions on that node only.
    //
    // `auth_session.paired_ms` is when a client exchanged the operator token
    // for its cookie, so a freshly paired phone may enroll the first passkey
    // within a short window. A row from before this has none and no window.
    //
    // `webauthn_credential.passkey` is the verifier's own record of the
    // credential (its public key, counter and flags), as JSON; the columns
    // beside it repeat what the interface lists. `webauthn_challenge` is one
    // ceremony in flight: single use, short-lived, bound to the cookie
    // session that asked for it and, for an assertion, to the one operation
    // it confirms. A finished assertion leaves a step-up proof on its row,
    // stored as a hash, single use too.
    r#"
    ALTER TABLE auth_session ADD COLUMN paired_ms INTEGER;
    CREATE TABLE webauthn_credential (
        id              TEXT PRIMARY KEY,
        passkey         TEXT NOT NULL,
        sign_count      INTEGER NOT NULL DEFAULT 0,
        backup_eligible INTEGER NOT NULL DEFAULT 0,
        backup_state    INTEGER NOT NULL DEFAULT 0,
        transports      TEXT,
        label           TEXT NOT NULL,
        created_ms      INTEGER NOT NULL,
        last_used_ms    INTEGER
    );
    CREATE TABLE webauthn_challenge (
        id               TEXT PRIMARY KEY,
        purpose          TEXT NOT NULL CHECK (purpose IN ('register', 'assert')),
        op_hash          TEXT,
        session_hash     TEXT NOT NULL,
        granted_by       TEXT,
        label            TEXT,
        state            TEXT NOT NULL,
        created_ms       INTEGER NOT NULL,
        expires_ms       INTEGER NOT NULL,
        used_ms          INTEGER,
        proof_hash       TEXT UNIQUE,
        proof_expires_ms INTEGER,
        proof_used_ms    INTEGER
    );
    CREATE INDEX webauthn_challenge_expiry ON webauthn_challenge(expires_ms);
    "#,
    // 63: device approval (`http::device`), for a window that cannot make a
    // passkey (the desktop app against a remote node): it asks, a signed-in
    // browser approves with one, and the window polls for the outcome.
    // Node-local, like the passkeys it leans on.
    //
    // `auth_session.delegated_from` names what approved a session made this
    // way (`local`, or the approving session's short ID); such a session has
    // no `paired_ms`, so no window to enroll a first passkey.
    //
    // `webauthn_challenge.action` and `.summary` keep what an assertion was
    // opened for, in the node's words, so a device approval made from the
    // challenge shows the operator the same line the prompt would have.
    //
    // `device_approval` is one request: the hash of the secret the window
    // polls with (never the secret), the short code both screens show, who
    // asked, and for a step-up the operation and the session it is bound
    // to. `code_misses` counts wrong codes typed by an approving browser;
    // the third denies the request. Rows stay a day after they are decided
    // or expire, as the record of what was approved by whom.
    r#"
    ALTER TABLE auth_session ADD COLUMN delegated_from TEXT;
    ALTER TABLE webauthn_challenge ADD COLUMN action TEXT;
    ALTER TABLE webauthn_challenge ADD COLUMN summary TEXT;
    CREATE TABLE device_approval (
        id                TEXT PRIMARY KEY,
        kind              TEXT NOT NULL CHECK (kind IN ('sign-in', 'step-up')),
        device_code_hash  TEXT NOT NULL UNIQUE,
        user_code         TEXT NOT NULL,
        requester_session TEXT,
        requester_agent   TEXT,
        requester_addr    TEXT,
        op_hash           TEXT,
        action            TEXT,
        summary           TEXT,
        status            TEXT NOT NULL DEFAULT 'pending'
                          CHECK (status IN ('pending', 'approved', 'denied', 'consumed', 'revoked')),
        approver          TEXT,
        issued            TEXT,
        code_misses       INTEGER NOT NULL DEFAULT 0,
        created_ms        INTEGER NOT NULL,
        expires_ms        INTEGER NOT NULL,
        interval_ms       INTEGER NOT NULL,
        last_poll_ms      INTEGER,
        decided_ms        INTEGER,
        consumed_ms       INTEGER,
        CHECK (kind = 'sign-in' OR (requester_session IS NOT NULL AND op_hash IS NOT NULL))
    );
    CREATE INDEX device_approval_created ON device_approval(created_ms);
    "#,
    // 64: `[[repo]]` recipes channel co-members offered this node, staged for
    // its operator. `repo` is the forge identity the recipe names and
    // `recipe_json` the recipe as received (never an image, a digest or a
    // credential). `state` is `pending`, then `accepted`, `declined`,
    // `superseded` (a newer offer from the same sender for the same
    // repository arrived) or `expired`. Node-local: an offer is to this node.
    r#"
    CREATE TABLE repo_recipe_offer (
        id           TEXT PRIMARY KEY,
        sender_node  TEXT NOT NULL,
        channel      TEXT NOT NULL,
        repo         TEXT NOT NULL,
        recipe_json  TEXT NOT NULL,
        note         TEXT,
        received_ms  INTEGER NOT NULL,
        expires_ms   INTEGER NOT NULL,
        state        TEXT NOT NULL DEFAULT 'pending',
        decided_ms   INTEGER,
        decided_path TEXT
    );
    CREATE INDEX repo_recipe_offer_sender ON repo_recipe_offer(sender_node, repo, state);
    CREATE INDEX repo_recipe_offer_received ON repo_recipe_offer(received_ms);
    -- A `[[repo]]` entry that keeps lending its credentials to a preparation
    -- a peer's accepted recipe changed: the node builds and warms nothing
    -- for it until the operator starts that build. `lending_hash` is of what
    -- the credentials would be lent to; an entry the operator has edited
    -- since no longer matches it and is not held.
    CREATE TABLE repo_credential_hold (
        path         TEXT PRIMARY KEY,
        offer_id     TEXT NOT NULL,
        sender_node  TEXT NOT NULL,
        repo         TEXT NOT NULL,
        credentials  TEXT NOT NULL,
        lending_hash TEXT NOT NULL,
        created_ms   INTEGER NOT NULL
    );
    "#,
    // 65: admin statements a peer spent here (`mesh::admin`): a peer this
    // node's `[mesh] admin_peers` names sends, with a config edit or a
    // provider sign-in, a statement its operator confirmed with a passkey,
    // and each is run once. A row is kept until its statement lapses, which
    // is all a replay needs. Node-local, never synced.
    r#"
    CREATE TABLE mesh_admin_statement (
        nonce      TEXT PRIMARY KEY,
        issuer     TEXT NOT NULL,
        op_hash    TEXT NOT NULL,
        spent_ms   INTEGER NOT NULL,
        expires_ms INTEGER NOT NULL
    );
    CREATE INDEX mesh_admin_statement_expires ON mesh_admin_statement(expires_ms);
    "#,
    // 66: why a review has no reviewer. A binding is only one of the reasons
    // none started; the review screen says the one that applied.
    r#"
    ALTER TABLE review ADD COLUMN review_session_reason TEXT;
    "#,
    // 67: what a review session found when it exercised the candidate
    // against one criterion (`review_finding`). A session's account, always
    // `inferred`, with the shown work it rests on; never a verdict on the
    // criterion, which stays the operator's alone in `criterion_judgement`.
    // Append-only, and node-local like the checks and shown work it cites.
    // Beside it, the revision each review session was started for.
    r#"
    CREATE TABLE review_finding (
        id             TEXT PRIMARY KEY,
        channel        TEXT NOT NULL,
        review_id      TEXT NOT NULL,
        candidate_id   TEXT NOT NULL,
        revision_id    TEXT,
        work_item_id   TEXT NOT NULL,
        brief_slug     TEXT NOT NULL,
        criterion_key  TEXT NOT NULL,
        criterion_text TEXT NOT NULL,
        outcome        TEXT NOT NULL CHECK (outcome IN ('supported','contradicted','not_shown')),
        note           TEXT NOT NULL,
        evidence_json  TEXT NOT NULL,
        provenance     TEXT NOT NULL CHECK (provenance = 'inferred'),
        session_id     TEXT NOT NULL,
        model          TEXT,
        created_ms     INTEGER NOT NULL
    );
    CREATE INDEX review_finding_candidate
        ON review_finding(work_item_id, candidate_id, created_ms DESC);
    CREATE INDEX review_finding_review ON review_finding(review_id, created_ms);
    -- The revision each review session was started for. A resubmission does
    -- not stop the earlier reviewer, so what it shows and finds stays bound
    -- to the candidate it exercised, not to whatever the review holds now.
    CREATE TABLE review_session_revision (
        session_id  TEXT PRIMARY KEY,
        review_id   TEXT NOT NULL,
        revision_id TEXT NOT NULL,
        created_ms  INTEGER NOT NULL
    );
    "#,
    // 68: a rollout target can be superseded by a newer rollout, after which
    // the signer never pushes its older bundle again. SQLite cannot alter a
    // CHECK, so the table is rebuilt with every row it held. Nothing
    // references it, so the copy-and-rename needs no foreign-key pause.
    r#"
    CREATE TABLE policy_rollout_target_next (
        rollout_id      TEXT NOT NULL REFERENCES policy_rollout(id) ON DELETE CASCADE,
        node_id         TEXT NOT NULL,
        status          TEXT NOT NULL CHECK(status IN ('pending','sent','offline','applied','rejected','superseded')),
        detail          TEXT,
        attempts        INTEGER NOT NULL DEFAULT 0,
        last_sent_ms    INTEGER,
        acknowledged_ms INTEGER,
        PRIMARY KEY (rollout_id, node_id)
    );
    INSERT INTO policy_rollout_target_next
        (rollout_id, node_id, status, detail, attempts, last_sent_ms, acknowledged_ms)
        SELECT rollout_id, node_id, status, detail, attempts, last_sent_ms, acknowledged_ms
        FROM policy_rollout_target;
    DROP TABLE policy_rollout_target;
    ALTER TABLE policy_rollout_target_next RENAME TO policy_rollout_target;
    CREATE INDEX policy_rollout_target_status ON policy_rollout_target(rollout_id, status);
    CREATE INDEX policy_rollout_target_node ON policy_rollout_target(node_id, status);
    "#,
    // 69: an approval card a peer mirrored here with no session behind it
    // (an external harness's) is held as a request like any other, so the
    // session becomes optional, and the request keeps the channel it was
    // mirrored on: a card on a session takes its channel from the session,
    // and one without has nothing else to say which channel's list closes
    // it. SQLite cannot drop a NOT NULL, so the table is rebuilt with every
    // row it held. Nothing references it.
    r#"
    CREATE TABLE permission_request_next (
        id               TEXT PRIMARY KEY,
        session_id       TEXT REFERENCES session(id),
        node_id          TEXT NOT NULL,
        rpc_id           INTEGER NOT NULL,
        tool_call_id     TEXT,
        title            TEXT NOT NULL,
        kind             TEXT,
        raw_input        TEXT,
        options          TEXT NOT NULL,
        state            TEXT NOT NULL,
        answer_option_id TEXT,
        created_ms       INTEGER NOT NULL,
        created_mono_ms  INTEGER NOT NULL,
        resolved_mono_ms INTEGER,
        expires_ms       INTEGER NOT NULL,
        channel          TEXT
    );
    INSERT INTO permission_request_next
        (id, session_id, node_id, rpc_id, tool_call_id, title, kind, raw_input, options, state,
         answer_option_id, created_ms, created_mono_ms, resolved_mono_ms, expires_ms)
        SELECT id, session_id, node_id, rpc_id, tool_call_id, title, kind, raw_input, options,
               state, answer_option_id, created_ms, created_mono_ms, resolved_mono_ms, expires_ms
        FROM permission_request;
    DROP TABLE permission_request;
    ALTER TABLE permission_request_next RENAME TO permission_request;
    CREATE INDEX perm_open ON permission_request(state, created_ms);
    "#,
    // 70: a harness that reports each upstream request's usage is matched to
    // the gateway request by request, by the provider's response id, rather
    // than only turn against turn. `model_usage.turn` is stamped when the
    // stream finishes, so a request can land on the next turn; the id is what
    // ties it back. `requests_matched` and `requests_unmatched` stay NULL for a
    // turn whose harness reported nothing per request.
    r#"
    ALTER TABLE model_usage ADD COLUMN request_id TEXT;
    CREATE INDEX model_usage_request ON model_usage(session_id, request_id);
    CREATE TABLE harness_request_usage (
        session_id        TEXT NOT NULL,
        turn              INTEGER NOT NULL,
        request_id        TEXT,
        input_tokens      INTEGER NOT NULL,
        output_tokens     INTEGER NOT NULL,
        cache_read_tokens INTEGER NOT NULL DEFAULT 0,
        at_ms             INTEGER NOT NULL
    );
    CREATE INDEX harness_request_usage_turn ON harness_request_usage(session_id, turn);
    ALTER TABLE turn_usage ADD COLUMN requests_matched INTEGER;
    ALTER TABLE turn_usage ADD COLUMN requests_unmatched INTEGER;
    "#,
    // 71: credentials removed here that peers are owed a revoke for, which
    // peers have confirmed theirs and what each did with its copy. Delivered
    // as policy rollouts are, but abandoned after a bounded number of sends.
    r#"
    CREATE TABLE credential_revoke (
        id            TEXT PRIMARY KEY,
        name          TEXT NOT NULL,
        grant_id      TEXT,
        grant_version INTEGER NOT NULL DEFAULT 0,
        created_ms    INTEGER NOT NULL
    );
    CREATE TABLE credential_revoke_target (
        revoke_id       TEXT NOT NULL REFERENCES credential_revoke(id) ON DELETE CASCADE,
        node_id         TEXT NOT NULL,
        status          TEXT NOT NULL CHECK(status IN ('pending','sent','offline','confirmed','abandoned')),
        outcome         TEXT CHECK(outcome IN ('dropped','kept','not_held','unknown')),
        detail          TEXT,
        attempts        INTEGER NOT NULL DEFAULT 0,
        last_sent_ms    INTEGER,
        acknowledged_ms INTEGER,
        PRIMARY KEY (revoke_id, node_id)
    );
    CREATE INDEX credential_revoke_target_node ON credential_revoke_target(node_id, status);
    "#,
    // 72: what a subscription provider said about its own limits on each
    // gateway call (a ChatGPT/Codex plan's usage windows and credits), beside
    // the `model_usage` row of that call. `raw_json` keeps the call's
    // limit-shaped `x-codex-*` headers as they arrived, so a field the
    // provider renames is not lost. The newest snapshot of the plan's own
    // limit is read on its own index, so a read never sorts the window.
    r#"
    CREATE TABLE provider_limit_snapshot (
        id                       INTEGER PRIMARY KEY AUTOINCREMENT,
        usage_id                 INTEGER REFERENCES model_usage(id),
        channel                  TEXT NOT NULL,
        provider                 TEXT NOT NULL,
        limit_id                 TEXT NOT NULL,
        at_ms                    INTEGER NOT NULL,
        primary_used_percent     REAL,
        primary_window_minutes   INTEGER,
        primary_resets_at        INTEGER,
        secondary_used_percent   REAL,
        secondary_window_minutes INTEGER,
        secondary_resets_at      INTEGER,
        credits_has              INTEGER,
        credits_unlimited        INTEGER,
        credits_balance          TEXT,
        limit_name               TEXT,
        reached_type             TEXT,
        raw_json                 TEXT NOT NULL
    );
    CREATE INDEX provider_limit_snapshot_channel ON provider_limit_snapshot(channel, provider, at_ms);
    CREATE INDEX provider_limit_snapshot_limit ON provider_limit_snapshot(channel, provider, limit_id, at_ms);
    "#,
    // 73: how a review session came to start: on the submission
    // (`submission`) or by the operator from the review page (`operator`).
    // Null for one started before this was recorded. And the reviewer
    // trigger (`auto` or `manual`) that applied when each revision was
    // submitted, which the channel's binding may since have changed.
    r#"
    ALTER TABLE review_session_revision ADD COLUMN started_by TEXT;
    CREATE TABLE review_revision_trigger (
        revision_id TEXT PRIMARY KEY,
        review_id   TEXT NOT NULL,
        trigger     TEXT NOT NULL
    );
    "#,
    // 74: the repository a workspace no session imported answers to. A review
    // session's workspace is its review's candidate, so nothing in the
    // `workspace://` chain leads back to a repository; the node records the
    // review's when it builds the workspace, and the session gets that
    // repository's image and environment from it. `repo` is NULL for a review
    // tied to none.
    r#"
    CREATE TABLE workspace_origin (
        workspace_id TEXT PRIMARY KEY,
        repo         TEXT,
        created_ms   INTEGER NOT NULL
    );
    "#,
    // 75: why a peer's review failed to publish, as its owner last listed it.
    // Only a mirrored row has it: the owner's publication record never leaves
    // the owner, and this node's own reviews read theirs off that record.
    r#"
    ALTER TABLE review ADD COLUMN publication_failed TEXT;
    "#,
    // 76: when a peer's review held here as `gone` was confirmed gone by its
    // owner. Builds before this one marked a peer's code review gone as soon
    // as the owner's listing left it out, which a decided review also does;
    // a gone copy with this NULL is read again from its owner once, and
    // either restored to what the owner holds or confirmed here.
    r#"
    ALTER TABLE review ADD COLUMN gone_confirmed_ms INTEGER;
    "#,
    // 77: the product brief, its acceptance criteria and a work item's
    // selected context are gone, and with them the operator's judgements on
    // criteria (43), the receipts of what each attempt was given (42), and a
    // reviewer's findings against criteria (67). None of them replicated.
    r#"
    DROP TABLE IF EXISTS criterion_judgement;
    DROP TABLE IF EXISTS context_receipt;
    DROP TABLE IF EXISTS review_finding;
    "#,
    // 78: each sandbox an elastic provider (DigitalOcean) ran for this node,
    // from create to destroy, with the hourly price its size had when it was
    // made: what infrastructure cost beside what inference cost. A row with
    // no `ended_ms` is still running. `session_id` is NULL for a run that
    // was not a session's (a check, a preparation).
    r#"
    CREATE TABLE sandbox_usage (
        sandbox_id         TEXT PRIMARY KEY,
        provider           TEXT NOT NULL,
        name               TEXT,
        kind               TEXT NOT NULL,
        session_id         TEXT,
        channel            TEXT,
        size               TEXT,
        price_per_hour_usd REAL,
        started_ms         INTEGER NOT NULL,
        ended_ms           INTEGER,
        end_reason         TEXT
    );
    CREATE INDEX sandbox_usage_started ON sandbox_usage(started_ms);
    CREATE INDEX sandbox_usage_open ON sandbox_usage(provider, ended_ms);
    CREATE INDEX sandbox_usage_session ON sandbox_usage(session_id);
    "#,
    // 79: plugins this node installed (`crate::plugin`). The active build's
    // version, archive digest, tree digest and manifest, NULL until its
    // first install is approved; the build before it, kept for rollback;
    // and one waiting on its install card, as JSON. Per node: never
    // replicated.
    r#"
    CREATE TABLE plugin (
        name        TEXT PRIMARY KEY,
        repo        TEXT NOT NULL,
        version     TEXT,
        digest      TEXT,
        tree_digest TEXT,
        manifest    TEXT,
        state       TEXT NOT NULL,
        previous    TEXT,
        pending     TEXT,
        updated_ms  INTEGER NOT NULL
    );
    "#,
    // 80: the token of the `tracon/preview` a plugin tool's card last showed
    // (`crate::mcp::Tools::approval_preview`). The node keeps it to sign into
    // the approved dispatch and never sends it to a page.
    r#"
    ALTER TABLE approval ADD COLUMN preview_token TEXT;
    "#,
    // 81: the loopback port a plugin's UI is served on, given the first time
    // it is opened and kept, so its origin stays the same; kept while the
    // plugin is removed with its data, and freed when it is purged.
    r#"
    ALTER TABLE plugin ADD COLUMN ui_port INTEGER;
    CREATE UNIQUE INDEX plugin_ui_port ON plugin(ui_port) WHERE ui_port IS NOT NULL;
    "#,
    // 82: the archive digest of the plugin build a plugin tool's call was
    // asked on. The card shows that build, and an approved call is refused
    // if another build would run it.
    r#"
    ALTER TABLE approval ADD COLUMN plugin_digest TEXT;
    "#,
    // 83: the arguments hash of the call a plugin tool's card last showed a
    // `tracon/preview` of (`crate::mcp::Tools::approval_preview`), NULL when
    // its last preview was refused, failed or not offered. Allow is refused
    // unless it names the call that would run, when the plugin's
    // `[[plugin]]` entry requires a preview.
    r#"
    ALTER TABLE approval ADD COLUMN preview_shown_for TEXT;
    "#,
    // 84: the session a session was forked from (`SessionRow::forked_from`):
    // a new session on a branch of its own from that session's, which
    // carried on. Indexed for a session's forks.
    r#"
    ALTER TABLE session ADD COLUMN forked_from TEXT;
    CREATE INDEX session_forked_from ON session(forked_from);
    "#,
    // 85: the id the caller gave a session's create, so a create retried
    // after an answer that never arrived (a peer's late ack, a proxy's 504)
    // finds the session the first one made instead of making a second. One
    // per owner and channel; NULL for every session made without one.
    r#"
    ALTER TABLE session ADD COLUMN request_id TEXT;
    CREATE UNIQUE INDEX session_request ON session(node_id, channel, request_id)
        WHERE request_id IS NOT NULL;
    "#,
    // 86: the plugin preview a waiting approval's card last showed, as JSON
    // (`previewable`, `summary`, `body`), NULL when its last preview was
    // refused, failed or not offered. Kept, like `preview_token`, once the
    // approval is decided, so its page still shows what was approved.
    r#"
    ALTER TABLE approval ADD COLUMN preview_shown TEXT;
    "#,
    // 87: which step an attempt at a publication is on, since when, and the
    // steps it planned (a JSON array of `review::publish::Step`), for the
    // review page to show them live. A failed attempt keeps the step it
    // stopped at. NULL on every row from before.
    r#"
    ALTER TABLE publication ADD COLUMN step TEXT;
    ALTER TABLE publication ADD COLUMN step_started_ms INTEGER;
    ALTER TABLE publication ADD COLUMN steps_json TEXT;
    "#,
    // 88: whether shown work is a proposal (`show_work` with `proposal`): a
    // layout or flow put to the operator to choose from, not an account of
    // work done. 0 on every row from before.
    r#"
    ALTER TABLE shown_work ADD COLUMN proposal INTEGER NOT NULL DEFAULT 0;
    "#,
    // 89: each repository's persistent volume for a catalogue service
    // (`crate::service_volume`): the volume's name, the repository it was
    // made for and the service whose data it holds, when it was made and
    // when a session last mounted it. Per node: never replicated.
    r#"
    CREATE TABLE service_volume (
        volume     TEXT PRIMARY KEY,
        repo_path  TEXT NOT NULL,
        service    TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        used_ms    INTEGER NOT NULL
    );
    CREATE UNIQUE INDEX service_volume_repo ON service_volume(repo_path, service);
    "#,
    // 90: repository images pushed to a registry, each as a node's signed
    // statement (`proto::image::ImageStatement`) that it built `image` from
    // `recipe_hash` of `repo` for `platform`. This node's own (`channel` is
    // empty) are sent to its channels; a co-member's are as it sent them on
    // `channel`, and taken in place of a build only while it still shares
    // that channel. `statement_json` is the statement whole, verified again
    // whenever it is used. Node-local and never replicated.
    r#"
    CREATE TABLE repo_image_statement (
        signer         TEXT NOT NULL,
        channel        TEXT NOT NULL,
        repo           TEXT NOT NULL,
        recipe_hash    TEXT NOT NULL,
        platform       TEXT NOT NULL,
        statement_json TEXT NOT NULL,
        signed_ms      INTEGER NOT NULL,
        received_ms    INTEGER NOT NULL,
        PRIMARY KEY (signer, channel, repo, recipe_hash, platform)
    );
    CREATE INDEX repo_image_statement_recipe
        ON repo_image_statement(repo, recipe_hash, platform);
    "#,
    // 91: the operator's review threads (`store::review_thread`): each bound
    // to the revision it was written on and, unless general, to a path and a
    // side, and for a line thread to a range of lines whose text is kept in
    // `anchor` (for a file thread, a hash of that file's diff). A thread is
    // never moved: on a later revision whose lines differ it reads outdated.
    // `state` is unresolved, addressed (the agent said so, on
    // `addressed_revision_id`) or resolved. Each thread's comments, the
    // operator's and the agent's, in order. Owned by the node that owns the
    // review: a peer reads and changes them through it, never replicated.
    r#"
    CREATE TABLE review_thread (
        id                    TEXT PRIMARY KEY,
        review_id             TEXT NOT NULL REFERENCES review(id),
        revision_id           TEXT NOT NULL REFERENCES review_revision(id),
        kind                  TEXT NOT NULL,
        path                  TEXT,
        side                  TEXT,
        start_line            INTEGER,
        end_line              INTEGER,
        anchor                TEXT,
        state                 TEXT NOT NULL,
        addressed_revision_id TEXT,
        created_ms            INTEGER NOT NULL,
        updated_ms            INTEGER NOT NULL
    );
    CREATE INDEX review_thread_review ON review_thread(review_id, created_ms);
    CREATE TABLE review_thread_comment (
        id          TEXT PRIMARY KEY,
        thread_id   TEXT NOT NULL REFERENCES review_thread(id),
        author      TEXT NOT NULL,
        body        TEXT NOT NULL,
        revision_id TEXT,
        created_ms  INTEGER NOT NULL
    );
    CREATE INDEX review_thread_comment_thread ON review_thread_comment(thread_id, created_ms);
    "#,
    // 92: what the active plugin build's `tools/list` named at its last
    // start that agreed with its manifest, as JSON (`store::plugins::Listed`),
    // so a later listing offers its tools without starting it. NULL until a
    // start of that build is ready; set NULL whenever another build becomes
    // active or the plugin is removed.
    r#"
    ALTER TABLE plugin ADD COLUMN listed TEXT;
    "#,
    // 93: who a session-less entry in a channel's external log came from
    // (`store::external::CallerKind`): an external harness, the operator API
    // (a plugin's page, under its route) or a plugin's own instance. Only
    // external harnesses are listed as the operator's agents. Rows from
    // before are told apart by their lane's form.
    r#"
    ALTER TABLE external_event ADD COLUMN caller TEXT NOT NULL DEFAULT 'external';
    UPDATE external_event SET caller = 'plugin' WHERE lane LIKE 'plugin:%';
    UPDATE external_event SET caller = 'operator' WHERE lane LIKE '/%';
    "#,
    // 94: drops 90's `repo_image_statement`: repository images are no
    // longer shared through a registry, so nothing signs or reads them.
    r#"
    DROP TABLE IF EXISTS repo_image_statement;
    "#,
    // 95: the reviews a review publishes after (`store::review_dependency`):
    // `after_id` is a review on the same channel, which may be a peer's
    // mirrored here or not yet arrived, so it references nothing. Set by the
    // submitter on the node that owns `review_id`, mirrored with the review
    // row (`mesh::review_events::ReviewMeta::after`), changed only there.
    r#"
    CREATE TABLE review_dependency (
        review_id  TEXT NOT NULL REFERENCES review(id),
        after_id   TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        PRIMARY KEY (review_id, after_id)
    );
    CREATE INDEX review_dependency_after ON review_dependency(after_id);
    "#,
    // 96: the node-local feed `events/subscribe` serves a plugin
    // (`store::plugin_events`): one row per change to a work item a plugin
    // created, local or a peer's, in the order it landed here. `seq` never
    // repeats, so it is the plugin's cursor; rows past a week are pruned, and
    // `plugin_work_event_pruned` remembers the last one dropped so an older
    // cursor reads as expired.
    r#"
    CREATE TABLE plugin_work_event (
        seq     INTEGER PRIMARY KEY AUTOINCREMENT,
        channel TEXT NOT NULL,
        plugin  TEXT NOT NULL,
        item_id TEXT NOT NULL,
        kind    TEXT NOT NULL,
        at_ms   INTEGER NOT NULL
    );
    CREATE INDEX plugin_work_event_plugin ON plugin_work_event(channel, plugin, seq);
    CREATE INDEX plugin_work_event_at ON plugin_work_event(at_ms);
    CREATE TABLE plugin_work_event_pruned (
        id      INTEGER PRIMARY KEY CHECK (id = 1),
        through INTEGER NOT NULL
    );
    "#,
    // 97: the plugin whose node call an approval holds, when a plugin asked
    // for an asked call to be held for the operator (`hold`) rather than
    // refused: approved, the call runs as that plugin, and the plugin reads
    // the outcome with `approval/status`. NULL for every other approval. A
    // column, not the lane, since an external harness names its own lane.
    r#"
    ALTER TABLE approval ADD COLUMN held_for_plugin TEXT;
    "#,
    // 98: where a session executes, beside the node that supervises it
    // (`SessionRow::runs_on`): the runtime placement put it on and that
    // runtime's tier, set when placement resolves and again if the session
    // is placed again. NULL until then, and on rows from before. A node's
    // own row carries the runtimes it offers (`NodeRow::runtimes_json`),
    // advertised in its hello like its models.
    r#"
    ALTER TABLE session ADD COLUMN runs_on TEXT;
    ALTER TABLE session ADD COLUMN runs_on_tier TEXT;
    ALTER TABLE node ADD COLUMN runtimes_json TEXT;
    "#,
    // 99: each provider's model list as it last gave it (`catalogue`), with
    // when it was fetched and why the last fetch failed. Node data: never
    // written to node.toml, never replicated.
    r#"
    CREATE TABLE provider_catalogue (
        provider     TEXT PRIMARY KEY,
        catalogue    TEXT NOT NULL
    );
    "#,
    // 100: schedules, session starts kept on the node that runs them
    // (`store::schedule`): what to start, the rule, what to do when the last
    // run is still going, the pause after failures, and when it fires next.
    // A run per firing, naming the session it started.
    r#"
    CREATE TABLE schedule (
        id             TEXT PRIMARY KEY,
        node_id        TEXT NOT NULL,
        channel        TEXT NOT NULL,
        name           TEXT NOT NULL,
        start_json     TEXT NOT NULL,
        rule_json      TEXT NOT NULL,
        overlap        TEXT NOT NULL DEFAULT 'skip',
        pause_after    INTEGER,
        paused_ms      INTEGER,
        paused_reason  TEXT,
        next_due_ms    INTEGER,
        created_ms     INTEGER NOT NULL,
        updated_ms     INTEGER NOT NULL
    );
    CREATE INDEX schedule_due ON schedule(node_id, next_due_ms);
    CREATE TABLE schedule_run (
        id            TEXT PRIMARY KEY,
        schedule_id   TEXT NOT NULL,
        due_ms        INTEGER NOT NULL,
        fired_ms      INTEGER NOT NULL,
        manual        INTEGER NOT NULL DEFAULT 0,
        session_id    TEXT,
        work_item_id  TEXT,
        outcome       TEXT NOT NULL,
        detail        TEXT,
        ended_ms      INTEGER
    );
    CREATE INDEX schedule_run_schedule ON schedule_run(schedule_id, fired_ms);
    CREATE INDEX schedule_run_session ON schedule_run(session_id);
    "#,
    // 101: each peer's schedules on each channel as it last reported them
    // (`schedules` payload), shown read-only while it is unreachable.
    r#"
    CREATE TABLE peer_schedule (
        node_id         TEXT NOT NULL,
        channel         TEXT NOT NULL,
        schedules_json  TEXT NOT NULL,
        reported_ms     INTEGER NOT NULL,
        PRIMARY KEY (node_id, channel)
    );
    "#,
    // 102: what started each session (`SessionRow::started_by`: operator,
    // schedule, session, follow_up; NULL on older rows, read as the
    // operator), what a session put away waiting on the operator waits on
    // (`held_on`), and a schedule whose runs keep their sandbox while they
    // wait (`keep_sandbox`).
    r#"
    ALTER TABLE session ADD COLUMN started_by TEXT;
    ALTER TABLE session ADD COLUMN held_on TEXT;
    ALTER TABLE schedule ADD COLUMN keep_sandbox INTEGER NOT NULL DEFAULT 0;
    "#,
    // 103: the node following up a failed check on a change it published,
    // by review (`crate::follow::follow_up`): how many times, on which head
    // last, by which session, and whether the operator stopped it.
    r#"
    CREATE TABLE follow_up (
        review_id     TEXT PRIMARY KEY,
        count         INTEGER NOT NULL DEFAULT 0,
        last_sha      TEXT,
        session_id    TEXT,
        last_ms       INTEGER,
        capped_ms     INTEGER,
        stopped_ms    INTEGER
    );
    "#,
    // 104: sessions an agent started with `session_start`
    // (`crate::mcp::sessions`), by the caller that started them, so its
    // limits and its stops are read against its own; and the senders a
    // session's operator muted (`session_message`).
    r#"
    CREATE TABLE session_starter (
        session_id   TEXT PRIMARY KEY,
        channel      TEXT NOT NULL,
        caller       TEXT NOT NULL,
        label        TEXT,
        started_ms   INTEGER NOT NULL
    );
    CREATE INDEX session_starter_caller ON session_starter(channel, caller);
    CREATE TABLE session_mute (
        session_id   TEXT NOT NULL,
        sender       TEXT NOT NULL,
        label        TEXT,
        muted_ms     INTEGER NOT NULL,
        PRIMARY KEY (session_id, sender)
    );
    "#,
    // 105: a coordinator session (`Phase::Coordinator`): the budget its
    // sessions share, and what it was last told of each of them, so it is
    // woken once for each change (`SessionManager::wake_coordinators`).
    r#"
    CREATE TABLE coordinator (
        session_id              TEXT PRIMARY KEY,
        sessions_budget_tokens  INTEGER,
        seen                    TEXT NOT NULL DEFAULT '{}'
    );
    "#,
    // 106: the repositories a session reads beside its own
    // (`NewSession::also_read`), each mounted read-only at `/repos/<name>`,
    // with the commit its copy was made at.
    r#"
    CREATE TABLE session_also_read (
        session_id   TEXT NOT NULL,
        position     INTEGER NOT NULL,
        repository   TEXT NOT NULL,
        reference    TEXT,
        name         TEXT NOT NULL,
        commit_sha   TEXT,
        PRIMARY KEY (session_id, position)
    );
    "#,
    // 107: whether a node holds the operator key (the policy key's private
    // half), as its hello says. NULL is a node that has not said.
    r#"
    ALTER TABLE node ADD COLUMN holds_operator_key INTEGER;
    "#, // 108: repository setups owned by a channel, each signed by the operator
    // key (`crate::repo_records`): the newest per repository, a removal kept
    // as one so it travels too.
    r#"
    CREATE TABLE repo_record (
        repo        TEXT PRIMARY KEY,
        channel     TEXT NOT NULL,
        issued_ms   INTEGER NOT NULL,
        setup_json  TEXT,
        sig_hex     TEXT NOT NULL,
        received_ms INTEGER NOT NULL,
        from_node   TEXT NOT NULL
    );
    CREATE INDEX repo_record_channel ON repo_record(channel);
    "#,
    // 109: `[[repo]]` entries a node's own file holds, or another node sent
    // (`Payload::RepoProposals`), that this node, holding the operator key,
    // has not signed as records: each waits for its operator because
    // something disagrees with it or no channel could be told.
    r#"
    CREATE TABLE repo_proposal (
        node        TEXT NOT NULL,
        repo        TEXT NOT NULL,
        channel     TEXT,
        setup_json  TEXT NOT NULL,
        received_ms INTEGER NOT NULL,
        PRIMARY KEY (node, repo)
    );
    "#,
    // 110: recipe offers are retired: a repository's setup is its channel's
    // signed record (migration 108), which replicates, so nothing is offered
    // node to node, and no entry is held for a peer's changed preparation.
    r#"
    DROP TABLE IF EXISTS repo_recipe_offer;
    DROP TABLE IF EXISTS repo_credential_hold;
    "#,
    // 111: how each node's builds of a channel's repository stand against
    // its current record (`Payload::RepoBuilds`), this node's own included:
    // the newest a node said per repository.
    r#"
    CREATE TABLE repo_build (
        repo      TEXT NOT NULL,
        node      TEXT NOT NULL,
        channel   TEXT NOT NULL,
        issued_ms INTEGER NOT NULL,
        state     TEXT NOT NULL,
        step      TEXT,
        error     TEXT,
        at_ms     INTEGER NOT NULL,
        PRIMARY KEY (repo, node)
    );
    "#,
    // 112: changes to a channel's repository setup made on a node that does
    // not hold the operator key (`Payload::RepoEdits`): on that node, its
    // own, sent until a record settles them; on one that holds the key,
    // each node's newest per repository, waiting for the operator, who
    // signs it or declines it.
    r#"
    CREATE TABLE repo_edit (
        node        TEXT NOT NULL,
        repo        TEXT NOT NULL,
        channel     TEXT,
        setup_json  TEXT,
        made_ms     INTEGER NOT NULL,
        received_ms INTEGER NOT NULL,
        declined_ms INTEGER,
        PRIMARY KEY (node, repo)
    );
    "#,
    // 113: settings owned by a channel, each signed by the operator key
    // (`crate::channel_settings`): the newest per channel and setting, a
    // removal kept as one so it travels too.
    r#"
    CREATE TABLE setting_record (
        channel     TEXT NOT NULL,
        key         TEXT NOT NULL,
        issued_ms   INTEGER NOT NULL,
        value_json  TEXT,
        sig_hex     TEXT NOT NULL,
        received_ms INTEGER NOT NULL,
        from_node   TEXT NOT NULL,
        PRIMARY KEY (channel, key)
    );
    "#,
    // 114: channel settings other nodes held before the channel had a
    // record of them, or that its first record overwrote, kept where the
    // operator key is until the operator picks one
    // (`crate::channel_settings::waiting`).
    r#"
    CREATE TABLE setting_proposal (
        node        TEXT NOT NULL,
        channel     TEXT NOT NULL,
        key         TEXT NOT NULL,
        value_json  TEXT NOT NULL,
        received_ms INTEGER NOT NULL,
        PRIMARY KEY (node, channel, key)
    );
    "#,
    // 115: the nonces of the operator assertions from home this node took
    // (`http::mesh_auth`), each kept until it could no longer verify, so
    // none is taken twice.
    r#"
    CREATE TABLE operator_assertion_spent (
        nonce    TEXT PRIMARY KEY,
        until_ms INTEGER NOT NULL
    );
    "#,
    // 116: a peer's admin command carries the operator's word, spent in
    // `operator_assertion_spent` (#1299); the admin statements a peer's own
    // key signed are gone with `[mesh] admin_peers`.
    r#"
    DROP TABLE IF EXISTS mesh_admin_statement;
    "#,
    // 117: a queued frame that is moot past a time (a command whose sender
    // stopped waiting) carries that time, and the outbox drops it unsent
    // once it has passed (#1412). NULL waits until delivered, as before.
    r#"
    ALTER TABLE mesh_outbox ADD COLUMN expires_ms INTEGER;
    "#,
    // 118: the newest transfer package version a node reads, as its hello
    // says (`transfers::TRANSFER_VERSION_HANDOFF` carries the handoff
    // bundle). NULL is a node that has not said, which reads version 2.
    r#"
    ALTER TABLE node ADD COLUMN transfer_version INTEGER;
    "#,
    // 119: each sign-in's model list (`catalogue`), keyed by the provider and
    // the credential that fetched it, since one provider can hold sign-ins
    // to different accounts, each serving its own channels (#1523). Rows of
    // `provider_catalogue` (99) are attributed to the sign-in that fetched
    // them when the node loads them (`catalogue::load`), then dropped.
    r#"
    CREATE TABLE sign_in_catalogue (
        provider     TEXT NOT NULL,
        credential   TEXT NOT NULL,
        catalogue    TEXT NOT NULL,
        PRIMARY KEY (provider, credential)
    );
    "#,
    // 120: when a waiting session's sandbox was put away (paused, with
    // everything in it kept) rather than released. NULL while it runs, and
    // once it is back or released.
    r#"
    ALTER TABLE session ADD COLUMN sandbox_paused_ms INTEGER;
    "#,
    // 121: the node's tools image (`[sandbox] build`) a build stood on, by
    // digest; empty for one on the stock base. A tools image is kept while a
    // current build names it here.
    r#"
    ALTER TABLE repo_image ADD COLUMN tools_image TEXT NOT NULL DEFAULT '';
    "#,
    // 122: what a session the node paused for the operator waits on (a
    // sign-in, its token budget, the watchdog), as JSON `{source, reason,
    // at_ms, ...}`. NULL while it runs, when the operator paused it, and for
    // an exhaustion pause the node wakes by itself (#1656).
    r#"
    ALTER TABLE session ADD COLUMN paused_for TEXT;
    "#,
    // 123: the plan a plan session wrote (`plan_write`), kept with the
    // session rather than as its work item's document (#1672). A peer's is
    // kept beside its mirrored session. `copy_plan_documents` fills it from
    // the documents earlier plans were.
    r#"
    CREATE TABLE session_plan (
        session_id  TEXT PRIMARY KEY,
        body        TEXT NOT NULL,
        hash        TEXT NOT NULL,
        written_ms  INTEGER NOT NULL
    );
    "#,
    // 124: the vector index has one table per dimension, partitioned by
    // channel (`store::vectors`). It is derived, so the old one is dropped
    // and the background sweep embeds the corpus again (#1670).
    r#"
    DROP TABLE IF EXISTS embedding_vec;
    DELETE FROM embedding;
    "#,
    // 125: the sessions the removed omp and OpenCode harnesses ran are put
    // away read-only, as `tracon session archive-legacy` did by hand
    // (#1685). Nothing of theirs is deleted. One that never ended is ended
    // with why, since its process is long gone and it would read as running
    // for ever; one that had ended keeps what it ended for. Their pending
    // approvals are closed, since nothing can answer them.
    r#"
    UPDATE permission_request
       SET state = 'expired', resolved_mono_ms = 0,
           answer_option_id = 'closed: the harness that asked was retired'
     WHERE state = 'new'
       AND session_id IN (SELECT id FROM session WHERE harness_id IN ('omp', 'opencode'));
    UPDATE session
       SET legacy_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000,
           updated_ms = CAST(strftime('%s', 'now') AS INTEGER) * 1000,
           archived_ms = COALESCE(archived_ms, CAST(strftime('%s', 'now') AS INTEGER) * 1000),
           end_reason = CASE WHEN state IN ('closed', 'killed_budget', 'failed')
                             THEN end_reason ELSE 'harness_retired' END,
           state = CASE WHEN state IN ('closed', 'killed_budget', 'failed')
                        THEN state ELSE 'closed' END
     WHERE harness_id IN ('omp', 'opencode') AND legacy_ms IS NULL;
    "#,
    // 126: the page a session's work came from, when a link named one
    // (#1681). NULL for every other session.
    r#"
    ALTER TABLE session ADD COLUMN origin TEXT;
    "#,
    // 127: the documents pinned to a channel, as operator notes
    // (`pinned_notes::copy_pinned_documents`).
    "",
    // 128: the pages `show_work` stores, out of the document tables
    // (`shown_pages::move_shown_documents`). `node_id` is the node whose agent
    // showed the page: a peer's is kept here once it has been opened.
    r#"
    CREATE TABLE IF NOT EXISTS shown_page (
        id         TEXT PRIMARY KEY,
        node_id    TEXT NOT NULL,
        channel    TEXT NOT NULL,
        slug       TEXT NOT NULL,
        title      TEXT NOT NULL,
        hash       TEXT NOT NULL,
        entry_path TEXT NOT NULL,
        created_ms INTEGER NOT NULL,
        UNIQUE (node_id, channel, slug)
    );
    CREATE TABLE IF NOT EXISTS shown_file (
        page_id      TEXT NOT NULL REFERENCES shown_page(id) ON DELETE CASCADE,
        path         TEXT NOT NULL,
        media_type   TEXT NOT NULL,
        size_bytes   INTEGER NOT NULL,
        content_hash TEXT NOT NULL,
        bytes        BLOB NOT NULL,
        PRIMARY KEY (page_id, path)
    );
    "#,
];

/// Migrations that SQL alone cannot express, run right after the numbered
/// entry's SQL.
type CodeMigration = fn(&Connection) -> rusqlite::Result<()>;

const CODE_MIGRATIONS: &[(usize, CodeMigration)] = &[
    (51, relax_session_columns),
    (123, super::session_plan::copy_plan_documents),
    (127, super::pinned_notes::copy_pinned_documents),
    (128, super::shown_pages::move_shown_documents),
];

/// The columns a session-less caller leaves empty, as each was declared.
const RELAXED: &[(&str, &str, &str)] = &[
    (
        "review",
        "session_id",
        "session_id      TEXT NOT NULL REFERENCES session(id)",
    ),
    ("approval", "session_id", "session_id TEXT NOT NULL"),
    (
        "operator_question",
        "session_id",
        "session_id TEXT NOT NULL",
    ),
    ("operator_issue", "session_id", "session_id TEXT NOT NULL"),
    (
        "candidate",
        "owner_session_id",
        "owner_session_id TEXT NOT NULL",
    ),
    (
        "authority_action",
        "session_id",
        "session_id  TEXT NOT NULL",
    ),
    ("check_run", "session_id", "session_id       TEXT NOT NULL"),
];

/// Drop `NOT NULL` from [`RELAXED`] by editing the stored schema, the
/// procedure SQLite documents for removing a NOT NULL constraint. `review`
/// and `candidate` are referenced by other tables, so the copy-and-rename
/// rebuild would have to run with foreign keys off; this changes nothing on
/// disk but the declaration.
fn relax_session_columns(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.pragma_query_value(None, "schema_version", |r| r.get(0))?;
    conn.pragma_update(None, "writable_schema", true)?;
    let edited = (|| {
        for (table, _, declared) in RELAXED {
            let relaxed = declared.replace(" NOT NULL", "");
            let changed = conn.execute(
                "UPDATE sqlite_schema SET sql = replace(sql, ?1, ?2)
                  WHERE type = 'table' AND name = ?3 AND instr(sql, ?1) > 0",
                rusqlite::params![declared, relaxed, table],
            )?;
            if changed != 1 {
                return Err(migration_failed(format!(
                    "{table}: the declaration to relax was not found"
                )));
            }
        }
        Ok(())
    })();
    conn.pragma_update(None, "writable_schema", false)?;
    edited?;
    conn.pragma_update(None, "schema_version", version + 1)?;
    for (table, column, _) in RELAXED {
        let notnull: bool = conn.query_row(
            &format!("SELECT \"notnull\" FROM pragma_table_info('{table}') WHERE name = ?1"),
            [column],
            |r| r.get(0),
        )?;
        if notnull {
            return Err(migration_failed(format!(
                "{table}.{column} is still NOT NULL"
            )));
        }
    }
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(migration_failed(format!(
            "integrity check after relaxing session columns: {check}"
        )));
    }
    Ok(())
}

fn apply(conn: &Connection, index: usize) -> rusqlite::Result<()> {
    conn.execute_batch(MIGRATIONS[index])?;
    let number = index + 1;
    for (at, run) in CODE_MIGRATIONS {
        if *at == number {
            run(conn)?;
        }
    }
    Ok(())
}

/// The first N migrations, for tests that build a database as an older build
/// left it and then migrate it forward.
#[cfg(test)]
pub(crate) fn migrate_to(conn: &Connection, version: usize) -> rusqlite::Result<()> {
    conn.pragma_update(None, "foreign_keys", true)?;
    for index in 0..version {
        apply(conn, index)?;
    }
    conn.pragma_update(None, "user_version", version as i64)?;
    Ok(())
}

pub fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    for i in 0..MIGRATIONS.len() {
        let target = i as i64 + 1;
        if version < target {
            apply(conn, i)?;
            conn.pragma_update(None, "user_version", target)?;
        }
    }
    // The replicated tables are one schema shared with the hub's replica.
    tracon_sync::schema::install(conn)?;
    Ok(())
}

/// A process can die after recording a run but before its runner returns.
/// Leave the evidence honest on the next open rather than making a stale
/// `running` row look like a pass or a cancellable live process.
///
/// Deliberately not part of `migrate`: every `Store::open` runs migrations
/// (CLI subcommands included), and a CLI opening the same database while the
/// serving node has a check genuinely running must not interrupt it. Call
/// this once, explicitly, from the serving node's own startup path.
pub fn reconcile_interrupted_runs(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE check_run
         SET outcome='interrupted', finished_ms=CAST(strftime('%s','now') AS INTEGER) * 1000,
             metadata_json=json_set(metadata_json, '$.interrupted_by_restart', true)
         WHERE outcome='running'",
        [],
    )?;
    Ok(())
}

fn migration_failed(message: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(message),
    )
}
