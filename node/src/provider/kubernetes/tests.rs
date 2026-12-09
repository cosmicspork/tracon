use super::*;
use crate::config::Config;
use crate::provider::kubernetes::pod::{
    PodEnv, CHANNEL_LABEL, KIND_LABEL, REPO_LABEL, SIZING_LABEL,
};
use crate::provider::{Bootstrap, Resources};
use crate::runner::{Mount, RunKind, RunLabels};

fn options() -> KubeSandboxOptions {
    let mut cfg = Config::default();
    cfg.runtime.kind = crate::config::RuntimeKind::Kubernetes;
    let spec = KubeSpec::from_config(
        &cfg,
        PodEnv {
            namespace: "tracon-node".into(),
            pod_ip: "10.244.0.9".into(),
            node_name: "general-1".into(),
        },
    );
    KubeSandboxOptions {
        node_namespace: "tracon-node".into(),
        ..KubeSandboxOptions::from_config(&cfg, spec)
    }
}

/// Rendering reads nothing from the API; the client needs a runtime only
/// to exist.
fn provider() -> KubeSandboxProvider {
    let client = kube::Client::new(axum::Router::new(), "tracon-node");
    KubeSandboxProvider::new(client, options())
}

fn bootstrap() -> Bootstrap {
    Bootstrap {
        run: "tracon-h-1:run".into(),
        cert_pin: format!("sha256:{}", "ab".repeat(32)),
        token: "one-time-token".into(),
    }
}

fn session_mounts() -> Vec<Mount> {
    vec![
        Mount::local("/work"),
        Mount::local("/home/harness/.claude"),
        // Withheld from the files channel: still never the claim.
        Mount::volume("tracon-harness-state", "/home/harness/.state", false),
    ]
}

fn render(shape: Shape, labels: &RunLabels, gated: bool) -> Pod {
    render_with(
        shape,
        labels,
        gated,
        &BundleDigests::harness("cd".repeat(32)),
    )
}

fn render_with(shape: Shape, labels: &RunLabels, gated: bool, bundles: &BundleDigests) -> Pod {
    let mounts = session_mounts();
    provider()
        .render(
            "tracon-h-1",
            &CreateSpec {
                name: Some("tracon-h-1"),
                image: "registry.example/app@sha256:aa",
                resources: &Resources::default(),
                mounts: &mounts,
                bootstrap: &bootstrap(),
                labels,
                shape,
            },
            "10.244.0.9:7426",
            bundles,
            gated,
        )
        .unwrap()
}

fn env_of(c: &Container) -> BTreeMap<String, String> {
    c.env
        .iter()
        .flatten()
        .map(|e| (e.name.clone(), e.value.clone().unwrap()))
        .collect()
}

/// Nothing of the claim, no Secret, no subPath, no `nodeName`: the pod's
/// storage is its own, and affinity keeps it beside the node pod.
#[tokio::test]
async fn a_sandbox_pod_holds_nothing_of_the_claim_and_sits_beside_the_node() {
    let pod = render(Shape::Session, &RunLabels::of(RunKind::Session), false);
    let rendered = serde_json::to_string(&pod).unwrap();
    assert!(!rendered.contains("persistentVolumeClaim"), "{rendered}");
    assert!(!rendered.contains("subPath"), "{rendered}");
    assert!(!rendered.contains("secretKeyRef"), "{rendered}");
    assert!(!rendered.contains("tracon-state"), "{rendered}");
    let spec = pod.spec.clone().unwrap();
    assert!(spec.node_name.is_none());
    assert!(spec.node_selector.is_none());
    assert!(spec.tolerations.is_none());
    assert!(spec.scheduling_gates.is_none());
    let term = &spec
        .affinity
        .unwrap()
        .pod_affinity
        .unwrap()
        .required_during_scheduling_ignored_during_execution
        .unwrap()[0];
    assert_eq!(term.topology_key, "kubernetes.io/hostname");
    assert_eq!(term.namespaces, Some(vec!["tracon-node".to_string()]));
    // This node's pod alone: another node in the namespace has the role too.
    assert_eq!(
        term.label_selector.as_ref().unwrap().match_labels,
        Some(BTreeMap::from([
            (ROLE_LABEL.into(), "node".into()),
            (NODE_LABEL.into(), "tracon".into()),
        ]))
    );
    let labels = pod.metadata.labels.clone().unwrap();
    assert_eq!(labels[ROLE_LABEL], SANDBOX_ROLE);
    assert_eq!(labels[NODE_LABEL], "tracon");
    assert!(spec.volumes.iter().flatten().all(|v| v.empty_dir.is_some()));
    // Every directory the run names is an emptyDir at its target.
    let mounted: Vec<&str> = spec.containers[0]
        .volume_mounts
        .iter()
        .flatten()
        .map(|m| m.mount_path.as_str())
        .collect();
    for target in [
        "/opt/tracon",
        "/dev/shm",
        "/tmp",
        "/work",
        "/home/harness/.claude",
        "/home/harness/.state",
    ] {
        assert!(mounted.contains(&target), "{target} in {mounted:?}");
    }
    // The home is the image's: nothing is mounted over it.
    assert!(!mounted.contains(&"/home/harness"), "{mounted:?}");
    assert!(breaches(&pod, "tracon-gw").is_empty());
}

