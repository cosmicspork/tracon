//! How a sprite comes to run `tracon-sandbox`, with no mount and nothing of
//! the node's but what is sent.
//!
//! It is closed before anything secret goes in: its policy denies every
//! domain, read back as exactly that. Where the node gives its sprites this
//! release's own bundle, the sprite first fetches the release's archive
//! itself ([`FETCH`]), while its network is still Fly's default and nothing
//! of the node's is in it; nothing in the archive is unpacked or run until
//! the policy reads back. Then [`SOCKETS`], the archive checked against the
//! node's digest again and unpacked ([`UNPACK`]), or else the node's bundle
//! written in (`deliver`), [`PREPARE`], and the supervisor as a service
//! listening on a socket ([`service`]), which the node connects in to
//! (`opener`). A service, not an exec: an exec ends after ten minutes.

use serde_json::{json, Value};

/// The service the supervisor runs as.
pub const SERVICE: &str = "tracon-sandbox";
/// Where `PREPARE` leaves the token; the supervisor removes it once read.
pub const TOKEN_FILE: &str = "/run/tracon/token";
/// The supervisor, as `UNPACK` or `deliver::INSTALL` leaves it.
pub const SUPERVISOR: &str = "/opt/tracon/bin/tracon-sandbox";
/// What a sprite's bundle is built for: Sprites run linux/amd64 whatever
/// the node runs on.
pub const ARCH: &str = "amd64";
/// The home the harness's environment names (`sandbox_images::HOME`).
const HOME: &str = crate::sandbox_images::HOME;

/// Where [`FETCH`] leaves the release's archive for [`UNPACK`]: a
/// directory only root reads.
pub const FETCHED: &str = "/var/tmp/tracon-fetch";

/// The release's archive fetched into [`FETCHED`] and checked against the
/// node's digest; removed if it does not match. Nothing in it is unpacked
/// or run.
macro_rules! fetch {
    () => {
        r#"f=/var/tmp/tracon-fetch
rm -rf "$f"
mkdir -m 700 "$f"
trap 'rm -rf "$f"' EXIT
if command -v curl >/dev/null 2>&1; then
  curl -fsSL --retry 3 -o "$f/bundle.tar.gz" "$TRACON_BUNDLE_URL"
else
  wget -q -O "$f/bundle.tar.gz" "$TRACON_BUNDLE_URL"
fi
if ! echo "$TRACON_BUNDLE_SHA256  $f/bundle.tar.gz" | sha256sum -c - >/dev/null 2>&1; then
  echo "the bundle fetched from $TRACON_BUNDLE_URL does not match its digest" >&2
  exit 5
fi
"#
    };
}

/// The archive [`FETCHED`] holds moved into a directory of this script's
/// own, checked against the node's digest again, and only then unpacked to
/// `/opt/tracon`, owned by root and read-only to everyone else.
macro_rules! unpack {
    () => {
        r#"d=$(mktemp -d /var/tmp/tracon-bundle.XXXXXX)
trap 'rm -rf "$d" /var/tmp/tracon-fetch' EXIT
mv /var/tmp/tracon-fetch/bundle.tar.gz "$d/bundle.tar.gz"
echo "$TRACON_BUNDLE_SHA256  $d/bundle.tar.gz" | sha256sum -c - >/dev/null
mkdir "$d/x"
tar -xzf "$d/bundle.tar.gz" -C "$d/x"
rm -rf /opt/tracon
mkdir -p /opt
mv "$d/x/$TRACON_BUNDLE_VERSION/amd64" /opt/tracon
chown -R 0:0 /opt/tracon
chmod -R go-w,a+rX /opt/tracon
test -x /opt/tracon/bin/tracon-sandbox
"#
    };
}

/// A sprite fetches the release's archive while its network is still Fly's default, and
/// nothing secret is in it. Its environment: `TRACON_BUNDLE_URL`,
/// `TRACON_BUNDLE_SHA256`. Exits 5 on a digest that does not match.
pub const FETCH: &str = concat!("set -eu\n", fetch!(), "trap - EXIT\necho fetched");

/// The archive checked and unpacked, once the sprite's network is closed
/// and read back. Its environment: `TRACON_BUNDLE_SHA256`,
/// `TRACON_BUNDLE_VERSION`.
pub const UNPACK: &str = concat!("set -eu\n", unpack!(), "echo installed");

