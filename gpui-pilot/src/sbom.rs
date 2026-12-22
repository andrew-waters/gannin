//! Software Bill of Materials (SBOM) & deployment topology, stored in a
//! top-level `sbom/` directory of each project's harness so everyone and every
//! agent session reads the same inventory:
//!
//! - `sbom/README.md`: format and conventions.
//! - `sbom/config.json`: team overrides (extra/excluded repos, repo roles,
//!   image-to-component mappings, environment path rules, ignored paths).
//! - `sbom/repos/<owner>__<repo>.json`: per-repo detected applications and
//!   packages, direct dependencies with lockfile-resolved versions, and merged
//!   GitHub Dependency Graph entries, each carrying provenance.
//! - `sbom/deployments/<owner>__<repo>.json`: per-k8s-repo Kustomize overlays
//!   and Helm charts, workloads, pinned images, and links back to code apps.
//!
//! Reads go through `harness_git::snapshot_prefix` (local git, no API cost).
//! Writes confirm first in the UI and commit through `review_record::commit_files`.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub const ROOT_PREFIX: &str = "sbom/";
pub const README_PATH: &str = "sbom/README.md";
pub const CONFIG_PATH: &str = "sbom/config.json";
pub const REPOS_PREFIX: &str = "sbom/repos/";
pub const DEPLOYMENTS_PREFIX: &str = "sbom/deployments/";

pub const SCHEMA_VERSION: u32 = 1;

pub const DEFAULT_README: &str = "\
# SBOM

Software bill of materials and deployment topology for this project's repos, kept by Gannin
(Security › SBOM) as JSON so everyone and every agent session reads the same inventory.

- `config.json`: Team overrides — extra/excluded repos, repo roles, Kustomize/Helm environment
  rules, container image to component mappings, and ignored paths.
- `repos/<owner>__<repo>.json`: One file per repo — head commit, detected applications and
  packages (Go, JS/TS including pnpm workspaces), direct dependencies with lockfile-resolved
  versions, and merged GitHub Dependency Graph entries, each carrying provenance.
- `deployments/<owner>__<repo>.json`: One file per Kubernetes repo (Kustomize overlays and
  Helm charts) — workloads, pinned images, charts, and links back to code components.
";