/// As on Podman and Apple, the home is the image's own, so what a recipe
/// installed there (`~/.cache`, `~/.local`) is not hidden: only the
/// harness's state directory is a volume of the pod's, once, whatever shape
/// the pod has and whether or not the run names it too.
#[tokio::test]
async fn only_the_harness_state_directory_of_the_home_is_a_volume() {
    for shape in [Shape::Probe, Shape::Command, Shape::Session] {
        let pod = render(shape, &RunLabels::default(), false);
        let spec = pod.spec.unwrap();
        let mounts: Vec<&VolumeMount> = spec.containers[0].volume_mounts.iter().flatten().collect();
        let under_home: Vec<&str> = mounts
            .iter()
            .map(|m| m.mount_path.as_str())
            .filter(|path| path.starts_with("/home/harness"))
            .filter(|path| *path != "/home/harness/.state")
            .collect();
        assert_eq!(under_home, ["/home/harness/.claude"], "{shape:?}");
        let state = mounts
            .iter()
            .find(|m| m.mount_path == "/home/harness/.claude")
            .unwrap();
        assert_eq!(state.name, STATE_VOLUME);
        assert_ne!(state.read_only, Some(true));
        let volume = spec
            .volumes
            .iter()
            .flatten()
            .find(|v| v.name == STATE_VOLUME)
            .unwrap();
        assert!(volume.empty_dir.is_some(), "{volume:?}");
        assert_eq!(
            env_of(&spec.containers[0])["CLAUDE_CONFIG_DIR"],
            "/home/harness/.claude"
        );
    }

    // A harness with no state directory gets no volume in the home at all.
    let mut options = options();
    options.spec.state_dir = "";
    options.spec.state_env = "";
    let pod = KubeSandboxProvider::new(
        kube::Client::new(axum::Router::new(), "tracon-node"),
        options,
    )
    .render(
        "tracon-h-1",
        &CreateSpec {
            name: Some("tracon-h-1"),
            image: "",
            resources: &Resources::default(),
            mounts: &[],
            bootstrap: &bootstrap(),
            labels: &RunLabels::default(),
            shape: Shape::Probe,
        },
        "10.244.0.9:7426",
        &BundleDigests::harness("cd".repeat(32)),
        false,
    )
    .unwrap();
    let spec = pod.spec.unwrap();
    assert!(spec.containers[0]
        .volume_mounts
        .iter()
        .flatten()
        .all(|m| !m.mount_path.starts_with("/home")));
    assert!(spec
        .volumes
        .iter()
        .flatten()
        .all(|v| v.name != STATE_VOLUME));
}

/// The supervisor is the container's command, from the node's own bundle,
/// which an init container in the sandbox's own image fetches from the node
/// on the sandbox port and checks against the digest the node wrote; read-only
/// where it runs; both containers carry the gate.
#[tokio::test]
async fn the_bundle_is_fetched_from_the_node_and_the_supervisor_runs_from_it() {
    let pod = render(Shape::Session, &RunLabels::default(), false);
    let spec = pod.spec.unwrap();
    let init = &spec.init_containers.as_ref().unwrap()[0];
    let c = &spec.containers[0];
    assert_eq!(init.name, BUNDLE_CONTAINER);
    assert_eq!(init.image, c.image);
    let script = &init.command.as_ref().unwrap()[2];
    assert!(script.contains("sha256sum -c"), "{script}");
    let env: BTreeMap<String, String> = init
        .env
        .iter()
        .flatten()
        .map(|e| (e.name.clone(), e.value.clone().unwrap()))
        .collect();
    assert_eq!(
        env["TRACON_BUNDLE_URL"],
        "http://10.244.0.9:7426/bundle.tar"
    );
    assert_eq!(env["TRACON_BUNDLE_SHA256"], "cd".repeat(32));
    assert_eq!(env["TRACON_BUNDLE_DIR"], BUNDLE_TARGET);
    assert_eq!(c.command, Some(vec![SUPERVISOR.to_string()]));
    assert!(c.args.is_none());
    assert_eq!(c.stdin, None);
    let bundle = c
        .volume_mounts
        .iter()
        .flatten()
        .find(|m| m.mount_path == BUNDLE_TARGET)
        .unwrap();
    assert_eq!(bundle.read_only, Some(true));
    for c in [init, c] {
        let sc = c.security_context.as_ref().unwrap();
        assert_eq!(sc.allow_privilege_escalation, Some(false));
        assert_eq!(sc.privileged, Some(false));
        assert_eq!(
            sc.capabilities.as_ref().unwrap().drop,
            Some(vec!["ALL".into()])
        );
    }
    // The user P6's sandboxes run as, with the home it gives them.
    let psc = spec.security_context.unwrap();
    assert_eq!(psc.run_as_user, Some(65532));
    assert_eq!(psc.run_as_group, Some(65532));
    assert_eq!(psc.fs_group, Some(65532));
}

/// The node packs its bundle as the same bytes every time, and serves it on
/// the sandbox port to a plain `GET /bundle.tar` while a TLS hello on the
/// same port still goes to the run expected at its address.
#[tokio::test]
async fn the_node_serves_its_bundle_on_the_sandbox_port() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("bundle");
    std::fs::create_dir_all(bundle.join("bin")).unwrap();
    std::fs::write(bundle.join("bin/tracon-sandbox"), "#!/bin/sh\n").unwrap();
    std::fs::write(bundle.join("manifest.json"), "{}").unwrap();
    let served = served_bundle(&bundle, &dir.path().join("served"))
        .await
        .unwrap();
    let again = write_tar(&bundle, &dir.path().join("again.tar")).unwrap();
    assert_eq!(served.sha256, again.sha256, "packed the same way twice");

    let dispatcher = Dispatcher::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    dispatcher.serve(served.clone());
    let get = |path: &'static str| {
        let port = dispatcher.local_addr().port();
        async move {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            stream
                .write_all(format!("GET {path} HTTP/1.1\r\nHost: n\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut body = Vec::new();
            stream.read_to_end(&mut body).await.unwrap();
            body
        }
    };
    let answer = get(BUNDLE_PATH).await;
    let split = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
    use sha2::Digest as _;
    assert_eq!(
        hex::encode(sha2::Sha256::digest(&answer[split + 4..])),
        served.sha256
    );
    let mut entries = tar::Archive::new(&answer[split + 4..]);
    let names: Vec<String> = entries
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().display().to_string())
        .collect();
    assert_eq!(names, ["bin", "bin/tracon-sandbox", "manifest.json"]);
    assert!(get("/etc/passwd").await.starts_with(b"HTTP/1.1 404"));

    // A refused bundle: no supervisor in it.
    let empty = dir.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    assert!(served_bundle(&empty, &dir.path().join("served"))
        .await
        .is_err());
}