/// Fail where a container runtime's socket is in the sprite: what a harness
/// could reach the sprite's own machine through.
pub const SOCKETS: &str = r#"set -eu
for s in /var/run/docker.sock /run/docker.sock /run/podman/podman.sock /run/containerd/containerd.sock; do
  if [ -S "$s" ]; then echo "a container runtime's socket is at $s" >&2; exit 3; fi
done
echo none"#;

/// Make the harness's directories, check for runtime sockets, and write
/// the token. Its environment: `TRACON_UID`, `TRACON_GID`, `TRACON_DIRS`
/// (one a line), `TRACON_TOKEN`.
pub const PREPARE: &str = r#"set -eu
for s in /var/run/docker.sock /run/docker.sock /run/podman/podman.sock /run/containerd/containerd.sock; do
  if [ -S "$s" ]; then echo "a container runtime's socket is at $s" >&2; exit 3; fi
done
printf '%s\n' "$TRACON_DIRS" | while IFS= read -r dir; do
  [ -n "$dir" ] || continue
  mkdir -p "$dir"
  chown "$TRACON_UID:$TRACON_GID" "$dir"
done
mkdir -p /run/tracon
chown "$TRACON_UID:$TRACON_GID" /run/tracon
chmod 700 /run/tracon
umask 077
printf '%s' "$TRACON_TOKEN" > /run/tracon/token.new
chown "$TRACON_UID:$TRACON_GID" /run/tracon/token.new
mv /run/tracon/token.new /run/tracon/token
echo prepared"#;

/// The image's user, as `uid gid` on two lines.
pub const WHO: &str = "id -u; id -g";

/// The directories a run's sandbox needs its user to own: its home, its
/// working directory, and every directory the run's trees are sent into.
pub fn dirs(mounts: &[crate::runner::Mount], workdir: &str) -> Vec<String> {
    let mut out = vec![HOME.to_string(), workdir.to_string()];
    for mount in mounts {
        let target = mount.target.as_str();
        let safe = target.starts_with('/')
            && !target.split('/').any(|part| part == "..")
            && !target.contains(['\n', '\r', '\0'])
            && target != super::super::BUNDLE_TARGET
            && !target.starts_with("/opt/tracon/");
        if safe && !out.iter().any(|d| d == target) {
            out.push(target.to_string());
        }
    }
    out
}

