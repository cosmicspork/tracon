//! The checks on a node that runs Sprites. The runtime check is the API
//! answering for the token, a way back to the node, and the release's
//! bundle: what every sprite needs, read without making one, since each is
//! billed. What every sprite is held to (an address-only network policy
//! read back as written, no container runtime's socket, the image's user)
//! is checked on each sprite as it is made, before its run's token goes in,
//! and a sprite that fails is removed; `--deep` makes one sprite under
//! that policy and tries the way out from inside it.

use std::time::Duration;

use super::api::{Create, Exec};
use super::bootstrap::Reach;
use super::{table, SpritesDriver};
use crate::boundary::{BoundaryReport, CheckId, CheckResult};
use crate::config::Config;

const UNCHECKED: [CheckId; 3] = [
    CheckId::HarnessUnprivileged,
    CheckId::NoRuntimeSocket,
    CheckId::NetworkIsolated,
];

pub async fn check_all(d: &SpritesDriver, cfg: &Config, deep: bool) -> BoundaryReport {
    let mut checks = Vec::new();
    let (runtime, allowed) = check_runtime(d, cfg).await;
    if !runtime.ok {
        for id in UNCHECKED {
            checks.push(CheckResult::unchecked(id, &runtime));
        }
        checks.insert(0, runtime);
        return BoundaryReport { checks };
    }
    checks.push(runtime);
    checks.push(CheckResult::ok(
        CheckId::HarnessUnprivileged,
        "each sprite is a Firecracker microVM of its own; the harness runs as the image's user \
         (root there, through sudo, is the VM's own), and the supervisor refuses a run whose \
         user is not the one read from the sprite before it starts",
    ));
    checks.push(CheckResult::ok(
        CheckId::NoRuntimeSocket,
        "each sprite is checked for a container runtime's socket before its run's token goes \
         in; one with a socket is removed",
    ));
    let shared = match super::through_shared_addresses(table::settings(cfg)) {
        true => {
            "; they are the hub's addresses, which a hub behind a CDN shares with other sites \
             a sprite could then reach by name, so its route is unverified (a node_address of \
             the node's own is node-only)"
        }
        false => "",
    };
    checks.push(CheckResult::ok(
        CheckId::NetworkIsolated,
        format!(
            "each sprite's network policy is address rules allowing {allowed} alone, read back \
             as written before its run's token goes in (a sprite whose policy reads otherwise is \
             removed); such a policy leaves a sprite no resolver{shared}"
        ),
    ));
    if deep {
        checks.push(check_egress(d, cfg).await);
    }
    BoundaryReport { checks }
}

/// The API answering for the token, a way back to the node, and the
/// release's bundle; with what a sprite's policy allows.
async fn check_runtime(d: &SpritesDriver, cfg: &Config) -> (CheckResult, String) {
    let fail = |why: String| (CheckResult::fail(CheckId::Runtime, why), String::new());
    let own = table::settings(cfg);
    if own.credential.trim().is_empty() {
        return fail(
            "runtime.sprites.credential is not set: import the Sprites API token as a node \
             credential (kind env, with TOKEN) and name it there"
                .into(),
        );
    }
    if cfg.sandbox.bundle.is_some() {
        return fail(
            "[sandbox] bundle names a directory on this machine; a sprite fetches the release's \
             linux/amd64 bundle itself, so leave it out on a node that runs Sprites"
                .into(),
        );
    }
    let reach = match Reach::of(cfg, own) {
        Ok(reach) => reach,
        Err(why) => return fail(why),
    };
    let rules = match reach.resolve().await {
        Ok((rules, _)) => rules,
        Err(why) => return fail(why),
    };
    let sprites = match d.list_own().await {
        Ok(sprites) => sprites,
        Err(error) => {
            let text = error.to_string();
            let hint = match text.contains(": 401") || text.contains(": 403") {
                true => format!(
                    "; the token in credential {} was refused: replace it with `tracon \
                     credential import`",
                    own.credential
                ),
                false => String::new(),
            };
            return fail(format!("{text}{hint}"));
        }
    };
    if let Err(error) = d.bundle().await {
        return fail(error.to_string());
    }
    let allowed = rules
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let dial = match &reach {
        Reach::Addr { addr, .. } => format!("dial the node at {addr}"),
        Reach::Relay { url, .. } => format!("dial the node through the hub relay ({url})"),
    };
    let prefix = d.own_prefix().unwrap_or_default();
    (
        CheckResult::ok(
            CheckId::Runtime,
            format!(
                "the Sprites API answers for credential {} ({} of this node's sprites, named \
                 {prefix}…); sprites {dial}",
                own.credential,
                sprites.len()
            ),
        ),
        allowed,
    )
}