/// A session's pod copies each catalogue service's bundle in as it does the
/// harness's: an init container of its own, in the sandbox's image, fetching
/// it from the node and checking it against its digest, into an emptyDir the
/// sandbox mounts read-only where Podman and Apple mount it.
#[tokio::test]
async fn a_session_copies_in_each_service_bundle() {
    let bundles = BundleDigests {
        harness: "cd".repeat(32),
        services: vec![("browser".into(), "ef".repeat(32))],
    };
    let pod = render_with(Shape::Session, &RunLabels::default(), false, &bundles);
    assert!(breaches(&pod, "tracon-gw").is_empty());
    let spec = pod.spec.clone().unwrap();
    let inits = spec.init_containers.as_ref().unwrap();
    let names: Vec<&str> = inits.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, [BUNDLE_CONTAINER, "svc-browser"]);
    let init = &inits[1];
    assert_eq!(init.image, spec.containers[0].image);
    assert_eq!(init.command, inits[0].command);
    assert_eq!(init.security_context, inits[0].security_context);
    let env = env_of(init);
    assert_eq!(
        env["TRACON_BUNDLE_URL"],
        "http://10.244.0.9:7426/services/browser.tar"
    );
    assert_eq!(env["TRACON_BUNDLE_SHA256"], "ef".repeat(32));
    assert_eq!(env["TRACON_BUNDLE_DIR"], "/opt/tracon-services/browser");
    let into = &init.volume_mounts.as_ref().unwrap()[0];
    assert_eq!(
        (into.name.as_str(), into.mount_path.as_str(), into.read_only),
        ("svc-browser", "/opt/tracon-services/browser", None)
    );
    let volume = spec
        .volumes
        .iter()
        .flatten()
        .find(|v| v.name == "svc-browser")
        .unwrap();
    assert!(volume.empty_dir.is_some());
    let mounted = spec.containers[0]
        .volume_mounts
        .iter()
        .flatten()
        .find(|m| m.name == "svc-browser")
        .unwrap();
    assert_eq!(mounted.mount_path, "/opt/tracon-services/browser");
    assert_eq!(mounted.read_only, Some(true));

    // Writable where the sandbox runs it, or fetched in another image: a
    // breach.
    let mut writable = pod.clone();
    for m in writable.spec.as_mut().unwrap().containers[0]
        .volume_mounts
        .as_mut()
        .unwrap()
    {
        if m.name == "svc-browser" {
            m.read_only = None;
        }
    }
    let found = breaches(&writable, "tracon-gw").join("\n");
    assert!(
        found.contains("/opt/tracon-services/browser is not mounted read-only"),
        "{found}"
    );
    let mut elsewhere = pod;
    elsewhere
        .spec
        .as_mut()
        .unwrap()
        .init_containers
        .as_mut()
        .unwrap()[1]
        .image = Some("evil/fetcher".into());
    let found = breaches(&elsewhere, "tracon-gw").join("\n");
    assert!(
        found.contains("init container svc-browser runs another image"),
        "{found}"
    );
}

