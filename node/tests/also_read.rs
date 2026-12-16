//! A session reads other repositories beside the one it changes
//! (`NewSession::also_read`): each cloned read-only into `/repos/<name>`,
//! from the start's list or its repository's `[[repo]]` default, and only
//! where the channel holds a credential that can clone it.

#[path = "support/mod.rs"]
mod support;
use support::harness::{harness_with, Harness};

use axum::http::StatusCode;
use serde_json::{json, Value};

async fn node(cfg: tracon::config::Config) -> Harness {
    let h = harness_with(cfg).await;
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

fn with_credential(h: &Harness) {
    h.tools.broker.write().unwrap().put(
        "gh",
        tracon::broker::Credential {
            env: [("GH_TOKEN".to_string(), "t".to_string())]
                .into_iter()
                .collect(),
            channels: vec!["personal".into()],
            ..Default::default()
        },
    );
}

async fn create(h: &Harness, own: &str, extra: Value) -> (StatusCode, Value) {
    let mut spec = json!({
        "channel": "personal",
        "repo_path": format!("github.com/{own}/repo"),
        "model": "m/a",
        "initial_prompt": "match the client to the server's new field",
    });
    for (k, v) in extra.as_object().unwrap() {
        spec[k] = v.clone();
    }
    support::http::call(&h.operator, "POST", "/api/sessions", Some(spec)).await
}

async fn until_running(h: &Harness, id: &str) {
    for _ in 0..400 {
        if h.store.get_session(id).unwrap().unwrap().state == "running" {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{id} did not start: {:?}", h.store.get_session(id).unwrap());
}

#[tokio::test]
async fn another_repository_is_read_only_where_the_channel_can_clone_it() {
    let h = node(Default::default()).await;
    support::state::managed_clone("ar-own");
    support::state::managed_clone("ar-lib");
    let lib = "github.com/ar-lib/repo";

    // No credential on the channel: refused, naming the repository.
    let (status, v) = create(&h, "ar-own", json!({ "also_read": [lib] })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert!(
        v.to_string().contains("github.com/ar-lib/repo") && v.to_string().contains("credential"),
        "{v}"
    );

    with_credential(&h);
    // Its own repository is not one it reads beside itself.
    let (status, v) = create(
        &h,
        "ar-own",
        json!({ "also_read": ["github.com/ar-own/repo"] }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert!(v.to_string().contains("own repository"), "{v}");

    let (status, row) = create(
        &h,
        "ar-own",
        json!({ "also_read": [{ "repository": lib, "ref": "main" }] }),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let id = row["id"].as_str().unwrap().to_string();
    until_running(&h, &id).await;

    let read = h.store.also_read_of(&id).unwrap();
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].repository, lib);
    assert_eq!(read[0].name, "repo");
    assert_eq!(read[0].reference.as_deref(), Some("main"));
    assert!(read[0].commit_sha.is_some(), "{read:?}");
    assert!(
        h.manager
            .backend()
            .volume_exists(&tracon::session::also_read_volume(&id, 0))
            .await
    );
    let told = h
        .store
        .last_event_payload(&id, "orientation")
        .unwrap()
        .unwrap();
    let told = told["text"].as_str().unwrap();
    assert!(
        told.contains("`/repos/repo` (`github.com/ar-lib/repo` at `main`"),
        "{told}"
    );
    assert!(told.contains("read-only"), "{told}");

    let (_, detail) =
        support::http::call(&h.operator, "GET", &format!("/api/sessions/{id}"), None).await;
    assert_eq!(detail["also_read"][0]["name"], "repo", "{detail}");
    // The session page reads it from the session itself: the authority,
    // audit and outcome views are gone (#1584).
    for view in ["authority", "audit", "outcome"] {
        let (status, _) = support::http::call(
            &h.operator,
            "GET",
            &format!("/api/sessions/{id}/{view}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{view}");
    }
}

#[tokio::test]
async fn a_repository_entry_names_the_default_and_a_start_may_change_it() {
    let mut cfg = tracon::config::Config::default();
    cfg.repo.push(tracon::config::Repo {
        path: "github.com/ar-def/repo".into(),
        also_read: vec!["github.com/ar-dlib/repo".into()],
        ..Default::default()
    });
    let h = node(cfg).await;
    support::state::managed_clone("ar-def");
    support::state::managed_clone("ar-dlib");
    with_credential(&h);

    let (_, default) = support::http::call(
        &h.operator,
        "GET",
        "/api/repos/also-read?repo=github.com/ar-def/repo",
        None,
    )
    .await;
    assert_eq!(default["also_read"], json!(["github.com/ar-dlib/repo"]));
    let (status, row) = create(&h, "ar-def", json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    let id = row["id"].as_str().unwrap();
    let read = h.store.also_read_of(id).unwrap();
    assert_eq!(read.len(), 1, "{read:?}");
    assert_eq!(read[0].repository, "github.com/ar-dlib/repo");

    // Given, even empty, the start's list is the one it reads.
    let (status, row) = create(&h, "ar-def", json!({ "also_read": [] })).await;
    assert_eq!(status, StatusCode::CREATED, "{row}");
    assert!(h
        .store
        .also_read_of(row["id"].as_str().unwrap())
        .unwrap()
        .is_empty());
}
