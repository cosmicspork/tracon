//! Publishing crosses two explicit boundaries. A candidate is read without a
//! credential from its runtime snapshot, then imported into a fresh
//! publisher-controlled bare repository. Only that publisher repository sees
//! broker-provided forge authentication.
//!
//! It also crosses a boundary in time. A push and an opened merge request are
//! side effects this node cannot take back, and a node can die between them.
//! So every attempt carries a record (`crate::store::publication`) written
//! before each side effect, and a resumed attempt *looks before it acts*: it
//! asks the forge what the branch holds and whether the change is already
//! open, and resumes from what it observes. Pushing twice, opening a second
//! merge request, and reporting a failure that already succeeded are all the
//! same bug — believing a local record over the forge.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

use crate::git_remote::{self, Credential};
use crate::{broker::SharedBroker, config::Config};

/// The home `$HOME` points at for publication's Git commands: node-owned,
/// empty, and never the operator's.
const PUBLISH_HOME: &str = "publish-home";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Github,
    Gitlab,
}

impl Provider {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "github" | "gh" | "pr" => Some(Self::Github),
            "gitlab" | "glab" | "mr" => Some(Self::Gitlab),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
        }
    }

    pub fn credential(&self) -> &'static str {
        match self {
            Self::Github => "gh",
            Self::Gitlab => "glab",
        }
    }

    pub fn command(&self, cfg: &Config) -> String {
        match self {
            Self::Github => cfg.publish.gh.clone(),
            Self::Gitlab => cfg.publish.glab.clone(),
        }
    }

    pub fn noun(&self) -> &'static str {
        match self {
            Self::Github => "pull request",
            Self::Gitlab => "merge request",
        }
    }

    /// The same forge, as the side of the node that already knows how to
    /// authenticate Git against it names it.
    pub fn forge(&self) -> crate::forge::Forge {
        match self {
            Self::Github => crate::forge::Forge::Github,
            Self::Gitlab => crate::forge::Forge::Gitlab,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Target {
    pub provider: String,
    /// The repository the change is opened on.
    pub project: String,
    pub base: String,
    pub branch: String,
    /// GitHub only: the fork `branch` is pushed to, when it is not `project`
    /// itself. The change is opened on `project` from `<owner>:<branch>`.
    /// Fixed at first submit, which checked that it is a fork of `project`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_project: Option<String>,
    /// External worktree provenance only. Publication still imports its
    /// immutable candidate into a distinct publisher repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    /// External only: the repository that worktree belongs to and the
    /// branch it had checked out, what a resubmission from another worktree
    /// is held to once the harness has removed this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<Checkout>,
    /// For a worktree a harness the operator runs submitted: the repository
    /// whose `[[repo]]` entry its review answers to, so its reviewer and the
    /// checks run on its candidate get that repository's image. Chosen once,
    /// at first submit (`environment::external_review_repo`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The change on the forge this review updates. `None` opens a new one.
    /// Fixed at first submit. Once there is a change its `base` is fixed too,
    /// because moving an opened change is the forge's business; until then a
    /// resubmission may name another base.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change: Option<ChangeRef>,
    /// The forge had no branches when this was submitted, so there is no base
    /// for a change to merge into: `branch` is the base itself, and
    /// publication pushes it as the repository's first commit and opens no
    /// change. Settled again by every submit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub initial: bool,
    /// `branch` is the base, and the base exists on the forge: publication
    /// fast-forwards the base to the approved revision and opens no change.
    /// Asked for by submitting with `branch` equal to `base`; settled again
    /// by every submit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    /// For a direct target: the operator is warned that it pushes straight
    /// to the base (`[publish] warn_direct`, as the repository, the channel
    /// and the node resolved it at submit).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub warn_direct: bool,
}

/// Where an external review's worktree was: its repository and branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub repo: String,
    pub branch: String,
}

impl Target {
    /// The repository `branch` is pushed to: the fork when there is one,
    /// otherwise `project`.
    pub fn head(&self) -> &str {
        self.head_project.as_deref().unwrap_or(&self.project)
    }

    /// The fork `branch` is pushed to, when it is not `project`.
    pub fn fork(&self) -> Option<&str> {
        self.head_project
            .as_deref()
            .filter(|head| !head.eq_ignore_ascii_case(&self.project))
    }

    /// The owner of the repository `branch` is pushed to.
    pub fn head_owner(&self) -> &str {
        self.head().split('/').next().unwrap_or_default()
    }

    /// The branch as the forge names it on `project`: `<owner>:<branch>` from
    /// a fork, the bare branch otherwise.
    pub fn head_ref(&self) -> String {
        match self.fork() {
            Some(_) => format!("{}:{}", self.head_owner(), self.branch),
            None => self.branch.clone(),
        }
    }

    /// Where approval pushes and what it opens, in words: the operator sees
    /// a change that goes to a repository other than the one pushed to.
    pub fn destination(&self) -> Option<String> {
        let fork = self.fork()?;
        Some(format!(
            "push to {fork}:{}, open the change on {}:{}",
            self.branch, self.project, self.base
        ))
    }

    /// The target after publication opened the change at `url`: what a
    /// resubmission of the same review updates rather than opening another.
    pub fn opened(mut self, url: &str) -> Self {
        if self.change.is_none() {
            self.change = change_number(url)
                .filter(|number| *number > 0)
                .map(|number| ChangeRef {
                    number,
                    url: url.to_string(),
                });
        }
        self
    }
}

/// An existing pull request (by number) or merge request (by iid).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRef {
    pub number: u64,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Description {
    pub title: String,
    pub body: String,
}

/// The fixed label the agent's text is collapsed under when
/// `[review] generated_details` is on.
pub const GENERATED_DETAILS: &str = "Generated details";

/// Why an approval under `[review] generated_details` is refused when it
/// sends a description without an opener. The review screen says the same.
pub const OPENER_MISSING: &str = "write an opener above the generated details";

/// A description as published under `[review] generated_details`: the
/// operator's `opener`, then the agent's `body` collapsed beneath it. The
/// blank lines inside `<details>` are what make GitHub and GitLab render the
/// Markdown in it. An empty body publishes the opener alone; a blank opener
/// is `None`, since the point is that a person wrote the first words.
pub fn compose_generated_details(opener: &str, body: &str) -> Option<String> {
    let opener = opener.trim();
    if opener.is_empty() {
        return None;
    }
    let body = body.trim();
    if body.is_empty() {
        return Some(opener.to_string());
    }
    Some(format!(
        "{opener}\n\n<details>\n<summary>{GENERATED_DETAILS}</summary>\n\n{body}\n\n</details>"
    ))
}

/// What a revision ships under the operator's name besides its tree: what
/// the forge shows, and the message and branch the tree is pushed with. The
/// review's own title and body are the operator's summary; they reach the
/// forge only as a new change's description when no other description is
/// given, and as the squashed commit's message when no message is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outputs {
    /// A new change opens with it; an existing change's title and
    /// description are replaced by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<Description>,
    /// Posted on the change once its commits are on the forge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    /// Open the new change as a draft. Meaningless for an existing one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    /// The message the squashed commit carries. Meaningless when the
    /// revision's commits are pushed as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The operator's message for each of the agent's commits they edited,
    /// by the commit's id. A commit not named keeps the agent's message.
    /// Meaningless when the revision ships as one squashed commit.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub messages: BTreeMap<String, String>,
    /// The operator's rename of the branch a new change is pushed to. An
    /// existing change's branch is the change's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

impl Outputs {
    /// What an approval sends: the operator's edits if they made any, else
    /// the revision's own, resolved against the target. Publication acts on
    /// exactly this, and the review screen's preview of the outgoing text
    /// is read from it, so the two cannot differ.
    pub fn approved(
        edited: Option<&Outputs>,
        revision: &Outputs,
        target: &Target,
        title: &str,
        body: &str,
    ) -> Self {
        edited
            .cloned()
            .unwrap_or_else(|| revision.clone())
            .resolve(target, title, body)
    }

    /// The outputs a publication acts on: a new change always has a
    /// description, and without one it is the approved title and body — which
    /// is all a review published before outputs existed ever asked for.
    pub fn resolve(mut self, target: &Target, title: &str, body: &str) -> Self {
        if target.change.is_none() && self.description.is_none() {
            self.description = Some(Description {
                title: title.to_string(),
                body: body.to_string(),
            });
        }
        if target.change.is_some() {
            self.draft = false;
            self.branch = None;
        }
        self
    }
}

/// One revision's publication intent, pinned when it is submitted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Intent {
    #[serde(default)]
    pub forge: Outputs,
    /// What the branch held on the forge when this revision was submitted,
    /// for an existing change or a declared rewrite. A push may replace
    /// exactly this and nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<String>,
    /// The branch's history was rewritten, so the push is not a fast-forward
    /// of `lease` and is forced — but only over `lease`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewrite: bool,
    /// The commit this worktree holds that stands for `lease` on an existing
    /// change: `lease` itself, or the revision an earlier squash pushed as
    /// `lease` was made from, which is all the agent ever had of it. Absent
    /// when the worktree holds neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// The commit the reviewed tree is squashed onto: `lease` when the push
    /// adds to what the branch holds, else where the branch leaves its base.
    /// Absent pushes the agent's commits as written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squash_onto: Option<String>,
    /// For a squash added to what the branch holds: the base commit the
    /// reviewed revision contains, made the squash's second parent unless
    /// `squash_onto` already has it. Without it a revision that merged its
    /// base to resolve a conflict would ship the resolution without the
    /// merge, and the forge would still see the conflict.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub squash_merges: Option<String>,
    /// The agent's commits beyond the base, oldest first, as listed beside
    /// the diff.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commits: Vec<super::prose::CommitLine>,
    /// Under squash: the message with which the squash is the agent's head
    /// but for its signature (`as_written`), so the head itself ships and
    /// keeps its SHA. Absent when no message would make it so. The screen
    /// compares the message the operator approves with it to say which
    /// commit ships.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_written: Option<String>,
    /// Under squash, when exactly one of the agent's commits is new to what
    /// it squashes onto: that commit's own message, trimmed. The squash
    /// carries it when no message was written for it (#592); a change's
    /// title and description never become a commit message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_message: Option<String>,
    /// Those of `commits` that carry a signature and that a commit made in
    /// publication would replace: under squash, those not already on what
    /// it squashes onto. A commit made in publication is never signed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signed: Vec<String>,
    /// For a direct target: what protects the base on the forge, as it was
    /// read at submit. The review page reads it again when it opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protection: Option<BaseProtection>,
}

/// What protects a base on the forge, in the words the review page shows,
/// for a review that pushes straight to it. Tracon does not refuse on it:
/// the forge is the authority, and this only says before approval what the
/// forge will do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseProtection {
    /// Each rule found, e.g. `requires a pull request`, `required checks
    /// title, spa`, `push restricted`, noted when this credential bypasses
    /// it. Empty: nothing protects it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<String>,
    /// Why the forge will refuse a direct push, when a rule says it will.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejects: Option<String>,
    /// The lookup failed, and why: then nothing is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

impl BaseProtection {
    /// A lookup that failed, said as `protection unknown`.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            unknown: Some(reason.into()),
            ..Self::default()
        }
    }
}

/// What a refusal to update a change that is no longer open says, so a
/// publication that failed on one is told apart (`publish_failed_view`).
pub const NOT_OPEN: &str = "is not open";

/// What the forge says about an existing change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeState {
    pub url: String,
    pub open: bool,
    /// Closed by merging, as opposed to closed and left.
    pub merged: bool,
    pub source_branch: String,
    pub target_branch: String,
    /// The change's source branch lives in another repository (a fork).
    pub cross_repository: bool,
    pub head_sha: String,
    /// A draft: the forge will not merge it until it is marked ready.
    pub draft: bool,
}

impl ChangeState {
    /// Why this change cannot be updated by publishing `target`, if it can't.
    pub fn refusal(&self, provider: Provider, target: &Target, number: u64) -> Option<String> {
        let noun = provider.noun();
        if !self.open {
            let how = if self.merged { "merged" } else { "closed" };
            Some(format!("{noun} {number} {NOT_OPEN}: it was {how}"))
        } else if self.cross_repository {
            Some(format!(
                "{noun} {number} comes from another repository; only a branch of {} can be updated",
                target.head()
            ))
        } else if self.source_branch != target.branch {
            Some(format!(
                "{noun} {number} is for branch {}, not {}",
                self.source_branch, target.branch
            ))
        } else if self.target_branch != target.base {
            Some(format!(
                "{noun} {number} merges into {}, not {}",
                self.target_branch, target.base
            ))
        } else {
            None
        }
    }

    /// Why this change is not the one a publication of `target` would have
    /// opened for `pushed`, if it is not: the same checks an update is held
    /// to, except that a merged change counts, and its head must be exactly
    /// the commit that was pushed. Each names what the forge holds instead.
    pub fn reconcile_refusal(
        &self,
        provider: Provider,
        target: &Target,
        number: u64,
        pushed: &str,
    ) -> Option<String> {
        let noun = provider.noun();
        if !self.open && !self.merged {
            return Some(format!("{noun} {number} was closed without being merged"));
        }
        let landed = Self {
            open: true,
            ..self.clone()
        };
        landed.refusal(provider, target, number).or_else(|| {
            (self.head_sha != pushed).then(|| {
                format!(
                    "{noun} {number}'s head is {:.8}, not {pushed:.8} that this publication pushed",
                    self.head_sha
                )
            })
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PublishError {
    #[error("{0}")]
    Broker(String),
    #[error("{provider} is not a provider this node publishes to")]
    UnknownProvider { provider: String },
    #[error("could not run {cli}: {source}")]
    Spawn { cli: String, source: std::io::Error },
    #[error("{cli} refused: {stderr}")]
    Refused { cli: String, stderr: String },
    #[error("the branch moved after approval (reviewed {reviewed:.8}, now {now:.8}); re-review before publishing")]
    BranchMoved { reviewed: String, now: String },
    #[error("candidate identity changed while transferring to the publisher")]
    IdentityChanged,
    #[error("the reviewed tree ({reviewed:.8}) is not what {head:.8} holds now ({found:.8}); re-review before publishing")]
    TreeChanged {
        head: String,
        reviewed: String,
        found: String,
    },
    #[error(
        "no reviewed tree is recorded for this candidate, so what would be pushed cannot be \
         checked against what was reviewed; resubmit it for review before publishing"
    )]
    NoReviewedTree,
    #[error(
        "{branch} on the forge holds {found} after the push, not the reviewed commit {expected:.8}"
    )]
    RefMismatch {
        branch: String,
        expected: String,
        found: String,
    },
    #[error(
        "{branch} on the forge holds {found:.8}, not {lease:.8} that this revision was submitted \
         against; somebody else pushed to it, so resubmit on top of what it holds now"
    )]
    LeaseLost {
        branch: String,
        lease: String,
        found: String,
    },
    #[error(
        "{onto:.8}, which this revision is squashed onto, is not on the forge's {branch} any \
         more; resubmit on top of what it holds now"
    )]
    SquashBaseGone { branch: String, onto: String },
    #[error(
        "{base}, which this change would merge into, is not a branch on the forge any more \
         (was its change merged and the branch deleted?), so nothing was pushed; rebase onto \
         the branch it merged into (main, for instance) and resubmit with that as the base"
    )]
    BaseGone { base: String },
    #[error("{0}")]
    Unknown(String),
    #[error("invalid publication target: {0}")]
    Target(String),
}

