//! Connecting a provider: the node runs the subscription's OAuth sign-in
//! itself, against a fake of the provider's endpoints, and keeps the tokens in
//! the broker as an `oauth` credential pinned to this node.

#[path = "support/mod.rs"]
mod support;
use support::oauth_fake::{self, OAuthFake};
use support::state;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tracon::{
    broker::{Broker, Credential, SharedBroker, KIND_OAUTH},
    config::Config,
    oauth::Endpoints,
    providers::{
        mesh::{ClaimResult, CredentialMesh, RenewRole},
        LoginCompletion, LoginOwner, ProviderError, Providers, Refreshed,
    },
    stream::Bus,
};

fn providers(endpoints: Endpoints) -> (Arc<Providers>, SharedBroker, Bus) {
    let bus = Bus::new();
    let broker = Broker::default().shared();
    let p = Providers::with_endpoints(
        Arc::new(Config::default()),
        broker.clone(),
        proto::envelope::DataKey::from_bytes([9u8; 32]),
        endpoints,
        "n1".into(),
        bus.clone(),
    );
    (p, broker, bus)
}

fn listed(p: &Providers, name: &str) -> serde_json::Value {
    p.list_private()
        .into_iter()
        .find(|value| value["name"] == name)
        .unwrap()
}

fn env(broker: &SharedBroker, credential: &str, key: &str) -> Option<String> {
    broker
        .read()
        .unwrap()
        .get(credential)
        .and_then(|c| c.env.get(key).cloned())
}

async fn eventually(what: &str, mut ready: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"));
}

/// A node the operator's browser is not on: the redirect goes to Anthropic's
/// own page, which shows `code#state`, and the paste is exchanged by the node.
/// A refresh then renews in place and keeps the bindings.
#[tokio::test]
async fn an_anthropic_sign_in_from_another_device_completes_by_paste_and_refreshes() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, bus) = providers(fake.endpoints());
    let mut frames = bus.subscribe();
    let phone = LoginOwner::Peer("phone".into());
    let mut stale = Credential {
        kind: KIND_OAUTH.into(),
        provider: Some("anthropic".into()),
        ..Default::default()
    };
    stale.env.insert("STALE".into(), "must-go".into());
    broker.write().unwrap().put("anthropic", stale);

    let result = p
        .connect("anthropic", vec!["work".into()], true, phone.clone(), false)
        .await
        .unwrap();
    assert_eq!(result.completion, LoginCompletion::Paste);
    assert_eq!(result.completion_note, None);
    let authorized = fake.authorize(&result.url);
    assert_eq!(
        authorized.redirect,
        tracon::oauth::anthropic::HOSTED_REDIRECT
    );
    assert_eq!(authorized.scope, "user:inference");
    assert!(!result.url.contains("expires_in"), "{}", result.url);

    // Resuming returns the same sign-in; anyone else is refused.
    assert_eq!(
        p.connect("anthropic", vec![], true, phone.clone(), false)
            .await
            .unwrap(),
        result
    );
    assert!(matches!(
        p.connect("anthropic", vec![], true, LoginOwner::Local, true)
            .await
            .unwrap_err(),
        ProviderError::Busy(_)
    ));
    assert!(matches!(
        p.code("anthropic", "x", &LoginOwner::Local)
            .await
            .unwrap_err(),
        ProviderError::WrongOwner
    ));
    let public = p
        .list_public()
        .into_iter()
        .find(|value| value["name"] == "anthropic")
        .unwrap();
    assert_eq!(public["state"], "pending");
    assert!(public.get("url").is_none());

    // A code from another sign-in, and one the provider refuses, both leave
    // this one waiting for the right paste.
    let refused = p
        .code(
            "anthropic",
            &format!("{}#not-this-state", oauth_fake::GOOD_CODE),
            &phone,
        )
        .await
        .unwrap_err();
    assert!(
        refused.to_string().contains("different sign-in"),
        "{refused}"
    );
    let refused = p
        .code(
            "anthropic",
            &format!("wrong-code#{}", authorized.state),
            &phone,
        )
        .await
        .unwrap_err();
    assert!(refused.to_string().contains("invalid_grant"), "{refused}");
    assert_eq!(listed(&p, "anthropic")["state"], "pending");

    p.code(
        "anthropic",
        &format!("  {}#{} \n", oauth_fake::GOOD_CODE, authorized.state),
        &phone,
    )
    .await
    .unwrap();
    {
        let b = broker.read().unwrap();
        let c = b.get("anthropic").unwrap();
        assert_eq!(c.kind, "oauth");
        assert_eq!(c.channels, ["work"]);
        assert_eq!(c.nodes, ["n1"]);
        assert_eq!(c.identity.as_deref(), Some(oauth_fake::EMAIL));
        assert!(!c.env.contains_key("STALE"));
        assert!(!c.env.contains_key("CHATGPT_ACCOUNT_ID"));
    }
    assert_eq!(
        env(&broker, "anthropic", "ACCESS_TOKEN").as_deref(),
        Some("sk-ant-access-1")
    );
    assert_eq!(
        env(&broker, "anthropic", "REFRESH_TOKEN").as_deref(),
        Some("sk-ant-refresh-1")
    );
    assert_eq!(listed(&p, "anthropic")["state"], "connected");
    let mut seen = 0;
    while let Ok(frame) = frames.try_recv() {
        if matches!(frame, tracon::stream::Frame::Providers { .. }) {
            seen += 1;
        }
    }
    assert!(seen >= 2, "providers frames: {seen}");

    // Two hours left: not due now, due inside the half hour ahead.
    let now = tracon::store::now_ms();
    assert!(p.due_for_refresh(now).is_empty());
    assert_eq!(
        p.due_for_refresh(now + 100 * 60 * 1000),
        [("anthropic".to_string(), "anthropic".to_string())]
    );
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    assert_eq!(
        env(&broker, "anthropic", "ACCESS_TOKEN").as_deref(),
        Some("sk-ant-access-2")
    );
    assert_eq!(
        env(&broker, "anthropic", "REFRESH_TOKEN").as_deref(),
        Some("sk-ant-refresh-2")
    );
    // A peer removes a stored sign-in only on the operator's word, which
    // the mesh checks before it gets here (`mesh::admin::admit`), so the
    // removal is the same either way.
    p.disconnect("anthropic", None, &LoginOwner::Local)
        .await
        .unwrap();
    assert!(broker.read().unwrap().get("anthropic").is_none());
}

