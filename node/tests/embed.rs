//! Building a vector index against a stub embedding endpoint.
//!
//! The stub is deterministic — it turns text into a vector by counting a few
//! marker words — so "the nearest neighbour is the right document" is a claim
//! about the indexing and search path rather than about a model.

#[path = "support/mod.rs"]
mod support;
use support::state;

use std::sync::{Arc, Mutex};

use axum::{extract::State, routing::post, Json, Router};
use serde_json::{json, Value};

use tracon::{
    config::Config,
    embed::Embedder,
    store::{now_ms, Store},
};

const DIM: usize = 4;
/// Each dimension is a topic. Two texts about the same topic point the same
/// way whether or not they share any words, which is the property that makes
/// this a fair stand-in for an embedding model.
const TOPICS: [&[&str]; DIM] = [
    &["test", "testing", "pest", "check", "suite"],
    &["deploy", "deploys", "release", "ship", "merge"],
    &["review", "approve", "verdict", "diff"],
    &["memory", "recall", "corpus", "document"],
];

#[derive(Clone, Default)]
struct Stub {
    seen: Arc<Mutex<Vec<Value>>>,
    /// What the node presented, so an endpoint that wants a key can check it.
    auth: Arc<Mutex<Vec<Option<String>>>>,
    fail: Arc<Mutex<bool>>,
    /// Return the wrong number of dimensions, to prove that is caught.
    wrong_dim: Arc<Mutex<bool>>,
}

async fn embeddings(
    State(s): State<Stub>,
    headers: axum::http::HeaderMap,
    Json(v): Json<Value>,
) -> Result<Json<Value>, axum::http::StatusCode> {
    s.auth.lock().unwrap().push(
        headers
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .map(str::to_string),
    );
    if *s.fail.lock().unwrap() {
        return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    }
    s.seen.lock().unwrap().push(v.clone());
    let inputs: Vec<String> = v["input"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| x.as_str().unwrap_or_default().to_lowercase())
                .collect()
        })
        .unwrap_or_default();
    let wrong = *s.wrong_dim.lock().unwrap();
    let data: Vec<Value> = inputs
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let mut v: Vec<f32> = TOPICS
                .iter()
                .map(|words| {
                    words
                        .iter()
                        .map(|w| text.matches(w).count() as f32)
                        .sum::<f32>()
                })
                .collect();
            if v.iter().all(|x| *x == 0.0) {
                v[3] = 0.5;
            }
            if wrong {
                v.push(1.0);
            }
            json!({ "index": i, "embedding": v })
        })
        .collect();
    Ok(Json(json!({ "data": data })))
}

async fn stub() -> (Stub, String) {
    let s = Stub::default();
    let app = Router::new()
        .route("/v1/embeddings", post(embeddings))
        .with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(l, app).await;
    });
    (s, format!("http://{addr}"))
}

fn config(base_url: &str) -> Arc<Config> {
    let mut cfg = Config::default();
    cfg.embed.enabled = true;
    cfg.embed.base_url = base_url.into();
    cfg.embed.model = "stub-embed".into();
    cfg.embed.dim = DIM;
    cfg.embed.batch = 2;
    Arc::new(cfg)
}

fn doc(store: &Store, _id: &str, channel: &str, slug: &str, title: &str, body: &str) -> String {
    match store
        .write_document_change(
            "n1", channel, slug, "guide", title, body, "h", None, false, slug, None, None,
        )
        .unwrap()
    {
        tracon::store::corpus::DocumentWrite::Written { row, .. } => row.id,
        other => panic!("document write refused: {other:?}"),
    }
}

fn memory(store: &Store, channel: &str, id: &str, body: &str) {
    memory_kind(store, channel, id, "fact", body)
}

fn memory_kind(store: &Store, channel: &str, id: &str, kind: &str, body: &str) {
    memory_aged(store, channel, id, kind, body, now_ms())
}

/// `created_ms` matters: a fact's rank decays on a 90-day half-life, so a
/// fresh confident fact sits level with a directive and an old one does not.
fn memory_aged(store: &Store, channel: &str, id: &str, kind: &str, body: &str, created_ms: i64) {
    store
        .write_change(
            "n1",
            channel,
            "memory",
            tracon_sync::ChangeOp::Upsert,
            id,
            serde_json::json!({
                "channel": channel,
                "scope": "global",
                "scope_ref": Value::Null,
                "kind": kind,
                "body": body,
                "source_session": Value::Null,
                "source_node": Value::Null,
                "confidence": 1.0,
                "state": "active",
                "created_ms": created_ms,
                "updated_ms": created_ms,
            }),
        )
        .unwrap();
}

