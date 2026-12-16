//! The replicated schema, installed behind its own version so the node's
//! migration list and the hub's fresh database both call one function.

use rusqlite::Connection;

/// Ordered, append-only. Each step runs once per database.
const STEPS: &[&str] = &[
    r#"
    CREATE TABLE IF NOT EXISTS hlc (
        id       INTEGER PRIMARY KEY CHECK (id = 1),
        last_ms  INTEGER NOT NULL,
        last_ctr INTEGER NOT NULL
    );
    INSERT OR IGNORE INTO hlc (id, last_ms, last_ctr) VALUES (1, 0, 0);

    CREATE TABLE IF NOT EXISTS change_log (
        site       TEXT    NOT NULL,
        site_seq   INTEGER NOT NULL,
        channel    TEXT    NOT NULL,
        tbl        TEXT    NOT NULL,
        op         TEXT    NOT NULL,
        record_id  TEXT    NOT NULL,
        hlc_ms     INTEGER NOT NULL,
        hlc_ctr    INTEGER NOT NULL,
        row_json   TEXT,
        applied    INTEGER NOT NULL,
        created_ms INTEGER NOT NULL,
        PRIMARY KEY (site, site_seq)
    );
    CREATE INDEX IF NOT EXISTS change_log_channel ON change_log(channel, site, site_seq);

    CREATE TABLE IF NOT EXISTS document (
        id         TEXT PRIMARY KEY,
        channel    TEXT NOT NULL,
        slug       TEXT NOT NULL,
        kind       TEXT NOT NULL DEFAULT 'other',
        title      TEXT NOT NULL DEFAULT '',
        body       TEXT NOT NULL DEFAULT '',
        hash       TEXT NOT NULL DEFAULT '',
        site       TEXT NOT NULL,
        site_seq   INTEGER NOT NULL,
        hlc_ms     INTEGER NOT NULL,
        hlc_ctr    INTEGER NOT NULL DEFAULT 0,
        deleted    INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL,
        updated_ms INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS document_slug ON document(channel, slug);

    CREATE TABLE IF NOT EXISTS memory (
        id             TEXT PRIMARY KEY,
        channel        TEXT NOT NULL,
        scope          TEXT NOT NULL DEFAULT 'global',
        scope_ref      TEXT,
        kind           TEXT NOT NULL,
        body           TEXT NOT NULL DEFAULT '',
        source_session TEXT,
        source_node    TEXT,
        confidence     REAL NOT NULL DEFAULT 1.0,
        state          TEXT NOT NULL DEFAULT 'active',
        site           TEXT NOT NULL,
        site_seq       INTEGER NOT NULL,
        hlc_ms         INTEGER NOT NULL,
        hlc_ctr        INTEGER NOT NULL DEFAULT 0,
        deleted        INTEGER NOT NULL DEFAULT 0,
        created_ms     INTEGER NOT NULL,
        updated_ms     INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS memory_channel ON memory(channel, state, kind);

    CREATE TABLE IF NOT EXISTS promotion (
        id            TEXT PRIMARY KEY,
        channel       TEXT NOT NULL,
        items_json    TEXT NOT NULL DEFAULT '[]',
        state         TEXT NOT NULL DEFAULT 'open',
        verdicts_json TEXT,
        decided_by    TEXT,
        decided_ms    INTEGER,
        site          TEXT NOT NULL,
        site_seq      INTEGER NOT NULL,
        hlc_ms        INTEGER NOT NULL,
        hlc_ctr       INTEGER NOT NULL DEFAULT 0,
        deleted       INTEGER NOT NULL DEFAULT 0,
        created_ms    INTEGER NOT NULL
    );

    CREATE VIRTUAL TABLE IF NOT EXISTS document_fts USING fts5(
        title, body, content='document', content_rowid='rowid', tokenize='porter unicode61'
    );
    CREATE TRIGGER IF NOT EXISTS document_ai AFTER INSERT ON document BEGIN
        INSERT INTO document_fts(rowid, title, body) VALUES (new.rowid, new.title, new.body);
    END;
    CREATE TRIGGER IF NOT EXISTS document_ad AFTER DELETE ON document BEGIN
        INSERT INTO document_fts(document_fts, rowid, title, body) VALUES ('delete', old.rowid, old.title, old.body);
    END;
    CREATE TRIGGER IF NOT EXISTS document_au AFTER UPDATE ON document BEGIN
        INSERT INTO document_fts(document_fts, rowid, title, body) VALUES ('delete', old.rowid, old.title, old.body);
        INSERT INTO document_fts(rowid, title, body) VALUES (new.rowid, new.title, new.body);
    END;

    CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
        body, content='memory', content_rowid='rowid', tokenize='porter unicode61'
    );
    CREATE TRIGGER IF NOT EXISTS memory_ai AFTER INSERT ON memory BEGIN
        INSERT INTO memory_fts(rowid, body) VALUES (new.rowid, new.body);
    END;
    CREATE TRIGGER IF NOT EXISTS memory_ad AFTER DELETE ON memory BEGIN
        INSERT INTO memory_fts(memory_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
    END;
    CREATE TRIGGER IF NOT EXISTS memory_au AFTER UPDATE ON memory BEGIN
        INSERT INTO memory_fts(memory_fts, rowid, body) VALUES ('delete', old.rowid, old.body);
        INSERT INTO memory_fts(rowid, body) VALUES (new.rowid, new.body);
    END;
    "#,
    // Step 2 (Phase 5): the work ledger. Readiness is derived from deps and
    // state at query time, never stored, so a replica needs nothing beyond
    // the rows to agree on the ready list.
    r#"
    CREATE TABLE IF NOT EXISTS work_item (
        id                    TEXT PRIMARY KEY,
        channel               TEXT NOT NULL,
        project_id            TEXT,
        title                 TEXT NOT NULL DEFAULT '',
        body                  TEXT NOT NULL DEFAULT '',
        state                 TEXT NOT NULL DEFAULT 'open',
        priority              INTEGER NOT NULL DEFAULT 0,
        deps_json             TEXT NOT NULL DEFAULT '[]',
        discovered_from       TEXT,
        discovered_by_session TEXT,
        phase_plan_slug       TEXT,
        closed_by_session     TEXT,
        site                  TEXT NOT NULL,
        site_seq              INTEGER NOT NULL,
        hlc_ms                INTEGER NOT NULL,
        hlc_ctr               INTEGER NOT NULL DEFAULT 0,
        deleted               INTEGER NOT NULL DEFAULT 0,
        created_ms            INTEGER NOT NULL,
        updated_ms            INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS work_item_channel ON work_item(channel, state);
    "#,
    // Step 3: an archived document is kept, and read by slug, but left out of
    // listings and search unless asked for. It replicates like any column: a
    // peer that predates it ignores the field, and a row from one leaves this
    // flag as it was.
    r#"
    ALTER TABLE document ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
    "#,
    // Step 4: HTML document generations retain their exact files as immutable,
    // chunked records. Defaults keep tombstones from newer peers insertable.
    r#"
    ALTER TABLE document ADD COLUMN format TEXT NOT NULL DEFAULT 'markdown';
    ALTER TABLE document ADD COLUMN entry_path TEXT;
    ALTER TABLE document ADD COLUMN source_name TEXT;

    CREATE TABLE IF NOT EXISTS document_bundle_file (
        id            TEXT PRIMARY KEY,
        channel       TEXT NOT NULL DEFAULT '',
        document_id   TEXT NOT NULL DEFAULT '',
        document_hash TEXT NOT NULL DEFAULT '',
        path          TEXT NOT NULL DEFAULT '',
        media_type    TEXT NOT NULL DEFAULT 'application/octet-stream',
        size_bytes    INTEGER NOT NULL DEFAULT 0,
        content_hash  TEXT NOT NULL DEFAULT '',
        chunk_count   INTEGER NOT NULL DEFAULT 0,
        site          TEXT NOT NULL,
        site_seq      INTEGER NOT NULL,
        hlc_ms        INTEGER NOT NULL,
        hlc_ctr       INTEGER NOT NULL DEFAULT 0,
        deleted       INTEGER NOT NULL DEFAULT 0,
        created_ms    INTEGER NOT NULL DEFAULT 0,
        updated_ms    INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS document_bundle_file_generation
        ON document_bundle_file(channel, document_id, document_hash, path);

    CREATE TABLE IF NOT EXISTS document_bundle_chunk (
        id            TEXT PRIMARY KEY,
        channel       TEXT NOT NULL DEFAULT '',
        document_id   TEXT NOT NULL DEFAULT '',
        document_hash TEXT NOT NULL DEFAULT '',
        file_id       TEXT NOT NULL DEFAULT '',
        chunk_ix      INTEGER NOT NULL DEFAULT 0,
        bytes_b64     TEXT NOT NULL DEFAULT '',
        content_hash  TEXT NOT NULL DEFAULT '',
        site          TEXT NOT NULL,
        site_seq      INTEGER NOT NULL,
        hlc_ms        INTEGER NOT NULL,
        hlc_ctr       INTEGER NOT NULL DEFAULT 0,
        deleted       INTEGER NOT NULL DEFAULT 0,
        created_ms    INTEGER NOT NULL DEFAULT 0,
        updated_ms    INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS document_bundle_chunk_file
        ON document_bundle_chunk(channel, document_id, document_hash, file_id, chunk_ix);
    "#,
    // Step 5: the document slug of an item's product brief, when it has one.
    // Null is the ordinary case and stays the ordinary case: a brief extends
    // an item, and an item that never gets one is not incomplete. A peer that
    // predates the column leaves the field out of its rows, so a row from one
    // keeps whatever link this replica already holds rather than clearing it.
    r#"
    ALTER TABLE work_item ADD COLUMN brief_slug TEXT;
    "#,
    // Step 6: a pinned document is included in every session's orientation,
    // in full, with no budget cap. Operator-set only. A peer that predates
    // the column leaves the field out of its rows, so a row from one keeps
    // whatever flag this replica already holds rather than clearing it.
    r#"
    ALTER TABLE document ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;
    "#,
    // Step 7: the lane of the harness outside the boundary that recorded an
    // item, so what an agent added reads apart from what the operator did.
    // Null for every other item. A peer that predates the column leaves the
    // field out of its rows, so a row from one keeps what this replica holds.
    r#"
    ALTER TABLE work_item ADD COLUMN discovered_by_lane TEXT;
    "#,
    // Step 8: the memory a candidate would replace, when an agent retained it
    // as a correction. Null for every other memory. Promoting the candidate
    // retires the one it names; rejecting it leaves that one live. A peer
    // that predates the column leaves the field out of its rows, so a row
    // from one keeps whatever link this replica already holds.
    r#"
    ALTER TABLE memory ADD COLUMN supersedes TEXT;
    CREATE INDEX IF NOT EXISTS memory_supersedes ON memory(supersedes);
    "#,
    // Step 9: the product brief is gone, and with it the link from step 5.
    // Rows are read by column name (`TABLES`), so a peer that predates this
    // still sends `brief_slug` and it is ignored, and a row from here leaves
    // the field out, which a peer that has the column reads as no change.
    r#"
    ALTER TABLE work_item DROP COLUMN brief_slug;
    "#,
    // Step 10: the names the operator gives records, which every node shows.
    // A generated name needs no row, so the table holds only overrides; a
    // revert is a tombstone, so it travels like any other change. A replica
    // that predates the table drops these changes as malformed and keeps
    // applying everything else from the same site.
    r#"
    CREATE TABLE IF NOT EXISTS entity_name (
        id         TEXT PRIMARY KEY,
        channel    TEXT NOT NULL DEFAULT '',
        kind       TEXT NOT NULL DEFAULT '',
        entity_id  TEXT NOT NULL DEFAULT '',
        name       TEXT NOT NULL DEFAULT '',
        site       TEXT NOT NULL,
        site_seq   INTEGER NOT NULL,
        hlc_ms     INTEGER NOT NULL,
        hlc_ctr    INTEGER NOT NULL DEFAULT 0,
        deleted    INTEGER NOT NULL DEFAULT 0,
        created_ms INTEGER NOT NULL DEFAULT 0,
        updated_ms INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX IF NOT EXISTS entity_name_lookup ON entity_name(channel, kind, name COLLATE NOCASE);
    "#,
    // Step 11: how an item ends once its work is published. `acceptance` is
    // `merge` (close when the change merges) or `operator` (stay open after
    // the merge until the operator accepts it); the change columns say what
    // was published, as which candidate, and where it stands; and the
    // acceptance names the candidate it judged, so a new candidate carries
    // none. A peer that predates the columns leaves the fields out of its
    // rows, so a row from one keeps whatever this replica already holds.
    // Since #1585 an item closes when its change merges, always: nothing
    // reads `acceptance` or `accepted_candidate` any more. The columns stay so
    // rows still replicate with older peers, and this replica writes
    // `acceptance` as `merge`.
    r#"
    ALTER TABLE work_item ADD COLUMN acceptance TEXT NOT NULL DEFAULT 'merge';
    ALTER TABLE work_item ADD COLUMN change_url TEXT;
    ALTER TABLE work_item ADD COLUMN change_candidate TEXT;
    ALTER TABLE work_item ADD COLUMN change_state TEXT;
    ALTER TABLE work_item ADD COLUMN accepted_candidate TEXT;
    "#,
    // Step 12: the plugin that created an item through the node's
    // `work/create` method, and the plugin's own opaque reference for it.
    // Null for every item an agent or the operator made. A peer that
    // predates the columns leaves the fields out of its rows, so a row from
    // one keeps whatever this replica already holds.
    r#"
    ALTER TABLE work_item ADD COLUMN origin_plugin TEXT;
    ALTER TABLE work_item ADD COLUMN origin_ref TEXT;
    "#,
];

/// Install or upgrade the replicated schema. Safe to call on every open.
pub fn install(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_schema (id INTEGER PRIMARY KEY CHECK (id = 1), version INTEGER NOT NULL);
         INSERT OR IGNORE INTO sync_schema (id, version) VALUES (1, 0);",
    )?;
    let version: i64 = conn.query_row("SELECT version FROM sync_schema WHERE id = 1", [], |r| {
        r.get(0)
    })?;
    for (i, ddl) in STEPS.iter().enumerate() {
        let target = i as i64 + 1;
        if version < target {
            conn.execute_batch(ddl)?;
            conn.execute("UPDATE sync_schema SET version = ?1 WHERE id = 1", [target])?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_is_idempotent_and_fts_answers() {
        let conn = Connection::open_in_memory().unwrap();
        install(&conn).unwrap();
        install(&conn).unwrap();
        conn.execute(
            "INSERT INTO document (id, channel, slug, title, body, site, site_seq, hlc_ms, created_ms, updated_ms)
             VALUES ('d', 'personal', 'guide-x', 'Test command', 'run just test', 's', 1, 1, 1, 1)",
            [],
        )
        .unwrap();
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM document_fts WHERE document_fts MATCH 'tests'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1, "porter stemming finds 'test' from 'tests'");
        conn.execute(
            "UPDATE document SET body = 'nothing here' WHERE id = 'd'",
            [],
        )
        .unwrap();
        let hits: i64 = conn
            .query_row(
                "SELECT count(*) FROM document_fts WHERE document_fts MATCH 'just'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(hits, 0, "the update trigger replaced the indexed text");
        let archived: i64 = conn
            .query_row("SELECT archived FROM document WHERE id = 'd'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(archived, 0, "a document is live until archived");
    }
}
