//! The vector index, beside FTS5 rather than instead of it.
//!
//! FTS is the floor: the highest-value lookups in this corpus are exact ("what
//! is the test command"), and pure vector search is bad at exactly those. What
//! vectors add is the query whose words are not the document's words. So both
//! run, and `corpus::recall` fuses them.
//!
//! Everything here is node-local. A vector is not a safe form of encrypted
//! content — embedding inversion recovers much of the source text from the
//! vector alone — so replicating one would give the hub a readable index of a
//! channel it cannot open. Each node embeds its own replica instead.

use rusqlite::{params, Connection, Result};

use super::{now_ms, Store};

/// One chunk's vector, with everything needed to know whether it is stale.
#[derive(Debug, Clone, PartialEq)]
pub struct Vector {
    pub source_table: String,
    pub source_id: String,
    pub chunk_ix: i64,
    pub channel: String,
    pub model: String,
    pub text_hash: String,
    /// Where this chunk sits in the source body, so a hit can render the text
    /// it actually matched rather than the whole document.
    pub offset: i64,
    pub len: i64,
}

/// A neighbour, as the index found it. `distance` is L2 over normalized
/// vectors, so smaller is nearer.
#[derive(Debug, Clone, PartialEq)]
pub struct Neighbour {
    pub source_table: String,
    pub source_id: String,
    pub chunk_ix: i64,
    pub offset: i64,
    pub len: i64,
    pub distance: f64,
    /// What embedded it: distances from two models cannot be compared.
    pub model: String,
}

/// The vector table for one dimension. `vec0` fixes the dimension at creation
/// and it is the embedding model's, so each is made when the first vector of
/// its length is written, and channels on different models each have theirs.
fn vec_table(dim: usize) -> String {
    format!("embedding_vec_{dim}")
}

fn as_blob(v: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(v.len() * 4);
    for f in v {
        out.extend_from_slice(&f.to_le_bytes());
    }
    out
}

/// Unit-normalize, so L2 distance ranks the same way cosine similarity would
/// and a long chunk does not beat a short one on magnitude alone.
fn normalize(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm == 0.0 {
        return v.to_vec();
    }
    v.iter().map(|x| x / norm).collect()
}

/// The vector tables this store holds, by dimension. `vec0` keeps shadow
/// tables beside each, under its name and a suffix.
fn dims(conn: &Connection) -> Result<Vec<usize>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name GLOB 'embedding_vec_*'",
    )?;
    let names = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for name in names {
        if let Some(dim) = name?
            .strip_prefix("embedding_vec_")
            .and_then(|d| d.parse().ok())
        {
            out.push(dim);
        }
    }
    Ok(out)
}

/// Remove the chunks `picked` selects (a `WHERE` over `embedding`), each
/// vector by its rowid before the metadata row that names it goes. SQLite
/// hands a reused rowid to the next insert, and `vec0` has no upsert, so a
/// vector left behind is not a stale row that the join hides: it is a
/// primary-key collision on the next write.
fn forget(conn: &Connection, picked: &str, params: impl rusqlite::Params) -> Result<usize> {
    let ids: Vec<(i64, i64)> = {
        let mut stmt = conn.prepare(&format!("SELECT id, dim FROM embedding WHERE {picked}"))?;
        let rows = stmt.query_map(params, |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<Result<_>>()?
    };
    for (id, dim) in &ids {
        conn.execute(
            &format!("DELETE FROM {} WHERE rowid = ?1", vec_table(*dim as usize)),
            params![id],
        )?;
        conn.execute("DELETE FROM embedding WHERE id = ?1", params![id])?;
    }
    Ok(ids.len())
}

/// What is indexed of one chunk: enough to tell whether it is current.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed {
    pub text_hash: String,
    pub model: String,
    pub dim: usize,
}

impl Store {
    /// Throw the whole index away: the vector tables and the metadata rows that
    /// point into them. Nothing in the corpus is touched, because nothing here is
    /// a source — this is what makes "delete it and rebuild it" a real answer
    /// to a corrupt index, a half-written file, or a changed chunker.
    pub fn vec_drop(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        for dim in dims(&conn)? {
            conn.execute_batch(&format!("DROP TABLE {};", vec_table(dim)))?;
        }
        conn.execute_batch("DELETE FROM embedding;")
    }

