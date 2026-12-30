//! What is left of the documents the node once kept: how a slug names its
//! kind and title. Documents are kept by an MCP server the operator
//! configures now; the ones stored here are read-only, for `tracon doc
//! export` and a plan an older release wrote, and `show_work` still stores
//! its bundles as `shown-<id>` documents.

/// The kind of the documents `show_work` stores its pages and files in.
pub const SHOWN: &str = "shown";

/// The kind of a plan (`corpus::work::plan_slug`).
pub const PLAN: &str = "plan";

/// What a slug with no kind's prefix is filed under.
pub const OTHER: &str = "other";

/// Every kind a stored document is filed under by its slug's prefix. A
/// prefix an operator once configured reads as [`OTHER`].
pub const KINDS: &[&str] = &[
    "guide",
    "ref",
    "architecture",
    "proposal",
    "repo",
    "note",
    "meeting",
    "inbox",
    PLAN,
    SHOWN,
];

/// Whether `slug` carries `prefix`: it is `prefix` or starts `prefix-`.
pub fn has_prefix(slug: &str, prefix: &str) -> bool {
    slug.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
}

/// `<kind>-<name>` → kind, else [`OTHER`].
pub fn kind_of(slug: &str) -> &'static str {
    KINDS
        .iter()
        .find(|kind| has_prefix(slug, kind))
        .unwrap_or(&OTHER)
}

/// What a slug reads as: de-prefixed and de-hyphenated.
pub fn title_of(slug: &str) -> String {
    slug.strip_prefix(kind_of(slug))
        .and_then(|rest| rest.strip_prefix('-'))
        .unwrap_or(slug)
        .replace('-', " ")
}

pub fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 120
        && slug.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.' || b == b'_'
        })
        && !slug.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_titles_follow_the_prefix_scheme() {
        assert_eq!(kind_of("guide-workspace"), "guide");
        assert_eq!(kind_of("ref"), "ref");
        assert_eq!(kind_of("refx-y"), OTHER);
        assert_eq!(kind_of("runbook-deploy"), OTHER);
        assert_eq!(kind_of("shown-x"), SHOWN);
        assert_eq!(title_of("plan-hdr-todo"), "hdr todo");
        assert_eq!(title_of("runbook-deploy"), "runbook deploy");
        assert!(valid_slug("guide-work_space.v2"));
        assert!(!valid_slug("Guide"));
        assert!(!valid_slug("../x"));
        assert!(!valid_slug(""));
    }
}
