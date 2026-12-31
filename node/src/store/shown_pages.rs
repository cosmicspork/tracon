//! The pages and files `show_work` stores: the bundle beside a `shown_work`
//! row, kept whole and never changed. They are the node's own and do not
//! replicate. A page a peer's agent showed is read from that peer when it is
//! opened here, and kept under the peer's id (`node_id`), so a peer can never
//! stand in for a page another node showed.

use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use super::{now_ms, Result, Store, StoreError};
use crate::corpus::html::{
    content_hash, media_type, validate_bundle, HtmlBundleError, HtmlFile, ValidatedHtmlBundle,
};
use crate::mcp::docs::{has_prefix, SHOWN};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShownPage {
    pub id: String,
    /// The node whose agent showed it.
    pub node_id: String,
    pub channel: String,
    pub slug: String,
    pub title: String,
    pub hash: String,
    pub entry_path: String,
    pub created_ms: i64,
}

impl ShownPage {
    fn from_row(row: &Row) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get("id")?,
            node_id: row.get("node_id")?,
            channel: row.get("channel")?,
            slug: row.get("slug")?,
            title: row.get("title")?,
            hash: row.get("hash")?,
            entry_path: row.get("entry_path")?,
            created_ms: row.get("created_ms")?,
        })
    }
}

/// One file of a page, without its bytes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShownPageFile {
    pub path: String,
    pub media_type: String,
    pub size_bytes: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum ShownPageError {
    #[error(transparent)]
    Bundle(#[from] HtmlBundleError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl Store {
    /// Validate and store what an agent on `node_id` showed as `slug`. A slug
    /// is written once: the same one again is refused.
    pub fn insert_shown_page(
        &self,
        node_id: &str,
        channel: &str,
        slug: &str,
        entry_path: &str,
        files: Vec<HtmlFile>,
    ) -> std::result::Result<ShownPage, ShownPageError> {
        let bundle = validate_bundle(slug, entry_path, files)?;
        let page = ShownPage {
            id: uuid::Uuid::now_v7().to_string(),
            node_id: node_id.to_string(),
            channel: channel.to_string(),
            slug: slug.to_string(),
            title: bundle.title.clone(),
            hash: bundle.hash.clone(),
            entry_path: bundle.entry_path.clone(),
            created_ms: now_ms(),
        };
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction().map_err(StoreError::from)?;
        insert(&tx, &page, &bundle).map_err(StoreError::from)?;
        tx.commit().map_err(StoreError::from)?;
        Ok(page)
    }

    pub fn shown_page(
        &self,
        node_id: &str,
        channel: &str,
        slug: &str,
    ) -> Result<Option<ShownPage>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM shown_page WHERE node_id = ?1 AND channel = ?2 AND slug = ?3",
                params![node_id, channel, slug],
                ShownPage::from_row,
            )
            .optional()?)
    }

    pub fn shown_page_by_id(&self, id: &str) -> Result<Option<ShownPage>> {
        let conn = self.conn.lock().unwrap();
        Ok(conn
            .query_row(
                "SELECT * FROM shown_page WHERE id = ?1",
                [id],
                ShownPage::from_row,
            )
            .optional()?)
    }

    /// The page's files, by path.
    pub fn shown_page_files(&self, page_id: &str) -> Result<Vec<ShownPageFile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT path, media_type, size_bytes FROM shown_file WHERE page_id = ?1 ORDER BY path",
        )?;
        let files = stmt
            .query_map([page_id], |row| {
                Ok(ShownPageFile {
                    path: row.get(0)?,
                    media_type: row.get(1)?,
                    size_bytes: row.get(2)?,
                })
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(files)
    }

    /// One file's media type and bytes; `None` when the page has no such
    /// file, or it no longer reads as it was stored.
    pub fn shown_page_file(&self, page_id: &str, path: &str) -> Result<Option<(String, Vec<u8>)>> {
        let conn = self.conn.lock().unwrap();
        let file: Option<(String, String, Vec<u8>)> = conn
            .query_row(
                "SELECT media_type, content_hash, bytes FROM shown_file
                 WHERE page_id = ?1 AND path = ?2",
                [page_id, path],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        Ok(file
            .filter(|(_, hash, bytes)| content_hash(bytes) == *hash)
            .map(|(media_type, _, bytes)| (media_type, bytes)))
    }
}

fn insert(
    conn: &Connection,
    page: &ShownPage,
    bundle: &ValidatedHtmlBundle,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO shown_page (id, node_id, channel, slug, title, hash, entry_path, created_ms)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            page.id,
            page.node_id,
            page.channel,
            page.slug,
            page.title,
            page.hash,
            page.entry_path,
            page.created_ms,
        ],
    )?;
    let mut stmt = conn.prepare(
        "INSERT INTO shown_file (page_id, path, media_type, size_bytes, content_hash, bytes)
         VALUES (?1,?2,?3,?4,?5,?6)",
    )?;
    for file in &bundle.files {
        stmt.execute(params![
            page.id,
            file.path,
            media_type(&file.path, file.path == bundle.entry_path),
            file.bytes.len() as i64,
            content_hash(&file.bytes),
            file.bytes,
        ])?;
    }
    Ok(())
}

