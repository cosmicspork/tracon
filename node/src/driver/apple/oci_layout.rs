//! A committed image, reconfigured without a build: its OCI layout archive
//! (what `container image save` writes) is read once, its layers copied
//! through untouched, and its config rewritten so the image runs as its
//! parent did. The digests above the config (manifest, nested index, the
//! layout's `index.json`) are recomputed, and the names in `index.json` moved
//! from the commit's to the snapshot's.
//!
//! Why: `container commit` keeps the run's environment (its token
//! included), forces the user to `0:0` and drops the labels, and takes no
//! `--change`. Building `FROM` the commit fixed that but made `container`'s
//! builder pull a copy of every commit into its cache, gigabytes each, never
//! reused (#1410). Rewriting the config never touches the builder, and drops a
//! run-only variable outright where a Containerfile could only empty it.
//!
//! The archive is streamed: only entries of at most [`SMALL`] bytes (JSON
//! blobs, `index.json`, `oci-layout`) are held in memory, so the temporary
//! space a snapshot needs is the one archive this writes.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};

use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

/// Entries up to this size are held in memory until the end; anything larger
/// is a layer, written through as it is read.
pub const SMALL: u64 = 4 << 20;

/// The configuration a commit is rewritten to.
pub struct Reconfigure<'a> {
    /// The parent image's OCI `config` object (`Env`, `User`, `Entrypoint`…).
    pub parent: &'a Value,
    /// Labels set on the result, over any the commit had.
    pub labels: &'a [(String, String)],
    /// The commit's repository (`localhost/snap-app-commit`), as its names in
    /// `index.json` carry it, and the snapshot's (`localhost/snap-app`).
    pub from_name: &'a str,
    pub to_name: &'a str,
    /// The full reference the result is loaded as, used when the archive
    /// names the commit in no way [`from_name`](Self::from_name) matches.
    pub reference: &'a str,
    /// RFC 3339, for the config's `created` and its history entry.
    pub created: &'a str,
}

/// The config fields taken from the parent. Each is the parent's, or absent
/// when the parent has none: what the run set is not kept.
const FROM_PARENT: [&str; 8] = [
    "Entrypoint",
    "Cmd",
    "Env",
    "ExposedPorts",
    "StopSignal",
    "Volumes",
    "Healthcheck",
    "Shell",
];

const INDEX_TYPES: [&str; 2] = [
    "application/vnd.oci.image.index.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
];
const MANIFEST_TYPES: [&str; 2] = [
    "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v2+json",
];

/// The annotations an OCI layout names an image under. `container image
/// load` names what it loads by the first alone, so it leads: a layout
/// given no recognised name gets that one.
const NAME_ANNOTATIONS: [&str; 3] = [
    "com.apple.containerization.image.name",
    "io.containerd.image.name",
    "org.opencontainers.image.ref.name",
];

