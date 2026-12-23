//! Building this node's vector index.
//!
//! The index is derived state: everything here can be thrown away and rebuilt
//! from the corpus, and nothing here is on the write path. A document is
//! written, committed and published first; the embedder notices afterwards.
//! That ordering is the point — an embedding endpoint that is slow, wrong, or
//! simply not running must cost search quality and nothing else.
//!
//! Every node embeds its own replica. Vectors do not replicate (see
//! `store::vectors`), so a node that cannot embed its own copy cannot search
//! it semantically, and the `processing` binding — which picks *one* node to
//! batch promotions — deliberately does not apply.

use std::sync::Arc;
use std::time::Duration;

use futures_core::future::BoxFuture;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::config::Config;
use crate::corpus::chunk;
use crate::store::vectors::Vector;
use crate::store::Store;
use crate::stream::{Bus, Frame};

/// One embedding request to a provider, for one channel, through this node's
/// model gateway (`gateway::model::embed_for_channel`): the status and body
/// it answered.
pub type Gateway =
    Arc<dyn Fn(Call) -> BoxFuture<'static, Result<(u16, Vec<u8>), String>> + Send + Sync + 'static>;

/// What [`Gateway`] is asked for.
pub struct Call {
    pub provider: String,
    /// The channel the text belongs to. The gateway holds the call to what
    /// the channel may use, and counts it there.
    pub channel: String,
    pub body: Vec<u8>,
}

/// The model a channel's text is embedded with on this node, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// What each vector is recorded under: a chunk another model embedded is
    /// not current.
    pub model: String,
    /// The model's id, as the request names it.
    id: String,
    /// The provider it goes to through the gateway, or none for `[embed]
    /// base_url` directly.
    provider: Option<String>,
    /// The length its vectors must have.
    dim: usize,
    min_similarity: f64,
    context_tokens: usize,
}

pub struct Embedder {
    cfg: Arc<Config>,
    store: Arc<Store>,
    http: reqwest::Client,
    gateway: Option<Gateway>,
}

#[derive(Deserialize)]
struct EmbeddingsResponse {
    data: Vec<EmbeddingDatum>,
}