async fn query(e: &Embedder, text: &str) -> Result<Vec<f32>, tracon::embed::EmbedError> {
    let target = e.target("personal").unwrap().unwrap();
    e.embed_query(&target, "personal", text).await
}

async fn indexed(e: &Embedder, store: &Store) -> usize {
    let mut n = 0;
    for (table, id, channel, body) in store.rows_to_embed().unwrap() {
        n += e.index_record(&table, &id, &channel, &body).await.unwrap();
    }
    n
}

fn setup(base: &str) -> (Arc<Store>, Embedder) {
    let store = Arc::new(Store::open_in_memory().unwrap());
    let e = Embedder::new(config(base), store.clone(), reqwest::Client::new());
    (store, e)
}

#[tokio::test]
async fn a_query_finds_the_document_that_means_the_same_thing() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    let d1 = doc(&store, "d1", "personal", "guide-testing", "Running the suite",
        "# Running the suite\n\nRun pest to check the whole workspace before you push anything at all.\n");
    let d2 = doc(&store, "d2", "personal", "guide-shipping", "Shipping",
        "# Shipping\n\nMerging to main deploys. A release goes out on every merge without further ceremony.\n");
    assert!(indexed(&e, &store).await >= 2);

    // The query shares no words with the document, which is the whole point:
    // FTS could not answer this one.
    let q = query(&e, "how do I run the check suite").await.unwrap();
    let hits = store
        .vec_search("personal", "document", "stub-embed", &q, 3)
        .unwrap();
    assert_eq!(hits[0].source_id, d1, "{hits:#?}");

    let q = query(&e, "what ships a release").await.unwrap();
    let hits = store
        .vec_search("personal", "document", "stub-embed", &q, 3)
        .unwrap();
    assert_eq!(hits[0].source_id, d2, "{hits:#?}");
}

/// A hit points at a span of the body, so the interface can show the paragraph
/// that matched rather than the top of the file.
#[tokio::test]
async fn a_hit_points_at_the_text_it_matched() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    let body = "# Guide\n\nSomething unrelated entirely, at some length so it stands as its own section.\n\n\
                ## Review\n\nAn approve or a verdict on the diff is how a change lands here.\n";
    let d1 = doc(&store, "d1", "personal", "guide-x", "Guide", body);
    indexed(&e, &store).await;

    let q = query(&e, "approve the diff").await.unwrap();
    let hits = store
        .vec_search("personal", "document", "stub-embed", &q, 1)
        .unwrap();
    let row = store.doc_by_id(&d1).unwrap().unwrap();
    // Offsets index the text the embedder built, title included.
    let text = tracon::store::corpus::embed_text(&row.title, &row.body);
    let span = &text[hits[0].offset as usize..(hits[0].offset + hits[0].len) as usize];
    assert!(span.contains("verdict"), "matched span was {span:?}");
}

/// Sweeping an unchanged corpus must cost nothing, or every replicated change
/// re-embeds the whole corpus.
#[tokio::test]
async fn nothing_is_re_embedded_when_nothing_changed() {
    state::isolate();
    let (s, base) = stub().await;
    let (store, e) = setup(&base);
    doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nTesting the suite with pest, at enough length to be its own section.\n",
    );
    assert!(indexed(&e, &store).await > 0);
    let after_first = s.seen.lock().unwrap().len();

    assert_eq!(indexed(&e, &store).await, 0, "a second sweep re-embedded");
    assert_eq!(
        s.seen.lock().unwrap().len(),
        after_first,
        "it called the endpoint again"
    );
}

#[tokio::test]
async fn an_edit_re_embeds_and_leaves_no_stale_vector() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nTesting the suite with pest, at enough length to be its own section.\n",
    );
    indexed(&e, &store).await;
    let before = store.vec_count().unwrap();

    let d1 = doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nDeploy on merge, release every time, at enough length to be its own section.\n",
    );
    assert!(indexed(&e, &store).await > 0, "an edit did not re-embed");
    assert_eq!(
        store.vec_count().unwrap(),
        before,
        "the old chunks were left behind"
    );

    let q = query(&e, "release and deploy").await.unwrap();
    let hits = store
        .vec_search("personal", "document", "stub-embed", &q, 1)
        .unwrap();
    assert_eq!(hits[0].source_id, d1);
}

/// A deleted document must not stay findable. The tombstone drops it from
/// `rows_to_embed`, so the sweep alone is not enough — the index has to be
/// cleared for it too.
#[tokio::test]
async fn deleting_a_document_removes_its_vectors() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    let d1 = doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nTesting the suite with pest, at enough length to be its own section.\n",
    );
    indexed(&e, &store).await;
    assert!(store.vec_count().unwrap() > 0);

    store.vec_forget("document", &d1).unwrap();
    assert_eq!(store.vec_count().unwrap(), 0);
    let q = query(&e, "testing the suite").await.unwrap();
    assert!(store
        .vec_search("personal", "document", "stub-embed", &q, 5)
        .unwrap()
        .is_empty());
}