/// Read the layout archive `input`, write the reconfigured one to `output`.
pub fn reconfigure(input: impl Read, output: impl Write, how: &Reconfigure) -> Result<(), String> {
    let mut archive = tar::Archive::new(input);
    let mut out = tar::Builder::new(output);
    out.mode(tar::HeaderMode::Deterministic);
    // Held back until the end, in the order they came.
    let mut small: Vec<(String, tar::Header, Vec<u8>)> = Vec::new();
    let mut written: HashSet<String> = HashSet::new();
    for entry in archive
        .entries()
        .map_err(|e| format!("read the saved image: {e}"))?
    {
        let mut entry = entry.map_err(|e| format!("read the saved image: {e}"))?;
        let path = entry
            .path()
            .map_err(|e| format!("read the saved image: {e}"))?
            .to_string_lossy()
            .trim_start_matches("./")
            .to_string();
        // `container image save` opens with an entry for the layout's root,
        // `./`, which names nothing a layout needs and which tar cannot
        // write back under an empty path.
        if path.is_empty() || path == "." {
            continue;
        }
        let mut header = entry.header().clone();
        if header.entry_type().is_dir() || entry.size() > SMALL {
            // By path rather than the header's own name field, which a long
            // name overflows into an entry of its own.
            out.append_data(&mut header, &path, &mut entry)
                .map_err(|e| format!("write the snapshot: {e}"))?;
            written.insert(path);
            continue;
        }
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry
            .read_to_end(&mut bytes)
            .map_err(|e| format!("read the saved image: {e}"))?;
        small.push((path, header, bytes));
    }
    let blobs: BTreeMap<String, Vec<u8>> = small
        .iter()
        .map(|(path, _, bytes)| (path.clone(), bytes.clone()))
        .collect();
    let index: Value = blobs
        .get("index.json")
        .ok_or("the saved image has no index.json")
        .and_then(|b| serde_json::from_slice(b).map_err(|_| "its index.json is not JSON"))?;
    let mut rewrite = Rewrite {
        blobs: &blobs,
        how,
        new: Vec::new(),
        replaced: HashSet::new(),
        configs: 0,
    };
    let index = rewrite.top_index(index)?;
    if rewrite.configs == 0 {
        return Err("the saved image holds no image manifest to configure".into());
    }
    let Rewrite { new, replaced, .. } = rewrite;
    for (path, header, bytes) in &small {
        if path == "index.json" || replaced.contains(path) || written.contains(path) {
            continue;
        }
        let mut header = header.clone();
        out.append_data(&mut header, path, bytes.as_slice())
            .map_err(|e| format!("write the snapshot: {e}"))?;
        written.insert(path.clone());
    }
    for (path, bytes) in &new {
        if written.insert(path.clone()) {
            append_file(&mut out, path, bytes)?;
        }
    }
    let index = serde_json::to_vec(&index).map_err(|e| e.to_string())?;
    append_file(&mut out, "index.json", &index)?;
    out.into_inner()
        .and_then(|mut w| w.flush())
        .map_err(|e| format!("write the snapshot: {e}"))
}

fn append_file(out: &mut tar::Builder<impl Write>, path: &str, bytes: &[u8]) -> Result<(), String> {
    let mut header = tar::Header::new_ustar();
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_entry_type(tar::EntryType::Regular);
    out.append_data(&mut header, path, bytes)
        .map_err(|e| format!("write the snapshot: {e}"))
}

struct Rewrite<'a> {
    blobs: &'a BTreeMap<String, Vec<u8>>,
    how: &'a Reconfigure<'a>,
    /// Blobs written by the rewrite, by path.
    new: Vec<(String, Vec<u8>)>,
    /// Blobs the rewrite replaced, left out of the result.
    replaced: HashSet<String>,
    configs: usize,
}

fn blob_path(digest: &str) -> Option<String> {
    let (algorithm, hex) = digest.split_once(':')?;
    (algorithm == "sha256" && hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| format!("blobs/sha256/{hex}"))
}

impl Rewrite<'_> {
    fn top_index(&mut self, mut index: Value) -> Result<Value, String> {
        let manifests = index["manifests"]
            .as_array_mut()
            .ok_or("index.json lists no manifests")?;
        for descriptor in manifests.iter_mut() {
            *descriptor = self.descriptor(descriptor.take())?;
            self.rename(descriptor);
        }
        Ok(index)
    }

    /// The snapshot's names where the commit's were. A layout that named it
    /// in no form the rewrite recognises is given the reference outright.
    fn rename(&self, descriptor: &mut Value) {
        let from = self.how.from_name;
        let mut renamed = false;
        if let Some(annotations) = descriptor
            .get_mut("annotations")
            .and_then(Value::as_object_mut)
        {
            for key in NAME_ANNOTATIONS {
                if let Some(Value::String(name)) = annotations.get_mut(key) {
                    if name.contains(from) {
                        *name = name.replace(from, self.how.to_name);
                        renamed = true;
                    }
                }
            }
        }
        if !renamed {
            if !descriptor["annotations"].is_object() {
                descriptor["annotations"] = json!({});
            }
            descriptor["annotations"][NAME_ANNOTATIONS[0]] = json!(self.how.reference);
        }
    }

    fn load(&self, descriptor: &Value) -> Result<(String, Value), String> {
        let digest = descriptor["digest"].as_str().unwrap_or_default();
        let path = blob_path(digest).ok_or_else(|| format!("a descriptor names {digest:?}"))?;
        let bytes = self
            .blobs
            .get(&path)
            .ok_or_else(|| format!("the saved image lacks {digest}"))?;
        let value = serde_json::from_slice(bytes).map_err(|_| format!("{digest} is not JSON"))?;
        Ok((path, value))
    }

    /// `value` as a new blob, and `descriptor` pointing at it.
    fn store(
        &mut self,
        old: String,
        mut descriptor: Value,
        value: &Value,
    ) -> Result<Value, String> {
        let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        let hex = hex::encode(Sha256::digest(&bytes));
        descriptor["digest"] = json!(format!("sha256:{hex}"));
        descriptor["size"] = json!(bytes.len());
        self.replaced.insert(old);
        self.new.push((format!("blobs/sha256/{hex}"), bytes));
        Ok(descriptor)
    }

    fn descriptor(&mut self, descriptor: Value) -> Result<Value, String> {
        let media = descriptor["mediaType"].as_str().unwrap_or_default();
        if INDEX_TYPES.contains(&media) {
            let (path, mut index) = self.load(&descriptor)?;
            if let Some(manifests) = index["manifests"].as_array_mut() {
                for inner in manifests.iter_mut() {
                    *inner = self.descriptor(inner.take())?;
                }
            }
            return self.store(path, descriptor, &index);
        }
        if MANIFEST_TYPES.contains(&media) {
            let (path, mut manifest) = self.load(&descriptor)?;
            let (config_path, config) = self.load(&manifest["config"])?;
            let config = configure(config, self.how);
            manifest["config"] = self.store(config_path, manifest["config"].take(), &config)?;
            self.configs += 1;
            return self.store(path, descriptor, &manifest);
        }
        Ok(descriptor)
    }
}

