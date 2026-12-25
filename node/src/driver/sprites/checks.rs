//! The checks on a node that runs Sprites. The runtime check is the API
//! answering for the token and the bundle every sprite is given: what every
//! sprite needs, read without making one, since each is billed. What every
//! sprite is held to (a network policy denying everything, read back as
//! written; no container runtime's socket; the image's user) is checked on
//! each sprite as it is made, before its run's token goes in, and a sprite
//! that fails is removed; `--deep` makes one sprite under that policy and
//! tries the way out from inside it.

use std::time::Duration;

use super::api::{Create, Exec};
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
    let runtime = check_runtime(d, cfg).await;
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
    checks.push(CheckResult::ok(
        CheckId::NetworkIsolated,
        "each sprite's network policy is one rule denying every domain, read back as exactly \
         that before anything secret goes into the sprite or anything from its bundle runs (one \
         whose policy reads otherwise is removed): it reaches nothing, the node included, and \
         has no resolver; the node connects in to it through the Sprites API",
    ));
    if deep {
        checks.push(check_egress(d, cfg).await);
    }
    BoundaryReport { checks }
}

/// The API answering for the token, and the bundle the node gives each
/// sprite.
async fn check_runtime(d: &SpritesDriver, cfg: &Config) -> CheckResult {
    let fail = |why: String| CheckResult::fail(CheckId::Runtime, why);
    let own = table::settings(cfg);
    if own.credential.trim().is_empty() {
        return fail(
            "runtime.sprites.credential is not set: import the Sprites API token as a node \
             credential (kind env, with TOKEN) and name it there"
                .into(),
        );
    }
    let sprites = match listed(d, own).await {
        Ok(sprites) => sprites,
        Err(why) => return fail(why),
    };
    let (dir, version) = match d.given().await {
        Ok(given) => given,
        Err(error) => return fail(error.to_string()),
    };
    let from = match &cfg.sandbox.bundle {
        Some(_) => format!("[sandbox] bundle {}", dir.display()),
        None => "this release's, fetched and checked".to_string(),
    };
    let given = match d.not_fetched() {
        None => format!(
            "each sprite fetches this release's archive itself just before it is closed, \
             and unpacks it only once it is, checked against the release's .sha256; where \
             that fails the node writes in its {} harness bundle {version} ({from})",
            super::deliver::ARCH
        ),
        Some(why) => format!(
            "the node writes in its {} harness bundle {version} ({from}), since {why}",
            super::deliver::ARCH
        ),
    };
    let prefix = d.own_prefix().unwrap_or_default();
    CheckResult::ok(
        CheckId::Runtime,
        format!(
            "the Sprites API answers for credential {} ({sprites} of this node's sprites, named \
             {prefix}…); the node connects in to each sprite through the API; {given}",
            own.credential,
        ),
    )
}

/// How many of this node's sprites the API lists, or why it would not.
async fn listed(d: &SpritesDriver, own: &table::SpritesRuntime) -> Result<usize, String> {
    match d.list_own().await {
        Ok(sprites) => Ok(sprites.len()),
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
            Err(format!("{text}{hint}"))
        }
    }
}

/// What a sprite under the deny rule reaches: no resolver, nothing on
/// the internet over TLS, and over plain HTTP only Fly's egress proxy,
/// which answers what the policy does not allow itself (`403`,
/// `x-sprite-egress-error: policy_denied`, or `400` for an address), as
/// seen on the live API.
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
            "a probe sprite whose policy denies every domain, read back as exactly that, resolved \
             no name, reached nothing over TLS, and over plain HTTP met only Fly's egress proxy refusing it",
        ),
        Err(why) => CheckResult::fail(CheckId::Egress, format!("probe sprite {name}: {why}")),
    }
}

async fn probe(d: &SpritesDriver, cfg: &Config, name: &str) -> Result<(), String> {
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
    d.close(name).await.map_err(|e| e.to_string())?;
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