/// A Markdown document that becomes HTML keeps its id, and HTML is never
/// embedded: its old vectors must neither answer a search with text the
/// document no longer has nor stay in the index.
#[tokio::test]
async fn a_document_that_becomes_html_leaves_no_stale_vector_hit() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    let d1 = doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nTesting the suite with pest, at enough length to be its own section.\n",
    );
    indexed(&e, &store).await;
    assert!(store.vec_count().unwrap() > 0);
    let (html, _) = store
        .write_html_document_change(
            &[],
            "n1",
            "personal",
            "guide-a",
            "guide-a.html",
            "guide-a.html",
            vec![tracon::corpus::html::HtmlFile {
                path: "guide-a.html".into(),
                bytes: b"<title>A</title><p>now a page</p>".to_vec(),
            }],
            Some("h"),
            false,
            None,
            None,
        )
        .unwrap();
    assert_eq!(html.id, d1);

    let question = "testing the suite";
    let q = query(&e, question).await.unwrap();
    let near = store
        .vec_search("personal", "document", "stub-embed", &q, 5)
        .unwrap();
    assert!(near.iter().any(|n| n.source_id == d1), "{near:?}");
    let hits = store
        .doc_search_hybrid(Some("personal"), None, "pest suite", 5, &near)
        .unwrap();
    assert!(hits.is_empty(), "{hits:#?}");

    assert!(store.vec_forget_unembedded_documents().unwrap() > 0);
    assert_eq!(store.vec_count().unwrap(), 0);
}

/// An endpoint that is not running is the normal case on a node where nobody
/// started one. It must cost search quality and nothing else.
#[tokio::test]
async fn a_dead_endpoint_is_an_error_not_a_panic() {
    state::isolate();
    let (store, e) = setup("http://127.0.0.1:1");
    doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nSome text long enough to be a section of its own here.\n",
    );
    let err = e
        .index_record("document", "d1", "personal", "body text here")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("embedding endpoint"), "{err}");
    // FTS is untouched: the corpus is still searchable as text.
    assert!(!store
        .doc_search(Some("personal"), None, "text", 5)
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn a_failing_endpoint_leaves_the_index_consistent() {
    state::isolate();
    let (s, base) = stub().await;
    let (store, e) = setup(&base);
    doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nTesting the suite with pest, at enough length to be its own section.\n",
    );
    indexed(&e, &store).await;
    let good = store.vec_count().unwrap();

    *s.fail.lock().unwrap() = true;
    let d1 = doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nDeploying and releasing, at enough length to be its own section here.\n",
    );
    assert!(e
        .index_record("document", &d1, "personal", "new body")
        .await
        .is_err());
    // The stale vectors are dropped rather than left claiming to describe text
    // that no longer exists: fewer results, never wrong ones.
    assert!(store.vec_count().unwrap() < good || store.vec_count().unwrap() == 0);
}

/// A model whose dimension does not match the configuration would silently
/// produce an index that cannot be searched. Catch it at the first call.
#[tokio::test]
async fn a_dimension_mismatch_is_refused() {
    state::isolate();
    let (s, base) = stub().await;
    let (store, e) = setup(&base);
    *s.wrong_dim.lock().unwrap() = true;
    doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nSome text long enough to be a section of its own here.\n",
    );
    let err = e
        .index_record("document", "d1", "personal", "body")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("dimension"), "{err}");
    assert_eq!(store.vec_count().unwrap(), 0);
}

#[tokio::test]
async fn a_memory_is_indexed_as_one_chunk_on_its_own_channel() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    memory(&store, "work", "m1", "the check command is pest");
    let rows = store.rows_to_embed().unwrap();
    assert!(rows.iter().any(|(t, ..)| t == "memory"));
    indexed(&e, &store).await;

    let q = query(&e, "how do I run the suite").await.unwrap();
    assert!(store
        .vec_search("personal", "memory", "stub-embed", &q, 5)
        .unwrap()
        .is_empty());
    assert!(!store
        .vec_search("work", "memory", "stub-embed", &q, 5)
        .unwrap()
        .is_empty());
}

