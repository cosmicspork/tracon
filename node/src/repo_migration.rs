//! `[[repo]]` tables moving into the channels' records (`crate::repo_records`).
//!
//! On a node in a mesh that pins the operator key, a `node.toml` entry named
//! by a forge identity is a setup a channel should own. Each such entry is a
//! proposal:
//!
//! - On a node that holds the key, its own entries and those other nodes
//!   send it are weighed together. One that no other proposal or record
//!   disagrees with, and whose channel is known, is signed as the channel's
//!   record, and its entry leaves the file. The rest wait for the operator,
//!   who picks which setup the channel keeps ([`resolve`]): two nodes'
//!   tables are never merged silently.
//! - A node that does not hold it sends its entries to the nodes that do
//!   ([`proposals`]), and drops an entry once a record says the same, or once
//!   a record issued after it proposed the entry settles it.
//!
//! An entry for an absolute path names one checkout on one machine, and
//! stays the node's own.

use std::collections::BTreeMap;
use std::sync::Arc;

use proto::repo_record::{RepoEdit, RepoProposal, RepoRecord};

use crate::config::{Config, Repo};
use crate::repo_records::{identity, setup_json};
use crate::store::Store;

/// The kv key under which a node notes when it first proposed an entry's
/// setup for a repository: `<ms> <setup sha256>`.
const PROPOSED_PREFIX: &str = "repo_proposed:";

fn hash(setup: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(setup.as_bytes()))
}

/// The channel a repository would belong to on this node: the one its
/// latest session here was on, else the only ordinary channel the node
/// holds.
pub fn owner_for(store: &Store, repo: &str) -> Option<String> {
    let held = |channel: &str| store.channel_get(channel).ok().flatten().is_some();
    let path = std::path::Path::new(repo);
    for (channel, repo_path) in store.recent_session_channels(500).unwrap_or_default() {
        if crate::config::repo_path_matches(path, std::path::Path::new(&repo_path))
            && held(&channel)
        {
            return Some(channel);
        }
    }
    let ordinary: Vec<String> = store
        .channel_list()
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.name)
        .filter(|name| !name.starts_with('@'))
        .collect();
    match ordinary.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// This node's own entries a channel should own: each file entry named by a
/// forge identity (the first for each) whose setup no record says.
pub fn own_proposals(cfg: &Config, store: &Store) -> Vec<RepoProposal> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for entry in cfg.file_repos().iter() {
        let Some(repo) = identity(entry) else {
            continue;
        };
        if seen.contains(&repo) {
            continue;
        }
        seen.push(repo.clone());
        let setup = setup_json(entry);
        let held = store.repo_record_get(&repo).ok().flatten();
        if held
            .as_ref()
            .is_some_and(|held| held.record.setup.as_deref() == Some(setup.as_str()))
        {
            continue;
        }
        let channel = held
            .map(|held| held.record.channel)
            .or_else(|| owner_for(store, &repo));
        out.push(RepoProposal {
            repo,
            channel,
            setup,
        });
    }
    out
}

/// The proposals a node without the key sends, noting when it first
/// proposed each setup.
pub fn proposals(cfg: &Config, store: &Store, now: i64) -> Vec<RepoProposal> {
    let out = own_proposals(cfg, store);
    for proposal in &out {
        let key = format!("{PROPOSED_PREFIX}{}", proposal.repo);
        let fresh = hash(&proposal.setup);
        let same = store
            .kv_get(&key)
            .ok()
            .flatten()
            .is_some_and(|noted| noted.split_once(' ').is_some_and(|(_, h)| h == fresh));
        if !same {
            let _ = store.kv_put(&key, &format!("{now} {fresh}"));
        }
    }
    out
}