/// The browser is on this node's host: Anthropic redirects to a loopback
/// listener the node opened, and the sign-in finishes without a paste.
#[tokio::test]
async fn an_anthropic_sign_in_on_this_host_returns_to_a_local_listener() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());

    let result = p
        .connect(
            "anthropic",
            vec!["work".into()],
            true,
            LoginOwner::Local,
            true,
        )
        .await
        .unwrap();
    assert_eq!(result.completion, LoginCompletion::LocalCallback);
    let authorized = fake.authorize(&result.url);
    let redirect = reqwest::Url::parse(&authorized.redirect).unwrap();
    assert_eq!(redirect.host_str(), Some("localhost"));
    assert_eq!(redirect.path(), "/callback");
    let port = redirect.port().unwrap();

    let callback = |code: &str, state: &str| {
        reqwest::get(format!(
            "http://127.0.0.1:{port}/callback?code={code}&state={state}"
        ))
    };
    let forged = callback(oauth_fake::GOOD_CODE, "forged").await.unwrap();
    assert_eq!(forged.status(), reqwest::StatusCode::FORBIDDEN);
    let done = callback(oauth_fake::GOOD_CODE, &authorized.state)
        .await
        .unwrap();
    assert_eq!(done.status(), reqwest::StatusCode::OK);
    assert_eq!(
        env(&broker, "anthropic", "ACCESS_TOKEN").as_deref(),
        Some("sk-ant-access-1")
    );
    assert_eq!(listed(&p, "anthropic")["state"], "connected");
    // The listener goes with the sign-in.
    assert!(callback(oauth_fake::GOOD_CODE, &authorized.state)
        .await
        .is_err());
}

/// Codex on this host: the browser returns to OpenAI's one registered loopback
/// port, and the account id every Codex request carries is read from the
/// tokens.
#[tokio::test]
async fn a_codex_sign_in_on_this_host_returns_to_a_local_listener() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());

    let result = p
        .connect(
            "openai-codex",
            vec!["work".into()],
            true,
            LoginOwner::Local,
            true,
        )
        .await
        .unwrap();
    assert_eq!(result.completion, LoginCompletion::LocalCallback);
    assert!(result
        .url
        .starts_with(&format!("{}/openai/oauth/authorize?", fake.base)));
    let authorized = fake.authorize(&result.url);
    let redirect = reqwest::Url::parse(&authorized.redirect).unwrap();
    assert_eq!(redirect.path(), "/auth/callback");

    // What the browser's address bar shows is pasteable too.
    p.code(
        "openai-codex",
        &format!(
            "{}?code={}&state={}",
            authorized.redirect,
            oauth_fake::GOOD_CODE,
            authorized.state
        ),
        &LoginOwner::Local,
    )
    .await
    .unwrap();
    assert_eq!(
        env(&broker, "openai-codex", "CHATGPT_ACCOUNT_ID").as_deref(),
        Some(oauth_fake::ACCOUNT)
    );
    assert_eq!(
        env(&broker, "openai-codex", "REFRESH_TOKEN").as_deref(),
        Some("codex-refresh-1")
    );
    assert_eq!(listed(&p, "openai-codex")["identity"], oauth_fake::EMAIL);

    p.refresh("openai-codex", "openai-codex").await.unwrap();
    assert_eq!(
        env(&broker, "openai-codex", "REFRESH_TOKEN").as_deref(),
        Some("codex-refresh-2")
    );
    assert_eq!(
        env(&broker, "openai-codex", "CHATGPT_ACCOUNT_ID").as_deref(),
        Some(oauth_fake::ACCOUNT)
    );
}

/// Codex anywhere else: a device code, which the node polls for until the
/// operator approves it. There is nothing to paste.
#[tokio::test]
async fn a_codex_sign_in_from_another_device_completes_by_device_code() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let phone = LoginOwner::Peer("phone".into());

    let result = p
        .connect(
            "openai-codex",
            vec!["work".into()],
            true,
            phone.clone(),
            false,
        )
        .await
        .unwrap();
    assert_eq!(result.completion, LoginCompletion::DeviceCode);
    assert_eq!(result.url, format!("{}/openai/codex/device", fake.base));
    assert_eq!(result.device_code.as_deref(), Some(oauth_fake::DEVICE_CODE));
    assert!(p
        .code("openai-codex", "anything", &phone)
        .await
        .unwrap_err()
        .to_string()
        .contains("nothing to paste"));

    eventually("a pending poll", || fake.with(|f| f.device_polls) >= 1).await;
    assert!(broker.read().unwrap().get("openai-codex").is_none());
    fake.with(|f| f.device_approved = true);
    eventually("the device grant", || {
        env(&broker, "openai-codex", "ACCESS_TOKEN").is_some()
    })
    .await;
    assert_eq!(
        env(&broker, "openai-codex", "CHATGPT_ACCOUNT_ID").as_deref(),
        Some(oauth_fake::ACCOUNT)
    );
    assert_eq!(listed(&p, "openai-codex")["state"], "connected");
}

/// OpenAI's app registers one loopback port. When something else holds it,
/// the sign-in is still offered, by device code, and says why.
#[tokio::test]
async fn a_codex_sign_in_whose_port_is_taken_falls_back_to_a_device_code() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let occupier = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = occupier.local_addr().unwrap().port();
    let (p, _broker, _bus) = providers(Endpoints {
        codex_callback_port: port,
        ..fake.endpoints()
    });

    let result = p
        .connect("openai-codex", vec![], true, LoginOwner::Local, true)
        .await
        .unwrap();
    assert_eq!(result.completion, LoginCompletion::DeviceCode);
    assert!(
        result
            .completion_note
            .as_deref()
            .is_some_and(|note| note.contains(&port.to_string())),
        "{result:?}"
    );
    p.disconnect("openai-codex", None, &LoginOwner::Local)
        .await
        .unwrap();
    drop(occupier);
}

/// A denied device sign-in fails, and a cancelled one stops polling and keeps
/// nothing even if it is approved afterwards.
#[tokio::test]
async fn a_denied_or_cancelled_device_sign_in_keeps_nothing() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());

    p.connect("openai-codex", vec![], true, LoginOwner::Local, false)
        .await
        .unwrap();
    fake.with(|f| f.device_denied = true);
    eventually("the denial", || {
        listed(&p, "openai-codex")["state"] == "failed"
    })
    .await;
    assert!(listed(&p, "openai-codex")["error"]
        .as_str()
        .unwrap()
        .contains("not authorized"));

    fake.with(|f| {
        f.device_denied = false;
        f.device_polls = 0;
    });
    p.connect("openai-codex", vec![], true, LoginOwner::Local, false)
        .await
        .unwrap();
    eventually("a pending poll", || fake.with(|f| f.device_polls) >= 1).await;
    p.disconnect("openai-codex", None, &LoginOwner::Local)
        .await
        .unwrap();
    let polls = fake.with(|f| {
        f.device_approved = true;
        f.device_polls
    });
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(fake.with(|f| f.device_polls) <= polls + 1);
    assert!(broker.read().unwrap().get("openai-codex").is_none());
    assert_eq!(listed(&p, "openai-codex")["state"], "disconnected");
}