/// The service definition: the supervisor listening on `opener::SOCKET` for
/// the whole run, its pin and the token's path, and `sandbox_env`, the
/// environment every process in the sandbox inherits from it (the harness's
/// home and proxies, `sandbox_images::harness_env`); none of it secret.
///
/// A sprite sets no environment of the node's own, so without `sandbox_env`
/// the harness ran in Sprites' (`HOME=/home/sprite`, no `NO_PROXY`), and a
/// session's egress grant, which sets only the proxy variables, sent its
/// calls to the gateway at loopback through the egress proxy, which refuses
/// them.
pub fn service(pin: &str, sandbox_env: &[(String, String)]) -> Value {
    let mut env = serde_json::Map::new();
    for (key, value) in sandbox_env {
        env.insert(key.clone(), Value::String(value.clone()));
    }
    env.insert(
        "TRACON_SANDBOX_LISTEN".into(),
        Value::String(super::opener::SOCKET.into()),
    );
    // Long enough for the node's first open after the service starts, and
    // its retries; a run that resumes is given its own window by the node.
    env.insert(
        "TRACON_SANDBOX_CONNECT_TIMEOUT_MS".into(),
        Value::String("120000".into()),
    );
    env.insert("TRACON_SANDBOX_PIN".into(), Value::String(pin.into()));
    env.insert(
        "TRACON_SANDBOX_TOKEN_FILE".into(),
        Value::String(TOKEN_FILE.into()),
    );
    json!({
        "description": "tracon-sandbox: the Tracon node's supervisor for this sprite",
        "process": { "argv": [SUPERVISOR], "env": env, "cwd": "/" },
        "restart": "never",
        "desired_state": "running",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh_n(script: &str) {
        let out = std::process::Command::new("sh")
            .args(["-n", "-c", script])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn the_scripts_parse() {
        sh_n(FETCH);
        sh_n(UNPACK);
        sh_n(SOCKETS);
        sh_n(super::super::deliver::INSTALL);
        sh_n(PREPARE);
        sh_n(WHO);
        sh_n(super::super::checks::EGRESS);
    }

    /// While the sprite's network is open the fetch only fetches: nothing
    /// in the archive is unpacked or run, and it reads nothing secret.
    #[test]
    fn the_fetch_runs_nothing_it_fetched() {
        for unrun in [
            "tar ",
            "/opt/tracon",
            "TRACON_TOKEN",
            "TRACON_BUNDLE_VERSION",
        ] {
            assert!(!FETCH.contains(unrun), "{unrun}");
        }
        assert!(FETCH.contains(FETCHED) && UNPACK.contains(FETCHED));
        assert!(!UNPACK.contains("TRACON_BUNDLE_URL") && !UNPACK.contains("curl"));
    }

    /// [`FETCH`] and [`UNPACK`] as a shell runs them, in a scratch directory
    /// rather than the sprite's `/var/tmp` and `/opt`, and as this user
    /// rather than root: an archive that matches the digest is kept and
    /// installed; one that does not is removed, and one changed after the
    /// fetch is never unpacked.
    #[test]
    fn a_fetched_archive_is_unpacked_only_while_it_matches() {
        use sha2::Digest as _;
        if std::process::Command::new("curl")
            .arg("--version")
            .output()
            .is_err()
        {
            eprintln!("no curl here; skipped");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let release = root.join("release");
        let bundle = release.join("0.80.0/amd64/bin");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("tracon-sandbox"), "#!/bin/sh\n").unwrap();
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(bundle.join("tracon-sandbox"), mode).unwrap();
        let archive = root.join("bundle.tar.gz");
        let made = std::process::Command::new("tar")
            .args(["-czf", archive.to_str().unwrap(), "-C"])
            .arg(&release)
            .arg("0.80.0")
            .status()
            .unwrap();
        assert!(made.success());
        let digest = hex::encode(sha2::Sha256::digest(std::fs::read(&archive).unwrap()));
        let local = |script: &str| {
            script
                .replace(FETCHED, &root.join("fetch").display().to_string())
                .replace("/var/tmp/", &format!("{}/", root.display()))
                .replace(
                    "/opt/tracon",
                    &root.join("opt/tracon").display().to_string(),
                )
                .replace(
                    "mkdir -p /opt\n",
                    &format!("mkdir -p {}/opt\n", root.display()),
                )
                .replace("chown -R 0:0", "true")
        };
        let run = |script: &str, sha: &str| {
            std::process::Command::new("sh")
                .args(["-c", &local(script)])
                .env("TRACON_BUNDLE_URL", format!("file://{}", archive.display()))
                .env("TRACON_BUNDLE_SHA256", sha)
                .env("TRACON_BUNDLE_VERSION", "0.80.0")
                .output()
                .unwrap()
        };
        let fetched = root.join("fetch/bundle.tar.gz");
        let installed = root.join("opt/tracon/bin/tracon-sandbox");

        // Fetched against another digest: exit 5, and nothing left.
        let out = run(FETCH, &"ab".repeat(32));
        assert_eq!(out.status.code(), Some(5), "{out:?}");
        assert!(!root.join("fetch").exists());

        // Fetched, then changed before it is unpacked: never unpacked.
        let out = run(FETCH, &digest);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "fetched");
        assert!(fetched.is_file() && !installed.exists());
        std::fs::write(&fetched, b"something else").unwrap();
        let out = run(UNPACK, &digest);
        assert!(!out.status.success(), "{out:?}");
        assert!(!installed.exists() && !root.join("fetch").exists());

        // Fetched and unpacked as it was published.
        assert!(run(FETCH, &digest).status.success());
        let out = run(UNPACK, &digest);
        assert!(out.status.success(), "{out:?}");
        assert!(installed.is_file() && !root.join("fetch").exists());
    }

    /// The token reaches the sprite through `PREPARE`'s environment only:
    /// never the service definition, which the API keeps and shows.
    #[test]
    fn the_service_carries_no_token() {
        let service = service("sha256:abc", &[]);
        let env = &service["process"]["env"];
        assert_eq!(env["TRACON_SANDBOX_LISTEN"], super::super::opener::SOCKET);
        assert_eq!(env["TRACON_SANDBOX_TOKEN_FILE"], TOKEN_FILE);
        assert!(env.get("TRACON_SANDBOX_TOKEN").is_none());
        assert_eq!(service["restart"], "never");
    }

    #[test]
    fn the_directories_are_the_home_the_work_and_each_tree() {
        let mounts = [
            crate::runner::Mount::at("v", "", "/cache", false),
            crate::runner::Mount::at("v", "", "/opt/tracon", true),
            crate::runner::Mount::at("v", "", "/x/../etc", false),
            crate::runner::Mount::at("v", "", "/work", false),
        ];
        assert_eq!(dirs(&mounts, "/work"), [HOME, "/work", "/cache"]);
    }
}
