//! `web_search`: the node searches the web for a caller through the one
//! provider `[search]` configures, never another, and counts each billed
//! search toward `[spend] infra_usd_per_day`.
//!
//! The provider here is a stand-in on loopback, reached through `[search]
//! endpoint`, that records each request and answers as the test sets it.

#[path = "support/mod.rs"]
mod support;
use support::{
    harness::{harness_on, Harness},
    rows::session_row,
};

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use serde_json::{json, Value};
use tracon::config::{Config, Search};
use tracon::mcp::{Audience, CallContext};
use tracon::session::Phase;

const TOKEN: &str = "kagi-secret-token-123";

/// What the stand-in was sent, and what it answers.
#[derive(Default)]
struct Provider {
    requests: Mutex<Vec<(String, Option<String>, String)>>,
    answer: Mutex<(u16, String)>,
}

async fn provider_route(
    State(p): State<Arc<Provider>>,
    method: axum::http::Method,
    headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    p.requests.lock().unwrap().push((
        method.to_string(),
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_string),
        body,
    ));
    let (status, body) = p.answer.lock().unwrap().clone();
    (StatusCode::from_u16(status).unwrap(), body)
}

async fn provider() -> (Arc<Provider>, String) {
    let p = Arc::new(Provider::default());
    *p.answer.lock().unwrap() = (200, kagi_ok());
    let app = axum::Router::new()
        .route("/search", axum::routing::any(provider_route))
        .with_state(p.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (p, format!("http://{addr}/search"))
}

fn kagi_ok() -> String {
    json!({
        "meta": {"trace": "trace-1"},
        "data": {
            "search": [
                {"url": "https://serde.rs/", "title": "Serde", "snippet": "A framework", "time": "2026-01-02"},
                {"url": "https://docs.rs/serde", "title": "serde - docs.rs", "snippet": "API docs"},
            ],
            "related_search": [{"title": "serde json"}],
        }
    })
    .to_string()
}

async fn node(search: Search, limit: Option<f64>) -> Harness {
    let mut cfg = Config {
        search,
        ..Config::default()
    };
    cfg.spend.infra_usd_per_day = limit;
    let h = harness_on(cfg, Arc::new(tracon::runner::local::LocalBackend)).await;
    *h.tools.broker.write().unwrap() = toml::from_str(&format!(
        r#"
        [credentials.kagi]
        kind = "env"
        [credentials.kagi.env]
        TOKEN = "{TOKEN}"
        "#
    ))
    .unwrap();
    h.store
        .insert_session(&session_row("s1", "n1", "personal"))
        .unwrap();
    h
}

fn kagi(endpoint: &str, usd: f64) -> Search {
    Search {
        provider: Some("kagi".into()),
        credential: Some("kagi".into()),
        endpoint: Some(endpoint.into()),
        usd_per_search: Some(usd),
        ..Search::default()
    }
}

async fn search(h: &Harness, ctx: &CallContext, args: Value) -> Result<Value, String> {
    h.tools.call(ctx, "web_search", &args).await
}

fn session() -> CallContext {
    CallContext::session("s1", "personal", "n1")
}

fn evidence(h: &Harness) -> Vec<Value> {
    h.store
        .events_after("s1", 0, 100)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "web_searched")
        .map(|event| event.payload)
        .collect()
}

fn offered(h: &Harness, audience: Audience) -> bool {
    h.tools
        .list_for("personal", "n1", audience)
        .iter()
        .any(|t| t["name"] == "web_search")
}

#[tokio::test]
async fn without_search_configured_nothing_offers_it_and_a_call_is_refused() {
    let h = node(Search::default(), None).await;
    for audience in [
        Audience::Session(Phase::Plan),
        Audience::Session(Phase::Execute),
        Audience::Session(Phase::Review),
        Audience::External,
    ] {
        assert!(!offered(&h, audience));
    }
    let refused = search(&h, &session(), json!({"query": "serde"}))
        .await
        .unwrap_err();
    assert!(refused.contains("web_search"), "{refused}");
    assert!(evidence(&h).is_empty());
}