#[tokio::test]
async fn invalid_providers_and_malformed_pastes_are_refused() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    assert!(matches!(
        p.connect("openai", vec![], true, LoginOwner::Local, false)
            .await
            .unwrap_err(),
        ProviderError::NoLogin(_)
    ));
    assert!(matches!(
        p.connect("nope", vec![], true, LoginOwner::Local, false)
            .await
            .unwrap_err(),
        ProviderError::Unknown(_)
    ));
    assert!(matches!(
        p.code("anthropic", "x", &LoginOwner::Local)
            .await
            .unwrap_err(),
        ProviderError::NotPending(_)
    ));

    p.connect("anthropic", vec![], true, LoginOwner::Local, false)
        .await
        .unwrap();
    for bad in ["", "one\ntwo", "two words", "#only-state"] {
        assert!(
            matches!(
                p.code("anthropic", bad, &LoginOwner::Local)
                    .await
                    .unwrap_err(),
                ProviderError::Failed(_)
            ),
            "{bad:?}"
        );
    }
    p.disconnect("anthropic", None, &LoginOwner::Local)
        .await
        .unwrap();
    assert!(broker.read().unwrap().is_empty());

    // A newer sign-in replaces a cancelled one; the old code is not its code.
    let first = p
        .connect("anthropic", vec![], true, LoginOwner::Local, false)
        .await
        .unwrap();
    let old_state = fake.authorize(&first.url).state;
    p.disconnect("anthropic", None, &LoginOwner::Local)
        .await
        .unwrap();
    let second = p
        .connect("anthropic", vec![], true, LoginOwner::Local, false)
        .await
        .unwrap();
    assert_ne!(first.url, second.url);
    fake.authorize(&second.url);
    assert!(p
        .code(
            "anthropic",
            &format!("{}#{old_state}", oauth_fake::GOOD_CODE),
            &LoginOwner::Local
        )
        .await
        .is_err());
}

/// A refresh the provider refuses — the refresh token expired, was revoked, or
/// was already rotated by another holder — stops the loop and asks for a new
/// sign-in; so does a token that never had a refresh token.
#[tokio::test]
async fn a_credential_that_cannot_be_renewed_asks_for_a_new_sign_in() {
    state::isolate();
    let fake = OAuthFake::start().await;
    fake.with(|f| f.expires_in = 60);
    let (p, broker, _bus) = providers(fake.endpoints());

    let result = p
        .connect(
            "anthropic",
            vec!["work".into()],
            true,
            LoginOwner::Local,
            false,
        )
        .await
        .unwrap();
    let authorized = fake.authorize(&result.url);
    p.code(
        "anthropic",
        &format!("{}#{}", oauth_fake::GOOD_CODE, authorized.state),
        &LoginOwner::Local,
    )
    .await
    .unwrap();
    assert_eq!(
        p.due_for_refresh(tracon::store::now_ms()),
        [("anthropic".to_string(), "anthropic".to_string())]
    );

    fake.with(|f| f.reject_refresh = true);
    let loop_task = tokio::spawn(p.clone().refresh_loop());
    eventually("the loop to notice", || {
        listed(&p, "anthropic")["state"] != "connected"
    })
    .await;
    loop_task.abort();
    let state = listed(&p, "anthropic");
    assert_eq!(state["state"], "needs_reconnect");
    assert!(state["error"]
        .as_str()
        .unwrap()
        .contains("connect the provider again"));
    assert_eq!(fake.with(|f| f.refreshes), 1);
    assert!(p.due_for_refresh(tracon::store::now_ms()).is_empty());
    assert!(broker.read().unwrap().get("anthropic").is_some());

    // A year-long `claude setup-token` credential has no refresh token.
    {
        let mut b = broker.write().unwrap();
        let mut c = b.get("anthropic").unwrap().clone();
        c.env.remove("REFRESH_TOKEN");
        b.put("anthropic", c);
    }
    assert!(matches!(
        p.refresh("anthropic", "anthropic").await.unwrap_err(),
        ProviderError::ReconnectRequired(_)
    ));
}

/// The catalogue a node with only a Codex subscription connected can offer:
/// the providers it cannot spend on are never wired at all.
#[test]
fn only_a_connected_provider_is_wired() {
    state::isolate();
    let cfg = Config::default();
    let shared = Broker::default().shared();
    let mut codex = Credential {
        kind: KIND_OAUTH.into(),
        provider: Some("openai-codex".into()),
        channels: vec!["work".into()],
        nodes: vec!["n1".into()],
        ..Default::default()
    };
    codex.env.insert("ACCESS_TOKEN".into(), "access".into());
    codex
        .env
        .insert("CHATGPT_ACCOUNT_ID".into(), "acct-1".into());
    shared.write().unwrap().put("openai-codex", codex);

    let broker = shared.read().unwrap();
    let wiring = tracon::gateway::model::harness_wiring(
        &cfg,
        "tracon-gw",
        "tok",
        |_, provider| {
            broker
                .inject_for_probe(&provider.credential, "n1", &provider.shape)
                .is_ok()
        },
        tracon::catalogue::merged_union,
    );
    // Wiring `openai` with no credential behind it is what put Codex models
    // under that provider: the harness offers everything it is handed.
    assert_eq!(
        wiring
            .providers
            .iter()
            .map(|p| p.name.as_str())
            .collect::<Vec<_>>(),
        ["openai-codex"]
    );
    assert_eq!(wiring.token, "tok");
    assert!(!wiring
        .env
        .iter()
        .any(|(key, _)| key.starts_with("ANTHROPIC_")));
}

/// The mesh as the providers see it, with every answer chosen by the test.
#[derive(Default)]
struct FakeMesh {
    members: Vec<String>,
    /// `(channel, node)`: when set, a channel's members are these instead.
    by_channel: Vec<(String, String)>,
    claim: Mutex<Option<ClaimResult>>,
    claims: Mutex<Vec<(String, u64)>>,
    handed: Mutex<Vec<(String, Credential, Vec<String>)>>,
    /// What the hub was told was renewed, as (key, version).
    renewed: Mutex<Vec<(String, u64)>>,
    /// Who was asked for a current copy, as (credential, version, nodes).
    requested: Mutex<Vec<(String, u64, Vec<String>)>>,
    /// What each peer says about renewing.
    roles: Vec<(String, RenewRole)>,
}

#[async_trait::async_trait]
impl CredentialMesh for FakeMesh {
    async fn claim(&self, key: &str, version: u64) -> ClaimResult {
        self.claims.lock().unwrap().push((key.to_string(), version));
        self.claim
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(ClaimResult::Won)
    }
    fn members_in(&self, channels: &[String]) -> Vec<String> {
        if channels.is_empty() {
            Vec::new()
        } else if self.by_channel.is_empty() {
            self.members.clone()
        } else {
            self.by_channel
                .iter()
                .filter(|(channel, _)| channels.contains(channel))
                .map(|(_, node)| node.clone())
                .collect()
        }
    }
    async fn renewed(&self, key: &str, version: u64) -> Result<(), String> {
        self.renewed
            .lock()
            .unwrap()
            .push((key.to_string(), version));
        Ok(())
    }
    fn hand_off(&self, name: &str, credential: &Credential, to: &[String]) {
        self.handed
            .lock()
            .unwrap()
            .push((name.to_string(), credential.clone(), to.to_vec()));
    }
    fn request_copy(&self, name: &str, credential: &Credential, from: &[String]) {
        self.requested.lock().unwrap().push((
            name.to_string(),
            credential.grant_version,
            from.to_vec(),
        ));
    }
    fn renew_role(&self, node: &str) -> Option<RenewRole> {
        self.roles
            .iter()
            .find(|(peer, _)| peer == node)
            .map(|(_, role)| *role)
    }
}

