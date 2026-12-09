//! The JSON output `docs/reference/stability.md` promises: `tracon session
//! start --json`, `tracon work start --json` and `tracon data show
//! <export> --jsonl` (`session show --jsonl` is pinned beside its renderer,
//! in `transfers.rs`). A field removed, renamed or given another type fails
//! here, so it cannot merge without a deliberate edit and a `!` in the
//! title. A field added passes.
//!
//! The two start commands print the row the node's `POST /api/sessions`
//! answers, verbatim. That API is internal; if its row has to change in a
//! way that breaks this list, the CLI maps the row to the pinned shape
//! rather than the API being frozen.

#[path = "support/mod.rs"]
mod support;
use support::harness::{harness, Harness};

use axum::http::StatusCode;
use serde_json::{json, Value};

/// What `session start --json` and `work start --json` print, at least:
/// each field and the JSON types it may have.
const SESSION_START: &[(&str, &[&str])] = &[
    ("id", &["string"]),
    ("node_id", &["string"]),
    ("channel", &["string"]),
    ("state", &["string"]),
    ("repo_path", &["string"]),
    ("branch", &["string"]),
    ("phase", &["string"]),
    ("harness_id", &["string"]),
    ("model", &["string"]),
    ("work_item_id", &["string", "null"]),
    ("request_id", &["string"]),
    ("budget_tokens", &["number"]),
    ("created_ms", &["number"]),
];

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn assert_session_start_shape(row: &Value) {
    for (field, types) in SESSION_START {
        let Some(value) = row.get(*field) else {
            panic!("`{field}` is missing from the printed session: {row}");
        };
        assert!(
            types.contains(&type_of(value)),
            "`{field}` is {} where the contract says {types:?}: {row}",
            type_of(value)
        );
    }
}

async fn node() -> Harness {
    let h = harness().await;
    let node = h.manager.node_id().to_string();
    let mut row = h.store.get_node(&node).unwrap().unwrap();
    row.models_json = Some(r#"[{"value":"m/a","name":"A"}]"#.into());
    row.harness_id = "fake".into();
    row.state = "ready".into();
    row.failed_check = None;
    row.failed_detail = None;
    row.harness_pinned = "1.0.0".into();
    row.harness_found = Some("1.0.0".into());
    row.reachable = 1;
    row.is_self = 1;
    h.store.put_node(&row).unwrap();
    h
}

async fn start(h: &Harness, spec: Value) -> Value {
    let (status, row) = support::http::call(&h.operator, "POST", "/api/sessions", Some(spec)).await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    row
}

#[tokio::test]
async fn session_start_json_keeps_its_fields_and_their_types() {
    let h = node().await;
    let row = start(
        &h,
        json!({
            "channel": "personal",
            "repo_path": "forge.invalid/o/r",
            "model": "m/a",
            "request_id": "0190aaaa-0000-7000-8000-0000000000aa",
        }),
    )
    .await;
    assert_session_start_shape(&row);
    assert!(row["work_item_id"].is_null(), "{row}");
}

#[tokio::test]
async fn work_start_json_keeps_its_fields_and_their_types() {
    let h = node().await;
    let item = tracon::corpus::work::create(
        &h.store,
        &h.bus,
        h.manager.node_id(),
        tracon::corpus::work::NewWork {
            channel: "personal".into(),
            project_id: None,
            title: "supervise plugins".into(),
            body: String::new(),
            deps: Vec::new(),
            priority: 0,
            discovered_from: None,
            discovered_by_session: None,
            discovered_by_lane: None,
            origin_plugin: None,
            origin_ref: None,
        },
    )
    .unwrap();
    // What `work start` posts: the task, its phase and a request id.
    let row = start(
        &h,
        json!({
            "channel": "personal",
            "repo_path": "forge.invalid/o/r",
            "model": "m/a",
            "work_item_id": item.id,
            "phase": "plan",
            "request_id": "0190aaaa-0000-7000-8000-0000000000bb",
        }),
    )
    .await;
    assert_session_start_shape(&row);
    assert_eq!(row["work_item_id"], json!(item.id), "{row}");
    assert_eq!(row["phase"], "plan", "{row}");
}

/// `data show <export> --jsonl` prints the export's records unchanged, one
/// per line: their shape is the data contract's, governed by its own tests
/// and versioning rule (`docs/reference/data-contract.md`), not a second
/// schema here.
#[tokio::test]
async fn data_show_jsonl_prints_the_exports_records_unchanged() {
    support::state::isolate();
    let store = tracon::store::Store::open_in_memory().unwrap();
    store.channel_put("personal", b"ring", "{}").unwrap();
    let identity = proto::keys::Identity::from_seed(&[7u8; 32]);
    let dir = support::state::scratch("cli-json-data-show");
    std::fs::create_dir_all(&dir).unwrap();
    let mut out = Vec::new();
    tracon::contract::export(&store, &identity, &dir, &mut out).unwrap();
    let path = dir.join("export.jsonl");
    std::fs::write(&path, &out).unwrap();

    let mut records = Vec::new();
    tracon::contract::read(std::io::BufReader::new(&out[..]), |record| {
        records.push(record.clone())
    })
    .unwrap();
    assert!(!records.is_empty());

    let shown = tokio::process::Command::new(env!("CARGO_BIN_EXE_tracon"))
        .args(["data", "show"])
        .arg(&path)
        .arg("--jsonl")
        .output()
        .await
        .unwrap();
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let printed: Vec<Value> = String::from_utf8(shown.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(printed, records);
}