/// Keep what `node` proposes, the whole of it, in place of what it last did.
pub fn receive(store: &Store, node: &str, proposals: &[RepoProposal], now: i64) {
    let rows: Vec<(String, Option<String>, String)> = proposals
        .iter()
        .filter(|p| crate::forge::valid_identity(&p.repo).is_ok())
        .filter(|p| p.setup.len() <= proto::repo_record::MAX_SETUP_BYTES)
        .map(|p| (p.repo.clone(), p.channel.clone(), p.setup.clone()))
        .collect();
    if let Err(error) = store.repo_proposals_set(node, &rows, now) {
        tracing::warn!(%node, %error, "repository proposals not kept");
    }
}

/// Keep the edits `node`, which does not hold the operator key, made to the
/// channels' repository setups, each newer than the one held from it, for
/// the operator here to confirm or decline. How many were kept.
pub fn receive_edits(store: &Store, node: &str, edits: &[RepoEdit], now: i64) -> usize {
    if node == crate::repo_records::OWN_EDITS {
        return 0;
    }
    edits
        .iter()
        .filter(|e| crate::forge::valid_identity(&e.repo).is_ok())
        .filter(|e| {
            e.setup
                .as_ref()
                .is_none_or(|setup| setup.len() <= proto::repo_record::MAX_SETUP_BYTES)
        })
        .filter(|e| e.channel.as_deref().is_none_or(proto::frame::valid_channel))
        .filter(|e| match store.repo_edit_put(node, e, now) {
            Ok(kept) => kept,
            Err(error) => {
                tracing::warn!(%node, repo = %e.repo, %error, "a repository edit was not kept");
                false
            }
        })
        .count()
}

/// The operator's refusal of `node`'s edit for `repo`, or of what it
/// proposes for it from its `[[repo]]` table: it stops waiting here, and
/// stays declined until that node sends a newer edit or a different
/// proposal (#1390).
pub fn decline(store: &Store, repo: &str, node: &str) -> Result<(), String> {
    if store
        .repo_edit_decline(repo, node, crate::store::now_ms())
        .map_err(|e| e.to_string())?
    {
        return Ok(());
    }
    let proposed = store
        .repo_proposals()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|row| row.repo == repo && row.node == node);
    match proposed {
        Some(row) => store
            .kv_put(&declined_key(node, repo), &hash(&row.setup))
            .map_err(|e| e.to_string()),
        None => Err(format!("{node} sent no change to {repo}")),
    }
}

/// Where the setup the operator declined from `node` for `repo` is kept, by
/// its hash: the proposal is resent whole on every heartbeat, so the mark
/// is kept beside it, not on its row.
const DECLINED_PREFIX: &str = "repo_proposal_declined:";

fn declined_key(node: &str, repo: &str) -> String {
    format!("{DECLINED_PREFIX}{node}:{repo}")
}

/// Whether the operator declined this very proposal.
fn declined(store: &Store, row: &crate::store::repo_records::ProposalRow) -> bool {
    store
        .kv_get(&declined_key(&row.node, &row.repo))
        .ok()
        .flatten()
        .is_some_and(|noted| noted == hash(&row.setup))
}

/// Every proposal still waiting: those the operator declined left out.
fn live_proposals(store: &Store) -> Vec<crate::store::repo_records::ProposalRow> {
    store
        .repo_proposals()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| !declined(store, row))
        .collect()
}