#[derive(Deserialize)]
struct EmbeddingDatum {
    embedding: Vec<f32>,
    #[serde(default)]
    index: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum EmbedError {
    #[error("embedding endpoint: {0}")]
    Http(String),
    /// The gateway, or the provider, will not do this for the channel: it is
    /// not bound to the provider, holds no sign-in there, or is at its daily
    /// ceiling. Another channel's call may still go through.
    #[error("embedding refused for channel {channel}: {reason}")]
    Refused { channel: String, reason: String },
    #[error("embedding endpoint returned {got} vectors for {want} inputs")]
    Count { want: usize, got: usize },
    #[error("embedding endpoint returned {got} dimensions, but [embed] dim is {want}")]
    Dim { want: usize, got: usize },
    #[error(transparent)]
    Store(#[from] rusqlite::Error),
    #[error(transparent)]
    Corpus(#[from] crate::store::StoreError),
}

impl Embedder {
    pub fn new(cfg: Arc<Config>, store: Arc<Store>, http: reqwest::Client) -> Self {
        Self {
            cfg,
            store,
            http,
            gateway: None,
        }
    }

    /// The same, able to reach a provider through this node's own gateway, so
    /// the egress allowlist and everything the channel is held to still apply.
    pub fn through(mut self, gateway: Option<Gateway>) -> Self {
        self.gateway = gateway;
        self
    }

    /// The model `channel` is embedded with here, or none when it is searched
    /// by keyword only.
    pub fn target(&self, _channel: &str) -> Option<Target> {
        let e = &self.cfg.embed;
        e.enabled.then(|| Target {
            model: e.model.clone(),
            id: e.model.clone(),
            provider: e.provider.clone(),
            dim: e.dim,
            min_similarity: e.min_similarity,
            context_tokens: e.context_tokens,
        })
    }

    /// The bearer token for a direct endpoint, read fresh so rotating the file
    /// takes effect without a restart. A configured file that cannot be read is
    /// an error rather than an unauthenticated call, which would fail later and
    /// less clearly.
    fn api_key(&self) -> Result<Option<String>, EmbedError> {
        let Some(path) = &self.cfg.embed.api_key_file else {
            return Ok(None);
        };
        // Checked at every read, not only when the key was written: its
        // content goes to `base_url`, so it must not have become one of the
        // node's own secrets, or a file an agent wrote, since. Read from the
        // file the check passed, not whatever the path names a moment later.
        let key = crate::config::path_guard::read_secret("embed.api_key_file", path)
            .map_err(|e| EmbedError::Http(format!("reading {}: {e}", path.display())))?;
        Ok(Some(key.trim().to_string()))
    }

    /// Embed a batch of `channel`'s texts, in order. The order matters: the
    /// caller pairs the results back to its chunks by position, so a response
    /// that reorders or drops one is an error rather than a silent mispairing.
    pub async fn embed(
        &self,
        target: &Target,
        channel: &str,
        texts: &[String],
    ) -> Result<Vec<Vec<f32>>, EmbedError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let body = json!({ "model": target.id, "input": texts });
        let limit = Duration::from_secs(self.cfg.embed.timeout_secs);
        let answered = match &target.provider {
            Some(provider) => {
                let gateway = self.gateway.as_ref().ok_or_else(|| {
                    EmbedError::Http("this node's model gateway is not up".into())
                })?;
                let call = Call {
                    provider: provider.clone(),
                    channel: channel.to_string(),
                    body: body.to_string().into_bytes(),
                };
                tokio::time::timeout(limit, gateway(call))
                    .await
                    .map_err(|_| EmbedError::Http(format!("{provider} did not answer in time")))?
                    .map_err(EmbedError::Http)?
            }
            None => self.direct(&body, limit).await?,
        };
        let (status, body) = answered;
        if !(200..300).contains(&status) {
            let said: String = String::from_utf8_lossy(&body).chars().take(200).collect();
            let reason = format!("{status}: {said}");
            return Err(match (&target.provider, status) {
                (Some(_), 401 | 403 | 429) => EmbedError::Refused {
                    channel: channel.to_string(),
                    reason,
                },
                _ => EmbedError::Http(reason),
            });
        }
        let parsed: EmbeddingsResponse =
            serde_json::from_slice(&body).map_err(|err| EmbedError::Http(err.to_string()))?;
        if parsed.data.len() != texts.len() {
            return Err(EmbedError::Count {
                want: texts.len(),
                got: parsed.data.len(),
            });
        }
        // `index` is authoritative where the endpoint sets it; falling back to
        // position keeps a server that omits it working.
        let mut out = vec![Vec::new(); texts.len()];
        for (pos, d) in parsed.data.into_iter().enumerate() {
            let at = if d.index < out.len() { d.index } else { pos };
            if d.embedding.len() != target.dim {
                return Err(EmbedError::Dim {
                    want: target.dim,
                    got: d.embedding.len(),
                });
            }
            out[at] = d.embedding;
        }
        Ok(out)
    }

    /// One request straight to `[embed] base_url`, which is how a model on
    /// this machine is reached without inventing a credential for it.
    async fn direct(
        &self,
        body: &serde_json::Value,
        limit: Duration,
    ) -> Result<(u16, Vec<u8>), EmbedError> {
        let base = self.cfg.embed.base_url.trim_end_matches('/');
        let mut req = self
            .http
            .post(format!("{base}/v1/embeddings"))
            .timeout(limit)
            .json(body);
        if let Some(key) = self.api_key()? {
            req = req.bearer_auth(key);
        }
        let failed = |err: reqwest::Error| EmbedError::Http(err.to_string());
        let res = req.send().await.map_err(failed)?;
        let status = res.status().as_u16();
        Ok((status, res.bytes().await.map_err(failed)?.to_vec()))
    }

    /// Re-embed one record if what is indexed no longer matches its text, or
    /// was embedded with another model. Returns how many chunks were written.
    pub async fn index_record(
        &self,
        table: &str,
        id: &str,
        channel: &str,
        body: &str,
    ) -> Result<usize, EmbedError> {
        let Some(target) = self.target(channel) else {
            self.store.vec_forget(table, id)?;
            return Ok(0);
        };
        let cap = chunk::cap(target.context_tokens);
        let chunks = match table {
            "document" => chunk::document(body, cap),
            _ => chunk::memory(body, cap),
        };
        // Compare what is indexed against what the body says now. Same count,
        // same hashes, same order, same model means nothing to do, which is
        // what keeps a sweep over an unchanged corpus free.
        let have = self.store.vec_indexed(table, id)?;
        if !chunks.is_empty()
            && have.len() == chunks.len()
            && have.iter().zip(&chunks).all(|(h, c)| {
                h.text_hash == chunk::hash(&c.text)
                    && h.model == target.model
                    && h.dim == target.dim
            })
        {
            return Ok(0);
        }
        // A body that lost its text, or a record that was deleted, leaves
        // nothing indexed rather than a vector pointing at text that is gone.
        self.store.vec_forget(table, id)?;
        if chunks.is_empty() {
            return Ok(0);
        }
        let batch_size = self.cfg.embed.batch.max(1);
        let mut written = 0;
        for (batch_ix, batch) in chunks.chunks(batch_size).enumerate() {
            let texts: Vec<String> = batch.iter().map(|c| c.text.clone()).collect();
            let vectors = self.embed(&target, channel, &texts).await?;
            for (within, (c, v)) in batch.iter().zip(vectors).enumerate() {
                self.store.vec_put(
                    &Vector {
                        source_table: table.into(),
                        source_id: id.into(),
                        chunk_ix: (batch_ix * batch_size + within) as i64,
                        channel: channel.into(),
                        model: target.model.clone(),
                        text_hash: chunk::hash(&c.text),
                        offset: c.offset as i64,
                        len: c.len as i64,
                    },
                    &v,
                )?;
                written += 1;
            }
        }
        Ok(written)
    }

    /// Embed the query itself, as `channel`'s, for the search side.
    pub async fn embed_query(
        &self,
        target: &Target,
        channel: &str,
        text: &str,
    ) -> Result<Vec<f32>, EmbedError> {
        let mut v = self.embed(target, channel, &[text.to_string()]).await?;
        Ok(v.pop().unwrap_or_default())
    }

    /// The indexed chunks nearest to a query, on one channel or, for the
    /// operator, on every one; or nothing at all when this node does not
    /// embed, the endpoint is down, or the query embeds to nothing. Only
    /// chunks at least `min_similarity` alike are near: callers admit a
    /// neighbour as a hit on its position alone, so a far one would read as a
    /// match.
    ///
    /// Nothing here returns an error. Semantic search is an addition to FTS,
    /// and a node whose embedding endpoint is unreachable must answer the
    /// query with the text results it already has rather than fail the search.
    pub async fn neighbours(&self, channel: Option<&str>, text: &str, limit: usize) -> Neighbours {
        if text.trim().is_empty() {
            return Neighbours::default();
        }
        let channels = match channel {
            Some(channel) => vec![channel.to_string()],
            None => self.store.embedded_channels().unwrap_or_default(),
        };
        // The query is embedded once for each model in use. Distances from
        // two models cannot be compared, so each model's results stay a list
        // of their own.
        let mut groups: Vec<(Target, Vec<String>)> = Vec::new();
        for channel in channels {
            let Some(target) = self.target(&channel) else {
                continue;
            };
            match groups.iter_mut().find(|(t, _)| *t == target) {
                Some((_, channels)) => channels.push(channel),
                None => groups.push((target, vec![channel])),
            }
        }
        // Deep enough to fuse with what keywords find.
        let limit = limit.max(crate::store::corpus::CANDIDATES);
        let mut out = Neighbours::default();
        for (target, channels) in groups {
            let query = match self.query_for_any(&target, &channels, text).await {
                Ok(query) => query,
                Err(err) => {
                    // Configured but unreachable is worth saying out loud: the
                    // results are narrower than this node normally gives, and a
                    // search that quietly got worse is the kind of thing nobody
                    // notices.
                    tracing::debug!(error = %err, "semantic search is unavailable; text only");
                    out.degraded = true;
                    continue;
                }
            };
            // Each table on its own, so a channel's many document chunks do
            // not crowd out its memories.
            for table in ["memory", "document"] {
                let mut near: Vec<_> = channels
                    .iter()
                    .flat_map(|channel| {
                        self.store
                            .vec_search(channel, table, &target.model, &query, limit)
                            .unwrap_or_default()
                    })
                    .filter(|n| similarity(n.distance) >= target.min_similarity)
                    .collect();
                near.sort_by(|a, b| a.distance.total_cmp(&b.distance));
                near.truncate(limit);
                out.hits.extend(near);
            }
        }
        out
    }

    /// The query embedded as the first of `channels` that may: one channel
    /// refused is not a reason to search none of them.
    async fn query_for_any(
        &self,
        target: &Target,
        channels: &[String],
        text: &str,
    ) -> Result<Vec<f32>, EmbedError> {
        let mut refused = None;
        for channel in channels {
            match self.embed_query(target, channel, text).await {
                Err(err @ EmbedError::Refused { .. }) => refused = Some(err),
                answered => return answered,
            }
        }
        Err(refused.unwrap_or_else(|| EmbedError::Http("no channel to embed for".into())))
    }
}

/// Cosine similarity from the index's distance, which is L2 over unit
/// vectors: `d² = 2 - 2·cos`.
fn similarity(distance: f64) -> f64 {
    1.0 - distance * distance / 2.0
}

/// What the vector leg found, and whether it was able to look at all.
#[derive(Debug, Default)]
pub struct Neighbours {
    pub hits: Vec<crate::store::vectors::Neighbour>,
    /// This node embeds, but the endpoint could not be reached for this query.
    pub degraded: bool,
}

/// What a rebuild did, for the operator who asked for it.
#[derive(Debug, Default, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Rebuilt {
    /// Corpus records walked: documents and memories.
    pub records: usize,
    /// Chunks embedded and written.
    pub chunks: usize,
}

/// Throw the vector index away and build it again from the corpus.
///
/// This is the command behind "vectors are derived data". The background
/// sweep only fills in what is missing or stale, which cannot help an index
/// that is present but wrong — a half-written file, a changed chunker, a model
/// swapped underneath the same `dim`. Dropping first makes the rebuild
/// unconditional.
///
/// Unlike the sweep, a failure here is returned rather than logged: someone is
/// waiting on the answer, and an index silently left half-built is worse than
/// an error that says the endpoint is down.
pub async fn rebuild(e: &Embedder) -> Result<Rebuilt, EmbedError> {
    if !e.cfg.embed.enabled {
        return Err(EmbedError::Http(
            "[embed] is off on this node; retrieval is text-only and there is no index to build"
                .into(),
        ));
    }
    let rows = e.store.rows_to_embed()?;
    e.store.vec_drop()?;
    let mut done = Rebuilt {
        records: rows.len(),
        chunks: 0,
    };
    // A channel that may not embed is said once the others are rebuilt.
    let mut refused: Vec<(String, EmbedError)> = Vec::new();
    for (table, id, channel, body) in rows {
        if refused.iter().any(|(c, _)| *c == channel) {
            continue;
        }
        match e.index_record(&table, &id, &channel, &body).await {
            Ok(chunks) => done.chunks += chunks,
            Err(err @ EmbedError::Refused { .. }) => refused.push((channel, err)),
            Err(err) => return Err(err),
        }
    }
    if let Some((_, err)) = refused.into_iter().next() {
        return Err(err);
    }
    Ok(done)
}

/// How long after a sweep that could not finish the next one runs, when
/// nothing changes before then: an endpoint comes back and a channel's daily
/// ceiling clears without a write to the corpus.
const RETRY: Duration = Duration::from_secs(600);

/// Walk the corpus, forget what is no longer embedded, and embed whatever is
/// missing or stale. Runs at startup and again whenever replication brings
/// something in. False when something is still to be embedded.
async fn sweep(e: &Embedder) -> bool {
    if let Err(err) = e.store.vec_forget_unembedded_documents() {
        tracing::warn!(error = %err, "could not forget vectors of documents no longer embedded");
    }
    let docs = match e.store.rows_to_embed() {
        Ok(d) => d,
        Err(err) => {
            tracing::warn!(error = %err, "could not list documents to embed");
            return false;
        }
    };
    let mut written = 0usize;
    // Per channel: each may be on its own model, and one refused or out of
    // budget is no reason to leave the others unembedded.
    let mut failed: std::collections::HashMap<String, usize> = Default::default();
    for (table, id, channel, body) in docs {
        if failed.get(&channel).is_some_and(|n| *n > 3) {
            continue;
        }
        match e.index_record(&table, &id, &channel, &body).await {
            Ok(n) => written += n,
            Err(EmbedError::Refused { channel, reason }) => {
                tracing::warn!(channel, reason, "not embedding this channel for now");
                failed.insert(channel, usize::MAX);
            }
            Err(err) => {
                // One bad record must not stop the sweep; the next pass tries
                // it again, and search stays FTS-only for it meanwhile.
                tracing::warn!(table, id, error = %err, "could not embed a record");
                let failures = failed.entry(channel).or_default();
                *failures += 1;
                if *failures > 3 {
                    tracing::warn!("giving up on this channel for this sweep; retrying later");
                }
            }
        }
    }
    if written > 0 {
        tracing::info!(chunks = written, "embedded");
    }
    failed.is_empty()
}

/// The embedding task: a sweep at startup, then another whenever replicated
/// state changes, or a while after one that could not finish. Returns
/// immediately when `[embed]` is off, which is the default and a complete
/// configuration — retrieval is FTS5-only.
pub async fn run(e: Embedder, bus: Bus) {
    if !e.cfg.embed.enabled {
        return;
    }
    tracing::info!(model = %e.cfg.embed.model, dim = e.cfg.embed.dim, "embedding the corpus");
    let mut rx = bus.subscribe();
    let mut whole = sweep(&e).await;
    loop {
        let retry = async move {
            match whole {
                true => std::future::pending().await,
                false => tokio::time::sleep(RETRY).await,
            }
        };
        // Frames that say nothing changed must not start the wait again.
        tokio::pin!(retry);
        loop {
            tokio::select! {
                _ = &mut retry => break,
                frame = rx.recv() => match frame {
                    // Lagged means changes were missed, and the sweep is a full
                    // reconciliation anyway, so the recovery is simply to run it.
                    Ok(Frame::Changes { .. }) | Err(RecvError::Lagged(_)) => break,
                    Ok(_) => {}
                    Err(RecvError::Closed) => return,
                },
            }
        }
        whole = sweep(&e).await;
    }
}