impl PublishError {
    /// Whether the outcome is genuinely unknown rather than settled. The
    /// caller must not turn this into either a success or a failure, and must
    /// not undo the publish claim: something may exist on the forge.
    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown(_))
    }
}

/// The node's record of one publication, told what is about to happen before
/// it happens. Implemented over the store; `publish` never writes the database
/// itself, so the boundary this module is about stays where it is.
pub trait Journal: Send + Sync {
    /// About to speak to the forge. Everything before this ran on this node
    /// alone, so an attempt that stops earlier was definitely not attempted
    /// as far as the forge is concerned.
    fn contacting(&self) -> Result<(), String>;
    /// The branch is on the forge and the forge was observed to hold it.
    fn pushed(&self, sha: &str) -> Result<(), String>;
    /// About to ask the forge to open the change. Recorded first: a crash
    /// inside the call must leave "a change may be open", not "nothing ran".
    fn opening(&self) -> Result<(), String>;
    fn opened(&self, url: &str) -> Result<(), String>;
    /// Best effort, and deliberately infallible: this is what is written when
    /// something has already gone wrong.
    fn uncertain(&self, note: &str);
    fn failed(&self, note: &str);
    /// The steps this attempt will run, in order: said once before the first
    /// one, and again when the attempt learns one of them is not needed
    /// (the forge already holds the push, the change is not a draft). Best
    /// effort: it is what the operator watches, never what a recovery reads.
    fn steps(&self, _steps: &[Step]) {}
    /// The attempt has begun `step`. Best effort, like [`Journal::steps`].
    fn step(&self, _step: Step) {}
}

/// What a publication attempt is doing, as the review page shows it: a small
/// fixed set, so the interface words each one itself and its wording can
/// change without a node release. Not every publication runs every step
/// ([`plan`]). A failed attempt keeps the step it stopped at, with the reason
/// in the record's note.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The candidate still holds the reviewed commit and tree, read into a
    /// fresh publisher repository.
    Verifying,
    /// The commit that ships is made: the squash, or the reworded commits.
    PreparingCommit,
    /// What the forge holds now: the change being updated, the branch, the
    /// base a new change opens into.
    InspectingForge,
    Pushing,
    /// The branch is read back to see the forge kept the push.
    ConfirmingPush,
    OpeningChange,
    /// The existing change's description is replaced.
    UpdatingChange,
    /// The existing change, a draft, is marked ready.
    MarkingReady,
    Commenting,
    Published,
}

impl Step {
    pub fn as_str(self) -> &'static str {
        match self {
            Step::Verifying => "verifying",
            Step::PreparingCommit => "preparing_commit",
            Step::InspectingForge => "inspecting_forge",
            Step::Pushing => "pushing",
            Step::ConfirmingPush => "confirming_push",
            Step::OpeningChange => "opening_change",
            Step::UpdatingChange => "updating_change",
            Step::MarkingReady => "marking_ready",
            Step::Commenting => "commenting",
            Step::Published => "published",
        }
    }
}

/// The steps `p` will run, worked out before it starts from what it is: a
/// first commit or a direct push opens no change and posts no comment, an
/// update replaces a description and marks a draft ready rather than opening
/// one, only a squash or a reword prepares a commit, and a resumed attempt
/// whose push the forge was seen to keep does not push again. Steps that do
/// not apply are left out, never listed as skipped.
pub fn plan(p: &Publication<'_>) -> Vec<Step> {
    let mut steps = vec![Step::Verifying];
    let rewording = p.reword.is_some_and(|reword| !reword.messages.is_empty());
    if p.squash.is_some() || rewording {
        steps.push(Step::PreparingCommit);
    }
    steps.push(Step::InspectingForge);
    if !p.pushed {
        steps.extend([Step::Pushing, Step::ConfirmingPush]);
    }
    let opens_nothing = p.target.initial || p.target.direct;
    match &p.target.change {
        Some(_) => {
            if p.outputs.description.is_some() {
                steps.push(Step::UpdatingChange);
            }
            // Only a draft is marked ready, and whether it is one is known
            // once the forge is asked; the step is dropped then if not.
            if p.ready {
                steps.push(Step::MarkingReady);
            }
        }
        None if !opens_nothing => steps.push(Step::OpeningChange),
        None => {}
    }
    if p.outputs.comment.is_some() && !opens_nothing {
        steps.push(Step::Commenting);
    }
    steps.push(Step::Published);
    steps
}

/// For the unit tests below and any caller with nothing to record.
pub struct NoJournal;

impl Journal for NoJournal {
    fn contacting(&self) -> Result<(), String> {
        Ok(())
    }
    fn pushed(&self, _sha: &str) -> Result<(), String> {
        Ok(())
    }
    fn opening(&self) -> Result<(), String> {
        Ok(())
    }
    fn opened(&self, _url: &str) -> Result<(), String> {
        Ok(())
    }
    fn uncertain(&self, _note: &str) {}
    fn failed(&self, _note: &str) {}
}

/// One publication of one immutable candidate.
pub struct Publication<'a> {
    pub channel: &'a str,
    pub node_id: &'a str,
    /// The publication record's id, which is also the publisher directory's
    /// name. It has to be derived from the review, revision, target and
    /// commit so that a retry resumes the record the interrupted attempt left.
    pub id: &'a str,
    /// A node-owned snapshot made immediately before approval, never the
    /// mutable agent workspace.
    pub candidate: &'a str,
    pub target: &'a Target,
    pub head_sha: &'a str,
    /// The tree hash the node recorded when it captured the candidate for
    /// review. It is the one value here that does not come from the directory
    /// being published, so it is what turns "this commit still resolves to a
    /// tree" into "this commit still holds the bytes that were reviewed".
    /// Required: a candidate with no recorded tree cannot be published.
    pub reviewed_tree: &'a str,
    /// Resolved (`Outputs::resolve`): a new change always has a description.
    pub outputs: &'a Outputs,
    /// For an existing change or a declared rewrite: what the branch held at
    /// submit, and whether the push replaces that history rather than
    /// fast-forwarding it.
    pub lease: Option<&'a str>,
    pub rewrite: bool,
    /// Push one commit holding the reviewed tree instead of `head_sha`.
    pub squash: Option<Squash<'a>>,
    /// Push the agent's commits with the operator's messages instead of
    /// `head_sha`. Never with `squash`.
    pub reword: Option<Reword<'a>>,
    /// A previous attempt for this same publication reached, or may have
    /// reached, the forge. Its side effects are observed rather than repeated.
    pub resume: bool,
    /// A previous attempt recorded a push the forge confirmed.
    pub pushed: bool,
    /// The operator approved this revision. An existing change that is a
    /// draft is marked ready with it, so approving never needs a second
    /// step. Without an operator (an authority grant publishing on its own),
    /// an existing change is left as it is, and a new one is opened as a
    /// draft (`Outputs::draft`): nothing becomes mergeable unless a person
    /// said so.
    pub ready: bool,
    pub before_push: Option<&'a (dyn Fn() -> Result<(), String> + Send + Sync)>,
    pub journal: &'a dyn Journal,
}

/// One commit carrying exactly the reviewed tree, made in the publisher
/// repository. Its parents, message, author and committer are all fixed before
/// it is made — the author and dates are the candidate head's own — so a
/// resumed attempt makes the identical commit and recognises it on the forge.
#[derive(Debug, Clone, Copy)]
pub struct Squash<'a> {
    pub onto: &'a str,
    /// A second parent from the base (`Intent::squash_merges`), dropped when
    /// `onto` already descends from it.
    pub merges: Option<&'a str>,
    pub message: &'a str,
}

/// The agent's commits with the messages the operator approved. Each commit
/// keeps its tree, its author and committer and both their dates; only its
/// message changes, and its parents where they were themselves rewritten. All
/// of that is fixed before anything is made, so a resumed attempt makes the
/// identical commits and recognises them on the forge.
#[derive(Debug, Clone, Copy)]
pub struct Reword<'a> {
    /// The revision's commits beyond the base, as listed at submit
    /// (`Intent::commits`); `head_sha` is one of them.
    pub commits: &'a [super::prose::CommitLine],
    /// Original commit id → the approved message.
    pub messages: &'a BTreeMap<String, String>,
}

/// Publish an immutable candidate. Git reads it with an empty credential
/// environment, writes a bundle, verifies commit and tree identity after
/// importing it, then pushes only from a new publisher repository with
/// broker authentication — and confirms afterwards that the forge holds what
/// was pushed.
pub async fn publish(
    broker: &SharedBroker,
    cfg: &Config,
    publication: &Publication<'_>,
) -> Result<String, PublishError> {
    let attempted = attempt(broker, cfg, publication).await;
    match &attempted {
        Err(error) if error.is_unknown() => {
            publication.journal.uncertain(&error.to_string());
            // Kept while the outcome is unknown, for whoever reconciles it.
            return attempted;
        }
        Err(error) => publication.journal.failed(&error.to_string()),
        Ok(_) => {}
    }
    // Settled: a retry makes both again from the candidate, so they would
    // otherwise only take a repository's worth of disk per publication.
    remove_publisher(publication.id);
    attempted
}

/// Remove a publication's working repository and its bundle.
fn remove_publisher(id: &str) {
    if let Ok(publisher) = publisher_dir(id) {
        let _ = std::fs::remove_dir_all(&publisher);
        let _ = std::fs::remove_file(publisher.with_extension("bundle"));
    }
}

