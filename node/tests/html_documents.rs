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
async fn a_shown_pages_preview_is_bound_to_it() {
    use tracon::corpus::html::HtmlFile;

    let h = support::harness::harness().await;
    let show = |slug: &str, path: &str, html: &[u8]| {
        h.store
            .insert_shown_page(
                "n1",
                "personal",
                slug,
                path,
                vec![HtmlFile {
                    path: path.into(),
                    bytes: html.to_vec(),
                }],
            )
            .unwrap()
    };
    show(
        "shown-first",
        "first.html",
        b"<title>First</title><p>first generation</p>",
    );
    show(
        "shown-secret",
        "secret.html",
        b"<title>Secret</title><p>not for the first token</p>",
    );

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

    // Gone from the store, gone from the address already given out.
    h.store
        .conn()
        .execute("DELETE FROM shown_page WHERE slug = 'shown-first'", [])
        .unwrap();
    let gone = preview
        .oneshot(
            Request::get(preview_url.path())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(gone.status(), StatusCode::NOT_FOUND);
}

/// Only shown work has a preview: a stored document of any other kind has
/// none, nor does a slug nothing is stored at.
#[tokio::test]
async fn only_shown_work_is_previewed() {
    let h = support::harness::harness().await;
    support::rows::stored_html_document(
        &h.store,
        "personal",
        "ref-page",
        &[("page.html", "<title>Page</title>")],
        false,
    );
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

/// A page larger than one answer carries is read in parts that put back
/// together are its files, in the order they are named.
#[tokio::test]
async fn a_page_is_given_to_a_peer_in_parts() {
    use base64::Engine;
    use tracon::corpus::html::HtmlFile;

    let h = support::harness::harness().await;
    let big: Vec<u8> = (0..1_500_000u32).map(|n| (n % 251) as u8).collect();
    let html = b"<title>Big</title>".to_vec();
    h.store
        .insert_shown_page(
            "n1",
            "personal",
            "shown-big",
            "index.html",
            vec![
                HtmlFile {
                    path: "a.bin".into(),
                    bytes: big.clone(),
                },
                HtmlFile {
                    path: "index.html".into(),
                    bytes: html.clone(),
                },
            ],
        )
        .unwrap();
    let get = |path: &str| {
        let request = Request::get(path).body(Body::empty()).unwrap();
        let app = h.operator.clone();
        async move {
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
            (status, body)
        }
    };
    let (_, page) = get("/api/shown/personal/shown-big").await;
    assert_eq!(page["files"][0]["size_bytes"], 1_500_000, "{page}");
    let mut read = Vec::new();
    for (part, len) in [
        (0, 1 << 20),
        (1, 1_500_000 + html.len() - (1 << 20)),
        (2, 0),
    ] {
        let (status, body) = get(&format!("/api/shown/personal/shown-big/{part}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(body["bytes_b64"].as_str().unwrap())
            .unwrap();
        assert_eq!(bytes.len(), len, "part {part}");
        read.extend(bytes);
    }
    assert_eq!(read, [big, html].concat());
    let (status, _) = get("/api/shown/personal/shown-big/99").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