/// The claim the roadmap set as the bar for doing this at all: a question FTS
/// cannot answer, because it shares no words with the document that answers it.
#[tokio::test]
async fn a_query_fts_cannot_answer_is_answered_by_the_vector_leg() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    doc(&store, "d1", "personal", "guide-testing", "Running the suite",
        "# Running the suite\n\nRun pest before pushing. It is the whole workspace, and nothing else runs it.\n");
    doc(&store, "d2", "personal", "guide-noise", "Unrelated",
        "# Unrelated\n\nA document about deploying and releasing, which shares no ideas with the other one.\n");
    indexed(&e, &store).await;

    // No word here appears in either document.
    let question = "how do I check my work";
    assert!(
        store
            .doc_search(Some("personal"), None, question, 5)
            .unwrap()
            .is_empty(),
        "FTS answered it after all; the test no longer proves anything"
    );

    let near = query(&e, question)
        .await
        .map(|v| {
            store
                .vec_search("personal", "document", "stub-embed", &v, 8)
                .unwrap()
        })
        .unwrap();
    let hits = store
        .doc_search_hybrid(Some("personal"), None, question, 5, &near)
        .unwrap();
    assert_eq!(
        hits.first().map(|h| h.slug.clone().unwrap()),
        Some("guide-testing".into()),
        "{hits:#?}"
    );
    // And the hit carries the paragraph it matched, not the top of the file.
    assert!(hits[0].text.contains("pest"), "{:?}", hits[0].text);
}

/// Directives are the operator's standing instructions, and outrank a fact
/// however good the fact's vector is. Vectors reorder within that decision,
/// they do not overturn it.
#[tokio::test]
async fn a_semantic_match_does_not_outrank_the_operators_own_directive() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    memory_kind(
        &store,
        "personal",
        "m-directive",
        "directive",
        "always run the test suite before pushing",
    );
    // A year old, so its tier is genuinely below the directive's: a *fresh*
    // confident fact sits level with one by design, and would not test this.
    memory_aged(
        &store,
        "personal",
        "m-fact",
        "fact",
        "the check suite is run with pest and testing takes a while",
        now_ms() - 365 * 24 * 3600 * 1000,
    );
    indexed(&e, &store).await;

    let near = query(&e, "running the test suite")
        .await
        .map(|v| {
            store
                .vec_search("personal", "memory", "stub-embed", &v, 8)
                .unwrap()
        })
        .unwrap();
    assert!(!near.is_empty(), "nothing was indexed to fuse");
    let hits = store
        .recall_hybrid("personal", "test suite", None, None, None, 8, &near)
        .unwrap();
    assert_eq!(hits[0].id, "m-directive", "{hits:#?}");
}

/// A semantic match must not become a way to read another project's memory:
/// the vector leg goes through the same scope predicate as the text one.
#[tokio::test]
async fn the_vector_leg_respects_memory_scope() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    store
        .write_change(
            "n1",
            "personal",
            "memory",
            tracon_sync::ChangeOp::Upsert,
            "m-other",
            serde_json::json!({
                "channel": "personal", "scope": "project", "scope_ref": "someone-elses-project",
                "kind": "fact", "body": "the check command here is pest",
                "source_session": Value::Null, "source_node": Value::Null,
                "confidence": 1.0, "state": "active",
                "created_ms": now_ms(), "updated_ms": now_ms(),
            }),
        )
        .unwrap();
    indexed(&e, &store).await;

    let near = query(&e, "how do I run the checks")
        .await
        .map(|v| {
            store
                .vec_search("personal", "memory", "stub-embed", &v, 8)
                .unwrap()
        })
        .unwrap();
    assert!(!near.is_empty(), "the memory was not indexed at all");
    let hits = store
        .recall_hybrid(
            "personal",
            "checks",
            Some("my-project"),
            None,
            None,
            8,
            &near,
        )
        .unwrap();
    assert!(
        hits.iter().all(|h| h.id != "m-other"),
        "a scoped memory leaked through the vector leg: {hits:#?}"
    );
}

/// With no vectors the hybrid path must be the text path, exactly.
#[tokio::test]
async fn no_vectors_is_the_text_only_ranking_unchanged() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, _e) = setup(&base);
    doc(
        &store,
        "d1",
        "personal",
        "guide-a",
        "A",
        "# A\n\nRun pest to test the suite, at enough length to be its own section.\n",
    );
    let plain = store.doc_search(Some("personal"), None, "pest", 5).unwrap();
    let hybrid = store
        .doc_search_hybrid(Some("personal"), None, "pest", 5, &[])
        .unwrap();
    assert_eq!(plain, hybrid);
    assert!(!plain.is_empty());
}