async fn attempt(
    broker: &SharedBroker,
    cfg: &Config,
    p: &Publication<'_>,
) -> Result<String, PublishError> {
    let mut steps = plan(p);
    p.journal.steps(&steps);
    p.journal.step(Step::Verifying);
    let provider = Provider::parse(&p.target.provider).ok_or(PublishError::UnknownProvider {
        provider: p.target.provider.clone(),
    })?;
    let env = broker
        .read()
        .unwrap()
        .env_for(provider.credential(), p.channel, p.node_id)
        .map_err(|e| PublishError::Broker(e.to_string()))?;
    if p.reviewed_tree.is_empty() {
        return Err(PublishError::NoReviewedTree);
    }

    let candidate_path = Path::new(p.candidate);
    let now = source_git(&cfg.publish.git, candidate_path, ["rev-parse", "HEAD"]).await?;
    if now != p.head_sha {
        return Err(PublishError::BranchMoved {
            reviewed: p.head_sha.to_string(),
            now,
        });
    }
    let source_type = source_git(
        &cfg.publish.git,
        candidate_path,
        ["cat-file", "-t", p.head_sha],
    )
    .await?;
    if source_type != "commit" {
        return Err(PublishError::IdentityChanged);
    }
    let source_tree = source_git(
        &cfg.publish.git,
        candidate_path,
        ["rev-parse", &format!("{}^{{tree}}", p.head_sha)],
    )
    .await?;
    // Every other identity here is read out of the directory being published,
    // so on its own it only proves that directory is self-consistent. This is
    // the reviewed tree, recorded elsewhere at capture time, read back with
    // replacement objects and grafts off.
    if p.reviewed_tree != source_tree {
        return Err(PublishError::TreeChanged {
            head: p.head_sha.to_string(),
            reviewed: p.reviewed_tree.to_string(),
            found: source_tree,
        });
    }
    if let Some(recheck) = p.before_push {
        recheck().map_err(PublishError::Broker)?;
    }

    let publisher = publisher_dir(p.id)?;
    let bundle = publisher.with_extension("bundle");
    let _ = std::fs::remove_dir_all(&publisher);
    let _ = std::fs::remove_file(&bundle);
    if let Some(parent) = publisher.parent() {
        std::fs::create_dir_all(parent).map_err(|source| PublishError::Spawn {
            cli: "mkdir".into(),
            source,
        })?;
    }
    init_publisher(&cfg.publish.git, &publisher).await?;
    // `git bundle create` needs the positive revision to resolve to a named
    // ref: a bare commit SHA has no ref to advertise in the bundle header, so
    // git refuses it as "empty" even though the objects are all there. Point
    // a throwaway ref at it for the bundle, then remove the ref again; the
    // candidate is a private snapshot, so nothing else observes it.
    let bundle_ref = "refs/tracon/publish-candidate";
    source_git(
        &cfg.publish.git,
        candidate_path,
        ["update-ref", bundle_ref, p.head_sha],
    )
    .await?;
    let bundled = source_git(
        &cfg.publish.git,
        candidate_path,
        [
            "bundle",
            "create",
            bundle.to_string_lossy().as_ref(),
            bundle_ref,
        ],
    )
    .await;
    let _ = source_git(
        &cfg.publish.git,
        candidate_path,
        ["update-ref", "-d", bundle_ref],
    )
    .await;
    bundled?;
    publisher_git(
        &cfg.publish.git,
        &publisher,
        [
            "fetch",
            "--no-tags",
            bundle.to_string_lossy().as_ref(),
            &format!("{}:refs/heads/candidate", p.head_sha),
        ],
    )
    .await?;
    let imported = publisher_git(
        &cfg.publish.git,
        &publisher,
        ["rev-parse", "refs/heads/candidate"],
    )
    .await?;
    let imported_tree = publisher_git(
        &cfg.publish.git,
        &publisher,
        ["rev-parse", "refs/heads/candidate^{tree}"],
    )
    .await?;
    // What is pushed below is `head_sha` out of this publisher repository, so
    // these three comparisons are what make the pushed commit the reviewed
    // one: the imported commit id, its tree, and the tree the review recorded.
    if imported != p.head_sha || imported_tree != source_tree || p.reviewed_tree != imported_tree {
        return Err(PublishError::IdentityChanged);
    }

    // The branch goes to the fork when there is one; the change is still
    // opened on `project`, whose base is read through `upstream`.
    let remote = remote_url(provider, &env, p.target.head())?;
    publisher_git(
        &cfg.publish.git,
        &publisher,
        ["remote", "add", "origin", &remote],
    )
    .await?;
    if let Some(_fork) = p.target.fork() {
        let upstream = remote_url(provider, &env, &p.target.project)?;
        publisher_git(
            &cfg.publish.git,
            &publisher,
            ["remote", "add", "upstream", &upstream],
        )
        .await?;
    }

    // From here on every Git command speaks to the forge, and it does so with
    // the credential the broker bound to this channel and node — never a
    // helper the host might offer.
    p.journal.contacting().map_err(PublishError::Broker)?;
    let token = provider.forge().token(&env).map(String::as_str);
    let credential = git_remote::brokered(provider.forge().git_user(), token);
    let refname = format!("refs/heads/{}", p.target.branch);

    // What is pushed: the reviewed commit, one commit holding its tree, or
    // the reviewed commits with the approved messages.
    if steps.contains(&Step::PreparingCommit) {
        p.journal.step(Step::PreparingCommit);
    }
    let pushing = match (&p.squash, &p.reword) {
        (Some(squash), _) => {
            squash_commit(cfg, &publisher, &credential, p, squash, &refname).await?
        }
        (None, Some(reword)) if !reword.messages.is_empty() => {
            reword_commits(cfg, &publisher, &credential, p, reword, &refname).await?
        }
        (None, _) => p.head_sha.to_string(),
    };
    let pushing = pushing.as_str();

    // An existing change is only ever updated in place: still open, still
    // this branch of this repository into this base.
    p.journal.step(Step::InspectingForge);
    let verified = match &p.target.change {
        Some(change) => {
            let state =
                change_state(provider, cfg, &publisher, &env, p.target, change.number).await?;
            if let Some(refusal) = state.refusal(provider, p.target, change.number) {
                return Err(PublishError::Target(refusal));
            }
            if !state.draft {
                without(p.journal, &mut steps, &[Step::MarkingReady]);
            }
            Some(state)
        }
        None => None,
    };

    // Look before acting: a resumed attempt asks what the forge holds rather
    // than repeating a push whose outcome it never learned. An update or a
    // leased push always looks, because what it may replace is exactly what
    // it was reviewed on. A first commit looks too: it was reviewed against
    // nothing, so a base the forge gained since is not what was approved.
    // A direct push looks too: it fast-forwards the base from exactly the
    // commit it was reviewed against.
    let observed = if p.resume
        || p.target.change.is_some()
        || p.lease.is_some()
        || p.target.initial
        || p.target.direct
    {
        Some(remote_sha(cfg, &publisher, &credential, &refname).await?)
    } else {
        None
    };
    if p.target.direct {
        let reviewed = p.lease.ok_or_else(|| {
            PublishError::Target(format!(
                "nothing records which commit of {} this was reviewed against, so it cannot \
                 be fast-forwarded from it; submit it again",
                p.target.base
            ))
        })?;
        match &observed {
            Some(Some(found)) if found == pushing || found == reviewed => {}
            Some(Some(found)) => {
                return Err(PublishError::Target(format!(
                    "{} moved to {found:.8} since this was reviewed; fetch, rebase and submit \
                     again",
                    p.target.base
                )))
            }
            Some(None) => {
                return Err(PublishError::Target(format!(
                    "{} is not a branch on the forge any more, so there is nothing to \
                     fast-forward; nothing was pushed",
                    p.target.base
                )))
            }
            None => {}
        }
    }
    if let (Some(Some(found)), Some(lease)) = (&observed, p.lease) {
        if found != pushing && found != lease {
            return Err(PublishError::LeaseLost {
                branch: p.target.branch.clone(),
                lease: lease.to_string(),
                found: found.clone(),
            });
        }
    }
    match observed {
        Some(Some(ref sha)) if sha == pushing => {
            // The interrupted attempt's push did land. Nothing to repeat.
            without(
                p.journal,
                &mut steps,
                &[Step::Pushing, Step::ConfirmingPush],
            );
            p.journal.pushed(sha).map_err(PublishError::Broker)?;
        }
        Some(found) if p.pushed => {
            // A push this node recorded as confirmed is no longer what the
            // branch holds: someone moved or deleted it. Say so; do not
            // quietly push over whatever is there now.
            return Err(PublishError::RefMismatch {
                branch: p.target.branch.clone(),
                expected: pushing.to_string(),
                found: found.unwrap_or_else(|| "nothing".into()),
            });
        }
        Some(Some(found)) if p.target.initial => {
            return Err(PublishError::Target(format!(
                "{} is on the forge at {found:.8} now, so this is not the repository's first \
                 commit any more; fetch it, rebase onto it and submit again",
                p.target.branch
            )));
        }
        _ => {
            // A new change merges into its base, so the base has to be there
            // before anything is pushed: a stacked change whose base was
            // merged and deleted since it was submitted would otherwise leave
            // its branch on the forge with nothing for a change to open into.
            if p.target.change.is_none() && !p.target.initial && !p.target.direct {
                let base = format!("refs/heads/{}", p.target.base);
                let holder = if p.target.fork().is_some() {
                    "upstream"
                } else {
                    "origin"
                };
                if ls_remote_of(cfg, &publisher, &credential, holder, &base)
                    .await?
                    .is_none()
                {
                    return Err(PublishError::BaseGone {
                        base: p.target.base.clone(),
                    });
                }
            }
            let refspec = format!("{}:refs/heads/{}", pushing, p.target.branch);
            // A rewrite is forced only over the commit it was reviewed
            // against; anything else there makes the forge refuse it.
            // A direct push is never forced: the base only fast-forwards.
            let lease = match (p.rewrite && !p.target.direct, p.lease) {
                (true, Some(lease)) => Some(format!("--force-with-lease={refname}:{lease}")),
                _ => None,
            };
            let mut args = vec!["push"];
            args.extend(lease.as_deref());
            args.extend(["origin", &refspec]);
            p.journal.step(Step::Pushing);
            publisher_git_with_credential(&cfg.publish.git, &publisher, &credential, args).await?;
            p.journal.step(Step::ConfirmingPush);
            // A push that reports success is not evidence the forge kept it:
            // a ref-update hook can reject it after the fact, and a proxy can
            // answer for a repository that is not the one named.
            match remote_sha(cfg, &publisher, &credential, &refname).await? {
                Some(sha) if sha == pushing => {
                    p.journal.pushed(&sha).map_err(PublishError::Broker)?
                }
                found => {
                    return Err(PublishError::RefMismatch {
                        branch: p.target.branch.clone(),
                        expected: pushing.to_string(),
                        found: found.unwrap_or_else(|| "nothing".into()),
                    })
                }
            }
        }
    }

    if let Some(recheck) = p.before_push {
        recheck().map_err(PublishError::Broker)?;
    }
    p.journal.opening().map_err(PublishError::Broker)?;
    // A repository's first commit is its base: there is nothing for a change
    // to merge into, and the branch the push made is what was published. A
    // direct push moved the base itself, and opens no change either.
    if p.target.initial || p.target.direct {
        let url = branch_url(provider, &remote, &p.target.branch);
        p.journal.opened(&url).map_err(PublishError::Broker)?;
        return Ok(url);
    }
    let (url, number) = match &p.target.change {
        Some(change) => {
            // Replacing a description is idempotent, so a resumed attempt
            // simply says it again.
            if let Some(description) = &p.outputs.description {
                p.journal.step(Step::UpdatingChange);
                edit_description(
                    provider,
                    cfg,
                    &publisher,
                    &env,
                    p.target,
                    change.number,
                    description,
                )
                .await?;
            }
            // Approved, a draft is made ready in the same step: a draft
            // here is one the agent, its reviewer or the node's backstop
            // made while this revision was on its way.
            if p.ready && verified.as_ref().is_some_and(|state| state.draft) {
                p.journal.step(Step::MarkingReady);
                set_ready(
                    provider,
                    cfg,
                    &publisher,
                    &env,
                    p.target,
                    change.number,
                    true,
                )
                .await?;
            }
            let url = verified.map(|state| state.url).unwrap_or_default();
            (url, change.number)
        }
        None => {
            // The same question for the second side effect: if an interrupted
            // attempt already opened the change, record that one rather than
            // opening another.
            p.journal.step(Step::OpeningChange);
            let found = if p.resume {
                existing_change(provider, cfg, &publisher, &env, p, pushing).await?
            } else {
                None
            };
            let url = match found {
                Some(url) => url,
                None => {
                    // Exactly the approved text: nothing is added that the
                    // operator did not see.
                    let description = p.outputs.description.clone().unwrap_or_default();
                    let args = open_change_args(
                        provider,
                        p.target,
                        &description.title,
                        description.body,
                        p.outputs.draft,
                    );
                    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                    run_cli(provider, cfg, &publisher, &env, &argv).await?
                }
            };
            let number = change_number(&url);
            (url, number.unwrap_or(0))
        }
    };
    if let Some(comment) = &p.outputs.comment {
        if number == 0 {
            return Err(PublishError::Unknown(format!(
                "{url} was opened, but its number could not be read from that address to post \
                 the comment; post it by hand or verify before retrying"
            )));
        }
        p.journal.step(Step::Commenting);
        post_comment_once(provider, cfg, &publisher, &env, p, number, comment).await?;
    }
    p.journal.opened(&url).map_err(PublishError::Broker)?;
    Ok(url)
}

/// Drop steps this attempt learned it will not run, and say the shorter list
/// again so the page does not wait on them.
fn without(journal: &dyn Journal, steps: &mut Vec<Step>, gone: &[Step]) {
    let before = steps.len();
    steps.retain(|step| !gone.contains(step));
    if steps.len() != before {
        journal.steps(steps);
    }
}

/// The number a forge gives a change, from its web address: the last path
/// segment of `…/pull/7` or `…/-/merge_requests/7`.
pub fn change_number(url: &str) -> Option<u64> {
    url.trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .and_then(|n| n.parse().ok())
}

/// A REST call to the forge through its own CLI, so the brokered environment
/// is the only credential it can use.
async fn forge_api(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    method: &str,
    path: &str,
    fields: &[(&str, &str)],
) -> Result<Value, PublishError> {
    let mut args: Vec<String> = vec!["api".into(), "-X".into(), method.into(), path.into()];
    for (key, value) in fields {
        // `-f` is a raw field: a value is never read as `@file`.
        args.push("-f".into());
        args.push(format!("{key}={value}"));
    }
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run_cli(provider, cfg, dir, env, &argv).await?;
    serde_json::from_str(&out).map_err(|error| PublishError::Refused {
        cli: provider.command(cfg),
        stderr: format!("{method} {path} answered something that is not JSON ({error})"),
    })
}

fn gitlab_project(project: &str) -> String {
    project.replace('/', "%2F")
}

fn change_path(provider: Provider, target: &Target, number: u64) -> String {
    match provider {
        Provider::Github => format!("repos/{}/pulls/{number}", target.project),
        Provider::Gitlab => format!(
            "projects/{}/merge_requests/{number}",
            gitlab_project(&target.project)
        ),
    }
}

fn comments_path(provider: Provider, target: &Target, number: u64) -> String {
    match provider {
        Provider::Github => format!("repos/{}/issues/{number}/comments", target.project),
        Provider::Gitlab => format!("{}/notes", change_path(provider, target, number)),
    }
}

/// Where a forge read made outside a publication runs: node-owned and empty,
/// like the home publication's commands get.
pub fn inspection_dir() -> Result<PathBuf, PublishError> {
    let dir = git_remote::home(PUBLISH_HOME);
    std::fs::create_dir_all(&dir).map_err(|source| PublishError::Spawn {
        cli: "mkdir".into(),
        source,
    })?;
    Ok(dir)
}

