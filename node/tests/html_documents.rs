//! Shown work's pages on the preview origin.

#[path = "support/mod.rs"]
mod support;

use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

#[tokio::test]
async fn a_shown_pages_preview_is_bound_to_it_and_replacement_invalidates_it() {
    use tracon::corpus::html::HtmlFile;

    let h = support::harness::harness().await;
    let (first, _) = h
        .store
        .write_html_document_change(
            "n1",
            "personal",
            "shown-first",
            "first.html",
            "first.html",
            vec![HtmlFile {
                path: "first.html".into(),
                bytes: b"<title>First</title><p>first generation</p>".to_vec(),
            }],
            None,
            true,
            None,
            None,
        )
        .unwrap();
    h.store
        .write_html_document_change(
            "n1",
            "personal",
            "shown-secret",
            "secret.html",
            "secret.html",
            vec![HtmlFile {
                path: "secret.html".into(),
                bytes: b"<title>Secret</title><p>not for the first token</p>".to_vec(),
            }],
            None,
            true,
            None,
            None,
        )
        .unwrap();

    let minted = h
        .operator
        .clone()
        .oneshot(
            Request::post("/api/shown/personal/shown-first/preview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(minted.status(), StatusCode::OK);
    let minted: serde_json::Value =
        serde_json::from_slice(&minted.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let preview_url = url::Url::parse(minted["url"].as_str().unwrap()).unwrap();
    let segments: Vec<_> = preview_url.path_segments().unwrap().collect();
    let token = segments[1];
    let preview = tracon::http::preview::router(h.store.clone(), h.manager.previews().clone());

    let served = preview
        .clone()
        .oneshot(
            Request::get(preview_url.path())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(served.headers()["cache-control"], "private, no-store");
    assert_eq!(
        served.headers()["content-security-policy"],
        tracon::http::preview::PREVIEW_CSP
    );
    assert_eq!(served.headers()["referrer-policy"], "no-referrer");
    assert_eq!(served.headers()["x-content-type-options"], "nosniff");
    assert!(!served.headers().contains_key("access-control-allow-origin"));
    assert_eq!(
        served.into_body().collect().await.unwrap().to_bytes(),
        &b"<title>First</title><p>first generation</p>"[..]
    );

    for forbidden in ["/api/node".to_string(), format!("/p/{token}/secret.html")] {
        let response = preview
            .clone()
            .oneshot(Request::get(forbidden).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }

    h.store
        .write_html_document_change(
            "n1",
            "personal",
            "shown-first",
            "first.html",
            "first.html",
            vec![HtmlFile {
                path: "first.html".into(),
                bytes: b"<title>First</title><p>second generation</p>".to_vec(),
            }],
            Some(&first.hash),
            false,
            None,
            None,
        )
        .unwrap();
    let stale = preview
        .oneshot(
            Request::get(preview_url.path())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::NOT_FOUND);
}

/// Only shown work has a preview: a stored document of any other kind has
/// none, nor does a slug nothing is stored at.
#[tokio::test]
async fn only_shown_work_is_previewed() {
    use tracon::corpus::html::HtmlFile;

    let h = support::harness::harness().await;
    h.store
        .write_html_document_change(
            "n1",
            "personal",
            "ref-page",
            "page.html",
            "page.html",
            vec![HtmlFile {
                path: "page.html".into(),
                bytes: b"<title>Page</title>".to_vec(),
            }],
            None,
            true,
            None,
            None,
        )
        .unwrap();
    for path in [
        "/api/shown/personal/ref-page/preview",
        "/api/shown/personal/shown-none/preview",
        "/api/docs/personal/ref-page/preview",
    ] {
        let response = h
            .operator
            .clone()
            .oneshot(Request::post(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
    }
}
