//! How a sprite the node connects in to (`dial = "in"`) gets its harness
//! bundle from the node, since once it is closed its network reaches
//! nothing, release downloads included: where `[sandbox] bundle` is set,
//! where this build is not the published release its version names, or
//! where the sprite could not fetch the release's archive itself before it
//! was closed (`bootstrap::FETCH`), or what it fetched did not match the
//! release's digest once it was.
//!
//! The node holds a linux/amd64 bundle whatever it runs on: `[sandbox]
//! bundle` where that is one (checked against its manifest), else this
//! release's, fetched and checked against its `.sha256` and manifest into
//! the node's state directory (`crate::bundle::ensure_at`). It is packed
//! once per process as a gzipped tar (entries in name order, no times or
//! owners), whose sha256 the node takes as it writes it.
//!
//! The tarball goes in as numbered parts through the API's file write
//! ([`Api::fs_write`], at most 16 MiB a file, several at once), which lands
//! them as root. [`INSTALL`], run as root before anything secret is in the
//! sprite, joins them, checks the whole against the node's digest, and only
//! then unpacks it to `/opt/tracon`, owned by root and read-only to the
//! sprite's user: nothing from the bundle runs, the supervisor included,
//! before its digest has been checked inside the sprite.
//!
//! The other way considered, the supervisor alone written this way and the
//! rest sent over its connection (`SandboxConn::import_tar`), is slower here
//! (the connection is one stream through the API's WebSocket exec, where
//! these writes go several at once), leaves the bundle owned by the user the
//! harness runs as, and needs the supervisor running before its own bundle
//! is checked.

use std::os::unix::fs::FileExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use sha2::{Digest as _, Sha256};
use tokio_tungstenite::tungstenite::Bytes;

use super::api::Api;
use crate::config::Config;

/// What a sprite runs, whatever the node runs on.
pub const ARCH: &str = super::bootstrap::ARCH;
/// Where the parts are written in the sprite.
pub const PARTS: &str = "/var/tmp/tracon-bundle";
/// The largest part: under the API's 16 MiB a file.
pub const PART: usize = 8 << 20;
/// Parts written at once: the API takes about 16 writes to a sprite at
/// once.
pub const AT_ONCE: usize = 6;

/// Join the parts, check them against the node's digest, and unpack them
/// to `/opt/tracon`; whatever a fetch that did not check out left goes too.
/// Its environment: `TRACON_BUNDLE_SHA256`, `TRACON_BUNDLE_PARTS` (how
/// many).
pub const INSTALL: &str = r#"set -eu
d=/var/tmp/tracon-bundle
n=$(ls "$d" | grep -c '^part-')
if [ "$n" != "$TRACON_BUNDLE_PARTS" ]; then echo "$n of $TRACON_BUNDLE_PARTS parts arrived" >&2; exit 4; fi
cat "$d"/part-* > "$d/bundle.tar.gz"
rm -f "$d"/part-*
echo "$TRACON_BUNDLE_SHA256  $d/bundle.tar.gz" | sha256sum -c - >/dev/null
rm -rf /opt/tracon.new
mkdir -p /opt/tracon.new
tar -xzf "$d/bundle.tar.gz" -C /opt/tracon.new --no-same-owner
rm -rf "$d" /var/tmp/tracon-fetch /opt/tracon
mv /opt/tracon.new /opt/tracon
chown -R 0:0 /opt/tracon
chmod -R go-w,a+rX /opt/tracon
test -x /opt/tracon/bin/tracon-sandbox
echo installed"#;

/// A bundle packed for sprites.
pub struct Packed {
    /// Unnamed, under the node's state directory: gone with the process.
    file: std::fs::File,
    pub len: u64,
    pub sha256: String,
    /// The bundle's version, as its manifest says.
    pub version: String,
}

impl Packed {
    /// How many parts it is written in.
    pub fn parts(&self) -> usize {
        (self.len as usize).div_ceil(PART).max(1)
    }

    /// Part `n`'s path in the sprite: in name order, the tarball's.
    pub fn part_path(n: usize) -> String {
        format!("{PARTS}/part-{n:05}")
    }

    fn part(&self, n: usize) -> std::io::Result<Vec<u8>> {
        let start = (n * PART) as u64;
        let len = (self.len - start).min(PART as u64) as usize;
        let mut buf = vec![0u8; len];
        self.file.read_exact_at(&mut buf, start)?;
        Ok(buf)
    }
}

/// The linux/amd64 bundle the node gives its sprites: `[sandbox] bundle`
/// where that is one, else this release's, fetched if it has to be.
pub async fn bundle_dir(
    cfg: &Config,
    release_url: &str,
    version: &str,
) -> Result<(PathBuf, String), String> {
    if let Some(dir) = &cfg.sandbox.bundle {
        let manifest = std::fs::read_to_string(dir.join("manifest.json"))
            .map_err(|e| format!("[sandbox] bundle {}: manifest.json: {e}", dir.display()))?;
        let manifest: crate::bundle::Manifest = serde_json::from_str(&manifest)
            .map_err(|e| format!("[sandbox] bundle {}: manifest.json: {e}", dir.display()))?;
        if manifest.arch != ARCH {
            return Err(format!(
                "[sandbox] bundle {} is for {}, and a sprite runs {ARCH}: leave it out so the \
                 node fetches this release's {ARCH} bundle for its sprites, or name an {ARCH} one",
                dir.display(),
                manifest.arch
            ));
        }
        let (check, v) = (dir.clone(), manifest.version.clone());
        tokio::task::spawn_blocking(move || crate::bundle::verify_dir(&check, &v, ARCH))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("[sandbox] bundle: {e}"))?;
        return Ok((dir.clone(), manifest.version));
    }
    let client = reqwest::Client::builder()
        .timeout(crate::bundle::FETCH_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    crate::bundle::ensure_at(&client, release_url, &Config::state_dir(), version, ARCH)
        .await
        .map(|ensured| (ensured.path().to_path_buf(), version.to_string()))
        .map_err(|e| format!("this release's {ARCH} harness bundle, for sprites: {e}"))
}