#[tokio::test]
async fn kagi_is_offered_everywhere_and_asked_with_the_bearer_token() {
    let (p, endpoint) = provider().await;
    let h = node(kagi(&endpoint, 0.025), None).await;
    for audience in [
        Audience::Session(Phase::Plan),
        Audience::Session(Phase::Execute),
        Audience::Session(Phase::Review),
        Audience::External,
    ] {
        assert!(offered(&h, audience), "{audience:?}");
    }
    let tool = h
        .tools
        .list_for("another-channel", "n1", Audience::External)
        .into_iter()
        .find(|t| t["name"] == "web_search")
        .expect("offered on every channel");
    assert!(tool["description"].as_str().unwrap().contains("Kagi"));

    let result = search(
        &h,
        &session(),
        json!({"query": "rust serde", "limit": 50, "recency": "week"}),
    )
    .await
    .unwrap();
    let text = result["content"][0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("[1] Serde (2026-01-02)\nhttps://serde.rs/\nA framework\n"),
        "{text}"
    );
    assert!(text.contains("## Related\n- serde json"), "{text}");
    assert_eq!(result["structuredContent"]["provider"], "kagi");
    assert_eq!(
        result["structuredContent"]["results"][1]["url"],
        "https://docs.rs/serde"
    );

    let requests = p.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let (method, auth, body) = &requests[0];
    assert_eq!(method, "POST");
    assert_eq!(auth.as_deref(), Some(format!("Bearer {TOKEN}").as_str()));
    let body: Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["query"], "rust serde");
    assert_eq!(body["workflow"], "search");
    assert_eq!(body["limit"], 20, "clamped, not refused");
    assert!(body["filters"]["after"].as_str().unwrap().len() == 10);

    let recorded = evidence(&h);
    assert_eq!(recorded.len(), 1);
    let e = &recorded[0];
    assert_eq!(e["provider"], "kagi");
    assert_eq!(e["status"], "ok");
    assert_eq!(e["results"], 2);
    assert_eq!(
        e["urls"],
        json!(["https://serde.rs/", "https://docs.rs/serde"])
    );
    assert_eq!(e["usd"], 0.025);
    assert_eq!(e["recency"], "week");

    // An external harness is offered it, and its search is logged on the
    // channel's external log.
    let external = CallContext::external(Some("laptop".into()), "personal", "n1");
    search(&h, &external, json!({"query": "serde derive"}))
        .await
        .unwrap();
    let spend = tracon::metrics::infra_spend_for(&h.store, &h.state.cfg, "n1");
    assert_eq!(spend.searches, 2);
    assert!((spend.search_usd - 0.05).abs() < 1e-9, "{spend:?}");
}