/// The corpus's own documents open with their title as an H1. Prepending the
/// title again is how a snippet ends up saying it twice.
#[tokio::test]
async fn a_title_the_body_already_carries_is_not_repeated() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    let d1 = doc(
        &store,
        "d1",
        "personal",
        "guide-testing",
        "Running the suite",
        "# Running the suite\n\nRun pest before pushing anything at all, every single time.\n",
    );
    indexed(&e, &store).await;

    let q = query(&e, "how do I verify my work").await.unwrap();
    let near = store
        .vec_search("personal", "document", "stub-embed", &q, 5)
        .unwrap();
    let hits = store
        .doc_search_hybrid(Some("personal"), None, "how do I verify my work", 5, &near)
        .unwrap();
    assert_eq!(hits[0].id, d1);
    assert_eq!(
        hits[0].text.matches("Running the suite").count(),
        1,
        "the title is in the snippet twice: {:?}",
        hits[0].text
    );
}

/// A local model server with an API key is the ordinary case, not an exotic
/// one, and the node reads it from a file so rotating the key is not a config
/// edit and the secret can be a Secret in a pod.
#[tokio::test]
async fn a_key_file_is_presented_to_the_endpoint() {
    state::isolate();
    let (s, base) = stub().await;
    let dir = std::env::temp_dir().join(format!("tracon-embed-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let key_path = dir.join("llama.key");
    std::fs::write(&key_path, "sk-local-abc\n").unwrap();

    let store = Arc::new(Store::open_in_memory().unwrap());
    let mut cfg = Config::default();
    cfg.embed.enabled = true;
    cfg.embed.base_url = base.clone();
    cfg.embed.model = "stub-embed".into();
    cfg.embed.dim = DIM;
    cfg.embed.api_key_file = Some(key_path.clone());
    let e = Embedder::new(Arc::new(cfg), store.clone(), reqwest::Client::new());

    query(&e, "anything").await.unwrap();
    let seen = s.auth.lock().unwrap().clone();
    // The trailing newline a key file always has must not reach the header.
    assert_eq!(seen.last().unwrap().as_deref(), Some("Bearer sk-local-abc"));

    // A key file that is configured but unreadable is an error, not a silent
    // unauthenticated call that fails later and less clearly.
    std::fs::remove_file(&key_path).unwrap();
    let err = query(&e, "anything").await.unwrap_err().to_string();
    assert!(err.contains("llama.key"), "{err}");
    std::fs::remove_dir_all(&dir).ok();
}

/// With no key file, nothing is sent — the common loopback case.
#[tokio::test]
async fn no_key_file_sends_no_authorization() {
    state::isolate();
    let (s, base) = stub().await;
    let (_store, e) = setup(&base);
    query(&e, "anything").await.unwrap();
    assert_eq!(s.auth.lock().unwrap().last().unwrap().as_deref(), None);
}

/// Vectors are derived data, and the proof of that is that losing them costs
/// nothing but the time to rebuild. Delete the index outright — the table and
/// its metadata, as a corrupt or half-written file would — and `tracon doc
/// reindex` puts the same answers back, from the corpus alone.
#[tokio::test]
async fn the_index_is_rebuilt_from_the_corpus_after_it_is_deleted() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, e) = setup(&base);
    let d1 = doc(&store, "d1", "personal", "guide-testing", "Running the suite",
        "# Running the suite\n\nRun pest to check the whole workspace before you push anything at all.\n");
    let d2 = doc(
        &store,
        "d2",
        "personal",
        "guide-shipping",
        "Shipping",
        "# Shipping\n\nMerging to main deploys. A release goes out on every merge.\n",
    );
    memory(
        &store,
        "personal",
        "m1",
        "the corpus is recalled per document",
    );
    indexed(&e, &store).await;

    let questions = [
        "how do I run the check suite",
        "what ships a release",
        "recall",
    ];
    let mut before = Vec::new();
    for q in questions {
        let v = query(&e, q).await.unwrap();
        before.push(
            store
                .vec_search("personal", "document", "stub-embed", &v, 3)
                .unwrap(),
        );
    }
    assert_eq!(before[0][0].source_id, d1);
    assert_eq!(before[1][0].source_id, d2);
    let indexed_chunks = store.vec_count().unwrap();
    assert!(indexed_chunks >= 3);

    // The index is gone: not stale, gone. The background sweep only fills in
    // what is missing per record, so this is the case that needs a command.
    store.vec_drop().unwrap();
    assert_eq!(store.vec_count().unwrap(), 0);
    let v = query(&e, questions[0]).await.unwrap();
    assert!(store
        .vec_search("personal", "document", "stub-embed", &v, 3)
        .unwrap()
        .is_empty());

    let done = tracon::embed::rebuild(&Embedder::new(
        config(&base),
        store.clone(),
        reqwest::Client::new(),
    ))
    .await
    .unwrap();
    assert_eq!(done.records, 3, "two documents and one memory");
    assert_eq!(done.chunks as i64, indexed_chunks);
    assert_eq!(store.vec_count().unwrap(), indexed_chunks);

    // Same query, same neighbours, in the same order.
    for (q, was) in questions.iter().zip(&before) {
        let v = query(&e, q).await.unwrap();
        let now = store
            .vec_search("personal", "document", "stub-embed", &v, 3)
            .unwrap();
        let ids = |hits: &Vec<tracon::store::vectors::Neighbour>| {
            hits.iter()
                .map(|h| (h.source_table.clone(), h.source_id.clone(), h.chunk_ix))
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&now), ids(was), "{q}");
    }
}