/// Why `head` cannot carry a change opened on `project`, if it can't: it
/// must be a fork in `project`'s network, which GitHub's `repos/{head}`
/// answers with `parent` (the repository it was forked from) and `source`
/// (the root of the network).
pub fn fork_refusal(head: &str, project: &str, repo: &Value) -> Option<String> {
    let named = |key: &str| {
        repo.pointer(&format!("/{key}/full_name"))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    let (parent, source) = (named("parent"), named("source"));
    let paired = [&parent, &source]
        .into_iter()
        .flatten()
        .any(|name| name.eq_ignore_ascii_case(project));
    if paired {
        return None;
    }
    let is = match (parent, source) {
        (None, None) => "is not a fork".to_string(),
        (Some(parent), _) => format!("is a fork of {parent}"),
        (None, Some(source)) => format!("is a fork of {source}"),
    };
    Some(format!(
        "head_project {head} {is}, not of {project}: a pull request on {project} can only come \
         from a fork in its network"
    ))
}

/// Whether `head` is a fork `project`'s changes can come from, asked of the
/// forge before anything is reviewed. GitHub only.
pub async fn check_fork(
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    head: &str,
    project: &str,
) -> Result<(), String> {
    let repo = forge_api(
        Provider::Github,
        cfg,
        dir,
        env,
        "GET",
        &format!("repos/{head}"),
        &[],
    )
    .await
    .map_err(|error| {
        format!("could not ask GitHub whether {head} is a fork of {project}: {error}")
    })?;
    match fork_refusal(head, project, &repo) {
        Some(refusal) => Err(refusal),
        None => Ok(()),
    }
}

/// What the forge holds for an existing change.
pub async fn change_state(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    target: &Target,
    number: u64,
) -> Result<ChangeState, PublishError> {
    let v = forge_api(
        provider,
        cfg,
        dir,
        env,
        "GET",
        &change_path(provider, target, number),
        &[],
    )
    .await?;
    let text = |pointer: &str| {
        v.pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    Ok(match provider {
        Provider::Github => ChangeState {
            url: text("/html_url"),
            open: text("/state") == "open",
            merged: v.get("merged").and_then(Value::as_bool).unwrap_or(false)
                || v.get("merged_at").is_some_and(Value::is_string),
            source_branch: text("/head/ref"),
            target_branch: text("/base/ref"),
            cross_repository: !text("/head/repo/full_name").eq_ignore_ascii_case(target.head()),
            head_sha: text("/head/sha"),
            draft: v.get("draft").and_then(Value::as_bool).unwrap_or(false),
        },
        Provider::Gitlab => ChangeState {
            url: text("/web_url"),
            open: text("/state") == "opened",
            merged: text("/state") == "merged",
            source_branch: text("/source_branch"),
            target_branch: text("/target_branch"),
            cross_repository: v.get("source_project_id") != v.get("target_project_id"),
            head_sha: text("/sha"),
            draft: v.get("draft").and_then(Value::as_bool).unwrap_or(false)
                || v.get("work_in_progress")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
        },
    })
}

/// Mark an open change ready for review, or with `ready: false` turn it back
/// into a draft, through the forge's CLI with the brokered credential. A
/// change already in that state is left as it is: both CLIs answer it
/// without a write.
pub async fn set_ready(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    target: &Target,
    number: u64,
    ready: bool,
) -> Result<(), PublishError> {
    let number = number.to_string();
    let project = target.project.as_str();
    let args: Vec<&str> = match (provider, ready) {
        (Provider::Github, true) => vec!["pr", "ready", &number, "--repo", project],
        (Provider::Github, false) => vec!["pr", "ready", &number, "--undo", "--repo", project],
        (Provider::Gitlab, true) => vec!["mr", "update", &number, "--ready", "--repo", project],
        (Provider::Gitlab, false) => vec!["mr", "update", &number, "--draft", "--repo", project],
    };
    run_cli(provider, cfg, dir, env, &args).await.map(drop)
}

/// What `target.branch` holds on the forge, or `None` when there is no such
/// branch.
pub async fn branch_head(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    target: &Target,
) -> Result<Option<String>, PublishError> {
    let (path, pointer) = match provider {
        Provider::Github => (
            format!("repos/{}/git/ref/heads/{}", target.head(), target.branch),
            "/object/sha",
        ),
        Provider::Gitlab => (
            format!(
                "projects/{}/repository/branches/{}",
                gitlab_project(&target.project),
                target.branch.replace('/', "%2F")
            ),
            "/commit/id",
        ),
    };
    match forge_api(provider, cfg, dir, env, "GET", &path, &[]).await {
        Ok(v) => match v.pointer(pointer).and_then(Value::as_str) {
            Some(sha) if !sha.is_empty() => Ok(Some(sha.to_string())),
            _ => Err(PublishError::Refused {
                cli: provider.command(cfg),
                stderr: format!("GET {path} named no commit"),
            }),
        },
        Err(PublishError::Refused { stderr, .. }) if stderr.contains("404") => Ok(None),
        Err(error) => Err(error),
    }
}

/// The open change for `target.branch`, if the forge has one: `(number, url)`.
pub async fn open_change_for_branch(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    target: &Target,
) -> Result<Option<(u64, String)>, PublishError> {
    let path = match provider {
        Provider::Github => {
            format!(
                "repos/{}/pulls?state=open&head={}:{}",
                target.project,
                target.head_owner(),
                target.branch
            )
        }
        Provider::Gitlab => format!(
            "projects/{}/merge_requests?state=opened&source_branch={}",
            gitlab_project(&target.project),
            target.branch
        ),
    };
    let listed = forge_api(provider, cfg, dir, env, "GET", &path, &[]).await?;
    let (number_key, url_key) = match provider {
        Provider::Github => ("number", "html_url"),
        Provider::Gitlab => ("iid", "web_url"),
    };
    Ok(listed.as_array().into_iter().flatten().find_map(|change| {
        Some((
            change.get(number_key)?.as_u64()?,
            change.get(url_key)?.as_str()?.to_string(),
        ))
    }))
}

/// What protects `target.base` on the forge, for a review that pushes
/// straight to it. On GitHub, the rulesets that apply to the branch (readable
/// with read access), whether this credential bypasses each, and its classic
/// protection where this credential can read it; on GitLab, the protected
/// branch. A lookup that fails says why, as `protection unknown`; it never
/// refuses anything.
pub async fn base_protection(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    target: &Target,
) -> BaseProtection {
    let base = &target.base;
    match provider {
        Provider::Github => {
            let rules = format!("repos/{}/rules/branches/{base}", target.project);
            let rules = match forge_api(provider, cfg, dir, env, "GET", &rules, &[]).await {
                Ok(rules) => rules,
                Err(error) => return BaseProtection::unknown(error.to_string()),
            };
            let classic = format!("repos/{}/branches/{base}/protection", target.project);
            let classic = match forge_api(provider, cfg, dir, env, "GET", &classic, &[]).await {
                Ok(classic) => Ok(Some(classic)),
                Err(PublishError::Refused { stderr, .. })
                    if stderr.contains("Branch not protected") =>
                {
                    Ok(None)
                }
                Err(error) => Err(error.to_string()),
            };
            let lookups = ruleset_ids(&rules).into_iter().map(|id| async move {
                // The repository's endpoint answers for an organization's
                // ruleset too, and is the one that names the caller's bypass.
                let path = format!("repos/{}/rulesets/{id}", target.project);
                let bypassed = forge_api(provider, cfg, dir, env, "GET", &path, &[])
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|ruleset| ruleset_bypassed(&ruleset));
                (id, bypassed)
            });
            let bypasses = futures_util::future::join_all(lookups)
                .await
                .into_iter()
                .collect();
            github_protection(base, &rules, &bypasses, classic)
        }
        Provider::Gitlab => {
            let path = format!(
                "projects/{}/protected_branches/{}",
                gitlab_project(&target.project),
                base.replace('/', "%2F")
            );
            match forge_api(provider, cfg, dir, env, "GET", &path, &[]).await {
                Ok(found) => gitlab_protection(base, Some(&found)),
                Err(PublishError::Refused { stderr, .. }) if stderr.contains("404") => {
                    gitlab_protection(base, None)
                }
                Err(error) => BaseProtection::unknown(error.to_string()),
            }
        }
    }
}

/// The rulesets behind those of `rules` that bear on a push, each once.
fn ruleset_ids(rules: &Value) -> BTreeSet<u64> {
    rules
        .as_array()
        .into_iter()
        .flatten()
        .filter(|rule| PushRules::default().add(rule))
        .filter_map(|rule| rule["ruleset_id"].as_u64())
        .collect()
}

/// Whether GitHub lets this credential push past a ruleset (`GET
/// …/rulesets/{id}`), or why that is not known. A bypass for pull requests
/// only does not cover a direct push.
fn ruleset_bypassed(ruleset: &Value) -> Result<bool, String> {
    match ruleset["current_user_can_bypass"].as_str() {
        Some(bypass) => Ok(matches!(bypass, "always" | "exempt")),
        None => Err("the forge did not say".to_string()),
    }
}

/// The rules on a GitHub branch that bear on a push, merged by kind.
#[derive(Default)]
struct PushRules {
    requires_change: bool,
    merge_queue: bool,
    restricted: bool,
    signed: bool,
    checks: BTreeSet<String>,
}

impl PushRules {
    /// Take in one of a ruleset's rules; false when it says nothing of a push.
    fn add(&mut self, rule: &Value) -> bool {
        match rule["type"].as_str().unwrap_or_default() {
            "pull_request" => self.requires_change = true,
            "merge_queue" => self.merge_queue = true,
            "update" => self.restricted = true,
            "required_signatures" => self.signed = true,
            "required_status_checks" => self
                .add_checks(&rule["parameters"]["required_status_checks"], |check| {
                    &check["context"]
                }),
            _ => return false,
        }
        true
    }

    fn add_classic(&mut self, classic: &Value) {
        self.requires_change |= classic["required_pull_request_reviews"].is_object();
        self.restricted |= classic["restrictions"].is_object();
        self.signed |= classic["required_signatures"]["enabled"] == true;
        let required = &classic["required_status_checks"];
        self.add_checks(&required["contexts"], |check| check);
        self.add_checks(&required["checks"], |check| &check["context"]);
    }

    fn add_checks(&mut self, checks: &Value, name: fn(&Value) -> &Value) {
        self.checks.extend(
            checks
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|check| name(check).as_str().map(str::to_string)),
        );
    }

    /// Each kind of rule here, in the words the review page shows.
    fn said(&self) -> Vec<String> {
        let mut said = Vec::new();
        if self.requires_change {
            said.push("requires a pull request".to_string());
        }
        if self.merge_queue {
            said.push("requires a merge queue".to_string());
        }
        if !self.checks.is_empty() {
            let checks: Vec<&str> = self.checks.iter().map(String::as_str).collect();
            said.push(format!("required checks {}", checks.join(", ")));
        }
        if self.signed {
            said.push("requires signed commits".to_string());
        }
        if self.restricted {
            said.push("push restricted".to_string());
        }
        said
    }

    /// Why these rules refuse a direct push to `base`, when one does.
    fn rejects(&self, base: &str) -> Option<String> {
        let why = if self.requires_change {
            format!("{base} requires a pull request")
        } else if self.merge_queue {
            format!("{base} only takes changes through its merge queue")
        } else if self.restricted {
            format!("{base} restricts who may push to it")
        } else {
            return None;
        };
        Some(rejection(&why))
    }
}

/// What GitHub's rules for `base` (`GET …/rules/branches/{base}`) and its
/// classic protection (`None` when the branch has none, an error when this
/// credential cannot read it) say about a direct push. `bypasses` says of
/// each ruleset whether this credential bypasses it, or why that is unknown:
/// a bypassed rule is listed and rejects nothing.
pub fn github_protection(
    base: &str,
    rules: &Value,
    bypasses: &BTreeMap<u64, Result<bool, String>>,
    classic: Result<Option<Value>, String>,
) -> BaseProtection {
    let mut enforced = PushRules::default();
    let mut bypassed = PushRules::default();
    let mut unread = PushRules::default();
    let mut unread_why = BTreeSet::new();
    for rule in rules.as_array().into_iter().flatten() {
        let bypass = rule["ruleset_id"].as_u64().and_then(|id| bypasses.get(&id));
        match bypass {
            Some(Ok(false)) => {
                enforced.add(rule);
            }
            Some(Ok(true)) => {
                bypassed.add(rule);
            }
            Some(Err(why)) => {
                if unread.add(rule) {
                    unread_why.insert(why.as_str());
                }
            }
            None => {
                if unread.add(rule) {
                    unread_why.insert("the rule names no ruleset");
                }
            }
        }
    }
    let mut unreadable = None;
    match classic {
        Ok(Some(classic)) => enforced.add_classic(&classic),
        Ok(None) => {}
        Err(error) => {
            unreadable = Some(format!(
                "classic branch protection not readable with this credential ({error})"
            ))
        }
    }
    let unread_why = Vec::from_iter(unread_why).join("; ");
    let mut found = enforced.said();
    found.extend(
        unread
            .said()
            .into_iter()
            .map(|rule| format!("{rule} (bypass state unknown: {unread_why})")),
    );
    found.extend(
        bypassed
            .said()
            .into_iter()
            .map(|rule| format!("{rule} (bypassed by this credential)")),
    );
    found.extend(unreadable);
    let rejects = enforced.rejects(base).or_else(|| {
        let rejects = unread.rejects(base)?;
        Some(format!(
            "{rejects} Whether this credential can bypass that rule is unknown."
        ))
    });
    BaseProtection {
        found,
        rejects,
        unknown: None,
    }
}

/// What GitLab's protected branch for `base` (`None` when it is not
/// protected) says about a direct push.
pub fn gitlab_protection(base: &str, protected: Option<&Value>) -> BaseProtection {
    let Some(protected) = protected else {
        return BaseProtection::default();
    };
    let levels: Vec<&Value> = protected["push_access_levels"]
        .as_array()
        .into_iter()
        .flatten()
        .collect();
    let nobody = !levels.is_empty() && levels.iter().all(|level| level["access_level"] == 0);
    let mut found = vec!["protected".to_string()];
    if nobody {
        found.push("no one may push".to_string());
    } else if !levels.is_empty() {
        let who: Vec<&str> = levels
            .iter()
            .filter_map(|level| level["access_level_description"].as_str())
            .collect();
        found.push(format!("push restricted to {}", who.join(", ")));
    }
    if protected["code_owner_approval_required"] == true {
        found.push("requires code owner approval".to_string());
    }
    BaseProtection {
        found,
        rejects: nobody.then(|| rejection(&format!("{base} allows no direct pushes"))),
        unknown: None,
    }
}

/// What the review page says of a rule that will refuse a direct push.
fn rejection(why: &str) -> String {
    format!("{why}; this push will be rejected. Resubmit on a branch to open a change.")
}

async fn edit_description(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    target: &Target,
    number: u64,
    description: &Description,
) -> Result<(), PublishError> {
    let (method, body_key) = match provider {
        Provider::Github => ("PATCH", "body"),
        Provider::Gitlab => ("PUT", "description"),
    };
    forge_api(
        provider,
        cfg,
        dir,
        env,
        method,
        &change_path(provider, target, number),
        &[("title", &description.title), (body_key, &description.body)],
    )
    .await?;
    Ok(())
}

/// Post the comment unless a resumed attempt finds this publication already
/// posted it: a comment, unlike a description, is not idempotent. The comment
/// is posted exactly as approved, so on resume it is recognised by its text —
/// or by the marker earlier versions appended.
async fn post_comment_once(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    p: &Publication<'_>,
    number: u64,
    comment: &str,
) -> Result<(), PublishError> {
    let path = comments_path(provider, p.target, number);
    let marker = legacy_marker(p.id);
    if p.resume {
        let listed = forge_api(
            provider,
            cfg,
            dir,
            env,
            "GET",
            &format!("{path}?per_page=100"),
            &[],
        )
        .await
        .map_err(|error| {
            PublishError::Unknown(format!(
                "the forge could not be asked whether this publication already commented \
                     ({error}); verify it before retrying"
            ))
        })?;
        let posted = listed.as_array().into_iter().flatten().any(|c| {
            c.get("body")
                .and_then(Value::as_str)
                .is_some_and(|body| body.contains(&marker) || same_text(body, comment))
        });
        if posted {
            return Ok(());
        }
    }
    forge_api(provider, cfg, dir, env, "POST", &path, &[("body", comment)]).await?;
    Ok(())
}