/// `owner/name` -> `owner__name` (safe filename stem).
pub fn repo_slug(repo: &str) -> String {
    let mut out = String::with_capacity(repo.len() + 2);
    for ch in repo.chars() {
        if ch == '/' {
            out.push_str("__");
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    out
}

pub fn repo_path(repo: &str) -> String {
    format!("{REPOS_PREFIX}{}.json", repo_slug(repo))
}

pub fn deployment_path(repo: &str) -> String {
    format!("{DEPLOYMENTS_PREFIX}{}.json", repo_slug(repo))
}

// MARK: - Core model

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProvenanceSource {
    Manifest,
    Lockfile,
    GithubDependencyGraph,
    Kustomize,
    Helm,
    Dockerfile,
    Manual,
    Agent,
}

impl ProvenanceSource {
    pub fn label(self) -> &'static str {
        match self {
            ProvenanceSource::Manifest => "manifest",
            ProvenanceSource::Lockfile => "lockfile",
            ProvenanceSource::GithubDependencyGraph => "github-sbom",
            ProvenanceSource::Kustomize => "kustomize",
            ProvenanceSource::Helm => "helm",
            ProvenanceSource::Dockerfile => "dockerfile",
            ProvenanceSource::Manual => "manual",
            ProvenanceSource::Agent => "agent",
        }
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub struct Provenance {
    pub source: ProvenanceSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Provenance {
    pub fn new(source: ProvenanceSource, file: Option<String>, detail: Option<String>) -> Self {
        Self { source, file, detail }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Ecosystem {
    Go,
    Npm,
    Oci,
    Helm,
    GithubActions,
    Other,
}

impl Ecosystem {
    pub fn title(self) -> &'static str {
        match self {
            Ecosystem::Go => "Go",
            Ecosystem::Npm => "JS/TS",
            Ecosystem::Oci => "Container",
            Ecosystem::Helm => "Helm",
            Ecosystem::GithubActions => "GitHub Actions",
            Ecosystem::Other => "Other",
        }
    }

    pub fn purl_type(self) -> &'static str {
        match self {
            Ecosystem::Go => "golang",
            Ecosystem::Npm => "npm",
            Ecosystem::Oci => "oci",
            Ecosystem::Helm => "helm",
            Ecosystem::GithubActions => "githubactions",
            Ecosystem::Other => "generic",
        }
    }

    pub fn from_purl_type(kind: &str) -> Self {
        match kind.to_ascii_lowercase().as_str() {
            "golang" | "go" => Ecosystem::Go,
            "npm" => Ecosystem::Npm,
            "oci" | "docker" => Ecosystem::Oci,
            "helm" => Ecosystem::Helm,
            "githubactions" => Ecosystem::GithubActions,
            _ => Ecosystem::Other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentKind {
    Application,
    Package,
    Library,
    Repository,
}

impl ComponentKind {
    pub fn title(self) -> &'static str {
        match self {
            ComponentKind::Application => "App",
            ComponentKind::Package => "Package",
            ComponentKind::Library => "Library",
            ComponentKind::Repository => "Repo",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DepScope {
    Runtime,
    Dev,
    Optional,
    Peer,
    Build,
}

impl DepScope {
    pub fn label(self) -> &'static str {
        match self {
            DepScope::Runtime => "runtime",
            DepScope::Dev => "dev",
            DepScope::Optional => "optional",
            DepScope::Peer => "peer",
            DepScope::Build => "build",
        }
    }
}

fn default_scope() -> DepScope {
    DepScope::Runtime
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RepoRole {
    Code,
    Monorepo,
    K8sInfra,
    Mixed,
    Unknown,
}

impl RepoRole {
    pub fn title(self) -> &'static str {
        match self {
            RepoRole::Code => "Code",
            RepoRole::Monorepo => "Monorepo",
            RepoRole::K8sInfra => "K8s Infra",
            RepoRole::Mixed => "Mixed",
            RepoRole::Unknown => "Unknown",
        }
    }
}

/// Builds a canonical Package URL (`purl`) for a dependency.
pub fn build_purl(ecosystem: Ecosystem, name: &str, version: Option<&str>) -> String {
    let encoded_name = if ecosystem == Ecosystem::Npm && name.starts_with('@') {
        name.replacen('@', "%40", 1)
    } else {
        name.to_string()
    };
    let kind = ecosystem.purl_type();
    match version.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => format!("pkg:{kind}/{encoded_name}@{v}"),
        None => format!("pkg:{kind}/{encoded_name}"),
    }
}

/// Parses `(ecosystem, name, version)` from a Package URL (`pkg:type/name@version`).
pub fn parse_purl(purl: &str) -> Option<(Ecosystem, String, Option<String>)> {
    let rest = purl.strip_prefix("pkg:")?;
    // Strip qualifiers (`?foo=bar`) and subpath (`#sub`) for identity matching.
    let without_frag = rest.split('#').next().unwrap_or(rest);
    let core = without_frag.split('?').next().unwrap_or(without_frag);
    let (kind, remainder) = core.split_once('/')?;
    let ecosystem = Ecosystem::from_purl_type(kind);
    let (raw_name, version) = match remainder.rsplit_once('@') {
        Some((n, v)) if !n.is_empty() && !v.is_empty() => (n, Some(v.to_string())),
        _ => (remainder, None),
    };
    let name = raw_name.replace("%40", "@").replace("%2F", "/").replace("%2f", "/");
    if name.is_empty() {
        return None;
    }
    Some((ecosystem, name, version))
}

/// A single direct dependency on a component, with resolved version & provenance.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Dependency {
    pub purl: String,
    pub name: String,
    pub ecosystem: Ecosystem,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved: Option<String>,
    #[serde(default = "default_scope")]
    pub scope: DepScope,
    /// Non-empty when two provenance sources disagree on the resolved version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_conflict: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance: Vec<Provenance>,
}

impl Dependency {
    pub fn add_provenance(&mut self, prov: Provenance) {
        if !self.provenance.contains(&prov) {
            self.provenance.push(prov);
            self.provenance.sort();
        }
    }
}

/// An application, workspace package, or Go module discovered inside a repo.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Component {
    pub id: String,
    pub name: String,
    pub kind: ComponentKind,
    pub ecosystem: Ecosystem,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frameworks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub base_images: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub internal_dependencies: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<Dependency>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance: Vec<Provenance>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct RepoSbom {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub repo: String,
    pub branch: String,
    pub commit: String,
    pub scanned_at: DateTime<Utc>,
    pub role: RepoRole,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github_dependency_graph: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub components: Vec<Component>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl RepoSbom {
    pub fn path(&self) -> String {
        repo_path(&self.repo)
    }

    pub fn total_dependencies(&self) -> usize {
        self.components.iter().map(|c| c.dependencies.len()).sum()
    }

    pub fn app_count(&self) -> usize {
        self.components.iter().filter(|c| c.kind == ComponentKind::Application).count()
    }

    pub fn to_pretty_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }
}

// MARK: - Kubernetes Deployments

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeploymentTool {
    Kustomize,
    Helm,
    RawManifest,
}

impl DeploymentTool {
    pub fn title(self) -> &'static str {
        match self {
            DeploymentTool::Kustomize => "Kustomize",
            DeploymentTool::Helm => "Helm",
            DeploymentTool::RawManifest => "Manifest",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ContainerImage {
    pub image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    pub purl: String,
    /// Linked component ID (`owner/repo:path`) or `"third-party"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_component: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance: Vec<Provenance>,
}

impl ContainerImage {
    pub fn display_ref(&self) -> String {
        match (&self.tag, &self.digest) {
            (Some(t), Some(d)) => format!("{}:{t}@{d}", self.image),
            (Some(t), None) => format!("{}:{t}", self.image),
            (None, Some(d)) => format!("{}@{d}", self.image),
            (None, None) => self.image.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct HelmChartRef {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    pub purl: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance: Vec<Provenance>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct WorkloadDeployment {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub tool: DeploymentTool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub path: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ContainerImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub charts: Vec<HelmChartRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provenance: Vec<Provenance>,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct DeploymentSbom {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub repo: String,
    pub branch: String,
    pub commit: String,
    pub scanned_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub workloads: Vec<WorkloadDeployment>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

impl DeploymentSbom {
    pub fn path(&self) -> String {
        deployment_path(&self.repo)
    }

    pub fn to_pretty_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }
}

// MARK: - Config (`sbom/config.json`)

#[derive(Clone, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SbomConfig {
    /// Additional repos (`owner/name`) to scan alongside `.gannin/project.json`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub extra_repos: Vec<String>,
    /// Repos to skip when scanning.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub excluded_repos: Vec<String>,
    /// Explicit repo role overrides (`owner/repo` -> role).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub repo_roles: BTreeMap<String, RepoRole>,
    /// Container image name (or suffix) -> component ID (`owner/repo:path`) or `"third-party"`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub image_mappings: BTreeMap<String, String>,
    /// Path substring -> environment name (e.g. `"overlays/production"` -> `"prod"`).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub environment_rules: BTreeMap<String, String>,
    /// Path prefixes inside repos to ignore during scanning.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignored_paths: Vec<String>,
}

impl SbomConfig {
    pub fn to_pretty_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }
}

// MARK: - Book (everything loaded from a harness's `sbom/`)

#[derive(Default, Clone, Debug)]
pub struct Book {
    pub config: SbomConfig,
    pub repos: Vec<RepoSbom>,
    pub deployments: Vec<DeploymentSbom>,
    /// Repos listed in `.gannin/project.json` for this harness.
    pub project_repos: Vec<String>,
    pub has_readme: bool,
}

impl Book {
    /// All repos to scan: project's repos + `config.extra_repos` - `config.excluded_repos`.
    pub fn target_repos(&self) -> Vec<String> {
        let excluded: HashSet<String> = self.config.excluded_repos.iter().map(|r| r.to_lowercase()).collect();
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for repo in self.project_repos.iter().chain(&self.config.extra_repos) {
            let trimmed = repo.trim();
            if trimmed.is_empty() || !trimmed.contains('/') {
                continue;
            }
            let lower = trimmed.to_lowercase();
            if excluded.contains(&lower) || !seen.insert(lower) {
                continue;
            }
            out.push(trimmed.to_string());
        }
        out.sort_by_key(|r| r.to_lowercase());
        out
    }

    pub fn repo(&self, name: &str) -> Option<&RepoSbom> {
        self.repos.iter().find(|r| r.repo.eq_ignore_ascii_case(name))
    }

    /// Every component ID across all scanned repos, sorted.
    pub fn all_component_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.repos.iter().flat_map(|r| r.components.iter().map(|c| c.id.clone())).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Environments where a given component ID is deployed (from `deployments`).
    pub fn environments_for_component(&self, component_id: &str) -> Vec<String> {
        let mut envs: BTreeSet<String> = BTreeSet::new();
        for dep in &self.deployments {
            for workload in &dep.workloads {
                if workload.images.iter().any(|img| img.linked_component.as_deref() == Some(component_id)) {
                    envs.insert(workload.environment.clone().unwrap_or_else(|| "default".into()));
                }
            }
        }
        envs.into_iter().collect()
    }

    /// Environments where any component belonging to `repo` is deployed.
    pub fn environments_for_repo(&self, repo: &str) -> Vec<String> {
        let Some(sbom) = self.repo(repo) else { return Vec::new() };
        let ids: HashSet<&str> = sbom.components.iter().map(|c| c.id.as_str()).collect();
        let mut envs: BTreeSet<String> = BTreeSet::new();
        for dep in &self.deployments {
            for workload in &dep.workloads {
                if workload.images.iter().any(|img| img.linked_component.as_deref().is_some_and(|id| ids.contains(id))) {
                    envs.insert(workload.environment.clone().unwrap_or_else(|| "default".into()));
                }
            }
        }
        envs.into_iter().collect()
    }
}

/// Cross-repo aggregated dependency view row (for the Dependencies tab).
#[derive(Clone, Debug)]
pub struct CrossRepoDep {
    pub name: String,
    pub ecosystem: Ecosystem,
    pub versions: Vec<String>,
    pub has_drift: bool,
    pub has_conflict: bool,
    pub uses: Vec<DepUsage>,
    pub sources: Vec<ProvenanceSource>,
}

#[derive(Clone, Debug)]
pub struct DepUsage {
    pub repo: String,
    pub component_id: String,
    pub component_name: String,
    pub declared: Option<String>,
    pub resolved: Option<String>,
    pub scope: DepScope,
    pub version_conflict: Option<String>,
    pub provenance: Vec<Provenance>,
    pub environments: Vec<String>,
}

impl Book {
    /// Groups direct dependencies across all repos by `(ecosystem, name)`.
    pub fn cross_repo_dependencies(&self) -> Vec<CrossRepoDep> {
        let mut groups: BTreeMap<(Ecosystem, String), Vec<DepUsage>> = BTreeMap::new();
        for repo in &self.repos {
            for comp in &repo.components {
                let envs = self.environments_for_component(&comp.id);
                for dep in &comp.dependencies {
                    groups.entry((dep.ecosystem, dep.name.clone())).or_default().push(DepUsage {
                        repo: repo.repo.clone(),
                        component_id: comp.id.clone(),
                        component_name: comp.name.clone(),
                        declared: dep.declared.clone(),
                        resolved: dep.resolved.clone(),
                        scope: dep.scope,
                        version_conflict: dep.version_conflict.clone(),
                        provenance: dep.provenance.clone(),
                        environments: envs.clone(),
                    });
                }
            }
        }
        groups
            .into_iter()
            .map(|((ecosystem, name), mut uses)| {
                uses.sort_by(|a, b| a.repo.cmp(&b.repo).then_with(|| a.component_name.cmp(&b.component_name)));
                let mut versions: BTreeSet<String> = BTreeSet::new();
                let mut sources: BTreeSet<ProvenanceSource> = BTreeSet::new();
                let mut has_conflict = false;
                for u in &uses {
                    if let Some(v) = u.resolved.as_deref().or(u.declared.as_deref()) {
                        versions.insert(v.to_string());
                    }
                    if u.version_conflict.is_some() {
                        has_conflict = true;
                    }
                    for p in &u.provenance {
                        sources.insert(p.source);
                    }
                }
                let versions: Vec<String> = versions.into_iter().collect();
                let has_drift = versions.len() > 1;
                CrossRepoDep { name, ecosystem, versions, has_drift, has_conflict, uses, sources: sources.into_iter().collect() }
            })
            .collect()
    }
}

// MARK: - Harness I/O

#[derive(Deserialize)]
struct ProjectFileRepos {
    #[serde(default)]
    repos: Vec<String>,
}

/// Reads the harness's `sbom/` directory and `.gannin/project.json` via local git.
/// Blocking: call off the main thread.
pub fn load(org: &str, harness: &str) -> Result<Book, String> {
    let sbom_snap = crate::harness_git::snapshot_prefix(org, harness, ROOT_PREFIX).ok_or_else(|| format!("Couldn't read {harness} with git."))?;
    let project_repos = crate::harness_git::snapshot(org, harness)
        .and_then(|s| s.file(".gannin/project.json").and_then(|t| serde_json::from_str::<ProjectFileRepos>(t).ok()))
        .map(|p| p.repos)
        .unwrap_or_default();

    let has_readme = sbom_snap.file(README_PATH).is_some();
    let config = sbom_snap.file(CONFIG_PATH).and_then(|t| serde_json::from_str::<SbomConfig>(t).ok()).unwrap_or_default();

    let mut repos: Vec<RepoSbom> = sbom_snap.under(REPOS_PREFIX).filter_map(|(_, text)| serde_json::from_str(text).ok()).collect();
    repos.sort_by_key(|r| r.repo.to_lowercase());

    let mut deployments: Vec<DeploymentSbom> = sbom_snap.under(DEPLOYMENTS_PREFIX).filter_map(|(_, text)| serde_json::from_str(text).ok()).collect();
    deployments.sort_by_key(|d| d.repo.to_lowercase());

    Ok(Book { config, repos, deployments, project_repos, has_readme })
}

/// Commits scanned repo and deployment SBOM files to `sbom/` in one commit.
pub fn save_scan(org: &str, harness: &str, repos: &[RepoSbom], deployments: &[DeploymentSbom], write_readme: bool) -> Result<Option<String>, String> {
    let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
    let mut additions: Vec<(String, String)> = Vec::new();
    if write_readme {
        additions.push((README_PATH.to_string(), DEFAULT_README.to_string()));
    }
    for repo in repos {
        additions.push((repo.path(), repo.to_pretty_json()));
    }
    for dep in deployments {
        additions.push((dep.path(), dep.to_pretty_json()));
    }
    if additions.is_empty() {
        return Ok(None);
    }
    let headline = match (repos.len(), deployments.len()) {
        (1, 0) => format!("Update SBOM for {}", repos[0].repo),
        (0, 1) => format!("Update deployment SBOM for {}", deployments[0].repo),
        (r, d) if d > 0 => format!("Update SBOM ({r} repos, {d} k8s)"),
        (r, _) => format!("Update SBOM ({r} repos)"),
    };
    let result = crate::review_record::commit_files(&token, harness, &headline, &additions, &[])?;
    crate::harness_git::refetch(org, harness);
    Ok(result)
}

/// Commits `sbom/config.json` (and optionally refreshed deployment links) to the harness.
pub fn save_config(org: &str, harness: &str, config: &SbomConfig, deployments: &[DeploymentSbom], write_readme: bool, headline: &str) -> Result<Option<String>, String> {
    let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
    let mut additions = vec![(CONFIG_PATH.to_string(), config.to_pretty_json())];
    if write_readme {
        additions.push((README_PATH.to_string(), DEFAULT_README.to_string()));
    }
    for dep in deployments {
        additions.push((dep.path(), dep.to_pretty_json()));
    }
    let result = crate::review_record::commit_files(&token, harness, headline, &additions, &[])?;
    crate::harness_git::refetch(org, harness);
    Ok(result)
}

// MARK: - GitHub Dependency Graph SPDX parsing & merge

/// Fetches GitHub's SPDX 2.3 SBOM (`GET /repos/{owner}/{repo}/dependency-graph/sbom`).
/// Returns `(deps, status_note)`.
pub fn fetch_github_sbom(token: &str, repo: &str) -> (Vec<Dependency>, String) {
    let path = format!("repos/{repo}/dependency-graph/sbom");
    match crate::github::rest_get(token, &path) {
        Ok(value) => {
            let deps = parse_github_spdx(&value);
            let status = format!("ok ({} direct)", deps.len());
            (deps, status)
        }
        Err((404, _)) => (Vec::new(), "disabled".into()),
        Err((403, _)) => (Vec::new(), "no-access".into()),
        Err((code, msg)) => {
            let short: String = msg.chars().take(80).collect();
            (Vec::new(), format!("error ({code}): {short}"))
        }
    }
}

/// Parses direct dependencies from GitHub's SPDX 2.3 JSON response.
/// Uses `DESCRIBES` -> `DEPENDS_ON` relationships when present so we keep
/// direct dependencies (and falls back to all packages with PURLs if GitHub
/// omits relationships).
pub fn parse_github_spdx(value: &Value) -> Vec<Dependency> {
    let sbom = value.get("sbom").unwrap_or(value);
    let packages = sbom.get("packages").and_then(Value::as_array).cloned().unwrap_or_default();
    let relationships = sbom.get("relationships").and_then(Value::as_array).cloned().unwrap_or_default();

    // Find the root SPDX element(s) described by the document.
    let mut described: HashSet<String> = HashSet::new();
    for rel in &relationships {
        if rel["relationshipType"].as_str() == Some("DESCRIBES") {
            if let Some(target) = rel["relatedSpdxElement"].as_str() {
                described.insert(target.to_string());
            }
        }
    }
    // Direct dependencies are elements that a root element DEPENDS_ON.
    let mut direct_ids: HashSet<String> = HashSet::new();
    if !described.is_empty() {
        for rel in &relationships {
            if rel["relationshipType"].as_str() == Some("DEPENDS_ON") {
                if let (Some(from), Some(to)) = (rel["spdxElementId"].as_str(), rel["relatedSpdxElement"].as_str()) {
                    if described.contains(from) {
                        direct_ids.insert(to.to_string());
                    }
                }
            }
        }
    }

    let filter_by_direct = !direct_ids.is_empty();
    let mut out = Vec::new();
    let mut seen_purls = HashSet::new();

    for pkg in &packages {
        let spdx_id = pkg["SPDXID"].as_str().unwrap_or_default();
        if described.contains(spdx_id) {
            continue;
        }
        if filter_by_direct && !direct_ids.contains(spdx_id) {
            continue;
        }
        let purl = pkg["externalRefs"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["referenceType"].as_str() == Some("purl"))
            .and_then(|r| r["referenceLocator"].as_str())
            .map(str::to_string);
        let Some(purl) = purl else { continue };
        if !seen_purls.insert(purl.clone()) {
            continue;
        }
        let Some((ecosystem, name, purl_version)) = parse_purl(&purl) else { continue };
        let version = pkg["versionInfo"].as_str().map(str::trim).filter(|v| !v.is_empty() && *v != "NOASSERTION").map(str::to_string).or(purl_version);
        let canonical_purl = build_purl(ecosystem, &name, version.as_deref());
        out.push(Dependency {
            purl: canonical_purl,
            name,
            ecosystem,
            declared: None,
            resolved: version,
            scope: DepScope::Runtime,
            version_conflict: None,
            provenance: vec![Provenance::new(ProvenanceSource::GithubDependencyGraph, None, (!spdx_id.is_empty()).then(|| spdx_id.to_string()))],
        });
    }

    out.sort_by(|a, b| a.ecosystem.cmp(&b.ecosystem).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Normalizes a version string for comparison (`v1.2.3` vs `1.2.3`).
fn norm_version(v: &str) -> &str {
    v.trim().strip_prefix('v').unwrap_or(v.trim())
}

/// Merges GitHub Dependency Graph dependencies into a scanned `RepoSbom`,
/// preserving provenance on every matched dep and flagging resolved version
/// disagreements. Any GitHub-only dependencies (e.g. GitHub Actions or
/// ecosystems without a native parser yet) are attached to a repository-level
/// component tagged with `github-dependency-graph` provenance.
pub fn merge_github_sbom(repo: &mut RepoSbom, gh_deps: Vec<Dependency>) {
    if gh_deps.is_empty() {
        return;
    }
    let mut unmatched = Vec::new();
    for gh in gh_deps {
        let mut matched_any = false;
        for comp in &mut repo.components {
            for dep in &mut comp.dependencies {
                if dep.ecosystem == gh.ecosystem && dep.name.eq_ignore_ascii_case(&gh.name) {
                    matched_any = true;
                    if let Some(gh_ver) = &gh.resolved {
                        match &dep.resolved {
                            Some(ours) if norm_version(ours) != norm_version(gh_ver) => {
                                dep.version_conflict = Some(format!("github-sbom: {gh_ver}"));
                            }
                            None => {
                                dep.resolved = Some(gh_ver.clone());
                                dep.purl = build_purl(dep.ecosystem, &dep.name, Some(gh_ver));
                            }
                            _ => {}
                        }
                    }
                    for prov in &gh.provenance {
                        dep.add_provenance(prov.clone());
                    }
                }
            }
        }
        if !matched_any {
            unmatched.push(gh);
        }
    }

    if !unmatched.is_empty() {
        // Group GitHub-only deps into a repository component (or append to an existing one).
        let repo_comp_id = format!("{}:github-sbom", repo.repo);
        if let Some(existing) = repo.components.iter_mut().find(|c| c.id == repo_comp_id) {
            existing.dependencies.extend(unmatched);
            existing.dependencies.sort_by(|a, b| a.ecosystem.cmp(&b.ecosystem).then_with(|| a.name.cmp(&b.name)));
        } else {
            let repo_name = repo.repo.split('/').last().unwrap_or(&repo.repo).to_string();
            let primary_eco = unmatched.first().map(|d| d.ecosystem).unwrap_or(Ecosystem::Other);
            repo.components.push(Component {
                id: repo_comp_id,
                name: format!("{repo_name} (GitHub SBOM)"),
                kind: ComponentKind::Repository,
                ecosystem: primary_eco,
                path: String::new(),
                runtime: None,
                frameworks: Vec::new(),
                base_images: Vec::new(),
                internal_dependencies: Vec::new(),
                dependencies: unmatched,
                provenance: vec![Provenance::new(ProvenanceSource::GithubDependencyGraph, None, None)],
            });
        }
    }
}

// MARK: - Linking K8s container images back to code components

/// Matches container images in `deployments` to code components across `repos`,
/// honoring `config.image_mappings` first and falling back to normalized name
/// matching against component names, paths, and repo names.
pub fn link_deployments(deployments: &mut [DeploymentSbom], repos: &[RepoSbom], config: &SbomConfig) {
    // Build lookup candidates from all discovered components.
    // Prefer Application components over generic Package/Library ones.
    let mut exact_keys: HashMap<String, String> = HashMap::new();
    let mut sorted_components: Vec<(&RepoSbom, &Component)> = repos.iter().flat_map(|r| r.components.iter().map(move |c| (r, c))).collect();
    sorted_components.sort_by_key(|(_, c)| match c.kind {
        ComponentKind::Application => 0,
        ComponentKind::Package => 1,
        ComponentKind::Library => 2,
        ComponentKind::Repository => 3,
    });

    let repo_app_counts: HashMap<&str, usize> = repos.iter().map(|r| (r.repo.as_str(), r.app_count())).collect();

    for (repo, comp) in &sorted_components {
        let short_repo = repo.repo.split('/').last().unwrap_or(&repo.repo).to_lowercase();
        let comp_name = comp.name.split('/').last().unwrap_or(&comp.name).to_lowercase();
        exact_keys.entry(comp.id.to_lowercase()).or_insert_with(|| comp.id.clone());
        exact_keys.entry(comp_name.clone()).or_insert_with(|| comp.id.clone());
        if !comp.path.is_empty() {
            if let Some(last_dir) = comp.path.split('/').last() {
                exact_keys.entry(last_dir.to_lowercase()).or_insert_with(|| comp.id.clone());
                exact_keys.entry(format!("{short_repo}-{last_dir}").to_lowercase()).or_insert_with(|| comp.id.clone());
            }
        }
        // Only bind bare repo name if the repo has <= 1 application (avoid ambiguous monorepo collisions).
        if repo_app_counts.get(repo.repo.as_str()).copied().unwrap_or(0) <= 1 {
            exact_keys.entry(short_repo.clone()).or_insert_with(|| comp.id.clone());
            exact_keys.entry(repo.repo.to_lowercase()).or_insert_with(|| comp.id.clone());
        }
    }

    for dep in deployments.iter_mut() {
        for workload in &mut dep.workloads {
            for img in &mut workload.images {
                // 1. Explicit manual mapping in `sbom/config.json` (exact image or suffix match).
                let lower_image = img.image.to_lowercase();
                let short_image = lower_image.rsplit('/').next().unwrap_or(&lower_image);
                let manual = config.image_mappings.iter().find_map(|(pattern, target)| {
                    let p = pattern.to_lowercase();
                    (lower_image == p || short_image == p || lower_image.ends_with(&format!("/{p}"))).then(|| target.clone())
                });
                if let Some(target) = manual {
                    img.linked_component = Some(target);
                    let prov = Provenance::new(ProvenanceSource::Manual, Some(CONFIG_PATH.into()), None);
                    if !img.provenance.contains(&prov) {
                        img.provenance.push(prov);
                    }
                    continue;
                }
                // 2. Heuristic match against detected code components.
                let last_two = lower_image.split('/').rev().take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/");
                if let Some(found) = exact_keys.get(&last_two).or_else(|| exact_keys.get(short_image)).or_else(|| exact_keys.get(&workload.name.to_lowercase())) {
                    img.linked_component = Some(found.clone());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn purl_round_trip() {
        let p = build_purl(Ecosystem::Npm, "@types/node", Some("22.10.0"));
        assert_eq!(p, "pkg:npm/%40types/node@22.10.0");
        assert_eq!(parse_purl(&p), Some((Ecosystem::Npm, "@types/node".into(), Some("22.10.0".into()))));

        let g = build_purl(Ecosystem::Go, "github.com/gin-gonic/gin", Some("v1.10.0"));
        assert_eq!(g, "pkg:golang/github.com/gin-gonic/gin@v1.10.0");
        assert_eq!(parse_purl(&g), Some((Ecosystem::Go, "github.com/gin-gonic/gin".into(), Some("v1.10.0".into()))));
    }

    #[test]
    fn github_spdx_parses_direct_only_and_merges_provenance() {
        let spdx = json!({
            "sbom": {
                "packages": [
                    { "SPDXID": "SPDXRef-Root", "name": "ctrl-hub/api" },
                    {
                        "SPDXID": "SPDXRef-go-gin",
                        "name": "github.com/gin-gonic/gin",
                        "versionInfo": "1.10.0",
                        "externalRefs": [{ "referenceType": "purl", "referenceLocator": "pkg:golang/github.com/gin-gonic/gin@1.10.0" }]
                    },
                    {
                        "SPDXID": "SPDXRef-transitive",
                        "name": "github.com/leodido/go-urn",
                        "versionInfo": "1.4.0",
                        "externalRefs": [{ "referenceType": "purl", "referenceLocator": "pkg:golang/github.com/leodido/go-urn@1.4.0" }]
                    },
                    {
                        "SPDXID": "SPDXRef-action",
                        "name": "actions/checkout",
                        "versionInfo": "4",
                        "externalRefs": [{ "referenceType": "purl", "referenceLocator": "pkg:githubactions/actions/checkout@4" }]
                    }
                ],
                "relationships": [
                    { "spdxElementId": "SPDXRef-DOCUMENT", "relationshipType": "DESCRIBES", "relatedSpdxElement": "SPDXRef-Root" },
                    { "spdxElementId": "SPDXRef-Root", "relationshipType": "DEPENDS_ON", "relatedSpdxElement": "SPDXRef-go-gin" },
                    { "spdxElementId": "SPDXRef-Root", "relationshipType": "DEPENDS_ON", "relatedSpdxElement": "SPDXRef-action" },
                    { "spdxElementId": "SPDXRef-go-gin", "relationshipType": "DEPENDS_ON", "relatedSpdxElement": "SPDXRef-transitive" }
                ]
            }
        });
        let gh_deps = parse_github_spdx(&spdx);
        assert_eq!(gh_deps.len(), 2);
        assert!(gh_deps.iter().any(|d| d.name == "github.com/gin-gonic/gin"));
        assert!(gh_deps.iter().any(|d| d.name == "actions/checkout" && d.ecosystem == Ecosystem::GithubActions));

        let mut repo = RepoSbom {
            schema_version: 1,
            repo: "ctrl-hub/api".into(),
            branch: "main".into(),
            commit: "abc123".into(),
            scanned_at: Utc::now(),
            role: RepoRole::Code,
            github_dependency_graph: Some("ok".into()),
            components: vec![Component {
                id: "ctrl-hub/api".into(),
                name: "api".into(),
                kind: ComponentKind::Application,
                ecosystem: Ecosystem::Go,
                path: String::new(),
                runtime: Some("go 1.24".into()),
                frameworks: vec!["go-cmd".into()],
                base_images: Vec::new(),
                internal_dependencies: Vec::new(),
                dependencies: vec![Dependency {
                    purl: "pkg:golang/github.com/gin-gonic/gin@v1.10.0".into(),
                    name: "github.com/gin-gonic/gin".into(),
                    ecosystem: Ecosystem::Go,
                    declared: Some("v1.10.0".into()),
                    resolved: Some("v1.10.0".into()),
                    scope: DepScope::Runtime,
                    version_conflict: None,
                    provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some("go.mod".into()), None)],
                }],
                provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some("go.mod".into()), None)],
            }],
            warnings: Vec::new(),
        };

        merge_github_sbom(&mut repo, gh_deps);
        let gin = &repo.components[0].dependencies[0];
        assert!(gin.version_conflict.is_none());
        assert_eq!(gin.provenance.len(), 2);
        assert!(gin.provenance.iter().any(|p| p.source == ProvenanceSource::GithubDependencyGraph));
        // Unmatched GitHub Actions dep landed on repository component
        assert_eq!(repo.components.len(), 2);
        assert_eq!(repo.components[1].dependencies[0].name, "actions/checkout");
    }

    #[test]
    fn link_deployments_matches_manual_and_heuristic() {
        let repos = vec![RepoSbom {
            schema_version: 1,
            repo: "ctrl-hub/billing-api".into(),
            branch: "main".into(),
            commit: "111".into(),
            scanned_at: Utc::now(),
            role: RepoRole::Code,
            github_dependency_graph: None,
            components: vec![Component {
                id: "ctrl-hub/billing-api:cmd/server".into(),
                name: "billing-api".into(),
                kind: ComponentKind::Application,
                ecosystem: Ecosystem::Go,
                path: "cmd/server".into(),
                runtime: None,
                frameworks: Vec::new(),
                base_images: Vec::new(),
                internal_dependencies: Vec::new(),
                dependencies: Vec::new(),
                provenance: Vec::new(),
            }],
            warnings: Vec::new(),
        }];
        let mut config = SbomConfig::default();
        config.image_mappings.insert("postgres".into(), "third-party".into());

        let mut deployments = vec![DeploymentSbom {
            schema_version: 1,
            repo: "ctrl-hub/infra.k8s".into(),
            branch: "main".into(),
            commit: "222".into(),
            scanned_at: Utc::now(),
            workloads: vec![WorkloadDeployment {
                id: "prod/billing/Deployment/billing-api".into(),
                name: "billing-api".into(),
                kind: "Deployment".into(),
                tool: DeploymentTool::Kustomize,
                environment: Some("prod".into()),
                namespace: Some("billing".into()),
                path: "overlays/prod/billing".into(),
                images: vec![
                    ContainerImage {
                        image: "ghcr.io/ctrl-hub/billing-api".into(),
                        tag: Some("v1.4.2".into()),
                        digest: None,
                        container: Some("api".into()),
                        purl: "pkg:oci/ghcr.io/ctrl-hub/billing-api@v1.4.2".into(),
                        linked_component: None,
                        provenance: Vec::new(),
                    },
                    ContainerImage {
                        image: "postgres".into(),
                        tag: Some("16-alpine".into()),
                        digest: None,
                        container: Some("db".into()),
                        purl: "pkg:oci/postgres@16-alpine".into(),
                        linked_component: None,
                        provenance: Vec::new(),
                    },
                ],
                charts: Vec::new(),
                provenance: Vec::new(),
            }],
            warnings: Vec::new(),
        }];

        link_deployments(&mut deployments, &repos, &config);
        assert_eq!(deployments[0].workloads[0].images[0].linked_component.as_deref(), Some("ctrl-hub/billing-api:cmd/server"));
        assert_eq!(deployments[0].workloads[0].images[1].linked_component.as_deref(), Some("third-party"));
    }
}