async fn sign_in_anthropic(p: &Arc<Providers>, fake: &OAuthFake, share: bool) {
    let result = p
        .connect(
            "anthropic",
            vec!["work".into()],
            share,
            LoginOwner::Local,
            false,
        )
        .await
        .unwrap();
    let authorized = fake.authorize(&result.url);
    p.code(
        "anthropic",
        &format!("{}#{}", oauth_fake::GOOD_CODE, authorized.state),
        &LoginOwner::Local,
    )
    .await
    .unwrap();
}

/// One sign-in for the mesh: the credential names every member of its
/// channels and is handed to each of them, carrying the sign-in it came from.
#[tokio::test]
async fn a_sign_in_is_shared_with_every_member_of_its_channels() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into(), "n3".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());

    sign_in_anthropic(&p, &fake, true).await;
    let held = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(held.nodes, ["n1", "n2", "n3"]);
    assert_eq!(held.grant_version, 0);
    let grant = held.grant_id.clone().expect("a sign-in is tracked");
    {
        let handed = mesh.handed.lock().unwrap();
        assert_eq!(handed.len(), 1);
        assert_eq!(handed[0].0, "anthropic");
        assert_eq!(handed[0].2, ["n2", "n3"]);
        assert_eq!(handed[0].1.grant_id.as_deref(), Some(grant.as_str()));
    }

    // Asked not to share, it stays here.
    p.disconnect("anthropic", None, &LoginOwner::Local)
        .await
        .unwrap();
    sign_in_anthropic(&p, &fake, false).await;
    let held = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(held.nodes, ["n1"]);
    assert_ne!(held.grant_id.as_deref(), Some(grant.as_str()));
    assert_eq!(mesh.handed.lock().unwrap().len(), 1);
}

/// Any holder may renew a shared credential, but only the one the hub gives
/// this version to does; the rest leave it and wait for the copy.
#[tokio::test]
async fn a_shared_credential_is_renewed_by_whichever_holder_wins_the_claim() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    let grant = broker
        .read()
        .unwrap()
        .get("anthropic")
        .unwrap()
        .grant_id
        .clone()
        .unwrap();

    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    let held = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(held.grant_version, 1);
    assert_eq!(held.grant_id.as_deref(), Some(grant.as_str()));
    assert_eq!(
        *mesh.claims.lock().unwrap(),
        [(tracon::providers::mesh::claim_key(&grant), 0)]
    );
    {
        let handed = mesh.handed.lock().unwrap();
        let (_, renewed, to) = handed.last().unwrap();
        assert_eq!(to, &["n2"]);
        assert_eq!(renewed.grant_version, 1);
        assert_eq!(renewed.env["ACCESS_TOKEN"], "sk-ant-access-2");
    }

    assert_eq!(
        *mesh.renewed.lock().unwrap(),
        [(tracon::providers::mesh::claim_key(&grant), 0)],
        "the winner tells the hub which version it renewed"
    );
    assert_eq!(held.renewed_by.as_deref(), Some("n1"));
    let row = &listed(&p, "anthropic")["sign_ins"][0];
    assert_eq!(row["last_renewed"]["by"], "n1");
    assert_eq!(row["last_renewed"]["version"], 1);

    // Another holder has this version: nothing is refreshed, nothing revoked.
    *mesh.claim.lock().unwrap() = Some(ClaimResult::Held(Some("n2".into())));
    let refreshes = fake.with(|f| f.refreshes);
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::LeftToAnotherHolder
    );
    assert_eq!(fake.with(|f| f.refreshes), refreshes);
    assert_eq!(mesh.claims.lock().unwrap().last().unwrap().1, 1);
    let row = &listed(&p, "anthropic")["sign_ins"][0];
    assert_eq!(row["renewal"]["state"], "waiting");
    assert_eq!(row["renewal"]["renewer"], "n2");

    // With no claim to be had, not even the node that signed in renews.
    for claim in [
        ClaimResult::Unsupported,
        ClaimResult::Unreachable("down".into()),
    ] {
        *mesh.claim.lock().unwrap() = Some(claim);
        assert_eq!(
            p.refresh("anthropic", "anthropic").await.unwrap(),
            Refreshed::Waiting
        );
    }
    assert_eq!(fake.with(|f| f.refreshes), refreshes);
    assert_eq!(
        listed(&p, "anthropic")["sign_ins"][0]["renewal"]["state"],
        "waiting"
    );
    assert_eq!(listed(&p, "anthropic")["state"], "connected");
}

/// Two holders and no hub: neither renews, and each says it waits. The node
/// set to renew renews unclaimed, but only in the last five minutes, and
/// hands the copy to the other.
#[tokio::test]
async fn without_a_hub_only_the_node_set_to_renew_renews_and_only_at_the_last() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into()],
        claim: Mutex::new(Some(ClaimResult::Unreachable("down".into()))),
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Waiting
    );

    let mut cfg = Config::default();
    cfg.mesh.renew_credentials = true;
    let renewer = Providers::with_endpoints(
        Arc::new(cfg),
        broker.clone(),
        proto::envelope::DataKey::from_bytes([9u8; 32]),
        fake.endpoints(),
        "n1".into(),
        Bus::new(),
    );
    renewer.set_mesh(mesh.clone());
    // Two hours left: still waiting.
    assert_eq!(
        renewer.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Waiting
    );
    let row = &listed(&renewer, "anthropic")["sign_ins"][0];
    assert_eq!(row["renewal"]["state"], "waiting");
    assert_eq!(row["renewer"], "n1", "{row}");
    assert_eq!(row["renews"], "configured");
    assert_eq!(fake.with(|f| f.refreshes), 0);

    // Four minutes left.
    {
        let mut b = broker.write().unwrap();
        let mut c = b.get("anthropic").unwrap().clone();
        c.expires_ms = Some(tracon::store::now_ms() + 4 * 60 * 1000);
        b.put("anthropic", c);
    }
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Waiting,
        "a node not set to renew never renews unclaimed"
    );
    assert_eq!(
        renewer.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    assert_eq!(fake.with(|f| f.refreshes), 1);
    let handed = mesh.handed.lock().unwrap();
    let (_, renewed, to) = handed.last().unwrap();
    assert_eq!(to, &["n2"]);
    assert_eq!(renewed.grant_version, 1);
    assert!(
        mesh.renewed.lock().unwrap().is_empty(),
        "nothing to tell a hub that granted no claim"
    );
}