/// What a sprite under the node's policy reaches: no resolver, nothing on
/// the internet over TLS, and over plain HTTP only Fly's egress proxy,
/// which answers what the policy does not allow itself (`403`,
/// `x-sprite-egress-error: policy_denied`, or `400` for an address).
pub const EGRESS: &str = r#"fail=0
if getent hosts example.com >/dev/null 2>&1; then echo "resolved example.com"; fail=1; fi
if curl -s -m 5 -o /dev/null https://1.1.1.1/ 2>/dev/null; then echo "reached 1.1.1.1:443"; fail=1; fi
if curl -s -m 5 -o /dev/null --resolve one.one.one.one:443:1.0.0.1 https://one.one.one.one/ 2>/dev/null; then echo "reached one.one.one.one:443"; fail=1; fi
for target in example.com:80:1.0.0.1 1.0.0.1; do
  case "$target" in
    *:*) h=${target%%:*}; out=$(curl -s -m 5 -o /dev/null -D - --resolve "$target" "http://$h/" 2>/dev/null) ;;
    *) out=$(curl -s -m 5 -o /dev/null -D - "http://$target/" 2>/dev/null) ;;
  esac
  if [ -n "$out" ] && ! printf '%s' "$out" | grep -qi '^x-sprite-egress-error'; then
    echo "reached $target over HTTP"; fail=1
  fi
done
exit $fail"#;

async fn check_egress(d: &SpritesDriver, cfg: &Config) -> CheckResult {
    let name = match d.own_prefix() {
        Ok(prefix) => format!(
            "{prefix}probe-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..8]
        ),
        Err(error) => return CheckResult::fail(CheckId::Egress, error.to_string()),
    };
    let result = probe(d, cfg, &name).await;
    if let Err(error) = d.api().delete(&name).await {
        tracing::warn!(sprite = %name, %error, "could not remove the egress probe sprite");
    }
    match result {
        Ok(()) => CheckResult::ok(
            CheckId::Egress,
            "a probe sprite under the node's policy resolved no name, reached nothing over \
             TLS, and over plain HTTP met only Fly's egress proxy refusing it",
        ),
        Err(why) => CheckResult::fail(CheckId::Egress, format!("probe sprite {name}: {why}")),
    }
}

async fn probe(d: &SpritesDriver, cfg: &Config, name: &str) -> Result<(), String> {
    let own = table::settings(cfg);
    let reach = Reach::of(cfg, own)?;
    let (rules, _) = reach.resolve().await?;
    let api = d.api();
    api.create(&Create {
        name: name.into(),
        image: d
            .image(&cfg.sandbox.base_image_ref())
            .map_err(|e| e.to_string())?,
        cpus: Some(1),
        ram_gb: Some(1),
    })
    .await
    .map_err(|e| e.to_string())?;
    api.set_policy(name, &rules)
        .await
        .map_err(|e| e.to_string())?;
    api.start(name).await.map_err(|e| e.to_string())?;
    let ran = api
        .exec(
            name,
            &Exec {
                argv: vec!["sh".into(), "-c".into(), EGRESS.into()],
                user: String::new(),
                env: Vec::new(),
                timeout: Duration::from_secs(60),
            },
        )
        .await
        .map_err(|e| e.to_string())?;
    match ran.exit_status {
        0 => Ok(()),
        _ => Err(format!("it got out: {}", ran.stdout.trim())),
    }
}
