//! What every sandbox on a Podman node starts from: the harness bundle for
//! this release, and the stock base pulled into Podman and pinned
//! (`crate::sandbox_images` keeps the pin).

use crate::config::Config;

use super::cli::{image_identity, podman};

/// Whether this node's own Podman converges and runs the stock base and the
/// bundle: a node that declares Podman, whose every sandbox there runs on
/// them.
pub fn enabled(cfg: &Config) -> bool {
    cfg.runtime.declares(crate::provider::ProviderKind::Podman)
}

/// What a Podman boundary's converge brings in: the bundle for this
/// release, and the base image pulled and pinned. `Ok(true)` when it
/// fetched or pulled anything.
pub async fn converge(cfg: &Config) -> Result<bool, String> {
    if !enabled(cfg) {
        return Ok(false);
    }
    let fetched = match crate::bundle::ensure(cfg).await {
        Ok(Some(crate::bundle::Ensured::Fetched(path))) => {
            tracing::info!(bundle = %path.display(), "fetched the harness bundle for this release");
            true
        }
        Ok(_) => false,
        Err(error) => return Err(format!("harness bundle: {error}")),
    };
    let configured = cfg.sandbox.base_image_ref();
    let (pinned, pulled) = pin_base(&configured).await?;
    crate::sandbox_images::pin(&configured, &pinned);
    Ok(fetched || pulled)
}

/// The base pulled into Podman for this host's architecture alone, pinned
/// by that architecture's manifest; `true` when it pulled. A registry that
/// cannot be asked (offline, or a credential only Podman holds) leaves it to
/// Podman to pull as configured, and what it holds is pinned.
pub async fn pin_base(configured: &str) -> Result<(String, bool), String> {
    async fn held(image: &str) -> bool {
        podman(&["image", "exists", image]).await.is_ok()
    }
    let arch = crate::boundary::registry::host_architecture();
    let platform = format!("linux/{arch}");
    let registry = crate::boundary::registry::Registry::new(None);
    let resolved = match crate::sandbox_images::resolve_base(&registry, configured, arch).await {
        Ok(resolved) => resolved,
        Err(error) => {
            tracing::warn!(image = %configured, %error, "could not resolve the sandbox base's {platform} manifest; pinning it as Podman holds it");
            None
        }
    };
    let Some(target) = resolved else {
        let mut pulled = false;
        if !held(configured).await {
            tracing::info!(image = %configured, "pulling the sandbox base image");
            podman(&["pull", "--quiet", "--platform", &platform, configured])
                .await
                .map_err(|error| format!("pull {configured}: {error}"))?;
            pulled = true;
        }
        let pinned = image_identity(configured)
            .await
            .ok_or_else(|| format!("{configured} has no digest to pin"))?;
        return Ok((pinned, pulled));
    };
    let mut pulled = false;
    if !held(&target).await {
        tracing::info!(image = %target, "pulling the sandbox base image for {platform}");
        podman(&["pull", "--quiet", "--platform", &platform, &target])
            .await
            .map_err(|error| format!("pull {target}: {error}"))?;
        pulled = true;
    }
    // Named as configured too, so a start that cannot reach the registry
    // still finds it.
    if !configured.contains('@') {
        podman(&["tag", &target, configured])
            .await
            .map_err(|error| format!("tag {target} as {configured}: {error}"))?;
    }
    Ok((target, pulled))
}

/// What [`converge`] depends on, for `Backend::definitions`: a change is a
/// reason to converge again.
pub fn definitions(cfg: &Config) -> String {
    if !enabled(cfg) {
        return String::new();
    }
    format!(
        "sandbox-images\0{}\0{}\0{}",
        env!("CARGO_PKG_VERSION"),
        crate::bundle::effective(cfg)
            .map(|path| path.display().to_string())
            .unwrap_or_default(),
        cfg.sandbox.base_image_ref()
    )
}

/// Every prepared snapshot image the runtime holds: pinned
/// (`name@sha256:…`, as the store records it) and as `podman image rm` takes
/// it.
pub async fn snapshot_images() -> Vec<(String, String)> {
    let filter = format!("label={}", crate::sandbox_images::KEY_LABEL);
    let Ok(out) = podman(&[
        "images",
        "--filter",
        &filter,
        "--format",
        "{{.Repository}} {{.Digest}} {{.ID}}",
    ])
    .await
    else {
        return Vec::new();
    };
    // Every node on the host labels its snapshots alike; only the name says
    // which are this node's.
    let ours = format!("{}-", crate::sandbox_images::snapshot_repo());
    out.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let (name, digest, id) = (fields.next()?, fields.next()?, fields.next()?);
            (name.starts_with(&ours) || name == crate::sandbox_images::snapshot_repo())
                .then(|| (format!("{name}@{digest}"), id.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_podman_node_runs_the_sandbox_images() {
        let mut cfg = Config::on("podman");
        assert!(enabled(&cfg));
        assert!(!enabled(&Config::default()));
        assert!(definitions(&cfg).starts_with("sandbox-images"));
        crate::config::validate_sandbox(&cfg).unwrap();
        cfg.sandbox.release_url = Some("ftp://example".into());
        assert!(crate::config::validate_sandbox(&cfg).is_err());
        let kube = Config::on("kubernetes");
        assert!(!enabled(&kube));
        assert_eq!(definitions(&kube), "");
    }
}
