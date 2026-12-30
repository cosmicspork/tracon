//! Cutting a memory into the pieces that get embedded.
//!
//! A memory is one fact and embeds whole, unless it is too long for the
//! model to take at all: then it is cut by line, and each piece carries where
//! it came from.

/// One piece of a body, and where it sits in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub text: String,
    pub offset: usize,
    pub len: usize,
}

/// The most bytes a chunk may hold for an endpoint that embeds at most
/// `context_tokens` tokens in one input. Bytes, because no tokenizer the
/// corpus meets makes more tokens than there are bytes (byte-level BPE and
/// SentencePiece with byte fallback alike), so a chunk under this fits
/// whatever the text is: prose, a diff, or CJK. An eighth is held back for
/// the special tokens and any instruction the server adds around the input.
/// Never below `MIN_CAP`, so a misconfigured context still makes progress.
pub fn cap(context_tokens: usize) -> usize {
    (context_tokens - context_tokens / 8).max(MIN_CAP)
}

/// Enough for any UTF-8 character, so a cut always moves forward.
const MIN_CAP: usize = 64;

/// Cut a body too long for the endpoint into pieces of at most `cap`
/// bytes: whole lines packed up to the cap, and a line longer than the cap
/// cut at it, on a character boundary.
///
/// The pieces tile the slice exactly and keep their text untrimmed, so
/// nothing is lost: their concatenation is the slice, leading spaces of a
/// diff's context lines included. Only a piece of nothing but whitespace is
/// left out.
fn split_lines(text: &str, base: usize, cap: usize, out: &mut Vec<Chunk>) {
    let mut start = 0usize;
    let mut cursor = 0usize;
    while cursor < text.len() {
        let line_end = text[cursor..]
            .find('\n')
            .map(|n| cursor + n + 1)
            .unwrap_or(text.len());
        if line_end - start <= cap {
            cursor = line_end;
            continue;
        }
        let end = if cursor > start {
            // The lines so far are a piece; this line starts the next one.
            cursor
        } else {
            // One line alone is over the cap: cut it there.
            let mut end = start + cap;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            end
        };
        push_exact(&text[start..end], base + start, out);
        start = end;
        cursor = end;
    }
    if start < text.len() {
        push_exact(&text[start..], base + start, out);
    }
}

fn push_exact(slice: &str, offset: usize, out: &mut Vec<Chunk>) {
    if slice.trim().is_empty() {
        return;
    }
    out.push(Chunk {
        text: slice.to_string(),
        offset,
        len: slice.len(),
    });
}

/// A memory is atomic by design — one fact, one lesson — so it is one chunk,
/// unless it is too long for the endpoint to embed at all: then it is cut by
/// line, since one chunk the server refuses is
/// no chunk.
pub fn memory(body: &str, cap: usize) -> Vec<Chunk> {
    if body.trim().is_empty() {
        return Vec::new();
    }
    let cap = cap.max(MIN_CAP);
    if body.len() > cap {
        let mut out = Vec::new();
        split_lines(body, 0, cap, &mut out);
        return out;
    }
    vec![Chunk {
        text: body.trim().to_string(),
        offset: 0,
        len: body.len(),
    }]
}

/// The hash recorded with a vector, so an edit re-embeds exactly the chunks
/// whose text changed and leaves the rest alone.
pub fn hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(text.as_bytes());
    hex::encode(h.finalize())[..16].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cap a node with the default `[embed]` config chunks to.
    const CAP: usize = 1792;

    #[test]
    fn the_default_cap_comes_from_the_default_context() {
        let ctx = crate::config::Embed::default().context_tokens;
        assert_eq!(cap(ctx), CAP);
        assert_eq!(cap(8192), 7168);
        assert_eq!(cap(0), MIN_CAP);
    }

    /// Pieces cut inside a paragraph must tile it: in order, no gap, no
    /// overlap, and each one's text exactly its slice of the body.
    fn tiles(body: &str, chunks: &[Chunk]) -> String {
        let mut at = chunks[0].offset;
        let mut joined = String::new();
        for c in chunks {
            assert_eq!(c.offset, at, "gap or overlap before {}", c.offset);
            assert_eq!(&body[c.offset..c.offset + c.len], c.text);
            at += c.len;
            joined.push_str(&c.text);
        }
        joined
    }

    /// A memory holding a raw diff. Sent whole it
    /// is refused by the endpoint on every sweep, so it is cut by line.
    #[test]
    fn a_diff_with_no_blank_lines_splits_by_line_under_the_cap() {
        let mut body = String::from("diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n");
        for i in 0..2000 {
            body.push_str(match i % 3 {
                0 => " context line that stays the same — ünïcödé\n",
                1 => "-let old = compute(input, 42);\n",
                _ => "+let new = compute(input, 43); // 変更\n",
            });
        }
        assert!(!body.contains("\n\n"));
        let chunks = memory(&body, CAP);
        assert!(chunks.len() > 10, "{} chunks", chunks.len());
        assert!(chunks.iter().all(|c| c.text.len() <= CAP));
        // Line packing: every piece but the last ends at a line end.
        assert!(chunks[..chunks.len() - 1]
            .iter()
            .all(|c| c.text.ends_with('\n')));
        assert_eq!(chunks[0].offset, 0);
        assert_eq!(tiles(&body, &chunks), body);
    }

    #[test]
    fn a_line_longer_than_the_cap_is_cut_at_it() {
        // Multi-byte characters throughout, so a cut at the cap lands inside
        // one unless it is moved to a character boundary.
        let body: String = "aé漢😀".repeat(10_000);
        assert!(body.len() >= 100_000);
        let chunks = memory(&body, CAP);
        assert!(chunks.len() >= body.len() / CAP);
        assert!(chunks.iter().all(|c| c.text.len() <= CAP));
        // A cut moves back at most the width of one character.
        assert!(chunks[..chunks.len() - 1]
            .iter()
            .all(|c| c.text.len() > CAP - 4));
        assert_eq!(tiles(&body, &chunks), body);

        let plain = "x".repeat(100_000);
        let chunks = memory(&plain, CAP);
        assert!(chunks[..chunks.len() - 1].iter().all(|c| c.len == CAP));
        assert_eq!(tiles(&plain, &chunks), plain);
    }

    /// A long line among short ones is cut, and the short lines around it
    /// still pack into pieces of their own.
    #[test]
    fn a_long_line_inside_a_paragraph_is_cut_and_its_neighbours_kept() {
        let body = format!(
            "# Log\n\nfirst short line\n{}\nlast short line\n",
            "y".repeat(5000)
        );
        let chunks = memory(&body, CAP);
        assert!(chunks.iter().all(|c| c.text.len() <= CAP));
        assert!(chunks[0].text.contains("first short line"));
        assert!(chunks.last().unwrap().text.contains("last short line"));
        assert_eq!(tiles(&body, &chunks), body);
    }

    #[test]
    fn a_memory_too_long_to_embed_is_cut_like_a_paragraph() {
        let body = "a line of a memory\n".repeat(500);
        let chunks = memory(&body, CAP);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.text.len() <= CAP));
        assert_eq!(tiles(&body, &chunks), body);
        assert_eq!(memory("short", CAP).len(), 1);
    }

    #[test]
    fn a_memory_is_one_chunk_and_an_empty_body_is_none() {
        assert_eq!(memory("the test command is just test", CAP).len(), 1);
        assert!(memory("   \n ", CAP).is_empty());
    }

    #[test]
    fn the_hash_follows_the_text() {
        assert_eq!(hash("a"), hash("a"));
        assert_ne!(hash("a"), hash("b"));
    }
}