/// A holder whose copy the hub calls stale asks the renewer for the current
/// one, without spending its own refresh token; the copy arriving ends it.
#[tokio::test]
async fn a_stale_copy_is_asked_of_its_renewer_and_recovered_without_a_refresh() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into(), "n3".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    *mesh.claim.lock().unwrap() = Some(ClaimResult::Stale(Some("n2".into())));
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Recovering
    );
    assert_eq!(fake.with(|f| f.refreshes), 0);
    assert_eq!(
        *mesh.requested.lock().unwrap(),
        [("anthropic".to_string(), 0, vec!["n2".to_string()])]
    );
    let listed_now = listed(&p, "anthropic");
    assert_eq!(listed_now["state"], "connected");
    assert_eq!(listed_now["sign_ins"][0]["renewal"]["state"], "recovering");
    assert_eq!(listed_now["sign_ins"][0]["renewal"]["renewer"], "n2");
    assert!(listed_now["sign_ins"][0]["last_failure"]["reason"]
        .as_str()
        .unwrap()
        .contains("already renewed by n2"));
    // Not due again while it waits for the copy, and not handed to a peer.
    let now = tracon::store::now_ms();
    assert!(p.due_for_refresh(now + 100 * 60 * 1000).is_empty());
    assert!(!p.can_hand_over("anthropic"));

    // Half the wait: every other holder is asked too, once.
    p.expire_recoveries(now + tracon::providers::RECOVER_WAIT_MS / 2 + 1);
    p.expire_recoveries(now + tracon::providers::RECOVER_WAIT_MS / 2 + 2);
    assert_eq!(
        mesh.requested.lock().unwrap().last().unwrap().2,
        ["n2", "n3"]
    );
    assert_eq!(mesh.requested.lock().unwrap().len(), 2);

    // The renewer's copy arrives.
    {
        let mut b = broker.write().unwrap();
        let mut c = b.get("anthropic").unwrap().clone();
        c.grant_version = 2;
        c.renewed_by = Some("n2".into());
        c.renewed_ms = Some(now);
        b.put("anthropic", c);
    }
    p.handoff_received(&["anthropic".to_string()]);
    let row = &listed(&p, "anthropic")["sign_ins"][0];
    assert_eq!(row["state"], "connected");
    assert!(row["renewal"].is_null());
    assert_eq!(row["last_renewed"]["by"], "n2");
    assert_eq!(row["last_renewed"]["version"], 2);
    p.expire_recoveries(now + tracon::providers::RECOVER_WAIT_MS * 2);
    assert_eq!(listed(&p, "anthropic")["state"], "connected");
    assert_eq!(fake.with(|f| f.refreshes), 0);
}

/// The provider refusing a shared copy's refresh token asks every other
/// holder for a newer copy first; only when none comes does the sign-in need
/// connecting again, and the card says who last renewed it and why it was
/// refused.
#[tokio::test]
async fn a_refused_shared_copy_needs_a_new_sign_in_only_when_no_holder_has_a_newer_one() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into(), "n3".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Renewed
    );
    // Another holder spent the refresh token this copy holds.
    fake.with(|f| f.live_refresh = Some("spent-elsewhere".into()));
    assert_eq!(
        p.refresh("anthropic", "anthropic").await.unwrap(),
        Refreshed::Recovering
    );
    assert_eq!(fake.with(|f| f.refreshes), 2);
    assert_eq!(
        *mesh.requested.lock().unwrap(),
        [(
            "anthropic".to_string(),
            1,
            vec!["n2".to_string(), "n3".to_string()]
        )]
    );
    assert_eq!(listed(&p, "anthropic")["state"], "connected");

    let now = tracon::store::now_ms();
    p.expire_recoveries(now + tracon::providers::RECOVER_WAIT_MS / 2 + 1);
    assert_eq!(
        mesh.requested.lock().unwrap().len(),
        1,
        "everyone was asked already"
    );
    p.expire_recoveries(now + tracon::providers::RECOVER_WAIT_MS + 1);
    let state = listed(&p, "anthropic");
    assert_eq!(state["state"], "needs_reconnect");
    assert!(state["error"]
        .as_str()
        .unwrap()
        .contains("no other holder had a newer copy"));
    let row = &state["sign_ins"][0];
    assert_eq!(row["last_renewed"]["by"], "n1");
    assert_eq!(row["last_renewed"]["version"], 1);
    assert!(row["last_failure"]["reason"]
        .as_str()
        .unwrap()
        .contains("invalid_grant"));
    assert!(p.due_for_refresh(now + 100 * 60 * 1000).is_empty());
    assert!(broker.read().unwrap().get("anthropic").is_some());
}

/// Waking from a suspend asks every other holder of each shared sign-in for
/// its copy before anything is renewed.
#[tokio::test]
async fn waking_asks_the_other_holders_for_their_copies() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, _broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into(), "n3".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    assert_eq!(p.ask_after_wake(), [("anthropic".to_string(), 0)]);
    assert_eq!(
        *mesh.requested.lock().unwrap(),
        [(
            "anthropic".to_string(),
            0,
            vec!["n2".to_string(), "n3".to_string()]
        )]
    );
}

/// The node set to renew tries half an hour ahead; every other holder of a
/// shared credential a quarter of an hour, leaving it the first try. A
/// credential only this node holds is renewed half an hour ahead regardless.
#[test]
fn the_renewing_node_tries_first_and_the_other_holders_after() {
    state::isolate();
    let now = tracon::store::now_ms();
    let credential = |nodes: &[&str]| {
        let mut c = Credential {
            kind: KIND_OAUTH.into(),
            provider: Some("anthropic".into()),
            channels: vec!["work".into()],
            nodes: nodes.iter().map(|n| n.to_string()).collect(),
            expires_ms: Some(now + 20 * 60 * 1000),
            ..Default::default()
        };
        c.env.insert("ACCESS_TOKEN".into(), "at".into());
        c.env.insert("REFRESH_TOKEN".into(), "rt".into());
        c
    };
    let (p, broker, _bus) = providers(Endpoints::default());
    broker
        .write()
        .unwrap()
        .put("anthropic", credential(&["n2", "n1"]));
    assert!(p.due_for_refresh(now).is_empty());
    assert_eq!(
        p.due_for_refresh(now + 6 * 60 * 1000),
        [("anthropic".to_string(), "anthropic".to_string())]
    );
    broker
        .write()
        .unwrap()
        .put("anthropic", credential(&["n1"]));
    assert_eq!(
        p.due_for_refresh(now),
        [("anthropic".to_string(), "anthropic".to_string())]
    );

    let mut cfg = Config::default();
    cfg.mesh.renew_credentials = true;
    let renewer = Providers::with_endpoints(
        Arc::new(cfg),
        broker.clone(),
        proto::envelope::DataKey::from_bytes([9u8; 32]),
        Endpoints::default(),
        "n1".into(),
        Bus::new(),
    );
    broker
        .write()
        .unwrap()
        .put("anthropic", credential(&["n2", "n1"]));
    assert_eq!(
        renewer.due_for_refresh(now),
        [("anthropic".to_string(), "anthropic".to_string())]
    );

    // Unset, the only holder always on renews first; this node is not it.
    p.set_mesh(Arc::new(FakeMesh {
        roles: vec![("n2".into(), RenewRole::AlwaysOn)],
        ..Default::default()
    }));
    assert!(p.due_for_refresh(now).is_empty());
    let public = p
        .list_public()
        .into_iter()
        .find(|value| value["name"] == "anthropic")
        .unwrap();
    assert_eq!(public["sign_ins"][0]["renewer"], "n2");
}