/// A node that does not embed has no index to rebuild, and says so rather than
/// reporting a successful rebuild of nothing.
#[tokio::test]
async fn a_rebuild_on_a_node_that_does_not_embed_is_refused() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, _e) = setup(&base);
    let mut cfg = Config::default();
    cfg.embed.enabled = false;
    let err = tracon::embed::rebuild(&Embedder::new(
        Arc::new(cfg),
        store.clone(),
        reqwest::Client::new(),
    ))
    .await
    .unwrap_err();
    assert!(err.to_string().contains("[embed] is off"), "{err}");
}

/// A query that means nothing in this corpus must find nothing. The vector
/// index always has a nearest chunk, however far, so without a similarity
/// floor every query came back with whichever document happened to be least
/// unlike it, ranked as a match.
#[tokio::test]
async fn a_query_nothing_resembles_finds_nothing() {
    state::isolate();
    let (_stub, base) = stub().await;
    let (store, _e) = setup(&base);
    doc(&store, "d1", "personal", "guide-testing", "Running the suite",
        "# Running the suite\n\nRun pest before pushing. It is the whole workspace, and nothing else runs it.\n");
    let cfg = config(&base);
    let e = Embedder::new(cfg.clone(), store.clone(), reqwest::Client::new());
    indexed(&e, &store).await;

    // No topic word, and no word of the document either: the stub embeds it
    // orthogonally to everything indexed.
    let question = "note-zxqv-plork";
    let near = Embedder::new(cfg.clone(), store.clone(), reqwest::Client::new())
        .neighbours(Some("personal"), question, 8)
        .await;
    let hits = store
        .doc_search_hybrid(Some("personal"), None, question, 8, &near.hits)
        .unwrap();
    assert!(
        hits.is_empty(),
        "an unrelated document came back: {hits:#?}"
    );

    // The floor must not cost the semantic match it exists beside.
    let question = "how do I check my work";
    let near = Embedder::new(cfg.clone(), store.clone(), reqwest::Client::new())
        .neighbours(Some("personal"), question, 8)
        .await;
    let hits = store
        .doc_search_hybrid(Some("personal"), None, question, 8, &near.hits)
        .unwrap();
    assert_eq!(
        hits.first().and_then(|h| h.slug.as_deref()),
        Some("guide-testing"),
        "{hits:#?}"
    );
}

/// Another model of the same length: nothing about the text or the vectors'
/// shape says so, only the model each was recorded under.
#[tokio::test]
async fn a_model_swapped_for_one_of_the_same_length_re_embeds() {
    state::isolate();
    let (stub, base) = stub().await;
    let (store, e) = setup(&base);
    memory(&store, "personal", "m1", "the check command is pest");
    assert_eq!(indexed(&e, &store).await, 1);
    assert_eq!(indexed(&e, &store).await, 0);
    let mut cfg = (*config(&base)).clone();
    cfg.embed.model = "another".into();
    let e = Embedder::new(Arc::new(cfg), store.clone(), reqwest::Client::new());
    assert_eq!(indexed(&e, &store).await, 1);
    assert_eq!(
        store.vec_indexed("memory", "m1").unwrap()[0].model,
        "another"
    );
    let near = e.neighbours(Some("personal"), "testing", 5).await;
    assert_eq!(near.hits.len(), 1);
    assert_eq!(
        stub.seen.lock().unwrap().last().unwrap()["model"],
        "another"
    );
}

// ---- a model per channel (#1670) ----

/// Every call the node made through its own gateway: `(channel, model)`.
type Calls = Arc<Mutex<Vec<(String, String)>>>;

/// A node with the feature on, no `[embed]`, and providers `local` and `host`
/// answered by the stub. A model named `…-long` answers twice the length, as
/// `grown` says any does.
struct PerChannel {
    store: Arc<Store>,
    e: Embedder,
    stub: Stub,
    calls: Calls,
    grown: Arc<Mutex<bool>>,
}

