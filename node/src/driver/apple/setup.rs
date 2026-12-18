//! What every sandbox on a Mac starts from: the harness bundle fetched or
//! checked, and the base image pulled for the VMs' platform and pinned by
//! digest in `container`'s image store, as an image built here is too.

use serde::Deserialize;

use super::cli::ContainerCli;
use super::{AppleDriver, VM_ARCH, VM_PLATFORM};
use crate::boundary::HarnessImage;
use crate::config::Config;

impl AppleDriver {
    /// `image` as `name@sha256:…`, if `container` holds it.
    pub async fn identity_of(&self, image: &str) -> Option<String> {
        identity(self.cli.as_ref(), image).await
    }

    /// Every name the image store holds, with the digest it names.
    pub(super) async fn references(&self) -> Vec<(String, String)> {
        #[derive(Deserialize)]
        struct Listed {
            configuration: Named,
        }
        #[derive(Deserialize)]
        struct Named {
            name: String,
            descriptor: ListedDescriptor,
        }
        #[derive(Deserialize)]
        struct ListedDescriptor {
            digest: String,
        }
        let Ok(text) = self.container(&["image", "list", "--format", "json"]).await else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<Listed>>(&text)
            .unwrap_or_default()
            .into_iter()
            .map(|l| (l.configuration.name, l.configuration.descriptor.digest))
            .collect()
    }

    /// `image` by digest, runnable as such: `container` finds an image only
    /// by a reference its store holds, and asks the registry for any other,
    /// which for an image built here is nowhere. So the digest reference is
    /// added to the store as a tag of its own.
    pub async fn pin_locally(&self, image: &str) -> Option<String> {
        let pinned = self.identity_of(image).await?;
        if pinned != image
            && self
                .container(&["image", "inspect", &pinned])
                .await
                .is_err()
        {
            if let Err(error) = self.container(&["image", "tag", image, &pinned]).await {
                tracing::warn!(%image, %error, "could not name the image by its digest");
                return None;
            }
        }
        Some(pinned)
    }

    /// Why `container` cannot run anything right now, or `None`.
    pub async fn unavailable(&self) -> Option<String> {
        if !cfg!(target_os = "macos") {
            return Some("runtime.kind = \"apple\" needs a Mac".into());
        }
        match self.container(&["system", "status"]).await {
            Ok(_) => None,
            Err(error) => Some(format!(
                "container's services are not running ({error}); start them with \
                 `container system start`"
            )),
        }
    }

    /// The bundle fetched or checked, and the base image pulled and pinned:
    /// what every sandbox here starts from. `Ok(true)` when anything was
    /// fetched or pulled.
    pub async fn converge_images(&self) -> Result<bool, String> {
        if let Some(why) = self.unavailable().await {
            return Err(why);
        }
        let fetched = match crate::bundle::ensure(&self.cfg).await {
            Ok(Some(crate::bundle::Ensured::Fetched(path))) => {
                tracing::info!(bundle = %path.display(), "fetched the harness bundle for this release");
                true
            }
            Ok(_) => false,
            Err(error) => return Err(format!("harness bundle: {error}")),
        };
        let configured = self.cfg.sandbox.base_image_ref();
        let pinned = self.converge_base(&configured).await;
        crate::sandbox_images::set_base_stage(None);
        let (pinned, pulled) = pinned?;
        crate::sandbox_images::pin(&configured, &pinned);
        let browser = crate::service_bundle::converge(&self.cfg).await?;
        Ok(fetched || pulled || browser)
    }

    /// `configured` pulled for the sandbox's platform, without pinning it in
    /// this process: what `tracon update` fetches for the next release's
    /// node before it restarts into it.
    pub async fn pull_base(&self, configured: &str) -> Result<(String, bool), String> {
        if let Some(why) = self.unavailable().await {
            return Err(why);
        }
        let pulled = self.converge_base(configured).await;
        crate::sandbox_images::set_base_stage(None);
        pulled
    }

    /// The base resolved for the sandbox's platform, pulled if it is not held,
    /// and the reference to pin it by; `true` when it pulled. Each stage is
    /// told to the runtime check as it starts (`sandbox_images::BaseStage`).
    async fn converge_base(&self, configured: &str) -> Result<(String, bool), String> {
        use crate::sandbox_images::{set_base_stage, BaseStage};
        set_base_stage(Some(BaseStage::Resolving));
        let registry = crate::boundary::registry::Registry::new(None);
        let resolved = match crate::sandbox_images::resolve_base(&registry, configured, VM_ARCH)
            .await
        {
            Ok(resolved) => resolved,
            Err(error) => {
                tracing::warn!(image = %configured, %error, "could not resolve the sandbox base's {VM_PLATFORM} manifest; pinning it as container holds it");
                None
            }
        };
        match resolved {
            Some(target) => self.pull_platform(configured, &target).await,
            None => {
                let mut pulled = false;
                if self.identity_of(configured).await.is_none() {
                    tracing::info!(image = %configured, "pulling the sandbox base image");
                    set_base_stage(Some(BaseStage::Pulling(configured.to_string())));
                    self.container(&["image", "pull", "--platform", VM_PLATFORM, configured])
                        .await
                        .map_err(|error| format!("pull {configured}: {error}"))?;
                    pulled = true;
                }
                let pinned = self
                    .pin_locally(configured)
                    .await
                    .ok_or_else(|| format!("{configured} has no digest to pin"))?;
                Ok((pinned, pulled))
            }
        }
    }

