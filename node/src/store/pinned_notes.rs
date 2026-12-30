//! Pinned documents become operator notes: a document pinned to a channel was
//! told to every session there in full, and the node keeps no documents of
//! its own to pin any more.

use rusqlite::{params, Connection};

use super::{manifest::KIND_INSTRUCTION, now_ms};
use crate::corpus::orientation::NOTES_CHARS;
use crate::manifest::{LaunchManifest, TextEntry};

/// The longest name the interface takes for a manifest item.
const NAME_CHARS: usize = 64;

/// A channel's operator notes that no longer fit what a session is told.
#[derive(Debug, PartialEq)]
struct Cut {
    channel: String,
    notes: Vec<String>,
}

/// Copy each pinned Markdown document of a channel into its launch manifest
/// as an operator note, unless it has one of that name. The document stays.
pub(super) fn copy_pinned_documents(conn: &Connection) -> rusqlite::Result<()> {
    for Cut { channel, notes } in copy(conn)? {
        tracing::warn!(
            channel,
            "the channel's operator notes are longer than the {NOTES_CHARS} characters a \
             session is told now that its pinned documents are among them, so these are cut \
             short or left out: {}. Shorten or remove some in Settings",
            notes.join(", ")
        );
    }
    Ok(())
}

fn copy(conn: &Connection) -> rusqlite::Result<Vec<Cut>> {
    // The replicated tables are installed after the numbered migrations, so
    // a new store has none yet, and one from before documents could be
    // pinned has nothing pinned.
    let columns: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('document')
          WHERE name IN ('pinned', 'format', 'archived')",
        [],
        |r| r.get(0),
    )?;
    if columns < 3 {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT channel, slug, body FROM document
          WHERE pinned != 0 AND format = 'markdown' AND archived = 0 AND deleted = 0
          ORDER BY channel, slug, id",
    )?;
    let pinned = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut channels = Vec::new();
    for (channel, slug, body) in pinned {
        let name = note_name(&slug);
        let added = conn.execute(
            "INSERT INTO manifest_item
                (channel, kind, name, source, digest, body, warnings, imported_ms)
             VALUES (?1,?2,?3,'operator','',?4,'[]',?5)
             ON CONFLICT(channel, kind, name) DO NOTHING",
            params![channel, KIND_INSTRUCTION, name, body, now_ms()],
        )?;
        if added == 0 {
            tracing::warn!(
                channel,
                document = slug,
                "a pinned document was not made an operator note: the channel has a note named \
                 {name}. `tracon doc export` still writes the document"
            );
            continue;
        }
        tracing::info!(
            channel,
            document = slug,
            "a pinned document is now the operator note {name}"
        );
        if channels.last() != Some(&channel) {
            channels.push(channel);
        }
    }
    let mut out = Vec::new();
    for channel in channels {
        let notes = cut_notes(conn, &channel)?;
        if !notes.is_empty() {
            out.push(Cut { channel, notes });
        }
    }
    Ok(out)
}

/// A slug as a name the interface takes (`http::api::plain_item_name`): it
/// may be longer than one, and may start with a character a name may not.
fn note_name(slug: &str) -> String {
    let name: String = slug
        .trim_start_matches(|c: char| !c.is_ascii_alphanumeric())
        .chars()
        .take(NAME_CHARS)
        .collect();
    match name.is_empty() {
        true => "document".into(),
        false => name,
    }
}