#[tokio::test]
async fn a_refused_or_limited_kagi_search_fails_and_says_why_without_the_token() {
    let (p, endpoint) = provider().await;
    let h = node(kagi(&endpoint, 0.5), Some(1.0)).await;
    *p.answer.lock().unwrap() = (
        401,
        json!({"meta": {"trace": "t-401"}, "error": [{"code": 401, "msg": "bad key"}]}).to_string(),
    );
    let refused = search(&h, &session(), json!({"query": "serde"}))
        .await
        .unwrap_err();
    assert!(
        refused.contains("Kagi refused the node's credential kagi"),
        "{refused}"
    );
    assert!(refused.contains("t-401"), "{refused}");
    assert!(!refused.contains(TOKEN));
    *p.answer.lock().unwrap() = (429, "{}".into());
    let limited = search(&h, &session(), json!({"query": "serde"}))
        .await
        .unwrap_err();
    assert!(limited.contains("rate limiting"), "{limited}");

    // Each failure is recorded, at no cost, and the token is nowhere.
    let recorded = evidence(&h);
    assert_eq!(recorded.len(), 2);
    assert_eq!(recorded[0]["status"], "refused");
    assert_eq!(recorded[1]["status"], "rate_limited");
    for e in &recorded {
        assert_eq!(e["usd"], 0.0);
        assert!(!e.to_string().contains(TOKEN));
    }
    let spend = tracon::metrics::infra_spend_for(&h.store, &h.state.cfg, "n1");
    assert_eq!(spend.search_usd, 0.0);
    // One provider, asked once per call: nothing else was tried.
    assert_eq!(p.requests.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn searches_count_toward_the_daily_limit_and_stop_at_it() {
    let (p, endpoint) = provider().await;
    let h = node(kagi(&endpoint, 0.5), Some(1.0)).await;
    for _ in 0..2 {
        search(&h, &session(), json!({"query": "serde"}))
            .await
            .unwrap();
    }
    let spend = tracon::metrics::infra_spend_for(&h.store, &h.state.cfg, "n1");
    assert!(spend.at(), "{spend:?}");
    assert_eq!(spend.search_usd, 1.0);
    assert_eq!(spend.today_usd, 1.0);
    let refused = search(&h, &session(), json!({"query": "serde"}))
        .await
        .unwrap_err();
    assert!(refused.contains("infra_usd_per_day"), "{refused}");
    assert_eq!(
        p.requests.lock().unwrap().len(),
        2,
        "never reached the provider"
    );
    // Still offered, so the agent reads why.
    assert!(offered(&h, Audience::Session(Phase::Execute)));
}

#[tokio::test]
async fn duckduckgo_is_parsed_from_its_html_page_and_its_challenge_is_a_limit() {
    let (p, endpoint) = provider().await;
    let h = node(
        Search {
            provider: Some("duckduckgo".into()),
            endpoint: Some(endpoint),
            ..Search::default()
        },
        None,
    )
    .await;
    *p.answer.lock().unwrap() = (
        200,
        include_str!("fixtures/search/duckduckgo.html").to_string(),
    );
    let result = search(
        &h,
        &session(),
        json!({"query": "serde", "recency": "month", "limit": 2}),
    )
    .await
    .unwrap();
    let results = result["structuredContent"]["results"].as_array().unwrap();
    assert_eq!(results.len(), 2);
    assert_eq!(results[0]["url"], "https://serde.rs/");
    let (method, auth, body) = p.requests.lock().unwrap()[0].clone();
    assert_eq!(method, "POST");
    assert_eq!(auth, None);
    assert_eq!(body, "q=serde&df=m");
    assert_eq!(evidence(&h)[0]["usd"], 0.0);

    *p.answer.lock().unwrap() = (
        202,
        include_str!("fixtures/search/duckduckgo-challenge.html").to_string(),
    );
    let limited = search(&h, &session(), json!({"query": "serde"}))
        .await
        .unwrap_err();
    assert!(
        limited.contains("DuckDuckGo is rate limiting or challenging"),
        "{limited}"
    );
}

#[test]
fn a_search_that_could_not_work_is_refused_at_load() {
    use tracon::config::validate_search;
    let ok = |s: Search| validate_search(&s);
    assert!(ok(Search::default()).is_ok());
    assert!(ok(Search {
        provider: Some("duckduckgo".into()),
        ..Search::default()
    })
    .is_ok());
    for bad in [
        Search {
            provider: Some("google".into()),
            ..Search::default()
        },
        Search {
            provider: Some("kagi".into()),
            usd_per_search: Some(0.025),
            ..Search::default()
        },
        Search {
            provider: Some("kagi".into()),
            credential: Some("kagi".into()),
            ..Search::default()
        },
        Search {
            provider: Some("duckduckgo".into()),
            usd_per_search: Some(-1.0),
            ..Search::default()
        },
        Search {
            provider: Some("duckduckgo".into()),
            usd_per_search: Some(f64::NAN),
            ..Search::default()
        },
        Search {
            provider: Some("duckduckgo".into()),
            endpoint: Some("ftp://example.com".into()),
            ..Search::default()
        },
    ] {
        assert!(ok(bad.clone()).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn a_policy_rule_denying_web_search_refuses_it_before_the_provider() {
    let (p, endpoint) = provider().await;
    let h = node(kagi(&endpoint, 0.025), None).await;
    h.tools.policy.write().rules.insert(
        0,
        tracon::policy::Rule {
            id: "no-search".into(),
            verdict: tracon::policy::Verdict::Deny,
            reason: "not on this node".into(),
            kinds: vec!["tool".into()],
            matches: vec!["web_search".into()],
            args: Default::default(),
            channels: vec![],
        },
    );
    let refused = search(&h, &session(), json!({"query": "serde"}))
        .await
        .unwrap_err();
    assert!(refused.contains("no-search"), "{refused}");
    assert!(refused.contains("not on this node"), "{refused}");
    assert!(p.requests.lock().unwrap().is_empty());
}