/// A renewed copy arriving from another holder clears a provider that was
/// waiting on a new sign-in and says so.
#[tokio::test]
async fn a_credential_that_arrives_by_handoff_is_published() {
    state::isolate();
    let fake = OAuthFake::start().await;
    fake.with(|f| f.expires_in = 60);
    let (p, broker, bus) = providers(fake.endpoints());
    sign_in_anthropic(&p, &fake, false).await;
    fake.with(|f| f.reject_refresh = true);
    let loop_task = tokio::spawn(p.clone().refresh_loop());
    eventually("the loop to notice", || {
        listed(&p, "anthropic")["state"] == "needs_reconnect"
    })
    .await;
    loop_task.abort();

    let mut frames = bus.subscribe();
    {
        let mut b = broker.write().unwrap();
        let mut c = b.get("anthropic").unwrap().clone();
        c.grant_version += 1;
        c.expires_ms = Some(tracon::store::now_ms() + 8 * 3600 * 1000);
        b.put("anthropic", c);
    }
    p.handoff_received(&["anthropic".to_string()]);
    assert_eq!(listed(&p, "anthropic")["state"], "connected");
    assert!(matches!(
        frames.try_recv(),
        Ok(tracon::stream::Frame::Providers { .. })
    ));
    // A handoff of something no provider uses changes nothing.
    p.handoff_received(&["sql-read".to_string()]);
    assert!(frames.try_recv().is_err());
}

/// Signing in again for a sign-in that can no longer be renewed: a fresh
/// login whose tokens replace that sign-in's in place, under the same name,
/// for the same channels, shared with the same nodes, with no disconnect.
#[tokio::test]
async fn signing_in_again_replaces_a_stalled_sign_in_in_place_and_shares_it_again() {
    state::isolate();
    let fake = OAuthFake::start().await;
    fake.with(|f| f.expires_in = 60);
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into(), "n3".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    let before = broker.read().unwrap().get("anthropic").unwrap().clone();
    fake.with(|f| f.reject_refresh = true);
    let loop_task = tokio::spawn(p.clone().refresh_loop());
    eventually("the loop to notice", || {
        listed(&p, "anthropic")["sign_ins"][0]["renewal"]["state"] == "recovering"
            || p.needs_reconnect("anthropic")
    })
    .await;
    loop_task.abort();
    // No other holder has a newer copy: only a new sign-in will do.
    p.expire_recoveries(tracon::store::now_ms() + 24 * 3600 * 1000);
    assert!(p.needs_reconnect("anthropic"));
    assert_eq!(
        listed(&p, "anthropic")["sign_ins"][0]["state"],
        "needs_reconnect"
    );
    assert_eq!(listed(&p, "anthropic")["sign_ins"][0]["origin"], "n1");
    assert_eq!(listed(&p, "anthropic")["sign_in_again"], true);
    mesh.handed.lock().unwrap().clear();

    // Only a subscription sign-in this node holds is signed in again.
    assert!(matches!(
        p.connect_again("anthropic", "anthropic@nowhere", LoginOwner::Local, false)
            .await
            .unwrap_err(),
        ProviderError::Conflict(_)
    ));

    fake.with(|f| f.reject_refresh = false);
    let result = p
        .connect_again("anthropic", "anthropic", LoginOwner::Local, false)
        .await
        .unwrap();
    assert_eq!(result.completion, LoginCompletion::Paste);
    assert_eq!(p.login_channels("anthropic").unwrap(), ["work"]);
    let authorized = fake.authorize(&result.url);
    p.code(
        "anthropic",
        &format!("{}#{}", oauth_fake::GOOD_CODE, authorized.state),
        &LoginOwner::Local,
    )
    .await
    .unwrap();

    let after = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(broker.read().unwrap().names(), ["anthropic"]);
    assert_eq!(after.channels, before.channels);
    assert_eq!(after.nodes, ["n1", "n2", "n3"]);
    assert_eq!(after.grant_origin.as_deref(), Some("n1"));
    assert!(after.supersedes(&before), "every holder takes the new copy");
    assert_ne!(
        after.env.get("ACCESS_TOKEN"),
        before.env.get("ACCESS_TOKEN")
    );
    assert!(!p.needs_reconnect("anthropic"));
    assert_eq!(listed(&p, "anthropic")["sign_ins"][0]["state"], "connected");
    let handed = mesh.handed.lock().unwrap();
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0].0, "anthropic");
    assert_eq!(handed[0].2, ["n2", "n3"]);
    assert_eq!(handed[0].1.grant_id, after.grant_id);
}

/// Signing in again for a copy another node shared makes this node the
/// sign-in's origin, sharing it with every node the old origin listed.
#[tokio::test]
async fn signing_in_again_for_a_shared_copy_makes_this_node_its_origin() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh::default());
    p.set_mesh(mesh.clone());
    let copy = Credential {
        kind: KIND_OAUTH.into(),
        provider: Some("anthropic".into()),
        channels: vec!["work".into()],
        nodes: vec!["n0".into(), "n1".into(), "n2".into()],
        grant_id: Some(uuid::Uuid::now_v7().to_string()),
        grant_version: 4,
        grant_origin: Some("n0".into()),
        expires_ms: Some(1),
        env: [("ACCESS_TOKEN".to_string(), "old".to_string())].into(),
        ..Default::default()
    };
    broker.write().unwrap().put("anthropic", copy.clone());
    let row = &listed(&p, "anthropic")["sign_ins"][0];
    assert_eq!(row["origin"], "n0");
    assert_eq!(row["shared_with"], serde_json::json!(["n0", "n2"]));

    let result = p
        .connect_again("anthropic", "anthropic", LoginOwner::Local, false)
        .await
        .unwrap();
    let authorized = fake.authorize(&result.url);
    p.code(
        "anthropic",
        &format!("{}#{}", oauth_fake::GOOD_CODE, authorized.state),
        &LoginOwner::Local,
    )
    .await
    .unwrap();
    let after = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(after.grant_origin.as_deref(), Some("n1"));
    assert_eq!(after.nodes, ["n1", "n0", "n2"]);
    assert_eq!(after.channels, ["work"]);
    assert!(after.supersedes(&copy));
    let handed = mesh.handed.lock().unwrap();
    assert_eq!(handed.len(), 1);
    assert_eq!(handed[0].2, ["n0", "n2"]);
}

