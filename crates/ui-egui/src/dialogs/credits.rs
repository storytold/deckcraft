//! The About window's credits: every contributor (GitHub login always; display and real names only
//! with recorded consent) and the AI models that helped. The tables are baked into the binary by
//! build.rs from contributors/contributors.json; nothing is
//! read at run time.

use craft::ui::patterns::form_dialogs::{Contributor as AboutContributor, Credits, ModelCredit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contributor {
    pub login: &'static str,
    pub display_name: Option<&'static str>,
    pub real_name: Option<&'static str>,
    pub prs: u64,
    pub commits: u64,
    pub lines_added: u64,
    pub lines_deleted: u64,
    pub binary_added: u64,
    pub binary_deleted: u64,
    /// ISO 8601 UTC; empty for someone credited only through a merged PR.
    pub first_commit: &'static str,
    pub last_commit: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub company: &'static str,
    pub model: &'static str,
    pub version: &'static str,
    pub commits: u64,
    pub lines_added: u64,
    pub lines_deleted: u64,
}

include!(concat!(env!("OUT_DIR"), "/credits.rs"));

/// Credits from the baked, consent-checked records, with explicit contributor profile links.
pub(crate) fn credits() -> Credits {
    let contributors: Vec<_> = CONTRIBUTORS
        .iter()
        .map(|record| {
            let mut contributor = AboutContributor::new(record.login)
                .profile(format!("https://github.com/{}", record.login))
                .counts(record.prs, record.commits)
                .lines(record.lines_added, record.lines_deleted)
                .binary(record.binary_added, record.binary_deleted)
                .active(record.first_commit, record.last_commit);
            if let Some(name) = record.display_name {
                contributor = contributor.display_name(name);
            }
            if let Some(name) = record.real_name {
                contributor = contributor.real_name(name);
            }
            contributor
        })
        .collect();
    let models: Vec<_> = MODELS
        .iter()
        .map(|record| ModelCredit::new(record.company, record.model, record.version).work(record.commits, record.lines_added, record.lines_deleted))
        .collect();
    Credits::new(contributors, models, TOTAL_COMMITS)
}