/// The commit's image config as its parent's was: the run's environment,
/// entrypoint and user replaced by the parent's, `labels` set, and a history
/// entry that says so. Layers and `rootfs` are untouched.
pub fn configure(mut config: Value, how: &Reconfigure) -> Value {
    if !config["config"].is_object() {
        config["config"] = json!({});
    }
    let inner = config["config"].as_object_mut().expect("an object");
    for key in FROM_PARENT {
        match how.parent.get(key).filter(|v| !v.is_null()) {
            Some(value) => {
                inner.insert(key.to_string(), value.clone());
            }
            None => {
                inner.remove(key);
            }
        }
    }
    let text = |key: &str, default: &str| {
        how.parent[key]
            .as_str()
            .filter(|v| !v.is_empty())
            .unwrap_or(default)
            .to_string()
    };
    inner.insert("User".into(), json!(text("User", "0:0")));
    inner.insert("WorkingDir".into(), json!(text("WorkingDir", "/")));
    let mut labels = inner
        .get("Labels")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (key, value) in how.labels {
        labels.insert(key.clone(), json!(value));
    }
    inner.insert("Labels".into(), Value::Object(labels));
    config["created"] = json!(how.created);
    if !config["history"].is_array() {
        config["history"] = json!([]);
    }
    config["history"]
        .as_array_mut()
        .expect("an array")
        .push(json!({
            "created": how.created,
            "created_by": "tracon: configured as the image the sandbox ran",
            "empty_layer": true,
        }));
    config
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn sha(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    /// An OCI layout as `container image save` writes one for a commit:
    /// `index.json` naming a nested index, a manifest, a config and a layer
    /// larger than [`SMALL`].
    pub(crate) fn saved_commit(name: &str) -> Vec<u8> {
        let layer = vec![7u8; (SMALL + 1) as usize];
        let config = json!({
            "architecture": "arm64", "os": "linux",
            "config": {
                "Env": ["PATH=/usr/bin", "SPIKE_TOKEN=s3cret", "REDIS_VERSION=run"],
                "User": "0:0", "Entrypoint": ["/bin/sh"], "WorkingDir": "/"
            },
            "rootfs": {"type": "layers", "diff_ids": [format!("sha256:{}", sha(&layer))]},
            "history": [{"created_by": "commit"}],
        });
        let config = serde_json::to_vec(&config).unwrap();
        let manifest = serde_json::to_vec(&json!({
            "schemaVersion": 2,
            "mediaType": MANIFEST_TYPES[0],
            "config": {"mediaType": "application/vnd.oci.image.config.v1+json", "digest": format!("sha256:{}", sha(&config)), "size": config.len()},
            "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar", "digest": format!("sha256:{}", sha(&layer)), "size": layer.len()}],
        }))
        .unwrap();
        let nested = serde_json::to_vec(&json!({
            "schemaVersion": 2,
            "mediaType": INDEX_TYPES[0],
            "manifests": [{"mediaType": MANIFEST_TYPES[0], "digest": format!("sha256:{}", sha(&manifest)), "size": manifest.len(),
                           "platform": {"os": "linux", "architecture": "arm64"}}],
        }))
        .unwrap();
        let index = serde_json::to_vec(&json!({
            "schemaVersion": 2,
            "manifests": [{"mediaType": INDEX_TYPES[0], "digest": format!("sha256:{}", sha(&nested)), "size": nested.len(),
                           "annotations": {"com.apple.containerization.image.name": format!("{name}:k1"), "io.containerd.image.name": format!("{name}:k1"), "org.opencontainers.image.ref.name": "k1"}}],
        }))
        .unwrap();
        let mut out = tar::Builder::new(Vec::new());
        let mut add = |path: &str, bytes: &[u8]| {
            let mut header = tar::Header::new_ustar();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            out.append_data(&mut header, path, bytes).unwrap();
        };
        add("oci-layout", br#"{"imageLayoutVersion":"1.0.0"}"#);
        add("index.json", &index);
        for blob in [&nested, &manifest, &config, &layer] {
            add(&format!("blobs/sha256/{}", sha(blob)), blob);
        }
        out.into_inner().unwrap()
    }

    /// Every file of a layout archive, by path.
    pub(crate) fn files(archive: &[u8]) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in tar::Archive::new(archive).entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            out.insert(path, bytes);
        }
        out
    }

    /// Follow `index.json` down to the image config, checking every digest
    /// on the way.
    pub(crate) fn config_of(files: &BTreeMap<String, Vec<u8>>) -> (Value, Value) {
        let get = |descriptor: &Value| -> Value {
            let digest = descriptor["digest"].as_str().unwrap();
            let path = blob_path(digest).unwrap();
            let bytes = &files[&path];
            assert_eq!(format!("sha256:{}", sha(bytes)), digest, "{path}");
            assert_eq!(descriptor["size"], bytes.len(), "{path}");
            serde_json::from_slice(bytes).unwrap()
        };
        let index: Value = serde_json::from_slice(&files["index.json"]).unwrap();
        let top = index["manifests"][0].clone();
        let nested = get(&top);
        let manifest = get(&nested["manifests"][0]);
        (top, get(&manifest["config"]))
    }

    #[test]
    fn a_commit_is_configured_as_its_parent_without_its_layer_changing() {
        let saved = saved_commit("localhost/snap-app-commit");
        let parent = json!({
            "Env": ["PATH=/usr/bin", "REDIS_VERSION=7.4.12"],
            "Entrypoint": ["docker-entrypoint.sh"], "Cmd": ["redis-server"],
            "User": "redis", "WorkingDir": "/data",
        });
        let labels = [("io.tracon.snapshot.key".to_string(), "k1".to_string())];
        let how = Reconfigure {
            parent: &parent,
            labels: &labels,
            from_name: "localhost/snap-app-commit",
            to_name: "localhost/snap-app",
            reference: "localhost/snap-app:k1",
            created: "2026-12-10T00:00:00Z",
        };
        let mut out = Vec::new();
        reconfigure(saved.as_slice(), &mut out, &how).unwrap();
        let before = files(&saved);
        let after = files(&out);
        let (top, config) = config_of(&after);
        let inner = &config["config"];
        assert_eq!(
            inner["Env"],
            json!(["PATH=/usr/bin", "REDIS_VERSION=7.4.12"])
        );
        assert_eq!(inner["Entrypoint"], json!(["docker-entrypoint.sh"]));
        assert_eq!(inner["Cmd"], json!(["redis-server"]));
        assert_eq!(inner["User"], "redis");
        assert_eq!(inner["WorkingDir"], "/data");
        assert_eq!(inner["Labels"]["io.tracon.snapshot.key"], "k1");
        assert_eq!(config["history"].as_array().unwrap().len(), 2);
        assert_eq!(config["history"][1]["empty_layer"], true);
        assert_eq!(config["rootfs"], {
            let (_, old) = config_of(&before);
            old["rootfs"].clone()
        });
        assert_eq!(
            top["annotations"]["com.apple.containerization.image.name"],
            "localhost/snap-app:k1"
        );
        assert_eq!(
            top["annotations"]["io.containerd.image.name"],
            "localhost/snap-app:k1"
        );
        assert_eq!(
            top["annotations"]["org.opencontainers.image.ref.name"],
            "k1"
        );
        // The layer is carried through byte for byte; the replaced JSON
        // blobs are gone.
        let layers: Vec<_> = before
            .iter()
            .filter(|(_, b)| b.len() as u64 > SMALL)
            .collect();
        assert_eq!(layers.len(), 1);
        assert_eq!(after.get(layers[0].0), Some(layers[0].1));
        assert_eq!(after.len(), before.len());
    }

    /// `saved` as `container image save` actually lays it out: a `./` entry
    /// for the root first, then every path under `./`.
    fn under_dot(saved: &[u8]) -> Vec<u8> {
        let mut out = tar::Builder::new(Vec::new());
        let mut root = tar::Header::new_ustar();
        root.as_old_mut().name[..2].copy_from_slice(b"./");
        root.set_entry_type(tar::EntryType::Directory);
        root.set_mode(0o755);
        root.set_size(0);
        root.set_cksum();
        out.append(&root, std::io::empty()).unwrap();
        for (path, bytes) in files(saved) {
            let mut header = tar::Header::new_ustar();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            out.append_data(&mut header, format!("./{path}"), bytes.as_slice())
                .unwrap();
        }
        out.into_inner().unwrap()
    }

    #[test]
    fn a_layout_saved_under_its_root_entry_is_configured() {
        let saved = under_dot(&saved_commit("localhost/snap-app-commit"));
        assert!(
            tar::Archive::new(saved.as_slice())
                .entries()
                .unwrap()
                .any(|e| e.unwrap().path_bytes().as_ref() == b"./"),
            "the fixture opens with ./"
        );
        let how = Reconfigure {
            parent: &json!({"Env": ["PATH=/usr/bin"]}),
            labels: &[],
            from_name: "localhost/snap-app-commit",
            to_name: "localhost/snap-app",
            reference: "localhost/snap-app:k1",
            created: "2026-12-10T00:00:00Z",
        };
        let mut out = Vec::new();
        reconfigure(saved.as_slice(), &mut out, &how).unwrap();
        let after = files(&out);
        assert!(
            after.keys().all(|p| !p.is_empty() && p != "."),
            "{:?}",
            after.keys()
        );
        let (top, _) = config_of(&after);
        assert_eq!(
            top["annotations"]["com.apple.containerization.image.name"],
            "localhost/snap-app:k1"
        );
        assert_eq!(
            top["annotations"]["io.containerd.image.name"],
            "localhost/snap-app:k1"
        );
    }

    #[test]
    fn a_layout_with_no_manifest_is_refused() {
        let mut archive = tar::Builder::new(Vec::new());
        let index = br#"{"schemaVersion":2,"manifests":[]}"#;
        let mut header = tar::Header::new_ustar();
        header.set_size(index.len() as u64);
        archive
            .append_data(&mut header, "index.json", &index[..])
            .unwrap();
        let saved = archive.into_inner().unwrap();
        let how = Reconfigure {
            parent: &json!({}),
            labels: &[],
            from_name: "a-commit",
            to_name: "a",
            reference: "a:t",
            created: "2026-12-10T00:00:00Z",
        };
        let refused = reconfigure(saved.as_slice(), Vec::new(), &how).unwrap_err();
        assert!(refused.contains("no image manifest"), "{refused}");
    }

    #[test]
    fn a_parent_without_a_user_or_workdir_gets_the_defaults_a_build_gave() {
        let how = Reconfigure {
            parent: &json!({"Env": ["A=1"]}),
            labels: &[],
            from_name: "",
            to_name: "",
            reference: "",
            created: "t",
        };
        let config = configure(
            json!({"config": {"User": "0:0", "Cmd": ["run-only"]}}),
            &how,
        );
        assert_eq!(config["config"]["User"], "0:0");
        assert_eq!(config["config"]["WorkingDir"], "/");
        assert!(config["config"].get("Cmd").is_none(), "{config}");
    }
}