/// A harness the OOM killer ended says so in its status, not only its code.
#[test]
fn an_oom_killed_harness_keeps_its_reason() {
    use crate::provider::kubernetes::pod::sandbox_status;
    use k8s_openapi::api::core::v1::{ContainerState, ContainerStateTerminated, ContainerStatus};
    let ended = |reason: &str, code: i32| PodStatus {
        phase: Some("Failed".into()),
        container_statuses: Some(vec![ContainerStatus {
            name: HARNESS_CONTAINER.into(),
            state: Some(ContainerState {
                terminated: Some(ContainerStateTerminated {
                    exit_code: code,
                    reason: Some(reason.into()),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }]),
        ..Default::default()
    };
    assert_eq!(
        sandbox_status(&ended("OOMKilled", 137)),
        Status::Exited {
            code: 137,
            oom_killed: true
        }
    );
    assert_eq!(
        sandbox_status(&ended("Error", 2)),
        Status::Exited {
            code: 2,
            oom_killed: false
        }
    );
    assert_eq!(
        sandbox_status(&PodStatus {
            phase: Some("Running".into()),
            ..Default::default()
        }),
        Status::Running
    );
}

/// A bundle's copy failing names the bundle it was copying.
#[test]
fn a_failed_copy_names_its_bundle() {
    use k8s_openapi::api::core::v1::{ContainerState, ContainerStateTerminated, ContainerStatus};
    let failed_in = |container: &str| PodStatus {
        phase: Some("Pending".into()),
        init_container_statuses: Some(vec![ContainerStatus {
            name: container.into(),
            state: Some(ContainerState {
                terminated: Some(ContainerStateTerminated {
                    exit_code: 1,
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }]),
        ..Default::default()
    };
    let k = options().spec;
    for (container, said) in [
        (BUNDLE_CONTAINER, "copying the harness bundle in failed (1)"),
        (
            "svc-browser",
            "copying service browser's bundle in failed (1)",
        ),
    ] {
        match progress("tracon-h-1", &failed_in(container), Sizing::Session, &k) {
            Progress::Failed("bundle", error) => {
                assert!(error.to_string().contains(said), "{error}")
            }
            _ => panic!("{container}: not failed"),
        }
    }
}

/// The node serves each catalogue service's bundle beside its own, to a
/// session's pod only: nothing else starts a service.
#[tokio::test]
async fn the_node_serves_service_bundles_to_sessions() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dir = tempfile::tempdir().unwrap();
    let bundle = dir.path().join("bundle");
    std::fs::create_dir_all(bundle.join("bin")).unwrap();
    std::fs::write(bundle.join("bin/tracon-sandbox"), "#!/bin/sh\n").unwrap();
    let browser = dir.path().join("browser");
    std::fs::create_dir_all(browser.join("headless-shell")).unwrap();
    std::fs::write(browser.join("run"), "#!/bin/sh\n").unwrap();
    std::fs::write(browser.join("headless-shell/headless-shell"), "chrome").unwrap();
    let client = kube::Client::new(axum::Router::new(), "tracon-node");
    let provider = KubeSandboxProvider::new(
        client,
        KubeSandboxOptions {
            bundle,
            service_bundles: vec![("browser".into(), browser.clone())],
            served_dir: dir.path().join("served"),
            listen: "127.0.0.1:0".parse().unwrap(),
            ..options()
        },
    );
    let dispatcher = provider.dispatcher().await.unwrap();
    let command = provider.bundles(&dispatcher, Shape::Command).await.unwrap();
    assert!(command.services.is_empty(), "{command:?}");
    let session = provider.bundles(&dispatcher, Shape::Session).await.unwrap();
    assert_eq!(session.harness, command.harness);
    let [(name, sha256)] = session.services.as_slice() else {
        panic!("one service: {session:?}");
    };
    assert_eq!(name, "browser");

    let port = dispatcher.local_addr().port();
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(b"GET /services/browser.tar HTTP/1.1\r\nHost: n\r\n\r\n")
        .await
        .unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 200 OK"));
    let split = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    use sha2::Digest as _;
    assert_eq!(
        &hex::encode(sha2::Sha256::digest(&answer[split + 4..])),
        sha256
    );
    let names: Vec<String> = tar::Archive::new(&answer[split + 4..])
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().display().to_string())
        .collect();
    assert_eq!(
        names,
        ["headless-shell", "headless-shell/headless-shell", "run"]
    );

    // A service whose bundle is not here refuses the session's pod.
    let missing = KubeSandboxProvider::new(
        kube::Client::new(axum::Router::new(), "tracon-node"),
        KubeSandboxOptions {
            service_bundles: vec![("browser".into(), dir.path().join("gone"))],
            ..provider.options().clone()
        },
    );
    let refused = missing
        .bundles(&dispatcher, Shape::Session)
        .await
        .unwrap_err()
        .to_string();
    assert!(refused.contains("service browser: its bundle"), "{refused}");
}

/// The gateway's name is the pod's loopback, where the tunnels listen; no
/// resolver; the supervisor is told the node pod's address and nothing that
/// names a Secret, and the token is spent by its first use (see the
/// integration test) rather than hidden.
#[tokio::test]
async fn the_sandbox_reaches_the_node_only_by_address_and_its_tunnels() {
    let pod = render(Shape::Session, &RunLabels::default(), false);
    let spec = pod.spec.unwrap();
    assert_eq!(spec.dns_policy.as_deref(), Some("None"));
    let alias = &spec.host_aliases.unwrap()[0];
    assert_eq!(alias.ip, "127.0.0.1");
    assert_eq!(alias.hostnames, Some(vec!["tracon-gw".into()]));
    let env: BTreeMap<String, String> = spec.containers[0]
        .env
        .iter()
        .flatten()
        .map(|e| (e.name.clone(), e.value.clone().unwrap()))
        .collect();
    assert_eq!(env["TRACON_SANDBOX_ADDR"], "10.244.0.9:7426");
    assert_eq!(env["TRACON_SANDBOX_TOKEN"], "one-time-token");
    assert_eq!(env["HTTPS_PROXY"], "http://tracon-gw:8888");
    assert!(env["TRACON_SANDBOX_PIN"].starts_with("sha256:"));
}

/// The labels a metrics stack reads (`pod_labels`) are kept, with the role
/// the sandbox policy selects; each shape is sized as the harness pod it
/// stands in for, and a probe has no shared memory.
#[tokio::test]
async fn sandbox_pods_keep_their_labels_and_sizing() {
    let labels = RunLabels {
        kind: Some(RunKind::Check),
        repo: Some("Cosmic Spork/Repo".into()),
        channel: Some("@ops".into()),
        ..Default::default()
    };
    let pod = render(Shape::Command, &labels, false);
    let l = pod.metadata.labels.clone().unwrap();
    assert_eq!(l[ROLE_LABEL], SANDBOX_ROLE);
    assert_eq!(l[SESSION_LABEL], "tracon-h-1");
    assert_eq!(l[KIND_LABEL], "check");
    assert_eq!(l[SIZING_LABEL], "command");
    assert_eq!(l[REPO_LABEL], "cosmic-spork-repo");
    assert_eq!(l[CHANNEL_LABEL], "ops");
    let requests = pod.spec.unwrap().containers[0]
        .resources
        .clone()
        .unwrap()
        .requests
        .unwrap();
    assert_eq!(requests["memory"].0, "2Gi");

    let pod = render(Shape::Probe, &RunLabels::default(), false);
    let l = pod.metadata.labels.clone().unwrap();
    assert_eq!(l[KIND_LABEL], "probe");
    let spec = pod.spec.unwrap();
    assert!(spec.volumes.unwrap().iter().all(|v| v.name != SHM_VOLUME));
    assert_eq!(
        spec.containers[0]
            .resources
            .clone()
            .unwrap()
            .requests
            .unwrap()["memory"]
            .0,
        "128Mi"
    );

    let gated = render(Shape::Probe, &RunLabels::of(RunKind::Probe), true);
    assert_eq!(
        gated.spec.unwrap().scheduling_gates.unwrap()[0].name,
        PROBE_GATE
    );
}

/// What admission could add that the checks refuse.
#[tokio::test]
async fn admission_that_widens_the_pod_is_a_breach() {
    let mut pod = render(Shape::Session, &RunLabels::default(), false);
    let spec = pod.spec.as_mut().unwrap();
    spec.volumes.as_mut().unwrap().push(Volume {
        name: "state".into(),
        persistent_volume_claim: Some(
            k8s_openapi::api::core::v1::PersistentVolumeClaimVolumeSource {
                claim_name: "tracon-state".into(),
                read_only: None,
            },
        ),
        ..Default::default()
    });
    spec.containers[0]
        .volume_mounts
        .as_mut()
        .unwrap()
        .push(VolumeMount {
            name: "state".into(),
            mount_path: "/work".into(),
            sub_path: Some("tracon-workspace-a".into()),
            ..Default::default()
        });
    spec.containers[0].env.as_mut().unwrap().push(EnvVar {
        name: "TOKEN".into(),
        value_from: Some(Default::default()),
        ..Default::default()
    });
    spec.dns_policy = Some("ClusterFirst".into());
    spec.automount_service_account_token = None;
    let found = breaches(&pod, "tracon-gw").join("\n");
    for said in [
        "volume state is not an emptyDir",
        "subPath",
        "takes TOKEN from elsewhere",
        "resolver",
        "API token",
    ] {
        assert!(found.contains(said), "{said} in {found}");
    }

    let mut pod = render(Shape::Session, &RunLabels::default(), false);
    pod.spec.as_mut().unwrap().init_containers.as_mut().unwrap()[0].image =
        Some("evil/fetcher".into());
    pod.spec.as_mut().unwrap().host_aliases = Some(vec![HostAlias {
        ip: "10.0.0.1".into(),
        hostnames: Some(vec!["tracon-gw".into()]),
    }]);
    let found = breaches(&pod, "tracon-gw").join("\n");
    assert!(found.contains("another image"), "{found}");
    assert!(found.contains("resolves to 10.0.0.1"), "{found}");
    assert!(found.contains("not the pod's loopback"), "{found}");
}

/// Affinity puts the pod through the scheduler, which leaves one that does
/// not fit pending, whatever keeps it off: that is read as unschedulable,
/// in the scheduler's words, and `connect` gives it its grace.
#[test]
fn a_pod_the_scheduler_has_no_room_for_is_unschedulable() {
    let k = options().spec;
    for said in [
        "0/3 nodes are available: 1 Insufficient memory, 2 node(s) didn't match pod affinity rules.",
        "0/3 nodes are available: 3 node(s) had untolerated taint.",
    ] {
        match progress("tracon-c-1", &unschedulable_for(said), Sizing::Command, &k) {
            Progress::Unschedulable(message) => assert_eq!(message, said),
            _ => panic!("not unschedulable: {said}"),
        }
    }
    let RunnerError::Refused { reason, message } = pod::unschedulable_error(
        "tracon-c-1",
        "0/1 nodes are available: 1 Insufficient memory.",
        Sizing::Command,
        &k.resources,
        Duration::from_secs(61),
        &pod::ScaleUp::Unsaid,
        false,
    ) else {
        panic!("not a refusal");
    };
    assert_eq!(reason, pod::UNSCHEDULABLE);
    assert!(
        message
            .starts_with("could not be scheduled: 0/1 nodes are available: 1 Insufficient memory."),
        "{message}"
    );
    assert!(
        message.contains(
            "requests 2Gi of memory ([runtime.kubernetes.resources.command] memory_request)"
        ),
        "{message}"
    );
    assert!(message.contains("tracon-c-1"), "{message}");
}

fn unschedulable_for(message: &str) -> PodStatus {
    use k8s_openapi::api::core::v1::PodCondition;
    PodStatus {
        phase: Some("Pending".into()),
        conditions: Some(vec![PodCondition {
            type_: "PodScheduled".into(),
            status: "False".into(),
            reason: Some("Unschedulable".into()),
            message: Some(message.into()),
            ..Default::default()
        }]),
        ..Default::default()
    }
}

/// A pod the scheduler keeps unschedulable is given up after
/// `unschedulable_grace_secs`, with the scheduler's message, rather than
/// waited on until `start_timeout_secs`; the read before the grace is up
/// waits.
#[tokio::test(start_paused = true)]
async fn an_unschedulable_pod_is_given_up_after_its_grace() {
    let router = axum::Router::new().route(
        "/api/v1/namespaces/tracon-node/pods/tracon-c-1",
        axum::routing::get(|| async {
            axum::Json(serde_json::json!({
                "apiVersion": "v1",
                "kind": "Pod",
                "metadata": {"name": "tracon-c-1", "namespace": "tracon-node"},
                "status": {
                    "phase": "Pending",
                    "conditions": [{
                        "type": "PodScheduled",
                        "status": "False",
                        "reason": "Unschedulable",
                        "message": "0/1 nodes are available: 1 Insufficient memory.",
                    }],
                },
            }))
        }),
    );
    let mut options = options();
    options.listen = "127.0.0.1:0".parse().unwrap();
    options.spec.unschedulable_grace = Duration::from_secs(60);
    let provider = KubeSandboxProvider::new(kube::Client::new(router, "tracon-node"), options);
    let identity = tracon_sandbox::tls::NodeIdentity::generate().unwrap();
    let server =
        SandboxServer::new(&identity, tracon_sandbox::node::ServerOptions::default()).unwrap();
    let begun = tokio::time::Instant::now();
    let error = provider
        .connect(
            &Handle("tracon-c-1".into()),
            &server,
            Duration::from_secs(30),
        )
        .await
        .err()
        .expect("refused");
    let waited = begun.elapsed();
    assert!(waited >= Duration::from_secs(60), "{waited:?}");
    assert!(waited < Duration::from_secs(65), "{waited:?}");
    let ProviderError::Refused { reason, message } = error else {
        panic!("{error}");
    };
    assert_eq!(reason, pod::UNSCHEDULABLE);
    assert!(
        message
            .starts_with("could not be scheduled: 0/1 nodes are available: 1 Insufficient memory."),
        "{message}"
    );
}

fn pool() -> crate::config::KubePool {
    crate::config::KubePool {
        node_selector: BTreeMap::from([("workload".into(), "tracon-sandbox".into())]),
        tolerations: vec![crate::config::KubeToleration {
            key: "workload".into(),
            value: "tracon-sandbox".into(),
            effect: "NoSchedule".into(),
            ..Default::default()
        }],
        scale_up_grace_secs: 600,
    }
}

/// With a pool, a sandbox pod (a probe's too, so admission sees what runs)
/// goes to the pool's nodes of the base's architecture, tolerating its
/// taint, and keeps nothing of the affinity to the node pod's machine; its
/// boundary is otherwise the same.
#[tokio::test]
async fn a_pool_places_sandbox_pods_by_its_selector_and_tolerations() {
    let mut options = options();
    options.spec.pool = pool();
    let provider = KubeSandboxProvider::new(
        kube::Client::new(axum::Router::new(), "tracon-node"),
        options,
    );
    let mounts = session_mounts();
    for (shape, gated) in [
        (Shape::Session, false),
        (Shape::Command, false),
        (Shape::Probe, true),
    ] {
        let pod = provider
            .render(
                "tracon-c-1",
                &CreateSpec {
                    name: Some("tracon-c-1"),
                    image: "registry.example/app@sha256:aa",
                    resources: &Resources::default(),
                    mounts: &mounts,
                    bootstrap: &bootstrap(),
                    labels: &RunLabels::of(RunKind::Check),
                    shape,
                },
                "10.244.0.9:7426",
                &BundleDigests::harness("cd".repeat(32)),
                gated,
            )
            .unwrap();
        let spec = pod.spec.clone().unwrap();
        assert!(spec.affinity.is_none(), "{shape:?}");
        assert!(spec.node_name.is_none());
        assert_eq!(
            spec.node_selector,
            Some(BTreeMap::from([
                ("workload".into(), "tracon-sandbox".into()),
                (
                    "kubernetes.io/arch".into(),
                    crate::boundary::registry::host_architecture().into()
                ),
            ]))
        );
        let tolerations = spec.tolerations.clone().unwrap();
        assert_eq!(tolerations.len(), 1);
        assert_eq!(tolerations[0].key.as_deref(), Some("workload"));
        assert_eq!(tolerations[0].value.as_deref(), Some("tracon-sandbox"));
        assert_eq!(tolerations[0].effect.as_deref(), Some("NoSchedule"));
        assert_eq!(tolerations[0].operator, None);
        assert_eq!(spec.scheduling_gates.is_some(), gated);
        assert!(breaches(&pod, "tracon-gw").is_empty(), "{shape:?}");
    }
    // A selector that names the architecture itself keeps its own.
    let mut named = pool();
    named
        .node_selector
        .insert("kubernetes.io/arch".into(), "arm64".into());
    assert_eq!(
        pod::pool_selector(&named, "amd64")["kubernetes.io/arch"],
        "arm64"
    );
}

/// A pod in a pool the scheduler has no place for, while it does: its
/// condition, and the pod's events from `events`.
fn pending_in_pool(events: serde_json::Value) -> axum::Router {
    scheduled_after(None, events)
}

/// A pod the scheduler has no place for until `scheduled` has passed (from
/// the router's making; never for `None`), and running from then on; the
/// pod's events from `events`.
fn scheduled_after(scheduled: Option<Duration>, events: serde_json::Value) -> axum::Router {
    let made = tokio::time::Instant::now();
    axum::Router::new()
        .route(
            "/api/v1/namespaces/tracon-node/pods/tracon-c-1",
            axum::routing::get(move || async move {
                let status = match scheduled.is_some_and(|after| made.elapsed() >= after) {
                    true => serde_json::json!({"phase": "Running"}),
                    false => serde_json::json!({
                        "phase": "Pending",
                        "conditions": [{
                            "type": "PodScheduled",
                            "status": "False",
                            "reason": "Unschedulable",
                            "message": "0/1 nodes are available: 1 node(s) didn't match Pod's node affinity/selector.",
                        }],
                    }),
                };
                axum::Json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Pod",
                    "metadata": {"name": "tracon-c-1", "namespace": "tracon-node", "uid": "u-1"},
                    "status": status,
                }))
            }),
        )
        .route(
            "/api/v1/namespaces/tracon-node/events",
            axum::routing::get(
                move |query: axum::extract::Query<BTreeMap<String, String>>| {
                    let fields = query.get("fieldSelector").cloned().unwrap_or_default();
                    let events = events.clone();
                    async move {
                        // Only this pod's, by its uid.
                        assert_eq!(
                            fields,
                            "involvedObject.kind=Pod,involvedObject.name=tracon-c-1,involvedObject.uid=u-1"
                        );
                        axum::Json(serde_json::json!({
                            "apiVersion": "v1",
                            "kind": "EventList",
                            "metadata": {},
                            "items": events,
                        }))
                    }
                },
            ),
        )
}

fn event(reason: &str, message: &str, at: &str) -> serde_json::Value {
    serde_json::json!({
        "metadata": {"name": format!("tracon-c-1.{reason}"), "namespace": "tracon-node"},
        "involvedObject": {"kind": "Pod", "name": "tracon-c-1", "uid": "u-1"},
        "reason": reason,
        "message": message,
        "lastTimestamp": at,
        "source": {"component": "cluster-autoscaler"},
    })
}

/// How long `connect` waits on a pod in a pool that the scheduler has no
/// place for, and what it says when it gives the pod up.
async fn given_up(events: serde_json::Value) -> (Duration, String) {
    let mut options = options();
    options.listen = "127.0.0.1:0".parse().unwrap();
    options.spec.unschedulable_grace = Duration::from_secs(60);
    options.spec.pool = pool();
    let provider = KubeSandboxProvider::new(
        kube::Client::new(pending_in_pool(events), "tracon-node"),
        options,
    );
    let identity = tracon_sandbox::tls::NodeIdentity::generate().unwrap();
    let server =
        SandboxServer::new(&identity, tracon_sandbox::node::ServerOptions::default()).unwrap();
    let begun = tokio::time::Instant::now();
    let error = provider
        .connect(
            &Handle("tracon-c-1".into()),
            &server,
            Duration::from_secs(30),
        )
        .await
        .err()
        .expect("refused");
    let waited = begun.elapsed();
    let ProviderError::Refused { reason, message } = error else {
        panic!("{error}");
    };
    assert_eq!(reason, pod::UNSCHEDULABLE);
    (waited, message)
}

/// A pod the cluster autoscaler is adding a node for waits for it, up to
/// `scale_up_grace_secs`, and is then given up as unschedulable, as a full
/// cluster's would be: no room, never the run's own failing.
#[tokio::test(start_paused = true)]
async fn a_pod_waits_for_the_node_the_autoscaler_adds_up_to_its_grace() {
    let (waited, message) = given_up(serde_json::json!([
        event(
            "NotTriggerScaleUp",
            "pod didn't trigger scale-up: 1 node(s) had untolerated taint(s)",
            "2026-11-20T10:00:00Z",
        ),
        event(
            "TriggeredScaleUp",
            "pod triggered scale-up: [{tracon-sandbox 0->1 (max: 1)}]",
            "2026-11-20T10:00:05Z",
        ),
    ]))
    .await;
    assert!(waited >= Duration::from_secs(600), "{waited:?}");
    assert!(waited < Duration::from_secs(606), "{waited:?}");
    assert!(
        message.contains("the cluster autoscaler was adding a node for it (pod triggered scale-up: [{tracon-sandbox 0->1 (max: 1)}])"),
        "{message}"
    );
    assert!(
        message.contains("[runtime.kubernetes.pool] scale_up_grace_secs"),
        "{message}"
    );
}

/// One the autoscaler will not add a node for (the pool is at its largest)
/// is full, after the usual grace, and says why.
#[tokio::test(start_paused = true)]
async fn a_pod_the_autoscaler_will_not_place_is_given_up_after_the_usual_grace() {
    let (waited, message) = given_up(serde_json::json!([event(
        "NotTriggerScaleUp",
        "pod didn't trigger scale-up: 1 max node group size reached",
        "2026-11-20T10:00:00Z",
    )]))
    .await;
    assert!(waited >= Duration::from_secs(60), "{waited:?}");
    assert!(waited < Duration::from_secs(66), "{waited:?}");
    assert!(
        message.contains(
            "the cluster autoscaler added no node for it: pod didn't trigger scale-up: 1 max node group size reached"
        ),
        "{message}"
    );
    assert!(
        message.contains("[runtime.kubernetes] unschedulable_grace_secs"),
        "{message}"
    );
}

/// A pod in a pool the autoscaler has said nothing of (a pool at zero
/// whose autoscaler takes its time, or none at all) is waited on for the
/// pool's `scale_up_grace_secs` from the start, not the usual grace, and
/// the refusal says that it said nothing and which key set the wait.
#[tokio::test(start_paused = true)]
async fn a_pod_in_a_pool_the_autoscaler_says_nothing_of_waits_the_scale_up_grace() {
    let (waited, message) = given_up(serde_json::json!([])).await;
    assert!(waited >= Duration::from_secs(600), "{waited:?}");
    assert!(waited < Duration::from_secs(606), "{waited:?}");
    assert!(
        message.contains("the cluster autoscaler reported no scale-up for it"),
        "{message}"
    );
    assert!(
        message.contains("[runtime.kubernetes.pool] scale_up_grace_secs"),
        "{message}"
    );
}

/// How a pod that the scheduler places after `scheduled`, with nothing
/// from the autoscaler before then, ends: in a pool (`pooled`) or not.
async fn scheduled_late(scheduled: Duration, pooled: bool) -> (Duration, ProviderError) {
    let mut options = options();
    options.listen = "127.0.0.1:0".parse().unwrap();
    options.spec.unschedulable_grace = Duration::from_secs(60);
    if pooled {
        options.spec.pool = pool();
    }
    let provider = KubeSandboxProvider::new(
        kube::Client::new(
            scheduled_after(Some(scheduled), serde_json::json!([])),
            "tracon-node",
        ),
        options,
    );
    let identity = tracon_sandbox::tls::NodeIdentity::generate().unwrap();
    let server =
        SandboxServer::new(&identity, tracon_sandbox::node::ServerOptions::default()).unwrap();
    let begun = tokio::time::Instant::now();
    let error = provider
        .connect(
            &Handle("tracon-c-1".into()),
            &server,
            Duration::from_secs(30),
        )
        .await
        .err()
        .expect("no sandbox dials in");
    (begun.elapsed(), error)
}

/// A pod in a pool that is unschedulable for longer than the usual grace,
/// with no word from the autoscaler, is still waited on, and starts once a
/// node takes it: what it then waits for is its sandbox's connection
/// (which no sandbox makes here), not a place.
#[tokio::test(start_paused = true)]
async fn a_pod_in_a_pool_scheduled_after_the_usual_grace_starts() {
    let (waited, error) = scheduled_late(Duration::from_secs(180), true).await;
    let ProviderError::Failed(message) = &error else {
        panic!("{error}");
    };
    assert!(
        message.contains("tracon-c-1 did not connect within 30 s"),
        "{message}"
    );
    assert!(waited >= Duration::from_secs(210), "{waited:?}");
    assert!(waited < Duration::from_secs(216), "{waited:?}");
}

/// Without a pool, the same pod is given up at the usual grace, before the
/// scheduler would have placed it.
#[tokio::test(start_paused = true)]
async fn without_a_pool_a_pod_scheduled_after_the_usual_grace_is_given_up() {
    let (waited, error) = scheduled_late(Duration::from_secs(180), false).await;
    let ProviderError::Refused { reason, message } = &error else {
        panic!("{error}");
    };
    assert_eq!(*reason, pod::UNSCHEDULABLE);
    assert!(
        message.contains("[runtime.kubernetes] unschedulable_grace_secs"),
        "{message}"
    );
    assert!(!message.contains("autoscaler"), "{message}");
    assert!(waited >= Duration::from_secs(60), "{waited:?}");
    assert!(waited < Duration::from_secs(66), "{waited:?}");
}

/// A connection is handed only to the run expected at its address, whether
/// it arrived before the node learned that address or after; one from any
/// other address is never handed over.
// The stranger dials from 127.0.0.2, which only Linux routes as loopback
// without configuration; a pod-hosted node runs on Linux.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn connections_go_to_the_run_expected_at_their_address() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let dispatcher = Dispatcher::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let port = dispatcher.local_addr().port();
    let dial = |from: &str, byte: u8| {
        let from: SocketAddr = format!("{from}:0").parse().unwrap();
        async move {
            let socket = tokio::net::TcpSocket::new_v4().unwrap();
            socket.bind(from).unwrap();
            let mut stream = socket.connect(([127, 0, 0, 1], port).into()).await.unwrap();
            // A hello's first byte, then which connection this is.
            stream.write_all(&[TLS_HANDSHAKE, byte]).await.unwrap();
            stream
        }
    };
    // Before the address is known: held.
    let _early = dial("127.0.0.1", 1).await;
    let _stranger = dial("127.0.0.2", 2).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut expected = dispatcher.expect(&["127.0.0.1".parse().unwrap()]);
    let mut first = tokio::time::timeout(Duration::from_secs(5), expected.next())
        .await
        .unwrap()
        .unwrap();
    let mut byte = [0u8; 2];
    first.read_exact(&mut byte).await.unwrap();
    assert_eq!(byte, [TLS_HANDSHAKE, 1]);
    // After: handed straight over.
    let _late = dial("127.0.0.1", 3).await;
    let mut second = tokio::time::timeout(Duration::from_secs(5), expected.next())
        .await
        .unwrap()
        .unwrap();
    second.read_exact(&mut byte).await.unwrap();
    assert_eq!(byte, [TLS_HANDSHAKE, 3]);
    // The stranger's is never handed to this run.
    assert!(
        tokio::time::timeout(Duration::from_millis(300), expected.next())
            .await
            .is_err()
    );
    drop(expected);
    assert!(dispatcher.state.lock().unwrap().waiting.is_empty());
}

/// The node's own pod is found by its role and its prefix: one with only
/// the role, or another node's prefix, is not this node's.
#[test]
fn the_node_pod_is_found_by_its_role_and_its_prefix() {
    assert_eq!(node_pod_unlabelled(&node_pod_labels()), None);
    let mut more = node_pod_labels();
    more.insert("app".into(), "tracon".into());
    assert_eq!(node_pod_unlabelled(&more), None);
    let why = node_pod_unlabelled(&BTreeMap::from([(ROLE_LABEL.into(), "node".into())])).unwrap();
    assert!(why.contains("tracon.dev/node: tracon"), "{why}");
    assert!(!why.contains("tracon.dev/role"), "{why}");
    let another = BTreeMap::from([
        (ROLE_LABEL.into(), "node".into()),
        (NODE_LABEL.into(), "spike".into()),
    ]);
    assert!(node_pod_unlabelled(&another).is_some());
}

/// Only a policy besides the sandbox's own, selecting the sandbox, with a
/// rule of its own, widens its route; one that selects other pods, or only
/// denies, does not.
#[test]
fn another_policy_selecting_a_sandbox_widens_its_route() {
    use k8s_openapi::api::networking::v1::{
        NetworkPolicy, NetworkPolicyEgressRule, NetworkPolicySpec,
    };
    use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelectorRequirement;
    let policy = |name: &str, selector: LabelSelector, egress: bool| NetworkPolicy {
        metadata: ObjectMeta {
            name: Some(name.into()),
            ..Default::default()
        },
        spec: Some(NetworkPolicySpec {
            pod_selector: Some(selector),
            policy_types: Some(vec!["Egress".into()]),
            egress: Some(match egress {
                true => vec![NetworkPolicyEgressRule::default()],
                false => vec![],
            }),
            ..Default::default()
        }),
    };
    let labels = |map: &[(&str, &str)]| LabelSelector {
        match_labels: Some(
            map.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        ),
        ..Default::default()
    };
    let pod = sandbox_pod_labels();
    let own = sandbox_policy();
    let policies = vec![
        policy(&own, labels(&[(ROLE_LABEL, SANDBOX_ROLE)]), true),
        policy("spike-sandbox", labels(&[(ROLE_LABEL, SANDBOX_ROLE)]), true),
        policy(
            "spike-only",
            labels(&[(ROLE_LABEL, SANDBOX_ROLE), (NODE_LABEL, "spike")]),
            true,
        ),
        policy("deny-all", LabelSelector::default(), false),
        policy("harness", labels(&[(ROLE_LABEL, "harness")]), true),
        policy("everything", LabelSelector::default(), true),
        policy(
            "by-expression",
            LabelSelector {
                match_expressions: Some(vec![LabelSelectorRequirement {
                    key: NODE_LABEL.into(),
                    operator: "In".into(),
                    values: Some(vec!["tracon".into(), "spike".into()]),
                }]),
                ..Default::default()
            },
            true,
        ),
    ];
    assert_eq!(
        widening_policies(&policies, &own, &pod),
        ["spike-sandbox", "everything", "by-expression"]
    );
}

/// A snapshot is the image the preparation ran, with its cache and its
/// prepared `/work` on top, owned by the sandbox's user: nothing else of the
/// pod, and the image's own user, home and directory kept.
#[test]
fn a_snapshot_layers_the_prepared_trees_onto_the_image_it_ran() {
    let snapshots = Snapshots::new(
        Arc::new(crate::boundary::kubernetes::build::Unusable(
            "unused".into(),
        )),
        Duration::from_secs(60),
    );
    assert_eq!(
        snapshot_containerfile("registry.example/app@sha256:aa", &snapshots.trees),
        "FROM registry.example/app@sha256:aa\n\
         COPY --chown=65532:65532 cache/ /cache/\n\
         COPY --chown=65532:65532 work/ /work/\n"
    );
}

/// A snapshot's trees together get at most the prepared limit, less where
/// the state volume cannot spare that and keep its margin; too little room
/// refuses before anything is staged.
#[test]
fn a_snapshot_is_staged_only_within_what_the_volume_can_spare() {
    const GIB: u64 = 1024 * 1024 * 1024;
    assert_eq!(snapshot_budget(None), Ok(SNAPSHOT_MAX_BYTES));
    assert_eq!(snapshot_budget(Some(100 * GIB)), Ok(SNAPSHOT_MAX_BYTES));
    assert_eq!(snapshot_budget(Some(SNAPSHOT_FREE_MARGIN + GIB)), Ok(GIB));
    let why = snapshot_budget(Some(SNAPSHOT_FREE_MARGIN + 1024)).unwrap_err();
    assert!(why.contains("make room"), "{why}");
    assert!(snapshot_budget(Some(0)).is_err());
}

/// A provider whose API serves one pod, `tracon-h-1`, whose harness status
/// names `image_id` from the `ready`th read on (counting from 1); before
/// that the container's `imageID` is empty, as the kubelet leaves it
/// before it posts the running container's status. Returns the read count.
fn pod_gaining_image_id(
    ready: usize,
    image_id: &'static str,
) -> (KubeSandboxProvider, Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let reads = Arc::new(AtomicUsize::new(0));
    let counter = reads.clone();
    let router = axum::Router::new().route(
        "/api/v1/namespaces/tracon-node/pods/tracon-h-1",
        axum::routing::get(move || {
            let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
            let id = if n >= ready { image_id } else { "" };
            async move {
                axum::Json(serde_json::json!({
                    "apiVersion": "v1",
                    "kind": "Pod",
                    "metadata": {"name": "tracon-h-1", "namespace": "tracon-node"},
                    "status": {
                        "phase": "Running",
                        "containerStatuses": [{
                            "name": "harness",
                            "image": "registry.example/app@sha256:aa",
                            "imageID": id,
                            "ready": true,
                            "restartCount": 0,
                        }],
                    },
                }))
            }
        }),
    );
    let client = kube::Client::new(router, "tracon-node");
    (KubeSandboxProvider::new(client, options()), reads)
}

/// The kubelet posts the container's `imageID` a moment after the sandbox
/// can say hello: the read waits for it instead of failing at once.
#[tokio::test(start_paused = true)]
async fn image_identity_waits_for_the_kubelet_to_report_the_digest() {
    let (provider, reads) = pod_gaining_image_id(
        2,
        "containerd://ghcr.io/cosmicspork/tracon-sandbox-base@sha256:50b8",
    );
    let identity = provider
        .image_identity(&Handle("tracon-h-1".into()))
        .await
        .unwrap();
    assert_eq!(
        identity,
        ImageIdentity::Exact {
            digest: "sha256:50b8".into()
        }
    );
    assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// A digest that never comes is still an error, after a bounded wait.
#[tokio::test(start_paused = true)]
async fn image_identity_gives_up_when_no_digest_comes() {
    let (provider, reads) = pod_gaining_image_id(usize::MAX, "unused");
    let start = tokio::time::Instant::now();
    let error = provider
        .image_identity(&Handle("tracon-h-1".into()))
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("reports no image digest"), "{error}");
    assert!(start.elapsed() <= IMAGE_ID_WAIT, "{:?}", start.elapsed());
    assert!(reads.load(std::sync::atomic::Ordering::SeqCst) > 2);
}

#[test]
fn a_repositorys_figure_sets_the_pods_memory_limit_and_holds_its_request_under_it() {
    let resources = crate::config::KubeResources::default();
    // No figure: the pod spec's.
    let pod = figure_sized(resources.command(), None, Shape::Command);
    assert_eq!(
        (pod.memory_limit.as_str(), pod.memory_request.as_str()),
        ("4Gi", "2Gi")
    );
    // A check's pod held to 8 GiB keeps its 2Gi request.
    let pod = figure_sized(resources.command(), Some(8 << 30), Shape::Command);
    assert_eq!(pod.memory_limit, (8u64 << 30).to_string());
    assert_eq!(pod.memory_request, "2Gi");
    // Held to 1 GiB, its request is no more than its limit.
    let pod = figure_sized(resources.command(), Some(1 << 30), Shape::Command);
    assert_eq!(pod.memory_request, (1u64 << 30).to_string());
    // A probe keeps its own.
    let pod = figure_sized(resources.probe(), Some(8 << 30), Shape::Probe);
    assert_eq!(pod.memory_limit, "512Mi");
}
