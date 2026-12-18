//! `podman build`: a repository's image, built where its runs find it, with
//! the network its steps get held to the hosts the operator named.

use async_trait::async_trait;

use super::cli::{guarded_podman, podman, podman_at, resolve_podman_env};
use super::PodmanDriver;
use crate::boundary::{
    log_tail, BuildEgress, BuildFailure, BuiltImage, ImageBuild, ImageBuilder, ImageStore,
    BUILD_PROXY_VARS,
};
use crate::driver::Driver as _;

/// The `podman build` arguments that hold a build's `RUN` steps to the
/// node's egress proxy on loopback `port`: a network namespace whose only
/// route is that one port spliced to the node's loopback (no interface, no
/// DNS), and the proxy variables taken from podman's own environment, so the
/// grant's credentials are on no argv. The host's own proxy settings are not
/// passed through.
pub(crate) fn build_egress_args(port: u16) -> Vec<String> {
    let mut args = vec![
        "--network".to_string(),
        format!("pasta:--splice-only,-T,{port}"),
        "--http-proxy=false".to_string(),
    ];
    for name in BUILD_PROXY_VARS {
        args.extend(["--build-arg".to_string(), name.to_string()]);
    }
    args
}

impl PodmanDriver {
    /// `podman build`, with its steps held to the proxy at loopback `port`
    /// through `proxy` (the grant's URL) when `egress` is given.
    async fn build_in(
        &self,
        build: ImageBuild<'_>,
        egress: Option<(u16, &str)>,
    ) -> Result<BuiltImage, BuildFailure> {
        let bin = match guarded_podman(&resolve_podman_env(&self.cfg)) {
            Ok(bin) => bin,
            Err(error) => {
                return Err(BuildFailure {
                    error: format!("podman build: {error}"),
                    ..Default::default()
                })
            }
        };
        let mut command = podman_at(&bin);
        command.arg("build");
        for (name, value) in build.labels {
            command.arg("--label").arg(format!("{name}={value}"));
        }
        if let Some((port, proxy)) = egress {
            command.args(build_egress_args(port));
            for name in BUILD_PROXY_VARS {
                command.env(name, proxy);
            }
        }
        command
            .arg("-f")
            .arg(build.containerfile)
            .arg("-t")
            .arg(build.tag)
            .arg(build.context)
            .stdin(std::process::Stdio::null())
            // A build abandoned at its deadline must not keep running.
            .kill_on_drop(true);
        let failure = |error: String, log: &[u8]| BuildFailure {
            error,
            log_tail: log_tail(log),
            ..Default::default()
        };
        // A failed build's layers carry no label and no name, so they are
        // removed as it fails or never (#1410).
        let begun = super::images::begin_build().await;
        let built = self.run_build(command, &build, failure).await;
        if built.is_err() {
            begun.failed(build.tag).await;
        }
        built
    }

    async fn run_build(
        &self,
        mut command: tokio::process::Command,
        build: &ImageBuild<'_>,
        failure: impl Fn(String, &[u8]) -> BuildFailure,
    ) -> Result<BuiltImage, BuildFailure> {
        let out = match tokio::time::timeout(build.timeout, command.output()).await {
            Ok(Ok(out)) => out,
            Ok(Err(error)) => return Err(failure(format!("podman build: {error}"), &[])),
            Err(_) => {
                return Err(failure(
                    format!(
                        "the build did not finish in {} minutes",
                        build.timeout.as_secs() / 60
                    ),
                    &[],
                ))
            }
        };
        let log = [out.stdout, out.stderr].concat();
        if !out.status.success() {
            let exit = out.status.code().unwrap_or(-1);
            return Err(failure(format!("podman build exited {exit}"), &log));
        }
        let Some(image) = ImageStore::identity(self, build.tag).await else {
            return Err(failure(
                format!("the runtime reported no digest for {}", build.tag),
                &log,
            ));
        };
        Ok(BuiltImage {
            image,
            log_tail: log_tail(&log),
        })
    }
}

#[async_trait]
impl ImageBuilder for PodmanDriver {
    async fn build(&self, build: ImageBuild<'_>) -> Result<BuiltImage, BuildFailure> {
        self.build_in(build, None).await
    }

    /// The steps reach the node's egress proxy through a listener of this
    /// build's own on the node's loopback, under a grant of exactly `hosts`:
    /// a route that needs no gateway container, so it is the same with
    /// `sandbox_tunnels` as without. Both go when the build ends.
    async fn build_with_egress(
        &self,
        build: ImageBuild<'_>,
        hosts: &[String],
    ) -> Result<BuiltImage, BuildFailure> {
        // Gone with the build, however it ends, abandoned at its deadline
        // included.
        let serving = BuildEgress::serve(&self.grants, self.egress_refusal(), hosts).await?;
        let (port, proxy) = (serving.port, serving.proxy(serving.port));
        self.build_in(build, Some((port, &proxy))).await
    }
}

#[async_trait]
impl ImageStore for PodmanDriver {
    async fn exists(&self, image: &str) -> bool {
        podman(&["image", "exists", image]).await.is_ok()
    }

    async fn identity(&self, image: &str) -> Option<String> {
        super::cli::image_identity(image).await
    }

    /// A pinned `name@sha256:…` goes with every tag of that name on the
    /// image. Each build has a tag of its own, so a cached rebuild that made
    /// the same image again left it under two, and Podman refuses to remove
    /// an image with more than one name by its digest. All but the last are
    /// taken off first; the last goes with the image, or stays with it while
    /// a container uses it, so the digest still resolves for that one.
    async fn remove(&self, image: &str) {
        if let Some((name, _)) = image.split_once('@') {
            let format = "{{.Id}}{{range .RepoTags}} {{.}}{{end}}";
            if let Ok(out) = podman(&["image", "inspect", "--format", format, image]).await {
                let mut fields = out.split_whitespace();
                let id = fields.next().unwrap_or_default().to_string();
                let tags: Vec<&str> = fields
                    .filter(|tag| crate::image_gc::repository_of(tag) == name)
                    .collect();
                if let Some((_, rest)) = tags.split_last() {
                    for tag in rest {
                        let _ = podman(&["untag", &id, tag]).await;
                    }
                }
            }
        }
        let _ = podman(&["image", "rm", image]).await;
    }
}

#[cfg(test)]
mod tests {
    /// A build's steps get one port of the node's loopback and nothing
    /// else, and the proxy variables by name only: their values, which carry
    /// the grant's credentials, come from podman's environment.
    #[test]
    fn build_steps_reach_only_the_proxy_port_and_never_name_its_credentials() {
        let args = super::build_egress_args(41234);
        assert_eq!(
            args[..3],
            [
                "--network",
                "pasta:--splice-only,-T,41234",
                "--http-proxy=false"
            ]
        );
        let named: Vec<&str> = args[3..]
            .chunks(2)
            .map(|pair| {
                assert_eq!(pair[0], "--build-arg");
                pair[1].as_str()
            })
            .collect();
        assert_eq!(named, crate::boundary::BUILD_PROXY_VARS);
        assert!(args.iter().all(|arg| !arg.contains('@')), "{args:?}");
    }
}