/// Migration 128: the pages earlier releases kept as `shown-…` documents move
/// to their own tables, under the id `shown_work` already names. One whose
/// files are not all here (a peer's, part received) stays a stored document.
pub(super) fn move_shown_documents(conn: &Connection) -> rusqlite::Result<()> {
    // The replicated tables are installed after the numbered migrations: a
    // new store has none yet, and one from before HTML documents no pages.
    let has_bundles: bool = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name = 'document_bundle_chunk'",
        [],
        |r| r.get(0),
    )?;
    if !has_bundles {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    let pages = tx
        .prepare(
            "SELECT id, site AS node_id, channel, slug, title, hash, entry_path, created_ms
             FROM document
             WHERE deleted = 0 AND format = 'html' AND entry_path IS NOT NULL
             ORDER BY hlc_ms DESC, hlc_ctr DESC",
        )?
        .query_map([], ShownPage::from_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    tx.execute_batch(
        "CREATE TEMP TABLE moved_record (tbl TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (tbl, id));",
    )?;
    let (mut moved, mut left) = (0, 0);
    for page in pages.iter().filter(|page| has_prefix(&page.slug, SHOWN)) {
        let taken: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM shown_page
                            WHERE node_id = ?1 AND channel = ?2 AND slug = ?3)",
            params![page.node_id, page.channel, page.slug],
            |r| r.get(0),
        )?;
        let bundle = match taken {
            true => None,
            false => stored_bundle(&tx, page)?,
        };
        let Some(bundle) = bundle else {
            left += 1;
            continue;
        };
        insert(&tx, page, &bundle)?;
        tx.execute(
            "INSERT INTO moved_record
             SELECT 'document', ?1
             UNION SELECT 'document_bundle_file', id FROM document_bundle_file WHERE document_id = ?1
             UNION SELECT 'document_bundle_chunk', id FROM document_bundle_chunk WHERE document_id = ?1",
            [&page.id],
        )?;
        for sql in [
            "DELETE FROM document_bundle_chunk WHERE document_id = ?1",
            "DELETE FROM document_bundle_file WHERE document_id = ?1",
            "DELETE FROM document WHERE id = ?1",
        ] {
            tx.execute(sql, [&page.id])?;
        }
        moved += 1;
    }
    // The log held each page a second time. Its entries stay, empty: a site
    // numbers its next change from the last one there.
    tx.execute(
        "UPDATE change_log SET row_json = NULL
         WHERE row_json IS NOT NULL AND (tbl, record_id) IN (SELECT tbl, id FROM moved_record)",
        [],
    )?;
    tx.execute_batch("DROP TABLE moved_record;")?;
    tx.commit()?;
    if moved > 0 {
        tracing::info!(moved, "shown work's pages now have tables of their own");
    }
    if left > 0 {
        tracing::warn!(
            left,
            "some shown work's pages are not whole here and stay stored documents; what they \
             were shown for says their files are gone"
        );
    }
    Ok(())
}