    /// Store one chunk's vector, replacing whatever was there for that chunk.
    pub fn vec_put(&self, v: &Vector, embedding: &[f32]) -> Result<()> {
        let normalized = normalize(embedding);
        let table = vec_table(normalized.len());
        let mut conn = self.conn.lock().unwrap();
        // Partitioned by channel and source, so a search reads only the
        // vectors it could return.
        conn.execute_batch(&format!(
            "CREATE VIRTUAL TABLE IF NOT EXISTS {table} USING vec0(
                 channel TEXT PARTITION KEY,
                 source_table TEXT PARTITION KEY,
                 embedding FLOAT[{}]
             );",
            normalized.len()
        ))?;
        let tx = conn.transaction()?;
        forget(
            &tx,
            "source_table = ?1 AND source_id = ?2 AND chunk_ix = ?3",
            params![v.source_table, v.source_id, v.chunk_ix],
        )?;
        tx.execute(
            "INSERT INTO embedding (source_table, source_id, chunk_ix, channel, model, dim,
                text_hash, offset, len, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                v.source_table,
                v.source_id,
                v.chunk_ix,
                v.channel,
                v.model,
                normalized.len() as i64,
                v.text_hash,
                v.offset,
                v.len,
                now_ms()
            ],
        )?;
        let id = tx.last_insert_rowid();
        // The vector row is keyed to the metadata rowid, so the two cannot
        // drift: one transaction writes both or neither.
        tx.execute(
            &format!(
                "INSERT INTO {table} (rowid, channel, source_table, embedding)
                 VALUES (?1, ?2, ?3, ?4)"
            ),
            params![id, v.channel, v.source_table, as_blob(&normalized)],
        )?;
        tx.commit()
    }

    /// Forget every chunk of one record — an edit before re-embedding, or a
    /// delete.
    pub fn vec_forget(&self, source_table: &str, source_id: &str) -> Result<usize> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let gone = forget(
            &tx,
            "source_table = ?1 AND source_id = ?2",
            params![source_table, source_id],
        )?;
        tx.commit()?;
        Ok(gone)
    }

    /// Forget every document vector whose source is no longer a live Markdown
    /// document: deleted, or now HTML, which is never embedded. The sweep
    /// visits only what it embeds, so without this a document that stopped
    /// being Markdown would keep answering searches with its old text.
    pub fn vec_forget_unembedded_documents(&self) -> Result<usize> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let gone = forget(
            &tx,
            "source_table = 'document' AND source_id NOT IN
                (SELECT id FROM document WHERE deleted = 0 AND format = 'markdown')",
            [],
        )?;
        tx.commit()?;
        Ok(gone)
    }

    /// What this node has already embedded for a record, in chunk order, so a
    /// caller can tell a stale chunk from a current one without re-embedding
    /// to find out.
    pub fn vec_indexed(&self, source_table: &str, source_id: &str) -> Result<Vec<Indexed>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT text_hash, model, dim FROM embedding
             WHERE source_table = ?1 AND source_id = ?2 ORDER BY chunk_ix",
        )?;
        let rows = stmt.query_map(params![source_table, source_id], |r| {
            Ok(Indexed {
                text_hash: r.get(0)?,
                model: r.get(1)?,
                dim: r.get::<_, i64>(2)? as usize,
            })
        })?;
        rows.collect()
    }

    /// The chunks of `source_table` on one channel nearest to `query`, which
    /// `model` embedded: vectors from two models are not comparable. Returns
    /// nothing when nothing of that length is indexed, which is the honest
    /// answer before the first embedding has been written.
    pub fn vec_search(
        &self,
        channel: &str,
        source_table: &str,
        model: &str,
        query: &[f32],
        limit: usize,
    ) -> Result<Vec<Neighbour>> {
        let conn = self.conn.lock().unwrap();
        if !dims(&conn)?.contains(&query.len()) {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(&format!(
            "SELECT e.source_table, e.source_id, e.chunk_ix, e.offset, e.len, v.distance, e.model
             FROM {} v JOIN embedding e ON e.id = v.rowid
             WHERE v.embedding MATCH ?1 AND k = ?2 AND v.channel = ?3 AND v.source_table = ?4
               AND e.model = ?5
             ORDER BY v.distance",
            vec_table(query.len())
        ))?;
        let rows = stmt.query_map(
            params![
                as_blob(&normalize(query)),
                limit as i64,
                channel,
                source_table,
                model
            ],
            |r| {
                Ok(Neighbour {
                    source_table: r.get(0)?,
                    source_id: r.get(1)?,
                    chunk_ix: r.get(2)?,
                    offset: r.get(3)?,
                    len: r.get(4)?,
                    distance: r.get(5)?,
                    model: r.get(6)?,
                })
            },
        )?;
        rows.collect()
    }

    /// Forget everything indexed on one channel.
    pub fn vec_forget_channel(&self, channel: &str) -> Result<usize> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        let gone = forget(&tx, "channel = ?1", params![channel])?;
        tx.commit()?;
        Ok(gone)
    }

    /// The length of the vectors `model` gave this channel, if any are held.
    pub fn vec_dim(&self, channel: &str, model: &str) -> Result<Option<usize>> {
        use rusqlite::OptionalExtension;
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT dim FROM embedding WHERE channel = ?1 AND model = ?2 LIMIT 1",
            params![channel, model],
            |r| r.get::<_, i64>(0),
        )
        .optional()
        .map(|dim| dim.map(|d| d as usize))
    }

    /// The models the index was built with, and the length of each one's
    /// vectors.
    pub fn vec_models(&self) -> Result<Vec<(String, usize)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT DISTINCT model, dim FROM embedding ORDER BY model, dim")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?;
        rows.collect()
    }

    /// How many chunks are indexed, for the Nodes screen and for tests.
    pub fn vec_count(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM embedding", [], |r| r.get(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector(id: &str, channel: &str, hash: &str) -> Vector {
        Vector {
            source_table: "document".into(),
            source_id: id.into(),
            chunk_ix: 0,
            channel: channel.into(),
            model: "test-embed".into(),
            text_hash: hash.into(),
            offset: 0,
            len: 10,
        }
    }

    #[test]
    fn the_extension_is_linked_in_and_answers() {
        let s = Store::open_in_memory().unwrap();
        let conn = s.conn.lock().unwrap();
        let v: String = conn
            .query_row("SELECT vec_version()", [], |r| r.get(0))
            .expect("sqlite-vec is compiled in");
        assert!(v.starts_with('v'), "{v}");
    }

    #[test]
    fn the_nearest_neighbour_is_the_one_pointing_the_same_way() {
        let s = Store::open_in_memory().unwrap();
        s.vec_put(&vector("a", "personal", "h1"), &[1.0, 0.0, 0.0, 0.0])
            .unwrap();
        s.vec_put(&vector("b", "personal", "h2"), &[0.0, 1.0, 0.0, 0.0])
            .unwrap();
        let hits = s
            .vec_search(
                "personal",
                "document",
                "test-embed",
                &[0.9, 0.1, 0.0, 0.0],
                2,
            )
            .unwrap();
        assert_eq!(hits[0].source_id, "a");
        assert!(hits[0].distance < hits[1].distance);
    }

    /// Magnitude is not relevance: normalizing is what stops a long chunk
    /// outranking a short one that means the same thing.
    #[test]
    fn magnitude_does_not_decide_the_ranking() {
        let s = Store::open_in_memory().unwrap();
        s.vec_put(&vector("small", "personal", "h"), &[0.1, 0.0, 0.0, 0.0])
            .unwrap();
        s.vec_put(&vector("big", "personal", "h"), &[0.0, 9.0, 0.0, 0.0])
            .unwrap();
        let hits = s
            .vec_search(
                "personal",
                "document",
                "test-embed",
                &[5.0, 0.0, 0.0, 0.0],
                2,
            )
            .unwrap();
        assert_eq!(hits[0].source_id, "small");
    }

    #[test]
    fn a_channel_never_sees_another_channels_vectors() {
        let s = Store::open_in_memory().unwrap();
        s.vec_put(&vector("work-doc", "work", "h"), &[1.0, 0.0, 0.0, 0.0])
            .unwrap();
        let hits = s
            .vec_search(
                "personal",
                "document",
                "test-embed",
                &[1.0, 0.0, 0.0, 0.0],
                5,
            )
            .unwrap();
        assert!(hits.is_empty());
        let hits = s
            .vec_search("work", "document", "test-embed", &[1.0, 0.0, 0.0, 0.0], 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn re_embedding_a_chunk_replaces_it_rather_than_duplicating_it() {
        let s = Store::open_in_memory().unwrap();
        s.vec_put(&vector("a", "personal", "old"), &[1.0, 0.0, 0.0, 0.0])
            .unwrap();
        s.vec_put(&vector("a", "personal", "new"), &[0.0, 1.0, 0.0, 0.0])
            .unwrap();
        assert_eq!(s.vec_count().unwrap(), 1);
        assert_eq!(
            s.vec_indexed("document", "a").unwrap(),
            [Indexed {
                text_hash: "new".into(),
                model: "test-embed".into(),
                dim: 4
            }]
        );
        // And the vector moved with the metadata, rather than the index still
        // answering with the old direction.
        let hits = s
            .vec_search(
                "personal",
                "document",
                "test-embed",
                &[0.0, 1.0, 0.0, 0.0],
                1,
            )
            .unwrap();
        assert!(hits[0].distance < 0.01, "{:?}", hits[0]);
    }

    #[test]
    fn forgetting_a_record_clears_the_index_too() {
        let s = Store::open_in_memory().unwrap();
        s.vec_put(&vector("a", "personal", "h"), &[1.0, 0.0, 0.0, 0.0])
            .unwrap();
        assert_eq!(s.vec_forget("document", "a").unwrap(), 1);
        assert_eq!(s.vec_count().unwrap(), 0);
        assert!(s
            .vec_search(
                "personal",
                "document",
                "test-embed",
                &[1.0, 0.0, 0.0, 0.0],
                5
            )
            .unwrap()
            .is_empty());
    }

    /// Two channels on models of different lengths each search their own, and
    /// a chunk re-embedded at another length leaves the old table.
    #[test]
    fn vectors_of_two_lengths_live_side_by_side() {
        let s = Store::open_in_memory().unwrap();
        let long = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        s.vec_put(&vector("a", "personal", "h"), &long[..4])
            .unwrap();
        s.vec_put(&vector("b", "work", "h"), &long).unwrap();
        let found = |channel: &str, query: &[f32]| -> Vec<String> {
            s.vec_search(channel, "document", "test-embed", query, 5)
                .unwrap()
                .into_iter()
                .map(|n| n.source_id)
                .collect()
        };
        assert_eq!(found("personal", &long[..4]), ["a"]);
        assert_eq!(found("work", &long), ["b"]);
        assert!(found("work", &long[..4]).is_empty());
        s.vec_put(&vector("a", "personal", "h"), &long).unwrap();
        assert!(found("personal", &long[..4]).is_empty());
        assert_eq!(found("personal", &long), ["a"]);
        assert_eq!(s.vec_count().unwrap(), 2);
        s.vec_drop().unwrap();
        assert_eq!(s.vec_count().unwrap(), 0);
        assert!(found("work", &long).is_empty());
    }

    /// A model swapped for another of the same length must not be searched
    /// with the new one's queries.
    #[test]
    fn another_models_vectors_are_not_neighbours() {
        let s = Store::open_in_memory().unwrap();
        s.vec_put(&vector("a", "personal", "h"), &[1.0, 0.0, 0.0, 0.0])
            .unwrap();
        assert!(s
            .vec_search("personal", "document", "other", &[1.0, 0.0, 0.0, 0.0], 5)
            .unwrap()
            .is_empty());
    }

    /// Searching before anything is indexed is a normal state, not an error:
    /// it is what every node looks like until the first backfill finishes.
    #[test]
    fn searching_an_index_that_does_not_exist_yet_is_empty_not_an_error() {
        let s = Store::open_in_memory().unwrap();
        assert!(s
            .vec_search("personal", "document", "test-embed", &[1.0, 0.0], 5)
            .unwrap()
            .is_empty());
    }
}