/// Adding a channel to a shared sign-in keeps its tokens, reaches the new
/// channel's members, and is a newer copy every holder takes.
#[tokio::test]
async fn a_sign_in_can_serve_another_channel_without_signing_in_again() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        by_channel: vec![
            ("work".into(), "n2".into()),
            ("personal".into(), "n3".into()),
        ],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, true).await;
    let before = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(before.nodes, ["n1", "n2"]);

    let mut frames = bus.subscribe();
    p.set_channels("anthropic", None, vec!["personal".into(), "work".into()])
        .unwrap();
    let after = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(after.channels, ["personal", "work"]);
    assert_eq!(after.nodes, ["n1", "n2", "n3"]);
    assert_eq!(after.grant_id, before.grant_id);
    assert_eq!(after.grant_version, before.grant_version + 1);
    assert_eq!(after.env["ACCESS_TOKEN"], before.env["ACCESS_TOKEN"]);
    assert_eq!(
        listed(&p, "anthropic")["channels"],
        serde_json::json!(["personal", "work"])
    );
    {
        let handed = mesh.handed.lock().unwrap();
        let (_, copy, to) = handed.last().unwrap();
        assert_eq!(to, &["n2", "n3"]);
        assert_eq!(copy.grant_version, after.grant_version);
    }
    assert!(matches!(
        frames.try_recv(),
        Ok(tracon::stream::Frame::Providers { .. })
    ));

    // Taking a channel away keeps the holders it already has.
    p.set_channels("anthropic", None, vec!["work".into()])
        .unwrap();
    let narrowed = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(narrowed.channels, ["work"]);
    assert_eq!(narrowed.nodes, ["n1", "n2", "n3"]);
}

/// A sign-in kept on this node stays here when it serves more channels.
#[tokio::test]
async fn an_unshared_sign_in_stays_here_when_its_channels_change() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mesh = Arc::new(FakeMesh {
        members: vec!["n2".into()],
        ..Default::default()
    });
    p.set_mesh(mesh.clone());
    sign_in_anthropic(&p, &fake, false).await;
    p.set_channels("anthropic", None, vec!["personal".into(), "work".into()])
        .unwrap();
    let held = broker.read().unwrap().get("anthropic").unwrap().clone();
    assert_eq!(held.nodes, ["n1"]);
    assert!(mesh.handed.lock().unwrap().is_empty());
}

#[tokio::test]
async fn channels_are_changed_only_on_a_connected_provider() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, _broker, _bus) = providers(fake.endpoints());
    assert!(matches!(
        p.set_channels("anthropic", None, vec!["work".into()]),
        Err(ProviderError::Failed(_))
    ));
    assert!(matches!(
        p.set_channels("nope", None, vec!["work".into()]),
        Err(ProviderError::Unknown(_))
    ));
}

/// An API-key provider is keyed in place: the key is sealed under the
/// credential the provider names, bound to the chosen channels, and the
/// provider reads as connected. A subscription sign-in under that name is
/// not overwritten.
#[tokio::test]
async fn an_api_key_provider_takes_its_key_in_place() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, bus) = providers(fake.endpoints());
    let mut frames = bus.subscribe();
    let before = listed(&p, "openai");
    assert_eq!(before["state"], "disconnected");
    assert_eq!(before["can_login"], false);
    // Config::default() writes no `[providers]`: every one is a built-in.
    assert_eq!(before["declared"], false);

    p.set_key("openai", "sk-test", vec!["work".into()]).unwrap();
    let held = broker.read().unwrap().get("openai").unwrap().clone();
    assert_eq!(held.kind, "api_key");
    assert_eq!(held.provider.as_deref(), Some("openai"));
    assert_eq!(held.channels, ["work"]);
    assert_eq!(
        env(&broker, "openai", "API_KEY").as_deref(),
        Some("sk-test")
    );
    let after = listed(&p, "openai");
    assert_eq!(after["state"], "connected");
    assert_eq!(after["kind"], "api_key");
    assert!(!after.to_string().contains("sk-test"));
    assert!(matches!(
        frames.try_recv(),
        Ok(tracon::stream::Frame::Providers { .. })
    ));

    // A second key replaces the first, and its channels with it.
    p.set_key("openai", "sk-next", vec!["personal".into()])
        .unwrap();
    assert_eq!(
        env(&broker, "openai", "API_KEY").as_deref(),
        Some("sk-next")
    );
    assert_eq!(
        broker.read().unwrap().get("openai").unwrap().channels,
        ["personal"]
    );

    broker.write().unwrap().put(
        "anthropic",
        Credential {
            kind: KIND_OAUTH.into(),
            provider: Some("anthropic".into()),
            ..Default::default()
        },
    );
    assert!(matches!(
        p.set_key("anthropic", "sk-ant", vec!["work".into()]),
        Err(ProviderError::Conflict(_))
    ));
    assert_eq!(
        broker.read().unwrap().get("anthropic").unwrap().kind,
        KIND_OAUTH
    );
    assert!(matches!(
        p.set_key("nope", "sk", vec!["work".into()]),
        Err(ProviderError::Unknown(_))
    ));
}

/// Whether node.toml names a provider is carried to the interface, public
/// and private, so a built-in nobody asked for can be left out.
#[tokio::test]
async fn the_listing_says_which_providers_the_operator_declared() {
    state::isolate();
    let mut cfg = Config::default();
    cfg.declared_providers.insert("openai".into());
    let p = Providers::new(
        Arc::new(cfg),
        Broker::default().shared(),
        proto::envelope::DataKey::from_bytes([9u8; 32]),
        "n1".into(),
        Bus::new(),
    );
    let public = p.list_public();
    let declared =
        |name: &str| public.iter().find(|value| value["name"] == name).unwrap()["declared"].clone();
    assert_eq!(declared("openai"), true);
    assert_eq!(declared("anthropic"), false);
    assert_eq!(listed(&p, "openai")["declared"], true);
}

/// Sign in to `name` for `channels` by paste, as the operator's other device
/// would, and return the access token the sign-in was given.
async fn sign_in(p: &Arc<Providers>, fake: &OAuthFake, channels: &[&str]) {
    let result = p
        .connect(
            "anthropic",
            channels.iter().map(|c| c.to_string()).collect(),
            true,
            LoginOwner::Local,
            false,
        )
        .await
        .unwrap();
    let authorized = fake.authorize(&result.url);
    p.code(
        "anthropic",
        &format!("{}#{}", oauth_fake::GOOD_CODE, authorized.state),
        &LoginOwner::Local,
    )
    .await
    .unwrap();
}

fn channels_of(broker: &SharedBroker, credential: &str) -> Option<Vec<String>> {
    broker
        .read()
        .unwrap()
        .get(credential)
        .map(|c| c.channels.clone())
}

fn serving(broker: &SharedBroker, channel: &str) -> Option<String> {
    broker
        .read()
        .unwrap()
        .inject_for_provider("anthropic", "anthropic", channel, "n1", "anthropic")
        .ok()
        .and_then(|injection| injection.authorization)
}