/// A stored page's files put back together, if they are all here and are
/// what its hash says.
fn stored_bundle(
    conn: &Connection,
    page: &ShownPage,
) -> rusqlite::Result<Option<ValidatedHtmlBundle>> {
    let records = conn
        .prepare(
            "SELECT id, path FROM document_bundle_file
             WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3 AND deleted = 0",
        )?
        .query_map(params![page.channel, page.id, page.hash], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut chunks = conn.prepare(
        "SELECT bytes_b64 FROM document_bundle_chunk
         WHERE channel = ?1 AND document_id = ?2 AND document_hash = ?3 AND file_id = ?4
           AND deleted = 0
         ORDER BY chunk_ix",
    )?;
    let mut files = Vec::with_capacity(records.len());
    for (file_id, path) in records {
        let mut bytes = Vec::new();
        let mut rows = chunks.query(params![page.channel, page.id, page.hash, file_id])?;
        while let Some(row) = rows.next()? {
            let encoded: String = row.get(0)?;
            match base64::engine::general_purpose::STANDARD.decode(encoded) {
                Ok(part) => bytes.extend(part),
                Err(_) => return Ok(None),
            }
        }
        files.push(HtmlFile { path, bytes });
    }
    // The hash covers every path and byte, so a file or chunk that is
    // missing, repeated or out of order does not pass.
    Ok(validate_bundle(&page.slug, &page.entry_path, files)
        .ok()
        .filter(|bundle| bundle.hash == page.hash))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str, bytes: &[u8]) -> HtmlFile {
        HtmlFile {
            path: path.into(),
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn a_page_is_written_once_and_read_a_file_at_a_time() {
        let store = Store::open_in_memory().unwrap();
        let files = || {
            vec![
                file("index.html", b"<title>Shown</title>"),
                file("img/a.png", b"png"),
            ]
        };
        let page = store
            .insert_shown_page("n1", "personal", "shown-1", "index.html", files())
            .unwrap();
        assert_eq!(page.title, "Shown");
        let paths: Vec<_> = store
            .shown_page_files(&page.id)
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.media_type, f.size_bytes))
            .collect();
        assert_eq!(
            paths,
            [
                ("img/a.png".into(), "image/png".into(), 3),
                (
                    "index.html".into(),
                    "text/html; charset=utf-8".to_string(),
                    20
                ),
            ]
        );
        assert_eq!(
            store.shown_page_file(&page.id, "img/a.png").unwrap(),
            Some(("image/png".into(), b"png".to_vec()))
        );
        assert_eq!(store.shown_page_file(&page.id, "b.png").unwrap(), None);
        assert!(store
            .insert_shown_page("n1", "personal", "shown-1", "index.html", files())
            .is_err());

        // Another node's page of the same name is its own.
        assert_eq!(store.shown_page("n2", "personal", "shown-1").unwrap(), None);
        let theirs = store
            .insert_shown_page("n2", "personal", "shown-1", "index.html", files())
            .unwrap();
        assert_ne!(theirs.id, page.id);

        store
            .conn()
            .execute(
                "UPDATE shown_file SET bytes = X'00' WHERE path = 'img/a.png'",
                [],
            )
            .unwrap();
        assert_eq!(store.shown_page_file(&page.id, "img/a.png").unwrap(), None);
    }

    /// A stored HTML document as the last release wrote one, change log
    /// included.
    fn stored(conn: &Connection, seq: &mut i64, id: &str, slug: &str, files: &[(&str, &[u8])]) {
        let bundle = validate_bundle(
            slug,
            "index.html",
            files.iter().map(|(p, b)| file(p, b)).collect(),
        )
        .unwrap();
        let mut log = |table: &str, record: &str| {
            *seq += 1;
            conn.execute(
                "INSERT INTO change_log (site, site_seq, channel, tbl, op, record_id, hlc_ms,
                                         hlc_ctr, row_json, applied, created_ms)
                 VALUES ('n1', ?1, 'personal', ?2, 'upsert', ?3, 1, 0, '{\"body\":\"PAGE\"}', 1, 1)",
                params![*seq, table, record],
            )
            .unwrap();
        };
        for (path, bytes) in files {
            let file_id = format!("{id}/{path}");
            conn.execute(
                "INSERT INTO document_bundle_file (id, channel, document_id, document_hash, path,
                                                   size_bytes, chunk_count, site, site_seq, hlc_ms)
                 VALUES (?1, 'personal', ?2, ?3, ?4, ?5, 2, 'n1', 1, 1)",
                params![file_id, id, bundle.hash, path, bytes.len() as i64],
            )
            .unwrap();
            log("document_bundle_file", &file_id);
            for (ix, part) in bytes.chunks(8).enumerate() {
                let chunk_id = format!("{file_id}/{ix}");
                conn.execute(
                    "INSERT INTO document_bundle_chunk (id, channel, document_id, document_hash,
                                                        file_id, chunk_ix, bytes_b64, site,
                                                        site_seq, hlc_ms)
                     VALUES (?1, 'personal', ?2, ?3, ?4, ?5, ?6, 'n1', 1, 1)",
                    params![
                        chunk_id,
                        id,
                        bundle.hash,
                        file_id,
                        ix as i64,
                        base64::engine::general_purpose::STANDARD.encode(part)
                    ],
                )
                .unwrap();
                log("document_bundle_chunk", &chunk_id);
            }
        }
        conn.execute(
            "INSERT INTO document (id, channel, slug, title, body, hash, format, entry_path, site,
                                   site_seq, hlc_ms, created_ms, updated_ms)
             VALUES (?1, 'personal', ?2, 'T', '', ?3, 'html', 'index.html', 'n1', 1, 1, 7, 7)",
            params![id, slug, bundle.hash],
        )
        .unwrap();
        log("document", id);
    }

    #[test]
    fn the_pages_an_older_release_kept_as_documents_move_to_their_own_tables() {
        let conn = Connection::open_in_memory().unwrap();
        super::super::schema::migrate_to(&conn, 127).unwrap();
        tracon_sync::schema::install(&conn).unwrap();
        let mut seq = 0;
        let html: &[u8] = b"<title>T</title><img src=a.png>";
        let whole: &[(&str, &[u8])] = &[("index.html", html), ("a.png", b"0123456789")];
        stored(&conn, &mut seq, "d-shown", "shown-1", whole);
        stored(&conn, &mut seq, "d-guide", "guide-page", whole);
        stored(&conn, &mut seq, "d-part", "shown-2", whole);
        conn.execute(
            "DELETE FROM document_bundle_chunk WHERE id = 'd-part/a.png/1'",
            [],
        )
        .unwrap();

        super::super::schema::migrate(&conn).unwrap();

        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM shown_page"), 1);
        let page = conn
            .query_row("SELECT * FROM shown_page", [], ShownPage::from_row)
            .unwrap();
        assert_eq!(
            (page.id.as_str(), page.node_id.as_str(), page.slug.as_str()),
            ("d-shown", "n1", "shown-1")
        );
        assert_eq!(page.created_ms, 7);
        let bytes: Vec<u8> = conn
            .query_row(
                "SELECT bytes FROM shown_file WHERE page_id = 'd-shown' AND path = 'index.html'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(bytes, html);

        // Only the page left the documents; the one that is not whole stays.
        let left: Vec<String> = conn
            .prepare("SELECT id FROM document ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(left, ["d-guide", "d-part"]);
        for table in ["document_bundle_file", "document_bundle_chunk"] {
            assert_eq!(
                count(&format!(
                    "SELECT COUNT(*) FROM {table} WHERE document_id = 'd-shown'"
                )),
                0
            );
        }
        assert_eq!(
            count("SELECT COUNT(*) FROM change_log WHERE row_json IS NOT NULL AND record_id LIKE 'd-shown%'"),
            0
        );
        assert!(count("SELECT COUNT(*) FROM change_log WHERE row_json IS NOT NULL AND record_id LIKE 'd-guide%'") > 0);
        assert_eq!(count("SELECT MAX(site_seq) FROM change_log"), seq);
    }
}