/// On a node that holds the operator key: take this node's own entries in
/// as proposals, sign each repository's that nothing disagrees with, and
/// take what was signed out of the file. Returns what it signed, already
/// queued for the mesh.
pub fn settle(cfg: &Config, store: &Arc<Store>, me: &str, now: i64) -> Vec<RepoRecord> {
    if !crate::policy::bundle::holds_key() {
        return Vec::new();
    }
    let own: Vec<RepoProposal> = own_proposals(cfg, store);
    receive(store, me, &own, now);
    let mut by_repo: BTreeMap<String, Vec<crate::store::repo_records::ProposalRow>> =
        BTreeMap::new();
    for row in live_proposals(store) {
        by_repo.entry(row.repo.clone()).or_default().push(row);
    }
    let mut signed = Vec::new();
    for (repo, rows) in by_repo {
        let held = store.repo_record_get(&repo).ok().flatten();
        if let Some(held) = &held {
            // A proposal of what the record already says is settled.
            let same: Vec<&str> = rows
                .iter()
                .filter(|row| held.record.setup.as_deref() == Some(row.setup.as_str()))
                .map(|row| row.node.as_str())
                .collect();
            for node in same {
                let _ = store.repo_proposals_drop(&repo, Some(node));
            }
            // Anything else disagrees with the channel's record: the operator's.
            continue;
        }
        let first = &rows[0];
        if rows.iter().any(|row| row.setup != first.setup) {
            continue;
        }
        let Some(channel) = rows
            .iter()
            .find_map(|row| row.channel.clone())
            .filter(|channel| store.channel_get(channel).ok().flatten().is_some())
        else {
            continue;
        };
        if rows
            .iter()
            .any(|row| row.channel.as_deref().is_some_and(|c| c != channel))
        {
            continue;
        }
        match crate::repo_records::sign_setup(store, &channel, &repo, Some(first.setup.clone())) {
            Ok(record) => {
                tracing::info!(%repo, %channel, nodes = rows.len(), "a [[repo]] entry is now the channel's record");
                let _ = store.repo_proposals_drop(&repo, None);
                signed.push(record);
            }
            Err(error) => tracing::warn!(%repo, %error, "a [[repo]] entry could not be signed"),
        }
    }
    if !signed.is_empty() {
        crate::repo_records::load(cfg, store);
        crate::repo_records::send(cfg, signed.clone());
    }
    tidy_file(cfg, store, |entry, record| {
        record.setup.as_deref() == Some(setup_json(entry).as_str())
    });
    signed
}

/// A record was kept from the mesh: this node's own entry for its
/// repository leaves the file when the record says the same, or when the
/// record was issued after this node proposed the entry, which is the
/// channel settling it.
pub fn record_kept(cfg: &Config, store: &Arc<Store>, record: &RepoRecord) {
    // This node's own edit of the repository is settled by a record issued
    // after it: the operator signed it, or something else since.
    let _ = store.repo_edits_drop(
        &record.repo,
        Some(crate::repo_records::OWN_EDITS),
        Some(record.issued_ms),
    );
    let proposed_ms = store
        .kv_get(&format!("{PROPOSED_PREFIX}{}", record.repo))
        .ok()
        .flatten()
        .and_then(|noted| {
            noted
                .split_once(' ')
                .and_then(|(ms, _)| ms.parse::<i64>().ok())
        });
    let repo = record.repo.clone();
    let settled = |entry: &Repo, held: &RepoRecord| {
        identity(entry).as_deref() == Some(repo.as_str())
            && (held.setup.as_deref() == Some(setup_json(entry).as_str())
                || proposed_ms.is_some_and(|ms| held.issued_ms > ms))
    };
    if tidy_file(cfg, store, settled) > 0 {
        let _ = store.kv_delete(&format!("{PROPOSED_PREFIX}{}", record.repo));
    }
}

/// Take out of the file each entry `settled` says its repository's record
/// settles. How many it took.
fn tidy_file(
    cfg: &Config,
    store: &Arc<Store>,
    settled: impl Fn(&Repo, &RepoRecord) -> bool,
) -> usize {
    let records: BTreeMap<String, RepoRecord> = store
        .repo_records()
        .unwrap_or_default()
        .into_iter()
        .map(|held| (held.record.repo.clone(), held.record))
        .collect();
    let settles = |entry: &Repo| {
        identity(entry)
            .and_then(|id| records.get(&id))
            .is_some_and(|record| settled(entry, record))
    };
    if !cfg.file_repos().iter().any(&settles) {
        return 0;
    }
    match crate::config::edit::retain_file_repos(
        cfg,
        store,
        "the channels' repository records",
        |entry| !settles(entry),
    ) {
        Ok(gone) => gone,
        Err(error) => {
            tracing::warn!(%error, "[[repo]] entries the channels' records settle stay in node.toml");
            0
        }
    }
}