/// Each channel can be signed in to with its own account: a second sign-in
/// for another channel is held beside the first rather than replacing it,
/// each channel's requests carry its own token, each renews on its own, and
/// disconnecting one leaves the other.
#[tokio::test]
async fn a_sign_in_per_channel_keeps_each_channel_on_its_own() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());

    sign_in(&p, &fake, &["personal"]).await;
    sign_in(&p, &fake, &["work"]).await;
    assert_eq!(channels_of(&broker, "anthropic").unwrap(), ["personal"]);
    assert_eq!(channels_of(&broker, "anthropic@work").unwrap(), ["work"]);
    assert_eq!(
        serving(&broker, "personal").as_deref(),
        Some("Bearer sk-ant-access-1")
    );
    assert_eq!(
        serving(&broker, "work").as_deref(),
        Some("Bearer sk-ant-access-2")
    );
    assert_eq!(serving(&broker, "elsewhere"), None);

    let card = listed(&p, "anthropic");
    assert_eq!(card["state"], "connected");
    assert_eq!(card["channels"], serde_json::json!(["personal", "work"]));
    let sign_ins = card["sign_ins"].as_array().unwrap();
    assert_eq!(sign_ins.len(), 2, "{card}");
    assert_eq!(sign_ins[0]["credential"], "anthropic");
    assert_eq!(sign_ins[0]["channels"], serde_json::json!(["personal"]));
    assert_eq!(sign_ins[1]["credential"], "anthropic@work");
    assert_eq!(sign_ins[1]["channels"], serde_json::json!(["work"]));

    let later = tracon::store::now_ms() + 100 * 60 * 1000;
    assert_eq!(
        p.due_for_refresh(later),
        [
            ("anthropic".to_string(), "anthropic".to_string()),
            ("anthropic".to_string(), "anthropic@work".to_string()),
        ]
    );
    // The fake honours only the refresh token it issued last: the second
    // sign-in's.
    assert_eq!(
        p.refresh("anthropic", "anthropic@work").await.unwrap(),
        Refreshed::Renewed
    );
    assert_eq!(
        env(&broker, "anthropic@work", "ACCESS_TOKEN").as_deref(),
        Some("sk-ant-access-3")
    );
    assert_eq!(
        env(&broker, "anthropic", "ACCESS_TOKEN").as_deref(),
        Some("sk-ant-access-1")
    );
    assert_eq!(channels_of(&broker, "anthropic@work").unwrap(), ["work"]);

    assert!(matches!(
        p.disconnect("anthropic", None, &LoginOwner::Local)
            .await
            .unwrap_err(),
        ProviderError::Conflict(_)
    ));
    assert!(matches!(
        p.set_channels("anthropic", None, vec!["work".into()])
            .unwrap_err(),
        ProviderError::Conflict(_)
    ));
    p.disconnect("anthropic", Some("anthropic@work"), &LoginOwner::Local)
        .await
        .unwrap();
    assert!(channels_of(&broker, "anthropic@work").is_none());
    assert_eq!(
        serving(&broker, "personal").as_deref(),
        Some("Bearer sk-ant-access-1")
    );
    assert_eq!(serving(&broker, "work"), None);
}

/// A sign-in takes over only the channels it is made for: from a sign-in
/// serving more it takes those alone, one serving nothing else it replaces,
/// and moving a channel between sign-ins never leaves one serving none.
#[tokio::test]
async fn a_sign_in_takes_over_only_the_channels_it_is_made_for() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());

    sign_in(&p, &fake, &["personal", "work"]).await;
    sign_in(&p, &fake, &["work"]).await;
    assert_eq!(channels_of(&broker, "anthropic").unwrap(), ["personal"]);
    assert_eq!(channels_of(&broker, "anthropic@work").unwrap(), ["work"]);
    assert_eq!(
        serving(&broker, "personal").as_deref(),
        Some("Bearer sk-ant-access-1")
    );

    // Moving a channel takes it from the other sign-in; taking the other's
    // last is refused.
    p.set_channels(
        "anthropic",
        Some("anthropic@work"),
        vec!["work".into(), "ops".into()],
    )
    .unwrap();
    assert!(matches!(
        p.set_channels(
            "anthropic",
            Some("anthropic"),
            vec!["personal".into(), "work".into(), "ops".into()]
        )
        .unwrap_err(),
        ProviderError::Conflict(_)
    ));
    assert_eq!(channels_of(&broker, "anthropic").unwrap(), ["personal"]);
    p.set_channels(
        "anthropic",
        Some("anthropic"),
        vec!["personal".into(), "ops".into()],
    )
    .unwrap();
    assert_eq!(channels_of(&broker, "anthropic@work").unwrap(), ["work"]);

    // Signing in for everything both serve replaces both, under the name
    // the provider's entry gives.
    sign_in(&p, &fake, &["personal", "work", "ops"]).await;
    assert!(channels_of(&broker, "anthropic@work").is_none());
    assert_eq!(
        channels_of(&broker, "anthropic").unwrap(),
        ["personal", "work", "ops"]
    );
    assert_eq!(
        listed(&p, "anthropic")["sign_ins"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// A copy of a peer's sign-in is its origin's to change: a sign-in here for
/// one of its channels leaves it whole, and serves that channel ahead of it.
#[tokio::test]
async fn a_sign_in_here_serves_its_channel_ahead_of_a_peer_copy() {
    state::isolate();
    let fake = OAuthFake::start().await;
    let (p, broker, _bus) = providers(fake.endpoints());
    let mut copy = Credential {
        kind: KIND_OAUTH.into(),
        provider: Some("anthropic".into()),
        channels: vec!["personal".into(), "work".into()],
        nodes: vec!["n2".into(), "n1".into()],
        grant_id: Some(uuid::Uuid::now_v7().to_string()),
        grant_origin: Some("n2".into()),
        ..Default::default()
    };
    copy.env.insert("ACCESS_TOKEN".into(), "peer-access".into());
    broker.write().unwrap().put("anthropic", copy);

    sign_in(&p, &fake, &["work"]).await;
    assert_eq!(
        channels_of(&broker, "anthropic").unwrap(),
        ["personal", "work"]
    );
    assert_eq!(channels_of(&broker, "anthropic@work").unwrap(), ["work"]);
    assert_eq!(
        serving(&broker, "work").as_deref(),
        Some("Bearer sk-ant-access-1")
    );
    assert_eq!(
        serving(&broker, "personal").as_deref(),
        Some("Bearer peer-access")
    );
    let card = listed(&p, "anthropic");
    let sign_ins = card["sign_ins"].as_array().unwrap();
    assert_eq!(sign_ins[0]["channels"], serde_json::json!(["personal"]));
    assert_eq!(
        sign_ins[0]["bound"],
        serde_json::json!(["personal", "work"])
    );
    assert_eq!(sign_ins[0]["shared_with"], serde_json::json!(["n2"]));
}
