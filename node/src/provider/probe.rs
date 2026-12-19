//! `tracon sandbox probe`: make one sandbox with a provider, connect to it
//! over the sandbox protocol, run a command in it, read its isolation back
//! from the provider, and remove it. A check that a provider works on this
//! host, end to end, before any session depends on it.
//!
//! On Kubernetes it runs inside the node's pod (`kubectl exec`), with the
//! node's own pod facts, client and `[runtime.kubernetes]` settings: one
//! sandbox pod beside the node's, which dials this process on the sandbox
//! port and fetches the bundle there, held to the sandbox NetworkPolicy the
//! deployment carries, which `verify_isolation` reads back. It is for a pod
//! whose node is not serving yet: a node serving its sandboxes holds the
//! port, and its boundary check covers the same ground.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Context as _, Result};
use tracon_sandbox::node::{SandboxServer, ServerOptions};
use tracon_sandbox::protocol::SpawnSpec;
use tracon_sandbox::tls::NodeIdentity;

use super::capabilities::{Dns, Route};
use super::{Bootstrap, Capabilities, Handle, ProviderKind, Resources};
use crate::driver::{CreateSpec, Driver, BUNDLE_TARGET};

/// How long the sandbox has to start and take the node's connection.
const CONNECT_WITHIN: Duration = Duration::from_secs(60);

pub struct ProbeOptions {
    pub provider: ProviderKind,
    /// The image to run; `None` is the runtime's own default
    /// (`Driver::probe_image`).
    pub image: Option<String>,
    /// The harness bundle for the provider's architecture, holding
    /// `bin/tracon-sandbox`. `None` is this release's for this host, fetched
    /// and checked as the node fetches its own.
    pub bundle: Option<PathBuf>,
    /// Leave the sandbox running afterwards, for a look inside.
    pub keep: bool,
    /// What to call the sandbox, where the provider names it as asked.
    pub name: Option<String>,
}

/// What one probe saw. Each line is printed as it happens.
pub async fn run(options: ProbeOptions) -> Result<()> {
    let cfg = crate::config::Config::load()
        .map_err(|error| anyhow::anyhow!("node.toml does not load: {error}"))?;
    let def = crate::driver::registry::of(options.provider)
        .ok_or_else(|| anyhow::anyhow!("no {} driver", options.provider.as_str()))?;
    if let Some(why) = (def.build)(&Arc::new(cfg.clone()), &Default::default()).probe_refused() {
        bail!("{} cannot be probed from here: {why}", def.name);
    }
    let bundle = match &options.bundle {
        Some(bundle) => bundle.clone(),
        None => {
            let ensured = crate::bundle::ensure_release(&cfg)
                .await
                .context("fetch this release's harness bundle (or pass --bundle)")?;
            line("bundle", ensured.path().display().to_string());
            ensured.path().to_path_buf()
        }
    };
    let bundle = bundle
        .canonicalize()
        .with_context(|| format!("bundle {}", bundle.display()))?;
    // The boundary this node's configuration describes: its network,
    // gateway and proxy, as a session's sandbox gets them.
    let mut probed = cfg.clone();
    probed.sandbox.bundle = Some(bundle.clone());
    let probed = Arc::new(probed);
    let driver = (def.build)(&probed, &Default::default());
    let image = options
        .image
        .clone()
        .unwrap_or_else(|| driver.probe_image(&cfg));
    let name = driver
        .probe_name(options.name.as_deref())
        .map_err(anyhow::Error::msg)?;
    driver.probe_ready().await.map_err(anyhow::Error::msg)?;
    let supervisor = bundle.join("bin/tracon-sandbox");
    if !supervisor.is_file() {
        bail!(
            "{} is missing: build tracon-sandbox for the provider's architecture into the bundle",
            supervisor.display()
        );
    }

    // A throwaway identity: the probe is its own node for one run.
    let identity = NodeIdentity::generate()?;
    let server = SandboxServer::new(&identity, ServerOptions::default())?;
    let bootstrap = Bootstrap {
        run: "probe".into(),
        cert_pin: server.pin().to_string(),
        token: server.tokens().issue("probe"),
    };

    let started = Instant::now();
    let handle = driver
        .create(&CreateSpec {
            harness: &probed.harness.id,
            name: name.as_deref(),
            image: &image,
            resources: &Resources::default(),
            mounts: &[],
            bootstrap: &bootstrap,
            labels: &crate::runner::RunLabels::of(crate::runner::RunKind::Probe),
            shape: super::Shape::Probe,
        })
        .await
        .context("create")?;
    line("created", format!("{} in {}", handle.0, ms(started)));

    // Interrupted, the sandbox is still removed (unless it is to be kept).
    let outcome = tokio::select! {
        outcome = exercise(driver.as_ref(), &server, &handle) => outcome,
        _ = tokio::signal::ctrl_c() => Err(anyhow::anyhow!("interrupted")),
    };
    match options.keep {
        true => line("kept", handle.0.clone()),
        false => {
            driver.destroy(&handle).await.context("destroy")?;
            line("destroyed", handle.0.clone());
        }
    }
    let caps = outcome?;
    if caps.route != Route::NodeOnly || caps.dns != Dns::None {
        bail!(
            "the sandbox has another way out: route {}, dns {}",
            caps.route.as_str(),
            caps.dns.as_str()
        );
    }
    println!("probe passed");
    Ok(())
}

async fn exercise(
    driver: &dyn Driver,
    server: &SandboxServer,
    handle: &Handle,
) -> Result<Capabilities> {
    let started = Instant::now();
    let conn = driver
        .connect(handle, server, CONNECT_WITHIN)
        .await
        .context("connect to the sandbox")?;
    let info = conn.info();
    line(
        "connected",
        format!(
            "in {}: tracon-sandbox {} on {}, pid {}{}",
            ms(started),
            info.version,
            info.arch,
            info.pid,
            if info.init { " (init)" } else { "" }
        ),
    );

    let started = Instant::now();
    let script = format!(
        "uname -sm; id -u; if touch {BUNDLE_TARGET}/.probe 2>/dev/null; then echo bundle-writable; else echo bundle-read-only; fi"
    );
    let output = conn
        .spawn(SpawnSpec::new(["sh", "-c", script.as_str()]))
        .await?
        .output()
        .await?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    line(
        "ran",
        format!("in {}: {}", ms(started), stdout.trim().replace('\n', " | ")),
    );
    if !output.status.success() {
        bail!(
            "the command failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    if stdout.contains("bundle-writable") {
        bail!("the sandbox could write to the bundle");
    }

    let observed = driver.observe(handle).await.context("verify isolation")?;
    let caps = observed.isolation.context("verify isolation")?;
    line(
        "isolation",
        format!(
            "tier {}, route {}, dns {}, privilege {}, runtime socket {}, image {}",
            caps.tier.as_str(),
            caps.route.as_str(),
            caps.dns.as_str(),
            caps.privilege.as_str(),
            caps.runtime_socket.as_str(),
            caps.image_identity.as_str()
        ),
    );
    let network = observed.network?;
    line("routes", network.destinations.join(", "));
    let image = observed.image?;
    line("image", format!("{image:?}"));
    conn.shutdown().await.context("shut the sandbox down")?;
    Ok(caps)
}

fn line(what: &str, detail: String) {
    println!("{what:<10} {detail}");
}

fn ms(since: Instant) -> String {
    format!("{} ms", since.elapsed().as_millis())
}