    /// `target`, the arm64 manifest `configured` resolved to, held under its
    /// own digest; `true` when it pulled. Pulled by that digest, so nothing
    /// of another platform comes with it. A `container` that cannot pull a
    /// platform's manifest by digest pulls `configured` for the platform and
    /// names it by `target`.
    pub(super) async fn pull_platform(
        &self,
        configured: &str,
        target: &str,
    ) -> Result<(String, bool), String> {
        if self.container(&["image", "inspect", target]).await.is_ok() {
            // Held already, perhaps under another release's tag (a base whose
            // digest did not change): make sure it is named as configured too.
            self.name_as_configured(configured, target).await;
            return Ok((target.to_string(), false));
        }
        tracing::info!(image = %target, "pulling the sandbox base image for {VM_PLATFORM}");
        crate::sandbox_images::set_base_stage(Some(crate::sandbox_images::BaseStage::Pulling(
            target.to_string(),
        )));
        let by_digest = self
            .container(&["image", "pull", "--platform", VM_PLATFORM, target])
            .await;
        if let Err(error) = by_digest {
            tracing::warn!(image = %target, %error, "could not pull the base by its platform's digest; pulling it as configured");
            crate::sandbox_images::set_base_stage(Some(crate::sandbox_images::BaseStage::Pulling(
                configured.to_string(),
            )));
            self.container(&["image", "pull", "--platform", VM_PLATFORM, configured])
                .await
                .map_err(|error| format!("pull {configured}: {error}"))?;
            self.container(&["image", "tag", configured, target])
                .await
                .map_err(|error| format!("tag {configured} as {target}: {error}"))?;
        } else {
            self.name_as_configured(configured, target).await;
        }
        Ok((target.to_string(), true))
    }

    /// The digest `container` says `image` is held as, if it holds it.
    async fn descriptor_digest(&self, image: &str) -> Option<String> {
        let text = self.container(&["image", "inspect", image]).await.ok()?;
        let inspected: Vec<InspectedImage> = serde_json::from_str(&text).ok()?;
        Some(inspected.first()?.configuration.descriptor.digest.clone())
    }

    /// Name `target` (the base's platform manifest, held) as `configured`
    /// when that tag does not already name the same image, so a start that
    /// cannot reach the registry still finds the base by its configured
    /// reference. A digest reference names itself. A failure is only a
    /// warning: the base is still pinned by digest for this run.
    async fn name_as_configured(&self, configured: &str, target: &str) {
        if configured.contains('@') {
            return;
        }
        let named = self.descriptor_digest(configured).await;
        if named.is_some() && named == self.descriptor_digest(target).await {
            return;
        }
        if let Err(error) = self.container(&["image", "tag", target, configured]).await {
            tracing::warn!(image = %target, %error, "could not name the base as configured");
        }
    }

    /// One image for every harness: the base, which the bundle completes.
    pub(super) async fn harness_images_of(&self, cfg: &Config) -> Vec<HarnessImage> {
        let image = crate::sandbox_images::base_image(cfg);
        let state = match self.identity_of(&image).await {
            Some(_) => "current",
            None => "missing",
        };
        crate::adapter::KNOWN
            .iter()
            .map(|id| HarnessImage {
                harness_id: id.to_string(),
                image: image.clone(),
                state,
            })
            .collect()
    }
}

/// What `container image inspect` says of an image, as far as it is read.
#[derive(Deserialize)]
struct InspectedImage {
    configuration: ImageConfiguration,
}

#[derive(Deserialize)]
struct ImageConfiguration {
    descriptor: ImageDescriptor,
}

#[derive(Deserialize)]
struct ImageDescriptor {
    digest: String,
}

/// `image` as `name@sha256:…`, the reference a later tag cannot move, if
/// `container` holds it. A name already pinned keeps its name.
pub(super) async fn identity(cli: &dyn ContainerCli, image: &str) -> Option<String> {
    let text = cli
        .run(&["image".into(), "inspect".into(), image.into()])
        .await
        .ok()?;
    let inspected: Vec<InspectedImage> = serde_json::from_str(&text).ok()?;
    // A digest reference the store holds is its own identity: the base is
    // pinned by its platform's manifest, which the store may keep under an
    // index of its own making.
    if image.contains('@') && crate::config::immutable_image(image).is_ok() {
        return Some(image.to_string());
    }
    let digest = &inspected.first()?.configuration.descriptor.digest;
    let name = image_name(image);
    let identity = format!("{name}@{digest}");
    crate::config::immutable_image(&identity)
        .is_ok()
        .then_some(identity)
}

/// A reference without its tag or digest: a tag is the last `:` after the
/// last `/`, and a registry's port is not one.
pub(crate) fn image_name(image: &str) -> &str {
    match image.split_once('@') {
        Some((name, _)) => name,
        None => match image.rsplit_once(':') {
            Some((name, tag)) if !tag.contains('/') => name,
            _ => image,
        },
    }
}