/// The CLI arguments that open the change. The squash choice is left to the
/// project's own merge settings: glab has no negated squash flag, and the
/// squash-merge subject is what semantic-release reads.
fn open_change_args(
    provider: Provider,
    target: &Target,
    title: &str,
    body: String,
    draft: bool,
) -> Vec<String> {
    let mut args = open_change_args_ready(provider, target, title, body);
    if draft {
        args.push("--draft".into());
    }
    args
}

fn open_change_args_ready(
    provider: Provider,
    target: &Target,
    title: &str,
    body: String,
) -> Vec<String> {
    match provider {
        Provider::Github => vec![
            "pr".into(),
            "create".into(),
            "--repo".into(),
            target.project.clone(),
            "--base".into(),
            target.base.clone(),
            "--head".into(),
            target.head_ref(),
            "--title".into(),
            title.to_string(),
            "--body".into(),
            body,
        ],
        Provider::Gitlab => vec![
            "mr".into(),
            "create".into(),
            "--repo".into(),
            target.project.clone(),
            "--target-branch".into(),
            target.base.clone(),
            "--source-branch".into(),
            target.branch.clone(),
            "--title".into(),
            title.to_string(),
            "--description".into(),
            body,
            "--yes".into(),
        ],
    }
}

/// The marker earlier versions appended to an opened change's body and to its
/// comment. Nothing writes it any more — approval publishes exactly the text
/// the operator saw — but a publication those versions interrupted is still
/// recognised by it when resumed.
pub fn legacy_marker(id: &str) -> String {
    format!("<!-- tracon-publication:{id} -->")
}

/// Whether text read back from a forge is the text that was sent. Forges
/// normalise line endings and trailing whitespace, and nothing else.
fn same_text(found: &str, sent: &str) -> bool {
    let norm = |s: &str| s.replace("\r\n", "\n").trim().to_string();
    norm(found) == norm(sent)
}

/// What the forge's branch points at, or `None` when the branch is absent. An
/// unreachable forge is `Unknown`: the push may or may not have landed, and
/// only the forge can settle that.
/// Make the squashed commit in the publisher repository and return it. The
/// commit it sits on is in the candidate's history for a new branch; for one
/// that adds to what the forge's branch holds it may be an earlier squash the
/// agent never had, so it is fetched from the branch.
async fn squash_commit(
    cfg: &Config,
    publisher: &Path,
    credential: &Credential<'_>,
    p: &Publication<'_>,
    squash: &Squash<'_>,
    refname: &str,
) -> Result<String, PublishError> {
    let git = &cfg.publish.git;
    if !hold_from_forge(git, publisher, credential, refname, squash.onto).await {
        return Err(PublishError::SquashBaseGone {
            branch: p.target.branch.clone(),
            onto: squash.onto.to_string(),
        });
    }
    // The merged base commit is in the candidate's history, imported above;
    // whether `onto` already has it is settled by those two fixed commits, so
    // a resumed attempt decides the same way.
    let merges = match squash.merges {
        Some(merged) => {
            publisher_git(
                git,
                publisher,
                ["cat-file", "-e", &format!("{merged}^{{commit}}")],
            )
            .await
            .map_err(|_| PublishError::IdentityChanged)?;
            let contained = publisher_git(
                git,
                publisher,
                ["merge-base", "--is-ancestor", merged, squash.onto],
            )
            .await
            .is_ok();
            (!contained).then_some(merged)
        }
        None => None,
    };
    // A revision that changes nothing the branch holds pushes nothing: an
    // empty commit is not a revision.
    let onto_tree = publisher_git(
        git,
        publisher,
        ["rev-parse", &format!("{}^{{tree}}", squash.onto)],
    )
    .await?;
    if onto_tree == p.reviewed_tree && merges.is_none() {
        return Ok(squash.onto.to_string());
    }
    let who = publisher_git(
        git,
        publisher,
        [
            "log",
            "-1",
            "--date=raw",
            "--format=%an%x00%ae%x00%ad%x00%cn%x00%ce%x00%cd",
            "refs/heads/candidate",
        ],
    )
    .await?;
    let who: Vec<&str> = who.split('\0').collect();
    let [author, author_email, author_date, committer, committer_email, committer_date] = who[..]
    else {
        return Err(PublishError::IdentityChanged);
    };
    let mut command = git_remote::git_bare(git, publisher, PUBLISH_HOME, &Credential::Anonymous)
        .map_err(|source| spawn_error(git, source))?;
    command
        .env("GIT_AUTHOR_NAME", author)
        .env("GIT_AUTHOR_EMAIL", author_email)
        .env("GIT_AUTHOR_DATE", author_date)
        .env("GIT_COMMITTER_NAME", committer)
        .env("GIT_COMMITTER_EMAIL", committer_email)
        .env("GIT_COMMITTER_DATE", committer_date)
        .args(["commit-tree", p.reviewed_tree, "-p", squash.onto]);
    if let Some(merged) = merges {
        command.args(["-p", merged]);
    }
    command.arg("-m").arg(squash.message);
    let made = output(git, command).await?;
    // The tree is the reviewed one by construction; read it back anyway, the
    // way every other identity on this path is.
    let tree = publisher_git(git, publisher, ["rev-parse", &format!("{made}^{{tree}}")]).await?;
    if tree != p.reviewed_tree {
        return Err(PublishError::IdentityChanged);
    }
    // The agent's own commit may already be exactly this one: one commit on
    // `onto`, the message unchanged. Pushing it keeps its signature, which a
    // commit made here never has (#551).
    if signed_as(git, publisher, p.head_sha, &made).await? {
        return Ok(p.head_sha.to_string());
    }
    Ok(made)
}

/// Whether `original` is `made` but for a signature: the same commit object
/// once its `gpgsig` headers are dropped. Then `original` is what would ship
/// anyway, and pushing it keeps the signature. Compared byte for byte, so it
/// decides the same way on a resumed attempt.
async fn signed_as(
    git: &str,
    publisher: &Path,
    original: &str,
    made: &str,
) -> Result<bool, PublishError> {
    if original == made {
        return Ok(true);
    }
    let original = publisher_raw(git, publisher, ["cat-file", "commit", original]).await?;
    let made = publisher_raw(git, publisher, ["cat-file", "commit", made]).await?;
    Ok(unsigned(&original) == made)
}

/// The message that makes a squash onto `onto` (and `merges`) the commit
/// `raw` already is but for its signature, so that commit ships as written.
/// It mirrors what `squash_commit` makes: `tree`, those parents, `author`,
/// `committer`, a blank line, then the trimmed message and one newline.
/// None when no message would: another parent, a header the squash never
/// writes, or a message the squash's trimming would change.
pub fn as_written(raw: &[u8], onto: &str, merges: Option<&str>) -> Option<String> {
    let raw = unsigned(raw);
    let at = raw.windows(2).position(|w| w == b"\n\n")?;
    let mut lines = std::str::from_utf8(&raw[..at]).ok()?.split('\n');
    lines.next()?.strip_prefix("tree ")?;
    for parent in std::iter::once(onto).chain(merges) {
        if lines.next()?.strip_prefix("parent ")? != parent {
            return None;
        }
    }
    lines.next()?.strip_prefix("author ")?;
    lines.next()?.strip_prefix("committer ")?;
    if lines.next().is_some() {
        return None;
    }
    let message = std::str::from_utf8(&raw[at + 2..])
        .ok()?
        .strip_suffix('\n')?;
    (!message.is_empty() && message.trim() == message).then(|| message.to_string())
}

/// A raw commit object's message, trimmed: what follows its headers, a
/// signature's included. None when it has none.
pub fn message_of(raw: &[u8]) -> Option<String> {
    let raw = unsigned(raw);
    let at = raw.windows(2).position(|w| w == b"\n\n")?;
    let message = String::from_utf8_lossy(&raw[at + 2..]).trim().to_string();
    (!message.is_empty()).then_some(message)
}

/// Whether a raw commit object carries a signature.
pub fn is_signed(raw: &[u8]) -> bool {
    unsigned(raw).len() != raw.len()
}

/// A raw commit object without its `gpgsig` and `gpgsig-sha256` headers and
/// their continuation lines. Everything else, the message included, is kept
/// as stored.
fn unsigned(raw: &[u8]) -> Vec<u8> {
    let end = raw
        .windows(2)
        .position(|w| w == b"\n\n")
        .map_or(raw.len(), |at| at + 1);
    let mut out = Vec::with_capacity(raw.len());
    let mut in_signature = false;
    for line in raw[..end].split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b" ") && in_signature {
            continue;
        }
        in_signature = line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 ");
        if !in_signature {
            out.extend_from_slice(line);
        }
    }
    out.extend_from_slice(&raw[end..]);
    out
}

/// Whether the publisher repository holds `commit`, fetching what the forge's
/// `refname` holds when it does not yet.
async fn hold_from_forge(
    git: &str,
    publisher: &Path,
    credential: &Credential<'_>,
    refname: &str,
    commit: &str,
) -> bool {
    let commit = format!("{commit}^{{commit}}");
    let held = || publisher_git(git, publisher, ["cat-file", "-e", commit.as_str()]);
    if held().await.is_ok() {
        return true;
    }
    let fetched = publisher_git_with_credential(
        git,
        publisher,
        credential,
        [
            "fetch",
            "--no-tags",
            "origin",
            &format!("+{refname}:refs/tracon/forge"),
        ],
    )
    .await;
    fetched.is_ok() && held().await.is_ok()
}

/// One of the agent's commits as Git recorded it, read raw out of the
/// publisher repository.
struct RawCommit {
    tree: String,
    parents: Vec<String>,
    /// `(name, email, date)`, the date as Git stores it: seconds and offset.
    author: (String, String, String),
    committer: (String, String, String),
    /// The message bytes exactly as stored.
    message: Vec<u8>,
}

fn read_commit(raw: &[u8]) -> Option<RawCommit> {
    let split = raw.windows(2).position(|w| w == b"\n\n");
    let (head, message) = match split {
        Some(at) => (&raw[..at], raw[at + 2..].to_vec()),
        None => (raw, Vec::new()),
    };
    let head = std::str::from_utf8(head).ok()?;
    let ident = |rest: &str| {
        let (who, date) = rest.rsplit_once("> ")?;
        let (name, email) = who.rsplit_once(" <")?;
        Some((name.to_string(), email.to_string(), date.to_string()))
    };
    let (mut tree, mut parents, mut author, mut committer) = (None, Vec::new(), None, None);
    for line in head.lines() {
        match line.split_once(' ') {
            Some(("tree", sha)) => tree = Some(sha.to_string()),
            Some(("parent", sha)) => parents.push(sha.to_string()),
            Some(("author", rest)) => author = ident(rest),
            Some(("committer", rest)) => committer = ident(rest),
            // A message in another encoding would be relabelled as UTF-8.
            Some(("encoding", encoding)) if !encoding.eq_ignore_ascii_case("utf-8") => return None,
            _ => {}
        }
    }
    Some(RawCommit {
        tree: tree?,
        parents,
        author: author?,
        committer: committer?,
        message,
    })
}

/// The agent's commits remade with the approved messages, parents first; the
/// rewritten head. A commit whose message and parents are unchanged is kept
/// as it is, so only an edited commit and what follows it change.
async fn reword_commits(
    cfg: &Config,
    publisher: &Path,
    credential: &Credential<'_>,
    p: &Publication<'_>,
    reword: &Reword<'_>,
    refname: &str,
) -> Result<String, PublishError> {
    let git = &cfg.publish.git;
    let listed: std::collections::BTreeSet<&str> =
        reword.commits.iter().map(|c| c.sha.as_str()).collect();
    if !listed.contains(p.head_sha) {
        return Err(PublishError::Target(
            "the reviewed commit is not among the commits listed for this revision, so their \
             messages cannot be edited; approve it again without editing them"
                .into(),
        ));
    }
    if let Some(sha) = reword
        .messages
        .keys()
        .find(|sha| !listed.contains(sha.as_str()))
    {
        return Err(PublishError::Target(format!(
            "{sha:.8} is not one of this revision's commits"
        )));
    }
    // Adding to what the branch holds cannot change a commit it already has.
    if let (Some(lease), false) = (p.lease, p.rewrite) {
        if !hold_from_forge(git, publisher, credential, refname, lease).await {
            return Err(PublishError::SquashBaseGone {
                branch: p.target.branch.clone(),
                onto: lease.to_string(),
            });
        }
        for sha in reword.messages.keys() {
            let held = publisher_git(git, publisher, ["merge-base", "--is-ancestor", sha, lease])
                .await
                .is_ok();
            if held {
                return Err(PublishError::Target(format!(
                    "{sha:.8} is already on {}; its message can change only by rewriting the \
                     branch, so resubmit with rewrite or leave it as it is",
                    p.target.branch
                )));
            }
        }
    }
    let mut originals = BTreeMap::new();
    for commit in reword.commits {
        let raw = publisher_raw(git, publisher, ["cat-file", "commit", &commit.sha]).await?;
        let read = read_commit(&raw).ok_or_else(|| {
            PublishError::Target(format!(
                "{:.8} is not a commit whose message can be rewritten here",
                commit.sha
            ))
        })?;
        originals.insert(commit.sha.as_str(), read);
    }
    let file = publisher.join("tracon-message");
    let mut made: BTreeMap<&str, String> = BTreeMap::new();
    // Parents before children, whatever order the listing came in. Each
    // round makes every commit whose listed parents are made; a round that
    // makes none means the listing is not a history.
    while made.len() < reword.commits.len() {
        let before = made.len();
        for commit in reword.commits {
            let sha = commit.sha.as_str();
            let original = &originals[sha];
            let waiting = original.parents.iter().any(|parent| {
                listed.contains(parent.as_str()) && !made.contains_key(parent.as_str())
            });
            if made.contains_key(sha) || waiting {
                continue;
            }
            let parents: Vec<&str> = original
                .parents
                .iter()
                .map(|parent| {
                    made.get(parent.as_str())
                        .map_or(parent.as_str(), String::as_str)
                })
                .collect();
            let written = String::from_utf8_lossy(&original.message);
            let edited = reword
                .messages
                .get(sha)
                .map(|message| message.trim())
                .filter(|message| *message != written.trim());
            if edited.is_none() && parents.iter().eq(original.parents.iter()) {
                made.insert(sha, sha.to_string());
                continue;
            }
            let message = match edited {
                Some(message) => format!("{message}\n").into_bytes(),
                None => original.message.clone(),
            };
            std::fs::write(&file, message).map_err(|source| PublishError::Spawn {
                cli: "write".into(),
                source,
            })?;
            let mut command =
                git_remote::git_bare(git, publisher, PUBLISH_HOME, &Credential::Anonymous)
                    .map_err(|source| spawn_error(git, source))?;
            let (author, committer) = (&original.author, &original.committer);
            command
                .env("GIT_AUTHOR_NAME", &author.0)
                .env("GIT_AUTHOR_EMAIL", &author.1)
                .env("GIT_AUTHOR_DATE", &author.2)
                .env("GIT_COMMITTER_NAME", &committer.0)
                .env("GIT_COMMITTER_EMAIL", &committer.1)
                .env("GIT_COMMITTER_DATE", &committer.2)
                .arg("commit-tree")
                .arg(&original.tree);
            for parent in &parents {
                command.args(["-p", parent]);
            }
            command.arg("-F").arg(&file);
            let remade = output(git, command).await?;
            let tree =
                publisher_git(git, publisher, ["rev-parse", &format!("{remade}^{{tree}}")]).await?;
            if tree != original.tree {
                return Err(PublishError::IdentityChanged);
            }
            made.insert(sha, remade);
        }
        if made.len() == before {
            return Err(PublishError::IdentityChanged);
        }
    }
    let _ = std::fs::remove_file(&file);
    let head = made[p.head_sha].clone();
    let tree = publisher_git(git, publisher, ["rev-parse", &format!("{head}^{{tree}}")]).await?;
    if tree != p.reviewed_tree {
        return Err(PublishError::IdentityChanged);
    }
    Ok(head)
}