/// What waits for the operator: each repository with proposals that were
/// not signed, or edits from nodes without the operator key not yet
/// confirmed or declined, the channel's record beside them.
pub fn waiting(store: &Store) -> Vec<serde_json::Value> {
    let mut by_repo: BTreeMap<String, Vec<crate::store::repo_records::ProposalRow>> =
        BTreeMap::new();
    for row in live_proposals(store) {
        by_repo.entry(row.repo.clone()).or_default().push(row);
    }
    let mut edits: BTreeMap<String, Vec<crate::store::repo_records::EditRow>> = BTreeMap::new();
    for row in store.repo_edits().unwrap_or_default() {
        if row.node != crate::repo_records::OWN_EDITS && row.declined_ms.is_none() {
            edits.entry(row.edit.repo.clone()).or_default().push(row);
        }
    }
    let repos: std::collections::BTreeSet<String> =
        by_repo.keys().chain(edits.keys()).cloned().collect();
    repos
        .into_iter()
        .map(|repo| {
            let rows = by_repo.remove(&repo).unwrap_or_default();
            let edits = edits.remove(&repo).unwrap_or_default();
            let held = store.repo_record_get(&repo).ok().flatten();
            let why = match &held {
                _ if !edits.is_empty() => "changed on a node without the operator key",
                Some(_) => "differs from the setup its channel holds",
                None if rows.iter().any(|row| row.setup != rows[0].setup) => {
                    "nodes' tables disagree"
                }
                None => "no channel could be told",
            };
            let entry = |setup: &str| {
                serde_json::from_str::<Repo>(setup).ok().map(|mut entry| {
                    entry.path = repo.clone().into();
                    entry
                })
            };
            let proposals = rows.iter().map(|row| {
                serde_json::json!({
                    "node": row.node,
                    "channel": row.channel,
                    "entry": entry(&row.setup),
                    "received_ms": row.received_ms,
                })
            });
            let edits = edits.iter().map(|row| {
                serde_json::json!({
                    "node": row.node,
                    "channel": row.edit.channel,
                    "entry": row.edit.setup.as_deref().and_then(entry),
                    "removed": row.edit.setup.is_none(),
                    "edit": true,
                    "made_ms": row.edit.made_ms,
                    "received_ms": row.received_ms,
                })
            });
            serde_json::json!({
                "repo": repo,
                "why": why,
                "record": held.map(|held| serde_json::json!({
                    "channel": held.record.channel,
                    "issued_ms": held.record.issued_ms,
                    "entry": crate::repo_records::entry_of(&held.record),
                    "removed": held.record.setup.is_none(),
                })),
                "proposals": edits.chain(proposals).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// The operator's choice for a waiting repository: the setup `from` node
/// sent as an edit or proposed, or the record's when `from` is `None`,
/// signed afresh for `channel`. Every proposal for it is dropped, and every
/// edit made before it, and this node's own entry leaves the file.
pub fn resolve(
    cfg: &Config,
    store: &Arc<Store>,
    repo: &str,
    from: Option<&str>,
    channel: &str,
) -> Result<RepoRecord, String> {
    if !crate::policy::bundle::holds_key() {
        return Err(
            "this node does not hold the operator key, which signs a channel's repository setups"
                .into(),
        );
    }
    if channel.starts_with('@')
        || store
            .channel_get(channel)
            .map_err(|e| e.to_string())?
            .is_none()
    {
        return Err(format!("this node does not hold channel {channel}"));
    }
    let rows = store.repo_proposals().map_err(|e| e.to_string())?;
    let edited = store
        .repo_edits()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|row| {
            Some(row.node.as_str()) == from
                && row.node != crate::repo_records::OWN_EDITS
                && row.edit.repo == repo
                && row.declined_ms.is_none()
        });
    let setup = match from {
        // A node's edit, when it sent one, is what it asks for now.
        Some(_) if edited.is_some() => edited.and_then(|row| row.edit.setup),
        Some(node) => Some(
            rows.iter()
                .find(|row| row.repo == repo && row.node == node)
                .ok_or_else(|| format!("{node} proposes nothing for {repo}"))?
                .setup
                .clone(),
        ),
        None => {
            store
                .repo_record_get(repo)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("no channel holds a setup for {repo}"))?
                .record
                .setup
        }
    };
    let record = crate::repo_records::sign_setup(store, channel, repo, setup)?;
    store
        .repo_proposals_drop(repo, None)
        .map_err(|e| e.to_string())?;
    // Every node's edit made before this choice is settled by it.
    store
        .repo_edits_drop(repo, None, Some(record.issued_ms))
        .map_err(|e| e.to_string())?;
    crate::repo_records::load(cfg, store);
    crate::repo_records::send(cfg, vec![record.clone()]);
    let id = repo.to_string();
    tidy_file(cfg, store, |entry, _| {
        identity(entry).as_deref() == Some(id.as_str())
    });
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("TRACON_STATE_DIR", dir.path());
        std::env::set_var("TRACON_CONFIG_DIR", dir.path());
        dir
    }

    fn entry(path: &str, checks: &[&str]) -> Repo {
        Repo {
            path: path.into(),
            checks: Some(checks.iter().map(|c| c.to_string()).collect()),
            ..Default::default()
        }
    }

    fn checks_of(cfg: &Config, path: &str) -> Option<Vec<String>> {
        cfg.repos()
            .iter()
            .find(|e| e.path == std::path::Path::new(path))
            .and_then(|e| e.checks.clone())
    }

    fn in_file(path: &str) -> bool {
        std::fs::read_to_string(Config::config_path())
            .unwrap_or_default()
            .contains(path)
    }

    const ORBIT: &str = "github.com/acme/orbit";
    const DOCS: &str = "github.com/acme/docs";

    #[test]
    fn the_holder_signs_what_agrees_and_leaves_the_rest_for_the_operator() {
        let _dir = isolated();
        let (signing, _) = crate::policy::bundle::generate_key();
        crate::policy::bundle::write_key(&signing).unwrap();
        let store = Arc::new(Store::open_in_memory().unwrap());
        store.channel_put("personal", b"ring", "{}").unwrap();
        let cfg = Config::default();
        crate::config::edit::update_repos(&cfg, &store, "test", |entries| {
            entries.push(entry(ORBIT, &["make"]));
            entries.push(entry(DOCS, &["a"]));
            entries.push(entry("/home/me/checkout", &["local"]));
            Ok::<_, String>(())
        })
        .unwrap();
        // Another node's table: the same for docs, another setup for orbit.
        let peer = |repo: &str, checks: &[&str]| RepoProposal {
            repo: repo.into(),
            channel: None,
            setup: setup_json(&entry(repo, checks)),
        };
        receive(
            &store,
            "peer",
            &[peer(ORBIT, &["other"]), peer(DOCS, &["a"])],
            1,
        );

        let signed = settle(&cfg, &store, "me", 2);
        assert_eq!(signed.len(), 1, "only docs, which every table agrees on");
        assert_eq!(signed[0].repo, DOCS);
        assert_eq!(signed[0].channel, "personal", "the only channel held");
        assert!(!in_file(DOCS) && in_file(ORBIT) && in_file("/home/me/checkout"));
        assert_eq!(checks_of(&cfg, DOCS), Some(vec!["a".to_string()]));
        assert_eq!(cfg.recorded.take_outgoing().len(), 1);

        let held = waiting(&store);
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(held[0]["repo"], ORBIT);
        assert_eq!(held[0]["why"], "nodes' tables disagree");
        assert_eq!(held[0]["proposals"].as_array().unwrap().len(), 2);

        // Settling again changes nothing: the operator's choice is awaited.
        assert!(settle(&cfg, &store, "me", 3).is_empty());

        let record = resolve(&cfg, &store, ORBIT, Some("peer"), "personal").unwrap();
        assert_eq!(record.channel, "personal");
        assert_eq!(checks_of(&cfg, ORBIT), Some(vec!["other".to_string()]));
        assert!(!in_file(ORBIT), "this node's own entry left the file");
        assert!(
            in_file("/home/me/checkout"),
            "one checkout stays the node's"
        );
        assert!(waiting(&store).is_empty());
        assert!(settle(&cfg, &store, "me", 4).is_empty());
    }

    /// A proposal no channel could take is declined like an edit: it
    /// leaves `waiting`, the same proposal resent stays declined, and a
    /// changed one waits again (#1390).
    #[test]
    fn a_migration_proposal_can_be_declined_until_it_changes() {
        let store = Store::open_in_memory().unwrap();
        let peer = |checks: &[&str]| RepoProposal {
            repo: ORBIT.into(),
            channel: None,
            setup: setup_json(&entry(ORBIT, checks)),
        };
        receive(&store, "mac", &[peer(&["make"])], 1);
        let held = waiting(&store);
        assert_eq!(held.len(), 1, "{held:?}");
        assert_eq!(held[0]["why"], "no channel could be told");
        assert!(decline(&store, ORBIT, "elsewhere").is_err());

        decline(&store, ORBIT, "mac").unwrap();
        assert!(waiting(&store).is_empty());
        receive(&store, "mac", &[peer(&["make"])], 2);
        assert!(
            waiting(&store).is_empty(),
            "the same proposal stays declined"
        );

        receive(&store, "mac", &[peer(&["make", "test"])], 3);
        let held = waiting(&store);
        assert_eq!(held.len(), 1, "a changed proposal waits again");
        assert_eq!(held[0]["proposals"][0]["node"], "mac");
    }

    #[test]
    fn with_two_channels_and_no_session_the_owner_is_the_operators_to_name() {
        let _dir = isolated();
        let store = Store::open_in_memory().unwrap();
        store.channel_put("personal", b"ring", "{}").unwrap();
        assert_eq!(owner_for(&store, ORBIT).as_deref(), Some("personal"));
        store.channel_put("work", b"ring", "{}").unwrap();
        store.channel_put("@mesh", b"ring", "{}").unwrap();
        assert_eq!(owner_for(&store, ORBIT), None);
    }

    #[test]
    fn a_record_settles_a_nodes_own_entry_only_when_it_agrees_or_came_after_it_was_proposed() {
        let _dir = isolated();
        let store = Arc::new(Store::open_in_memory().unwrap());
        let cfg = Config::default();
        crate::config::edit::update_repos(&cfg, &store, "test", |entries| {
            entries.push(entry(ORBIT, &["mine"]));
            Ok::<_, String>(())
        })
        .unwrap();
        assert_eq!(proposals(&cfg, &store, 100).len(), 1);
        let record = |issued_ms: i64, checks: &[&str]| RepoRecord {
            channel: "personal".into(),
            repo: ORBIT.into(),
            issued_ms,
            setup: Some(setup_json(&entry(ORBIT, checks))),
            sig_hex: format!("{issued_ms:02x}"),
        };
        // Issued before this node proposed its own: the operator has not
        // seen this node's entry, so it stays, and is proposed again.
        let early = record(50, &["theirs"]);
        store.repo_record_put(&early, "peer", 1).unwrap();
        record_kept(&cfg, &store, &early);
        assert!(in_file(ORBIT));
        assert_eq!(proposals(&cfg, &store, 120).len(), 1);
        // Issued after: the channel settled it.
        let late = record(200, &["theirs"]);
        store.repo_record_put(&late, "peer", 2).unwrap();
        record_kept(&cfg, &store, &late);
        assert!(!in_file(ORBIT));
        assert!(proposals(&cfg, &store, 300).is_empty());
    }
}
