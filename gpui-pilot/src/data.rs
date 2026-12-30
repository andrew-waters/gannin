//! The org's Actions history, in the Swift app's `ActionsHistory` shape
//! (dates as ISO 8601), kept by the pilot's own sync (`actions.rs`). Only
//! the fields the page uses are decoded; jobs are skipped.

use chrono::{DateTime, Utc};
use gannin_ci_metrics::Outcome;
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;

/// `ActionsHistory.currentVersion` in the Swift app.
pub const CURRENT_VERSION: i64 = 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct History {
    pub version: i64,
    pub org_login: String,
    pub repositories: HashMap<String, Repository>,
    /// Keyed by run ID; Swift writes `[Int: WorkflowRun]` with string keys.
    pub runs: HashMap<String, WorkflowRun>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub covered_from: DateTime<Utc>,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct WorkflowRun {
    pub repo: String,
    pub attempt: i64,
    pub status: String,
    pub conclusion: Option<String>,
    pub created_at: DateTime<Utc>,
    pub started_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

impl WorkflowRun {
    pub fn short_name(&self) -> &str {
        self.repo.rsplit('/').next().unwrap_or(&self.repo)
    }
}

impl gannin_ci_metrics::Run for WorkflowRun {
    fn repo(&self) -> &str {
        &self.repo
    }
    fn outcome(&self) -> Outcome {
        gannin_ci_metrics::outcome(&self.status, self.conclusion.as_deref())
    }
    fn attempt(&self) -> i64 {
        self.attempt
    }
    fn created(&self) -> f64 {
        crate::metrics::seconds(self.created_at)
    }
    fn duration(&self) -> Option<f64> {
        let started = self.started_at.map(crate::metrics::seconds);
        gannin_ci_metrics::duration(self.outcome(), started, crate::metrics::seconds(self.updated_at))
    }
}

pub fn cache_path(org: &str) -> PathBuf {
    crate::cache::path(crate::cache::Kind::Actions, org)
}

/// The orgs the pilot knows: those of folders opened here, those with
/// settings of their own, and those with caches from before they moved into
/// their harness. By name, once each.
pub fn orgs() -> Vec<String> {
    let mut orgs: Vec<String> = Vec::new();
    let found = crate::folders::recent().into_iter().filter_map(|r| r.org);
    for org in found.chain(crate::projects::orgs_with_settings()).chain(crate::cache::fallback_orgs()) {
        if !org.is_empty() && !orgs.iter().any(|o| o.eq_ignore_ascii_case(&org)) {
            orgs.push(org);
        }
    }
    orgs.sort_by_key(|org| org.to_lowercase());
    orgs
}

pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