async fn remote_sha(
    cfg: &Config,
    publisher: &Path,
    credential: &Credential<'_>,
    refname: &str,
) -> Result<Option<String>, PublishError> {
    ls_remote(cfg, publisher, credential, refname)
        .await
        .map_err(|error| {
            PublishError::Unknown(format!(
                "the forge could not be asked what {refname} holds ({error}); \
                 the push may or may not have landed — verify the branch before retrying"
            ))
        })
}

/// What the forge's `refname` holds, or `None` when it has no such ref. A
/// failure to ask is returned as it is: before anything was pushed, it is
/// not an unknown outcome, only a failed one.
async fn ls_remote(
    cfg: &Config,
    publisher: &Path,
    credential: &Credential<'_>,
    refname: &str,
) -> Result<Option<String>, PublishError> {
    ls_remote_of(cfg, publisher, credential, "origin", refname).await
}

/// What `remote`'s `refname` holds: `origin` is where the branch is pushed,
/// `upstream` the repository a fork's change is opened on.
async fn ls_remote_of(
    cfg: &Config,
    publisher: &Path,
    credential: &Credential<'_>,
    remote: &str,
    refname: &str,
) -> Result<Option<String>, PublishError> {
    let listed = publisher_git_with_credential(
        &cfg.publish.git,
        publisher,
        credential,
        ["ls-remote", remote, refname],
    )
    .await?;
    Ok(listed
        .lines()
        .find_map(|line| line.split_whitespace().next())
        .map(str::to_string))
}

/// The change this publication already opened, if it did.
///
/// A change carries nothing the node chose — the forge assigns the number —
/// so it is recognised by what it was opened with: this branch of this
/// repository, into this base, at the reviewed commit, with exactly the
/// approved title and description. A change from the branch at another commit
/// is not this publication's. One at this commit whose text differs, or more
/// than one that matches, is not guessed between: the outcome is `Unknown`
/// and the operator verifies it. A change an earlier version opened is
/// recognised by the marker it wrote into the body.
async fn existing_change(
    provider: Provider,
    cfg: &Config,
    publisher: &Path,
    env: &BTreeMap<String, String>,
    p: &Publication<'_>,
    pushed: &str,
) -> Result<Option<String>, PublishError> {
    let args: Vec<String> = match provider {
        Provider::Github => vec![
            "pr".into(),
            "list".into(),
            "--repo".into(),
            p.target.project.clone(),
            "--head".into(),
            p.target.branch.clone(),
            "--state".into(),
            "all".into(),
            "--limit".into(),
            "50".into(),
            "--json".into(),
            "url,title,body,headRefOid,baseRefName,isCrossRepository,headRepositoryOwner".into(),
        ],
        Provider::Gitlab => vec![
            "mr".into(),
            "list".into(),
            "--repo".into(),
            p.target.project.clone(),
            "--source-branch".into(),
            p.target.branch.clone(),
            "--all".into(),
            "--output".into(),
            "json".into(),
        ],
    };
    let argv: Vec<&str> = args.iter().map(String::as_str).collect();
    let listed = run_cli(provider, cfg, publisher, env, &argv)
        .await
        .map_err(|error| {
            PublishError::Unknown(format!(
                "the forge could not be asked whether this publication already opened a \
                 {} ({error}); verify it before retrying",
                provider.noun()
            ))
        })?;
    let parsed: Value = serde_json::from_str(&listed).map_err(|error| {
        PublishError::Unknown(format!(
            "the forge's list of open changes could not be read ({error}); \
             verify whether a {} is already open before retrying",
            provider.noun()
        ))
    })?;
    let changes: Vec<Listed> = parsed
        .as_array()
        .into_iter()
        .flatten()
        .map(|change| Listed::read(provider, change))
        .collect();
    match recognise(&changes, p, pushed) {
        Recognised::Ours(url) => Ok(Some(url)),
        Recognised::None => Ok(None),
        Recognised::Ambiguous(why) => Err(PublishError::Unknown(format!(
            "{why}; verify which {} this publication opened before retrying",
            provider.noun()
        ))),
    }
}

/// One change as a forge's list reports it.
#[derive(Debug, Default)]
struct Listed {
    url: String,
    title: String,
    body: String,
    head_sha: String,
    base: String,
    cross_repository: bool,
    /// Whose repository the change's branch is in, where the list says.
    head_owner: Option<String>,
}