async fn per_channel() -> PerChannel {
    let (stub, base) = stub().await;
    let mut cfg = Config::default();
    cfg.providers.clear();
    for (name, shape) in [
        ("local", "openai"),
        ("host", "openai"),
        ("claude", "anthropic"),
    ] {
        cfg.providers.insert(
            name.into(),
            tracon::config::Provider {
                upstream: base.clone(),
                shape: shape.into(),
                ..Default::default()
            },
        );
    }
    let store = Arc::new(Store::open_in_memory().unwrap());
    store
        .kv_put("labs", r#"{"channel-embedding": true}"#)
        .unwrap();
    let calls = Calls::default();
    let grown = Arc::new(Mutex::new(false));
    let shared = Arc::new(tracon::embed::Shared::default());
    let (seen, longer) = (calls.clone(), grown.clone());
    shared.set_gateway(Arc::new(move |call: tracon::embed::Call| {
        let (seen, longer, base) = (seen.clone(), longer.clone(), base.clone());
        Box::pin(async move {
            let model = serde_json::from_slice::<Value>(&call.body).unwrap()["model"]
                .as_str()
                .unwrap()
                .to_string();
            seen.lock().unwrap().push((call.channel, model.clone()));
            let res = reqwest::Client::new()
                .post(format!("{base}/v1/embeddings"))
                .header("content-type", "application/json")
                .body(call.body)
                .send()
                .await
                .map_err(|e| e.to_string())?;
            let status = res.status().as_u16();
            let mut body: Value = res.json().await.unwrap_or(Value::Null);
            if model.ends_with("-long") || *longer.lock().unwrap() {
                for d in body["data"].as_array_mut().into_iter().flatten() {
                    let v = d["embedding"].as_array_mut().unwrap();
                    v.extend(vec![json!(0.0); DIM]);
                }
            }
            Ok((status, body.to_string().into_bytes()))
        })
    }));
    let e = Embedder::new(Arc::new(cfg), store.clone(), reqwest::Client::new()).sharing(shared);
    PerChannel {
        store,
        e,
        stub,
        calls,
        grown,
    }
}

fn choose(store: &Store, channel: &str, model: Option<&str>) {
    let bindings = match model {
        Some(model) => json!({ "embed": { "model": model } }),
        None => json!({}),
    };
    store
        .channel_put(channel, b"ring", &bindings.to_string())
        .unwrap();
}

#[tokio::test]
async fn channels_on_models_of_two_lengths_each_search_their_own() {
    state::isolate();
    let n = per_channel().await;
    choose(&n.store, "personal", Some("local/small"));
    choose(&n.store, "work", Some("host/big-long"));
    memory(&n.store, "personal", "p", "the check command is pest");
    memory(&n.store, "work", "w", "verify with the suite");
    assert_eq!(indexed(&n.e, &n.store).await, 2);
    // One request never holds two channels' text, and each goes to its own
    // channel's model, by the id the provider knows.
    let mut calls = n.calls.lock().unwrap().clone();
    calls.sort();
    let named = |c: &str, m: &str| (c.to_string(), m.to_string());
    assert_eq!(
        calls,
        [named("personal", "small"), named("work", "big-long")]
    );

    for (channel, id) in [("personal", "p"), ("work", "w")] {
        let near = n.e.neighbours(Some(channel), "testing", 5).await;
        let ids: Vec<&str> = near.hits.iter().map(|h| h.source_id.as_str()).collect();
        assert_eq!(ids, [id], "{channel}");
    }
    // Together, the query is embedded once for each model.
    n.calls.lock().unwrap().clear();
    let near = n.e.neighbours(None, "testing", 5).await;
    assert_eq!(near.hits.len(), 2);
    assert!(!near.degraded);
    assert_eq!(n.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn changing_one_channels_model_embeds_that_channel_again_and_no_other() {
    state::isolate();
    let n = per_channel().await;
    choose(&n.store, "personal", Some("local/small"));
    choose(&n.store, "work", Some("local/small"));
    memory(&n.store, "personal", "p", "the check command is pest");
    memory(&n.store, "work", "w", "verify with the suite");
    assert_eq!(indexed(&n.e, &n.store).await, 2);
    // Another model of the same length.
    n.calls.lock().unwrap().clear();
    choose(&n.store, "work", Some("host/small"));
    assert!(n
        .e
        .neighbours(Some("work"), "testing", 5)
        .await
        .hits
        .is_empty());
    n.calls.lock().unwrap().clear();
    assert_eq!(indexed(&n.e, &n.store).await, 1);
    assert_eq!(n.calls.lock().unwrap()[0].0, "work");
    assert_eq!(
        n.store.vec_indexed("memory", "p").unwrap()[0].model,
        "local/small"
    );
    assert_eq!(
        n.store.vec_indexed("memory", "w").unwrap()[0].model,
        "host/small"
    );
}

/// Another model served under the same name: only the length of what it
/// answers says so, and a query is what finds out.
#[tokio::test]
async fn a_model_that_answers_another_length_starts_the_channel_over() {
    state::isolate();
    let n = per_channel().await;
    choose(&n.store, "personal", Some("local/small"));
    choose(&n.store, "work", Some("local/small"));
    for (channel, id) in [("personal", "p1"), ("personal", "p2"), ("work", "w")] {
        memory(&n.store, channel, id, "the check command is pest");
    }
    assert_eq!(indexed(&n.e, &n.store).await, 3);
    *n.grown.lock().unwrap() = true;
    assert!(n
        .e
        .neighbours(Some("personal"), "testing", 5)
        .await
        .hits
        .is_empty());
    assert!(n.store.vec_indexed("memory", "p1").unwrap().is_empty());
    assert_eq!(n.store.vec_indexed("memory", "w").unwrap()[0].dim, DIM);
    assert_eq!(indexed(&n.e, &n.store).await, 2);
    assert_eq!(n.store.vec_indexed("memory", "p2").unwrap()[0].dim, 2 * DIM);
    assert_eq!(
        n.e.neighbours(Some("personal"), "testing", 5)
            .await
            .hits
            .len(),
        2
    );
}

#[tokio::test]
async fn a_channel_with_no_model_or_none_it_can_reach_is_searched_by_keyword() {
    state::isolate();
    let n = per_channel().await;
    // No choice and no [embed]: nothing is asked, and nothing fell short.
    choose(&n.store, "personal", None);
    choose(&n.store, "quiet", Some("off"));
    choose(&n.store, "work", Some("elsewhere/embeds"));
    choose(&n.store, "wrong", Some("claude/embeds"));
    for channel in ["personal", "quiet", "work", "wrong"] {
        memory(&n.store, channel, channel, "the check command is pest");
    }
    for (channel, short) in [
        ("personal", false),
        ("quiet", false),
        ("work", true),
        ("wrong", true),
    ] {
        let near = n.e.neighbours(Some(channel), "testing", 5).await;
        assert!(near.hits.is_empty(), "{channel}");
        assert_eq!(near.degraded, short, "{channel}");
    }
    assert!(tracon::embed::rebuild(&n.e).await.is_err());
    assert!(n.calls.lock().unwrap().is_empty());
    let why = n.e.standing("work").unwrap().error.unwrap();
    assert_eq!(why, "this node has no provider named `elsewhere`");
    assert!(n
        .e
        .standing("wrong")
        .unwrap()
        .error
        .unwrap()
        .contains("`anthropic`-shaped"));

    // A model that stops answering says so, and stops once it answers.
    choose(&n.store, "work", Some("local/small"));
    *n.stub.fail.lock().unwrap() = true;
    assert!(n.e.neighbours(Some("work"), "testing", 5).await.degraded);
    let standing = n.e.standing("work").unwrap();
    assert!(standing.error.unwrap().contains("500"));
    assert_eq!((standing.indexed, standing.chunks), (0, 1));
    *n.stub.fail.lock().unwrap() = false;
    // The rest of the corpus is no error of the rebuild's.
    assert_eq!(tracon::embed::rebuild(&n.e).await.unwrap().chunks, 1);
    let standing = n.e.standing("work").unwrap();
    assert_eq!(standing.error, None);
    assert_eq!((standing.indexed, standing.chunks), (1, 1));
}

/// The background task applies a choice made while it runs, forgets a channel
/// turned off, and with the flag off a channel's choice means nothing.
#[tokio::test]
async fn a_choice_applies_without_a_restart() {
    state::isolate();
    let n = per_channel().await;
    choose(&n.store, "personal", None);
    memory(&n.store, "personal", "p", "the check command is pest");
    let bus = tracon::stream::Bus::new();
    let shared = n.e.shared();
    let store = n.store.clone();
    let task = tokio::spawn(tracon::embed::run(n.e, bus.clone()));
    for (model, chunks) in [
        (Some("local/small"), 1),
        (Some("off"), 0),
        (Some("host/x-long"), 1),
    ] {
        choose(&store, "personal", model);
        shared.wake();
        let mut tries = 0;
        while store.vec_count().unwrap() != chunks {
            tries += 1;
            assert!(tries < 500, "{model:?} never applied");
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
    task.abort();
    n.calls.lock().unwrap().clear();
    store.kv_put("labs", "{}").unwrap();
    let e = Embedder::new(
        Arc::new(Config::default()),
        store.clone(),
        reqwest::Client::new(),
    );
    assert_eq!(e.target("personal"), Ok(None));
}