/// The channel's operator notes that end past what a session is told of
/// them, in the order they are told.
fn cut_notes(conn: &Connection, channel: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT name, body FROM manifest_item WHERE channel = ?1 AND kind = ?2 ORDER BY name",
    )?;
    let notes = stmt
        .query_map(params![channel, KIND_INSTRUCTION], |r| {
            Ok(TextEntry {
                name: r.get(0)?,
                body: r.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut told = LaunchManifest::default();
    let mut cut = Vec::new();
    for note in notes {
        let name = note.name.clone();
        told.instructions.push(note);
        if told.operator_notes().trim().len() > NOTES_CHARS {
            cut.push(name);
        }
    }
    Ok(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::schema;

    /// A store the release before left, with these documents: slug, body,
    /// format, pinned, archived, deleted.
    fn older(documents: &[(&str, &str, &str, i64, i64, i64)]) -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate_to(&conn, 126).unwrap();
        tracon_sync::schema::install(&conn).unwrap();
        for (i, (slug, body, format, pinned, archived, deleted)) in documents.iter().enumerate() {
            conn.execute(
                "INSERT INTO document (id, channel, slug, title, body, hash, format, pinned,
                     archived, deleted, site, site_seq, hlc_ms, created_ms, updated_ms)
                 VALUES ('d' || ?1, 'personal', ?2, 'T', ?3, 'h', ?4, ?5, ?6, ?7,
                     'n1', ?1, 1, 7, 7)",
                params![i as i64, slug, body, format, pinned, archived, deleted],
            )
            .unwrap();
        }
        conn
    }

    fn notes(conn: &Connection) -> Vec<(String, String, String)> {
        let mut stmt = conn
            .prepare(
                "SELECT name, source, body FROM manifest_item
                  WHERE channel = 'personal' AND kind = 'instruction' ORDER BY name",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn pinned_markdown_documents_become_operator_notes_and_nothing_else_does() {
        let long = format!("guide-{}", "x".repeat(80));
        let conn = older(&[
            (
                "guide-commits",
                "# Commits\n\nSmall ones.",
                "markdown",
                1,
                0,
                0,
            ),
            ("guide-style", "the document's", "markdown", 1, 0, 0),
            ("guide-plain", "not pinned", "markdown", 0, 0, 0),
            ("guide-old", "archived", "markdown", 1, 1, 0),
            ("guide-gone", "deleted", "markdown", 1, 0, 1),
            ("guide-page", "<p>page</p>", "html", 1, 0, 0),
            ("_odd", "an odd name", "markdown", 1, 0, 0),
            (&long, "a long name", "markdown", 1, 0, 0),
        ]);
        conn.execute(
            "INSERT INTO manifest_item (channel, kind, name, source, digest, body, imported_ms)
             VALUES ('personal', 'instruction', 'guide-style', 'operator', '', 'the note', 1)",
            [],
        )
        .unwrap();
        schema::migrate(&conn).unwrap();
        let got = notes(&conn);
        let of = |name: &str, body: &str| (name.to_string(), "operator".into(), body.to_string());
        assert_eq!(
            got,
            [
                of("guide-commits", "# Commits\n\nSmall ones."),
                of("guide-style", "the note"),
                of(&long[..64], "a long name"),
                of("odd", "an odd name"),
            ]
        );
        for (name, ..) in &got {
            assert!(crate::http::api::plain_item_name(name), "{name}");
        }
        // The documents stay, and the migration runs once.
        let kept: i64 = conn
            .query_row("SELECT COUNT(*) FROM document", [], |r| r.get(0))
            .unwrap();
        assert_eq!(kept, 8);
        conn.execute("DELETE FROM manifest_item", []).unwrap();
        schema::migrate(&conn).unwrap();
        assert!(notes(&conn).is_empty());
    }

    #[test]
    fn notes_past_what_a_session_is_told_are_named() {
        let half = "y".repeat(NOTES_CHARS / 2);
        let documents = [
            ("guide-a", half.as_str(), "markdown", 1, 0, 0),
            ("guide-b", half.as_str(), "markdown", 1, 0, 0),
        ];
        assert_eq!(copy(&older(&documents[..1])).unwrap(), []);
        assert_eq!(
            copy(&older(&documents)).unwrap(),
            [Cut {
                channel: "personal".into(),
                notes: vec!["guide-b".into()],
            }]
        );
    }

    /// The replicated tables come after the numbered migrations on a new
    /// store.
    #[test]
    fn a_new_store_has_nothing_to_copy() {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate(&conn).unwrap();
        assert!(notes(&conn).is_empty());
    }
}