/// The bundle at `dir` packed, once per process for each directory.
pub async fn packed(dir: &Path) -> Result<Arc<Packed>, String> {
    static MADE: OnceLock<tokio::sync::Mutex<std::collections::HashMap<PathBuf, Arc<Packed>>>> =
        OnceLock::new();
    let mut made = MADE.get_or_init(Default::default).lock().await;
    if let Some(packed) = made.get(dir) {
        return Ok(packed.clone());
    }
    let from = dir.to_path_buf();
    let packed = tokio::task::spawn_blocking(move || pack(&from, &Config::state_dir()))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("pack the harness bundle {}: {e}", dir.display()))?;
    let packed = Arc::new(packed);
    made.insert(dir.to_path_buf(), packed.clone());
    Ok(packed)
}

/// Counts and hashes what passes through it.
struct Hashing<W> {
    inner: W,
    hash: Sha256,
    len: u64,
}

impl<W: std::io::Write> std::io::Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        self.len += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

pub(crate) fn pack(dir: &Path, scratch: &Path) -> std::io::Result<Packed> {
    fn add<W: std::io::Write>(
        builder: &mut tar::Builder<W>,
        root: &Path,
        at: &Path,
    ) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(root.join(at))?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let rel = at.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path())?;
            let mut header = tar::Header::new_ustar();
            header.set_mtime(0);
            header.set_uid(0);
            header.set_gid(0);
            if meta.is_dir() {
                header.set_entry_type(tar::EntryType::Directory);
                header.set_mode(0o755);
                header.set_size(0);
                builder.append_data(&mut header, &rel, std::io::empty())?;
                add(builder, root, &rel)?;
            } else if meta.is_file() {
                use std::os::unix::fs::PermissionsExt as _;
                header.set_entry_type(tar::EntryType::Regular);
                header.set_mode(meta.permissions().mode() & 0o755);
                header.set_size(meta.len());
                builder.append_data(&mut header, &rel, std::fs::File::open(entry.path())?)?;
            }
            // Anything else is no part of a bundle and is left out.
        }
        Ok(())
    }
    let manifest: crate::bundle::Manifest =
        serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json"))?)
            .map_err(std::io::Error::other)?;
    std::fs::create_dir_all(scratch)?;
    let file = tempfile::tempfile_in(scratch)?;
    let hashing = Hashing {
        inner: std::io::BufWriter::with_capacity(1 << 20, file.try_clone()?),
        hash: Sha256::new(),
        len: 0,
    };
    let gz = flate2::write::GzEncoder::new(hashing, flate2::Compression::default());
    let mut builder = tar::Builder::new(gz);
    add(&mut builder, dir, Path::new(""))?;
    let mut hashing = builder.into_inner()?.finish()?;
    std::io::Write::flush(&mut hashing)?;
    Ok(Packed {
        file,
        len: hashing.len,
        sha256: hex::encode(hashing.hash.finalize()),
        version: manifest.version,
    })
}

/// Write every part of `packed` into sprite `name`, [`AT_ONCE`] at a time.
pub async fn send(api: &Api, name: &str, packed: &Arc<Packed>) -> Result<(), String> {
    let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
    let mut writes = tokio::task::JoinSet::new();
    for n in 0..packed.parts() {
        let (api, name, packed, gate) =
            (api.clone(), name.to_string(), packed.clone(), gate.clone());
        writes.spawn(async move {
            let _slot = gate.acquire_owned().await.map_err(|e| e.to_string())?;
            let read = packed.clone();
            let bytes = tokio::task::spawn_blocking(move || read.part(n))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("read part {n} of the bundle: {e}"))?;
            api.fs_write(&name, &Packed::part_path(n), "0600", Bytes::from(bytes))
                .await
                .map_err(|e| e.to_string())
        });
    }
    while let Some(done) = writes.join_next().await {
        match done {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(error),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same bundle packs to the same bytes, which unpack to it.
    #[test]
    fn a_bundle_packs_the_same_each_time_and_unpacks_to_itself() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("b");
        std::fs::create_dir_all(bundle.join("bin")).unwrap();
        std::fs::write(bundle.join("bin/tracon-sandbox"), b"#!/bin/sh\n").unwrap();
        std::fs::write(
            bundle.join("manifest.json"),
            r#"{"schema":1,"version":"0.80.0","arch":"amd64","components":{}}"#,
        )
        .unwrap();
        let a = pack(&bundle, dir.path()).unwrap();
        let b = pack(&bundle, dir.path()).unwrap();
        assert_eq!((a.sha256.clone(), a.len), (b.sha256.clone(), b.len));
        assert_eq!(a.version, "0.80.0");
        assert_eq!(a.parts(), 1);
        let bytes = a.part(0).unwrap();
        assert_eq!(hex::encode(Sha256::digest(&bytes)), a.sha256);
        let mut names: Vec<String> = tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..]))
            .entries()
            .unwrap()
            .map(|e| e.unwrap().path().unwrap().display().to_string())
            .collect();
        names.sort();
        assert_eq!(names, ["bin", "bin/tracon-sandbox", "manifest.json"]);
        assert_eq!(Packed::part_path(3), "/var/tmp/tracon-bundle/part-00003");
    }
}