impl Listed {
    fn read(provider: Provider, change: &Value) -> Self {
        let text = |key: &str| {
            change
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        match provider {
            Provider::Github => Listed {
                url: text("url"),
                title: text("title"),
                body: text("body"),
                head_sha: text("headRefOid"),
                base: text("baseRefName"),
                cross_repository: change
                    .get("isCrossRepository")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                head_owner: change
                    .pointer("/headRepositoryOwner/login")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
            Provider::Gitlab => Listed {
                url: text("web_url"),
                title: text("title"),
                body: text("description"),
                head_sha: text("sha"),
                base: text("target_branch"),
                cross_repository: change.get("source_project_id")
                    != change.get("target_project_id"),
                head_owner: None,
            },
        }
    }
}

#[derive(Debug, PartialEq)]
enum Recognised {
    Ours(String),
    None,
    Ambiguous(String),
}

fn recognise(changes: &[Listed], p: &Publication<'_>, pushed: &str) -> Recognised {
    let marker = legacy_marker(p.id);
    if let Some(change) = changes.iter().find(|c| c.body.contains(&marker)) {
        return Recognised::Ours(change.url.clone());
    }
    // `gh pr list --head` matches the branch name alone, so a change from
    // another fork's branch of the same name is listed too: only one from
    // the repository this pushed to is this publication's.
    let fork = p.target.fork().is_some();
    let from_head = |c: &Listed| {
        c.cross_repository == fork
            && c.head_owner
                .as_deref()
                .is_none_or(|owner| owner.eq_ignore_ascii_case(p.target.head_owner()))
    };
    let at_head: Vec<&Listed> = changes
        .iter()
        .filter(|c| from_head(c) && c.base == p.target.base && c.head_sha == pushed)
        .collect();
    if at_head.is_empty() {
        return Recognised::None;
    }
    let description = p.outputs.description.clone().unwrap_or_default();
    let ours: Vec<&&Listed> = at_head
        .iter()
        .filter(|c| {
            c.title.trim() == description.title.trim() && same_text(&c.body, &description.body)
        })
        .collect();
    match ours.as_slice() {
        [one] => Recognised::Ours(one.url.clone()),
        [] => Recognised::Ambiguous(format!(
            "{} is open at the reviewed commit, but not with the approved title and description",
            at_head[0].url
        )),
        many => Recognised::Ambiguous(format!(
            "{} changes match the reviewed commit and the approved text",
            many.len()
        )),
    }
}

fn publisher_dir(id: &str) -> Result<PathBuf, PublishError> {
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(PublishError::Target(
            "publication id must be an opaque safe id".into(),
        ));
    }
    Ok(Config::state_dir().join("publishers").join(id))
}

fn remote_url(
    provider: Provider,
    env: &BTreeMap<String, String>,
    project: &str,
) -> Result<String, PublishError> {
    if project.is_empty()
        || project.starts_with('/')
        || project.split('/').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    {
        return Err(PublishError::Target("project path is not canonical".into()));
    }
    let raw_host = match provider {
        Provider::Github => env
            .get("GITHUB_HOST")
            .map(String::as_str)
            .unwrap_or("github.com"),
        Provider::Gitlab => env
            .get("GITLAB_HOST")
            .map(String::as_str)
            .unwrap_or("gitlab.com"),
    };
    let host = raw_host
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/');
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
    {
        return Err(PublishError::Target("forge host is not canonical".into()));
    }
    Ok(format!("https://{host}/{project}.git"))
}

/// The forge's web page for `branch`, from the remote it was pushed to.
fn branch_url(provider: Provider, remote: &str, branch: &str) -> String {
    let project = remote.strip_suffix(".git").unwrap_or(remote);
    match provider {
        Provider::Github => format!("{project}/tree/{branch}"),
        Provider::Gitlab => format!("{project}/-/tree/{branch}"),
    }
}

/// A program that could not be started, the path guard's refusal included.
fn spawn_error(cli: &str, source: std::io::Error) -> PublishError {
    PublishError::Spawn {
        cli: cli.to_string(),
        source,
    }
}

async fn source_git<'a>(
    git: &str,
    dir: &Path,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<String, PublishError> {
    let mut command = git_remote::git_in(git, dir, PUBLISH_HOME, &Credential::Anonymous)
        .map_err(|source| spawn_error(git, source))?;
    command.args(args);
    output(git, command).await
}

async fn init_publisher(git: &str, dir: &Path) -> Result<String, PublishError> {
    let mut command = git_remote::git(git, PUBLISH_HOME, &Credential::Anonymous)
        .map_err(|source| spawn_error(git, source))?;
    command.args(["init", "--bare"]).arg(dir);
    output(git, command).await
}

async fn publisher_git<'a>(
    git: &str,
    dir: &Path,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<String, PublishError> {
    publisher_git_with_credential(git, dir, &Credential::Anonymous, args).await
}

/// A publisher Git command's output as bytes, untrimmed.
async fn publisher_raw<'a>(
    git: &str,
    dir: &Path,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<u8>, PublishError> {
    let mut command = git_remote::git_bare(git, dir, PUBLISH_HOME, &Credential::Anonymous)
        .map_err(|source| spawn_error(git, source))?;
    command.args(args);
    let out = command
        .output()
        .await
        .map_err(|source| PublishError::Spawn {
            cli: git.to_string(),
            source,
        })?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(PublishError::Refused {
            cli: git.to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

async fn publisher_git_with_credential<'a>(
    git: &str,
    dir: &Path,
    credential: &Credential<'_>,
    args: impl IntoIterator<Item = &'a str>,
) -> Result<String, PublishError> {
    let mut command = git_remote::git_bare(git, dir, PUBLISH_HOME, credential)
        .map_err(|source| spawn_error(git, source))?;
    command.args(args);
    output(git, command).await
}

/// Bounded by `[publish] forge_timeout_secs`. A call that runs out of time
/// may still have done what it was asked on the forge, so it is `Unknown`
/// rather than a refusal.
async fn run_cli(
    provider: Provider,
    cfg: &Config,
    dir: &Path,
    env: &BTreeMap<String, String>,
    args: &[&str],
) -> Result<String, PublishError> {
    let cli = provider.command(cfg);
    let key = match provider {
        Provider::Github => "publish.gh",
        Provider::Gitlab => "publish.glab",
    };
    let program = crate::config::path_guard::program(key, &cli)
        .map_err(|source| spawn_error(&cli, source))?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", crate::config::path_guard::child_path())
        .env("HOME", git_remote::home(PUBLISH_HOME))
        .envs(env)
        .kill_on_drop(true);
    let limit = std::time::Duration::from_secs(cfg.publish.forge_timeout_secs);
    tokio::time::timeout(limit, output(&cli, command))
        .await
        .unwrap_or_else(|_| {
            Err(PublishError::Unknown(format!(
                "{cli} {} did not answer within {}s",
                args.first().copied().unwrap_or_default(),
                limit.as_secs()
            )))
        })
}

async fn output(cli: &str, mut command: Command) -> Result<String, PublishError> {
    let out = command
        .output()
        .await
        .map_err(|source| PublishError::Spawn {
            cli: cli.to_string(),
            source,
        })?;
    if out.status.success() {
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(if stdout.is_empty() {
            String::from_utf8_lossy(&out.stderr).trim().to_string()
        } else {
            stdout
        })
    } else {
        Err(PublishError::Refused {
            cli: cli.to_string(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_rules_that_require_a_change_say_the_push_will_be_rejected() {
        let enforced = BTreeMap::from([(1, Ok(false))]);
        let rules = serde_json::json!([
            { "type": "pull_request", "ruleset_id": 1, "parameters": {} },
            { "type": "required_status_checks", "ruleset_id": 1, "parameters": { "required_status_checks": [
                { "context": "title" }, { "context": "spa" }
            ] } },
            { "type": "deletion" },
        ]);
        let found = github_protection("main", &rules, &enforced, Ok(None));
        assert_eq!(
            found.found,
            ["requires a pull request", "required checks spa, title"]
        );
        assert_eq!(
            found.rejects.as_deref(),
            Some(
                "main requires a pull request; this push will be rejected. Resubmit on a branch \
                 to open a change."
            )
        );
        assert_eq!(found.unknown, None);

        // Checks alone name what runs; classic restrictions reject.
        let checks = serde_json::json!([{ "type": "required_status_checks", "ruleset_id": 1, "parameters": {
            "required_status_checks": [{ "context": "title" }] } }]);
        let found = github_protection("main", &checks, &enforced, Ok(None));
        assert_eq!(found.rejects, None);
        let classic = serde_json::json!({
            "required_status_checks": { "contexts": ["title", "ci"] },
            "restrictions": { "users": [] },
        });
        let found = github_protection("main", &checks, &enforced, Ok(Some(classic)));
        assert_eq!(
            found.found,
            ["required checks ci, title", "push restricted"]
        );
        assert!(found
            .rejects
            .unwrap()
            .starts_with("main restricts who may push"));

        // Classic protection this credential cannot read is said, not guessed.
        let found = github_protection(
            "main",
            &serde_json::json!([]),
            &enforced,
            Err("HTTP 403".into()),
        );
        assert_eq!(found.rejects, None);
        assert!(found.found[0].contains("not readable"), "{:?}", found.found);
        assert!(
            github_protection("main", &serde_json::json!([]), &enforced, Ok(None))
                .found
                .is_empty()
        );
    }

    /// A ruleset this credential bypasses refuses nothing, and its rules are
    /// still listed; each ruleset is judged on its own (#1711).
    #[test]
    fn a_ruleset_this_credential_bypasses_rejects_nothing() {
        let rules = serde_json::json!([
            { "type": "pull_request", "ruleset_id": 1 },
            { "type": "required_status_checks", "ruleset_id": 1, "parameters": {
                "required_status_checks": [{ "context": "title" }] } },
            { "type": "pull_request", "ruleset_id": 2 },
            { "type": "update", "ruleset_id": 2 },
        ]);
        let both = BTreeMap::from([(1, Ok(true)), (2, Ok(true))]);
        let found = github_protection("main", &rules, &both, Ok(None));
        assert_eq!(found.rejects, None);
        assert_eq!(
            found.found,
            [
                "requires a pull request (bypassed by this credential)",
                "required checks title (bypassed by this credential)",
                "push restricted (bypassed by this credential)",
            ]
        );

        let mixed = BTreeMap::from([(1, Ok(true)), (2, Ok(false))]);
        let found = github_protection("main", &rules, &mixed, Ok(None));
        assert_eq!(
            found.rejects,
            Some(rejection("main requires a pull request"))
        );
        assert_eq!(
            found.found,
            [
                "requires a pull request",
                "push restricted",
                "requires a pull request (bypassed by this credential)",
                "required checks title (bypassed by this credential)",
            ]
        );

        // Bypassing a ruleset is no way past classic protection.
        let classic = serde_json::json!({ "required_pull_request_reviews": {} });
        let found = github_protection("main", &rules, &both, Ok(Some(classic)));
        assert_eq!(
            found.rejects,
            Some(rejection("main requires a pull request"))
        );
    }

    #[test]
    fn a_ruleset_whose_bypass_cannot_be_read_keeps_the_warning_and_says_so() {
        let rules = serde_json::json!([{ "type": "pull_request", "ruleset_id": 1 },
            { "type": "update", "ruleset_id": 2 }]);
        let unread = BTreeMap::from([(1, Err("HTTP 403".to_string())), (2, Ok(true))]);
        let found = github_protection("main", &rules, &unread, Ok(None));
        let rejects = found.rejects.unwrap();
        assert!(
            rejects.starts_with(&rejection("main requires a pull request"))
                && rejects.ends_with("Whether this credential can bypass that rule is unknown."),
            "{rejects}"
        );
        assert_eq!(
            found.found,
            [
                "requires a pull request (bypass state unknown: HTTP 403)",
                "push restricted (bypassed by this credential)",
            ]
        );

        // A rule that is known to refuse the push leaves nothing in doubt.
        let known = BTreeMap::from([(1, Err("HTTP 403".to_string())), (2, Ok(false))]);
        let found = github_protection("main", &rules, &known, Ok(None));
        assert_eq!(
            found.rejects,
            Some(rejection("main restricts who may push to it"))
        );
    }

    #[test]
    fn only_a_standing_bypass_lets_a_direct_push_through() {
        for (said, bypasses) in [
            ("always", true),
            ("exempt", true),
            ("pull_requests_only", false),
            ("never", false),
        ] {
            let ruleset = serde_json::json!({ "current_user_can_bypass": said });
            assert_eq!(ruleset_bypassed(&ruleset), Ok(bypasses), "{said}");
        }
        assert!(ruleset_bypassed(&serde_json::json!({ "id": 1 })).is_err());
    }

    #[test]
    fn a_gitlab_branch_nobody_may_push_to_rejects_the_push() {
        assert_eq!(gitlab_protection("main", None), BaseProtection::default());
        let maintainers = serde_json::json!({ "push_access_levels": [
            { "access_level": 40, "access_level_description": "Maintainers" }
        ] });
        let found = gitlab_protection("main", Some(&maintainers));
        assert_eq!(found.found, ["protected", "push restricted to Maintainers"]);
        assert_eq!(found.rejects, None);
        let nobody = serde_json::json!({ "push_access_levels": [
            { "access_level": 0, "access_level_description": "No one" }
        ] });
        let found = gitlab_protection("main", Some(&nobody));
        assert!(found
            .rejects
            .unwrap()
            .starts_with("main allows no direct pushes; this push will be rejected"));
    }

    /// The opener leads and the agent's text folds away beneath it, with the
    /// blank lines the forges need to render Markdown inside `<details>`.
    #[test]
    fn generated_details_fold_the_agents_text_beneath_the_opener() {
        assert_eq!(
            compose_generated_details("  Fixes the flaky sync.\n", "\n## What\n\nLong text.\n")
                .as_deref(),
            Some(
                "Fixes the flaky sync.\n\n<details>\n<summary>Generated details</summary>\n\n\
                 ## What\n\nLong text.\n\n</details>"
            )
        );
    }

    /// The interface composes a mirrored review's preview itself, from the
    /// cases in `spa/fixtures/generated-details.json`, which its tests check
    /// too: every one is what this node publishes.
    #[test]
    fn the_spa_composes_generated_details_as_the_node_does() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../spa/fixtures/generated-details.json");
        let text = std::fs::read_to_string(&path).expect("spa/fixtures/generated-details.json");
        let fixture: serde_json::Value = serde_json::from_str(&text).unwrap();
        let cases = fixture["cases"].as_array().expect("cases");
        assert!(!cases.is_empty());
        for case in cases {
            let opener = case["opener"].as_str().unwrap();
            let body = case["body"].as_str().unwrap();
            assert_eq!(
                compose_generated_details(opener, body).as_deref(),
                case["published"].as_str(),
                "{case}"
            );
        }
    }

    /// No agent text, no empty fold: the opener is the whole description.
    #[test]
    fn generated_details_without_a_body_are_the_opener_alone() {
        assert_eq!(
            compose_generated_details("Fixes the flaky sync.", "").as_deref(),
            Some("Fixes the flaky sync.")
        );
        assert_eq!(
            compose_generated_details("Fixes the flaky sync.", " \n\t").as_deref(),
            Some("Fixes the flaky sync.")
        );
    }

    /// A blank opener is no opener, whatever the body.
    #[test]
    fn generated_details_need_an_opener_with_words_in_it() {
        assert_eq!(compose_generated_details("", "body"), None);
        assert_eq!(compose_generated_details(" \n\t ", "body"), None);
    }

    /// Only the signature headers go, continuation lines and all; a message
    /// line that merely looks like one is the message's.
    #[test]
    fn a_commit_without_its_signature_keeps_every_other_byte() {
        let signed = b"tree t\nparent p\nauthor a <a@e> 1 +0000\ncommitter a <a@e> 1 +0000\n\
gpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\
\nsubject\n\ngpgsig in the body\n";
        let bare = b"tree t\nparent p\nauthor a <a@e> 1 +0000\ncommitter a <a@e> 1 +0000\n\
\nsubject\n\ngpgsig in the body\n";
        assert_eq!(unsigned(signed), bare.to_vec());
        assert_eq!(unsigned(bare), bare.to_vec());
        assert!(is_signed(signed));
        assert!(!is_signed(bare));
    }

    /// A commit's message starts past its headers, a signature's continuation lines and all.
    #[test]
    fn a_commit_message_is_read_past_its_signature() {
        let signed = b"tree t\nparent p\nauthor a\ncommitter c\ngpgsig -----BEGIN-----\n \n sig\n                        -----END-----\n\nfix: subject\n\nbody\n\n";
        assert_eq!(message_of(signed).as_deref(), Some("fix: subject\n\nbody"));
        assert_eq!(message_of(b"tree t\nauthor a\ncommitter c\n\n\n"), None);
    }

    /// The message a squash must carry to remake a commit is its own, and
    /// only for a commit the squash could make at all: on those parents, with
    /// no header the squash never writes.
    #[test]
    fn a_commit_ships_as_written_only_on_the_squash_parents() {
        let one = b"tree t\nparent p\nauthor a <a@e> 1 +0000\ncommitter a <a@e> 1 +0000\n\
gpgsig -----BEGIN SSH SIGNATURE-----\n abc\n -----END SSH SIGNATURE-----\n\
\nsubject\n\nbody\n";
        assert_eq!(
            as_written(one, "p", None).as_deref(),
            Some("subject\n\nbody")
        );
        assert_eq!(as_written(one, "q", None), None, "another parent");
        assert_eq!(as_written(one, "p", Some("m")), None, "a merge it lacks");
        let merged = b"tree t\nparent p\nparent m\nauthor a <a@e> 1 +0000\n\
committer a <a@e> 1 +0000\n\nmerge\n";
        assert_eq!(as_written(merged, "p", Some("m")).as_deref(), Some("merge"));
        assert_eq!(as_written(merged, "p", None), None);
        let encoded = b"tree t\nparent p\nauthor a <a@e> 1 +0000\ncommitter a <a@e> 1 +0000\n\
encoding ISO-8859-1\n\nsubject\n";
        assert_eq!(
            as_written(encoded, "p", None),
            None,
            "a header it never writes"
        );
        let padded = b"tree t\nparent p\nauthor a <a@e> 1 +0000\ncommitter a <a@e> 1 +0000\n\
\nsubject\n\n";
        assert_eq!(
            as_written(padded, "p", None),
            None,
            "a message trimming changes"
        );
    }

    fn publication<'a>(
        target: &'a Target,
        outputs: &'a Outputs,
        journal: &'a NoJournal,
    ) -> Publication<'a> {
        Publication {
            channel: "work",
            node_id: "n1",
            id: "pub1",
            candidate: "/nonexistent-candidate",
            target,
            head_sha: "deadbeef",
            reviewed_tree: "cafebabe",
            outputs,
            lease: None,
            rewrite: false,
            squash: None,
            reword: None,
            resume: false,
            pushed: false,
            ready: true,
            before_push: None,
            journal,
        }
    }

    /// The record's `step` is written with `as_str` and its `steps_json` with
    /// serde: both must name each step as the interface keys its words.
    #[test]
    fn a_step_is_named_the_same_in_the_step_and_in_the_plan() {
        use Step::*;
        let all = [
            (Verifying, "verifying"),
            (PreparingCommit, "preparing_commit"),
            (InspectingForge, "inspecting_forge"),
            (Pushing, "pushing"),
            (ConfirmingPush, "confirming_push"),
            (OpeningChange, "opening_change"),
            (UpdatingChange, "updating_change"),
            (MarkingReady, "marking_ready"),
            (Commenting, "commenting"),
            (Published, "published"),
        ];
        for (step, name) in all {
            assert_eq!(step.as_str(), name);
            assert_eq!(serde_json::to_value(step).unwrap(), name);
        }
    }

    #[test]
    fn a_publication_plans_only_the_steps_it_will_run() {
        use Step::*;
        let (mut target, mut outputs) = approved();
        let journal = NoJournal;
        outputs.comment = Some("thanks".into());
        assert_eq!(
            plan(&publication(&target, &outputs, &journal)),
            [
                Verifying,
                InspectingForge,
                Pushing,
                ConfirmingPush,
                OpeningChange,
                Commenting,
                Published
            ]
        );

        // A squash prepares its commit; a resumed push the forge kept is not
        // pushed again.
        let mut squashed = publication(&target, &outputs, &journal);
        squashed.squash = Some(Squash {
            onto: "base",
            merges: None,
            message: "feat: x",
        });
        squashed.pushed = true;
        assert_eq!(
            plan(&squashed),
            [
                Verifying,
                PreparingCommit,
                InspectingForge,
                OpeningChange,
                Commenting,
                Published
            ]
        );

        // An update replaces the description and marks a draft ready.
        target.change = Some(ChangeRef {
            number: 7,
            url: String::new(),
        });
        outputs.comment = None;
        assert_eq!(
            plan(&publication(&target, &outputs, &journal)),
            [
                Verifying,
                InspectingForge,
                Pushing,
                ConfirmingPush,
                UpdatingChange,
                MarkingReady,
                Published
            ]
        );

        // A direct push opens nothing and posts nothing.
        target.change = None;
        target.direct = true;
        outputs.comment = Some("thanks".into());
        assert_eq!(
            plan(&publication(&target, &outputs, &journal)),
            [
                Verifying,
                InspectingForge,
                Pushing,
                ConfirmingPush,
                Published
            ]
        );
    }

    fn listed(url: &str, title: &str, body: &str, head: &str) -> Listed {
        Listed {
            url: url.into(),
            title: title.into(),
            body: body.into(),
            head_sha: head.into(),
            base: "main".into(),
            cross_repository: false,
            head_owner: None,
        }
    }

    fn approved() -> (Target, Outputs) {
        let target = Target {
            provider: "github".into(),
            project: "owner/name".into(),
            head_project: None,
            base: "main".into(),
            branch: "feat/x".into(),
            worktree: None,
            checkout: None,
            repo: None,
            change: None,
            initial: false,
            direct: false,
            warn_direct: false,
        };
        let outputs = Outputs {
            description: Some(Description {
                title: "feat: x".into(),
                body: "why\nand how".into(),
            }),
            ..Outputs::default()
        };
        (target, outputs)
    }

    #[test]
    fn a_resumed_publication_recognises_its_change_by_commit_and_approved_text() {
        let (target, outputs) = approved();
        let journal = NoJournal;
        let p = publication(&target, &outputs, &journal);
        let changes = [
            // An earlier change from the branch, at another commit.
            listed("u/1", "feat: x", "why\nand how", "0ld"),
            // The forge hands the body back with its own line endings.
            listed("u/2", "feat: x", "why\r\nand how\n", "deadbeef"),
        ];
        assert_eq!(
            recognise(&changes, &p, p.head_sha),
            Recognised::Ours("u/2".into())
        );
    }

    #[test]
    fn a_change_only_at_another_commit_is_not_this_publications() {
        let (target, outputs) = approved();
        let journal = NoJournal;
        let p = publication(&target, &outputs, &journal);
        let mut elsewhere = listed("u/1", "feat: x", "why\nand how", "deadbeef");
        elsewhere.base = "release".into();
        let mut fork = listed("u/2", "feat: x", "why\nand how", "deadbeef");
        fork.cross_repository = true;
        let changes = [
            listed("u/3", "feat: x", "why\nand how", "0ld"),
            elsewhere,
            fork,
        ];
        assert_eq!(recognise(&changes, &p, p.head_sha), Recognised::None);
    }

    #[test]
    fn a_change_at_the_commit_with_other_text_or_two_matches_is_not_guessed_between() {
        let (target, outputs) = approved();
        let journal = NoJournal;
        let p = publication(&target, &outputs, &journal);
        let edited = [listed("u/1", "feat: x", "someone edited this", "deadbeef")];
        assert!(matches!(
            recognise(&edited, &p, p.head_sha),
            Recognised::Ambiguous(why) if why.contains("u/1")
        ));
        let twice = [
            listed("u/1", "feat: x", "why\nand how", "deadbeef"),
            listed("u/2", "feat: x", "why\nand how", "deadbeef"),
        ];
        assert!(matches!(
            recognise(&twice, &p, p.head_sha),
            Recognised::Ambiguous(_)
        ));
    }

    #[test]
    fn a_change_an_earlier_version_marked_is_still_recognised() {
        let (target, outputs) = approved();
        let journal = NoJournal;
        let p = publication(&target, &outputs, &journal);
        let body = format!("why\nand how\n\n{}", legacy_marker("pub1"));
        let changes = [listed("u/9", "feat: x", &body, "deadbeef")];
        assert_eq!(
            recognise(&changes, &p, p.head_sha),
            Recognised::Ours("u/9".into())
        );
    }

    fn forked() -> (Target, Outputs) {
        let (mut target, outputs) = approved();
        target.project = "laravel/rust-framework".into();
        target.head_project = Some("cosmicspork/rust-framework".into());
        target.base = "0.x".into();
        (target, outputs)
    }

    #[test]
    fn a_fork_pull_request_is_opened_upstream_from_the_forks_owner() {
        let (target, _) = forked();
        let args = open_change_args(Provider::Github, &target, "fix: x", "b".into(), true);
        let after = |flag: &str| {
            let at = args.iter().position(|a| a == flag).unwrap();
            args[at + 1].as_str()
        };
        assert_eq!(after("--repo"), "laravel/rust-framework");
        assert_eq!(after("--base"), "0.x");
        assert_eq!(after("--head"), "cosmicspork:feat/x");
        assert_eq!(target.head(), "cosmicspork/rust-framework");
        assert_eq!(
            target.destination().as_deref(),
            Some(
                "push to cosmicspork/rust-framework:feat/x, open the change on \
                 laravel/rust-framework:0.x"
            )
        );
    }

    #[test]
    fn without_a_fork_the_branch_and_destination_are_unchanged() {
        let (mut target, _) = approved();
        let args = open_change_args(Provider::Github, &target, "fix: x", "b".into(), false);
        let at = args.iter().position(|a| a == "--head").unwrap();
        assert_eq!(args[at + 1], "feat/x");
        assert_eq!(target.head(), "owner/name");
        assert_eq!(target.destination(), None);
        // Naming the project itself as the head is no fork.
        target.head_project = Some("Owner/Name".into());
        assert_eq!(target.fork(), None);
        assert_eq!(target.head_ref(), "feat/x");
        assert_eq!(target.destination(), None);
    }

    #[test]
    fn a_fork_publication_recognises_only_its_own_forks_change() {
        let (target, outputs) = forked();
        let journal = NoJournal;
        let p = publication(&target, &outputs, &journal);
        let from = |url: &str, owner: &str| {
            let mut change = listed(url, "feat: x", "why\nand how", "deadbeef");
            change.base = "0.x".into();
            change.cross_repository = true;
            change.head_owner = Some(owner.into());
            change
        };
        // Another fork's branch of the same name, at the same commit and
        // with the same text, is not ours; ours is.
        let changes = [from("u/1", "someone-else"), from("u/2", "cosmicspork")];
        assert_eq!(
            recognise(&changes, &p, p.head_sha),
            Recognised::Ours("u/2".into())
        );
        assert_eq!(recognise(&changes[..1], &p, p.head_sha), Recognised::None);
        // Nor is a branch of the upstream repository itself.
        let mut upstream = from("u/3", "laravel");
        upstream.cross_repository = false;
        assert_eq!(recognise(&[upstream], &p, p.head_sha), Recognised::None);
    }

    #[test]
    fn a_change_from_another_owner_is_not_taken_without_a_fork_either() {
        let (target, outputs) = approved();
        let journal = NoJournal;
        let p = publication(&target, &outputs, &journal);
        let mut theirs = listed("u/1", "feat: x", "why\nand how", "deadbeef");
        theirs.head_owner = Some("someone-else".into());
        let mut ours = listed("u/2", "feat: x", "why\nand how", "deadbeef");
        ours.head_owner = Some("owner".into());
        assert_eq!(
            recognise(&[theirs, ours], &p, p.head_sha),
            Recognised::Ours("u/2".into())
        );
    }

    #[test]
    fn only_a_fork_in_the_projects_network_may_carry_its_change() {
        let project = "laravel/rust-framework";
        let fork = "cosmicspork/rust-framework";
        let parent = serde_json::json!({ "fork": true, "parent": { "full_name": "Laravel/Rust-Framework" } });
        assert_eq!(fork_refusal(fork, project, &parent), None);
        // A fork of a fork: its network's root is the project.
        let source = serde_json::json!({
            "fork": true,
            "parent": { "full_name": "middle/rust-framework" },
            "source": { "full_name": project },
        });
        assert_eq!(fork_refusal(fork, project, &source), None);
        let elsewhere =
            serde_json::json!({ "fork": true, "parent": { "full_name": "other/repo" } });
        let refusal = fork_refusal(fork, project, &elsewhere).unwrap();
        assert!(
            refusal.contains(fork) && refusal.contains(project) && refusal.contains("other/repo")
        );
        let not_a_fork = serde_json::json!({ "fork": false });
        let refusal = fork_refusal(fork, project, &not_a_fork).unwrap();
        assert!(refusal.contains("is not a fork") && refusal.contains(project));
    }

    #[test]
    fn a_commit_is_read_raw_and_exactly() {
        let raw = b"tree t1\nparent p1\nparent p2\n\
            author A B <a@e> 981173106 +0100\n\
            committer C <c@e> 1015211167 +0200\n\
            gpgsig -----BEGIN-----\n line\n -----END-----\n\
            \nfeat: x\n\nbody  \n\n";
        let read = read_commit(raw).unwrap();
        assert_eq!(read.tree, "t1");
        assert_eq!(read.parents, ["p1", "p2"]);
        assert_eq!(
            read.author,
            ("A B".into(), "a@e".into(), "981173106 +0100".into())
        );
        assert_eq!(read.committer.2, "1015211167 +0200");
        assert_eq!(read.message, b"feat: x\n\nbody  \n\n");
        assert!(read_commit(
            b"tree t\nauthor A <a@e> 1 +0000\ncommitter A <a@e> 1 +0000\nencoding latin1\n\nx\n"
        )
        .is_none());
    }

    #[test]
    fn gitlab_change_leaves_squash_to_the_project() {
        let target = Target {
            provider: "gitlab".into(),
            project: "group/app".into(),
            head_project: None,
            base: "master".into(),
            branch: "fix/x".into(),
            worktree: None,
            checkout: None,
            repo: None,
            change: None,
            initial: false,
            direct: false,
            warn_direct: false,
        };
        let args = open_change_args(Provider::Gitlab, &target, "fix: x", "b".into(), false);
        assert_eq!(
            args,
            [
                "mr",
                "create",
                "--repo",
                "group/app",
                "--target-branch",
                "master",
                "--source-branch",
                "fix/x",
                "--title",
                "fix: x",
                "--description",
                "b",
                "--yes",
            ]
        );
        assert!(!args.iter().any(|a| a.contains("squash")));
    }

    #[test]
    fn providers_map_to_their_cli_and_credential() {
        assert_eq!(Provider::parse("gitlab"), Some(Provider::Gitlab));
        assert_eq!(Provider::parse("mr"), Some(Provider::Gitlab));
        assert_eq!(Provider::parse("github"), Some(Provider::Github));
        assert_eq!(Provider::parse("pr"), Some(Provider::Github));
        assert_eq!(Provider::parse("bitbucket"), None);
        assert_eq!(Provider::Gitlab.credential(), "glab");
        assert_eq!(Provider::Github.credential(), "gh");
    }

    #[tokio::test]
    async fn publishing_without_a_bound_credential_is_refused_before_anything_runs() {
        let broker = crate::broker::Broker::default().shared();
        let target = Target {
            provider: "gitlab".into(),
            project: "custom-development/integrations".into(),
            head_project: None,
            base: "main".into(),
            branch: "feat/x".into(),
            worktree: None,
            checkout: None,
            repo: None,
            change: None,
            initial: false,
            direct: false,
            warn_direct: false,
        };
        let err = publish(
            &broker,
            &Config::default(),
            &publication(&target, &Outputs::default(), &NoJournal),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, PublishError::Broker(_)), "{err}");
    }

    #[tokio::test]
    async fn an_unknown_provider_is_refused() {
        let target = Target {
            provider: "bitbucket".into(),
            project: "x/y".into(),
            head_project: None,
            base: "main".into(),
            branch: "feat/x".into(),
            worktree: None,
            checkout: None,
            repo: None,
            change: None,
            initial: false,
            direct: false,
            warn_direct: false,
        };
        let err = publish(
            &crate::broker::Broker::default().shared(),
            &Config::default(),
            &publication(&target, &Outputs::default(), &NoJournal),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, PublishError::UnknownProvider { .. }));
    }

    /// The reviewed tree is what makes the pushed bytes the reviewed bytes.
    /// Without one there is nothing to compare against, so publication stops
    /// rather than proceeding on the candidate directory's own word.
    #[tokio::test]
    async fn a_candidate_with_no_recorded_tree_is_not_published() {
        let broker = toml::from_str::<crate::broker::Broker>(
            "[credentials.gh]\nchannels = [\"work\"]\n[credentials.gh.env]\nGH_TOKEN = \"t\"\n",
        )
        .unwrap()
        .shared();
        let target = Target {
            provider: "github".into(),
            project: "owner/name".into(),
            head_project: None,
            base: "main".into(),
            branch: "feat/x".into(),
            worktree: None,
            checkout: None,
            repo: None,
            change: None,
            initial: false,
            direct: false,
            warn_direct: false,
        };
        let journal = NoJournal;
        let outputs = Outputs::default();
        let mut p = publication(&target, &outputs, &journal);
        p.reviewed_tree = "";
        let err = publish(&broker, &Config::default(), &p).await.unwrap_err();
        assert!(matches!(err, PublishError::NoReviewedTree), "{err}");
    }

    #[test]
    fn publication_remote_is_reconstructed_not_read_from_candidate_config() {
        let env = BTreeMap::from([("GITHUB_HOST".into(), "github.example".into())]);
        assert_eq!(
            remote_url(Provider::Github, &env, "group/project").unwrap(),
            "https://github.example/group/project.git"
        );
        assert!(remote_url(Provider::Github, &env, "../project").is_err());
    }

    #[test]
    fn a_first_commit_is_published_as_its_branch_on_the_forge() {
        assert_eq!(
            branch_url(
                Provider::Github,
                "https://github.example/group/project.git",
                "main"
            ),
            "https://github.example/group/project/tree/main"
        );
        assert_eq!(
            branch_url(
                Provider::Gitlab,
                "https://gitlab.example/group/project.git",
                "main"
            ),
            "https://gitlab.example/group/project/-/tree/main"
        );
    }

    #[test]
    fn an_unknown_outcome_is_neither_success_nor_failure() {
        assert!(PublishError::Unknown("x".into()).is_unknown());
        assert!(!PublishError::IdentityChanged.is_unknown());
    }

    #[test]
    fn a_change_reconciles_open_or_merged_but_only_at_the_pushed_commit() {
        let target = Target {
            provider: "github".into(),
            project: "owner/name".into(),
            head_project: None,
            base: "main".into(),
            branch: "feat/x".into(),
            worktree: None,
            checkout: None,
            repo: None,
            change: None,
            initial: false,
            direct: false,
            warn_direct: false,
        };
        let state = ChangeState {
            url: "https://github.test/pull/7".into(),
            open: false,
            merged: true,
            source_branch: "feat/x".into(),
            target_branch: "main".into(),
            cross_repository: false,
            head_sha: "abc123".into(),
            draft: false,
        };
        let gh = Provider::Github;
        assert_eq!(state.reconcile_refusal(gh, &target, 7, "abc123"), None);
        let moved = state.reconcile_refusal(gh, &target, 7, "def456").unwrap();
        assert!(
            moved.contains("abc123") && moved.contains("def456"),
            "{moved}"
        );
        let closed = ChangeState {
            merged: false,
            ..state.clone()
        };
        assert!(closed
            .reconcile_refusal(gh, &target, 7, "abc123")
            .unwrap()
            .contains("closed without being merged"));
        let elsewhere = ChangeState {
            target_branch: "release".into(),
            ..state
        };
        assert!(elsewhere
            .reconcile_refusal(gh, &target, 7, "abc123")
            .unwrap()
            .contains("merges into release, not main"));
    }
}
