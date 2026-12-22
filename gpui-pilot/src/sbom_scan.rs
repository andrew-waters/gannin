//! Automated SBOM & deployment scanners for repositories in a harness project.
//!
//! Fetches default-branch trees and manifest/lockfile/k8s blobs from GitHub
//! (no local clones required), parses:
//! - Go (`go.work`, `go.mod`, `cmd/*/main.go`, `Dockerfile`)
//! - JS/TS (`package.json`, `pnpm-workspace.yaml` with catalogs, `pnpm-lock.yaml` v6/v9, `package-lock.json`, `yarn.lock`)
//! - Kubernetes deployments (Kustomize overlays + `images:`/`patches`/`helmCharts`, Helm `Chart.yaml` + `values*.yaml`, Flux `HelmRelease`, ArgoCD `Application`)
//! - GitHub Dependency Graph SPDX SBOM (merged with explicit provenance)
//!
//! All network calls are blocking; call off the main thread.

use crate::sbom::{
    self, build_purl, Component, ComponentKind, ContainerImage, DepScope, Dependency, DeploymentSbom, DeploymentTool, Ecosystem, HelmChartRef, Provenance, ProvenanceSource, RepoRole, RepoSbom, SbomConfig, WorkloadDeployment, SCHEMA_VERSION,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Result of scanning a single repository.
#[derive(Clone, Debug)]
pub struct ScanOutcome {
    pub repo_sbom: RepoSbom,
    pub deployment_sbom: Option<DeploymentSbom>,
    /// True when the repo's head commit matched the previous scan and was skipped.
    pub unchanged: bool,
}

/// Scans `repo` (`owner/name`) at its default branch, skipping the scan if
/// `previous` already covers the same commit (unless `force` is true).
pub fn scan_repo(token: &str, repo: &str, config: &SbomConfig, previous: Option<&RepoSbom>, prev_deploy: Option<&DeploymentSbom>, force: bool) -> Result<ScanOutcome, String> {
    let (owner, name) = repo.split_once('/').ok_or_else(|| format!("{repo} isn't owner/name"))?;
    let (branch, commit) = fetch_head(token, owner, name)?;
    if !force {
        if let Some(prev) = previous {
            if prev.commit == commit {
                return Ok(ScanOutcome {
                    repo_sbom: prev.clone(),
                    deployment_sbom: prev_deploy.cloned(),
                    unchanged: true,
                });
            }
        }
    }

    let (all_paths, truncated) = fetch_tree(token, repo, &commit)?;
    let mut warnings = Vec::new();
    if truncated {
        warnings.push("GitHub truncated the recursive file tree; root manifests were checked as fallback.".into());
    }

    let mut filtered_paths: Vec<String> = all_paths
        .into_iter()
        .filter(|p| !is_ignored_path(p, &config.ignored_paths))
        .collect();
    if truncated {
        for fallback in ["go.mod", "go.work", "package.json", "pnpm-workspace.yaml", "pnpm-lock.yaml", "package-lock.json", "yarn.lock", "kustomization.yaml", "Chart.yaml", "Dockerfile"] {
            if !filtered_paths.iter().any(|p| p == fallback) {
                filtered_paths.push(fallback.to_string());
            }
        }
    }

    let wanted = select_interesting_paths(&filtered_paths);
    let blobs = fetch_blobs(token, owner, name, &commit, &wanted)?;

    let mut repo_sbom = analyze_code_repo(repo, &branch, &commit, &filtered_paths, &blobs, config, warnings);
    let deployment_sbom = analyze_k8s_repo(repo, &branch, &commit, &filtered_paths, &blobs, config);

    // Refine detected repo role (unless explicitly overridden in `sbom/config.json`).
    if let Some(&forced_role) = config.repo_roles.get(repo).or_else(|| config.repo_roles.iter().find(|(k, _)| k.eq_ignore_ascii_case(repo)).map(|(_, v)| v)) {
        repo_sbom.role = forced_role;
    } else if deployment_sbom.is_some() {
        repo_sbom.role = if repo_sbom.components.is_empty() { RepoRole::K8sInfra } else { RepoRole::Mixed };
    }

    // Fetch and merge GitHub's Dependency Graph SPDX SBOM with provenance.
    let (gh_deps, gh_status) = sbom::fetch_github_sbom(token, repo);
    repo_sbom.github_dependency_graph = Some(gh_status);
    sbom::merge_github_sbom(&mut repo_sbom, gh_deps);

    Ok(ScanOutcome { repo_sbom, deployment_sbom, unchanged: false })
}

// MARK: - GitHub API reads

fn fetch_head(token: &str, owner: &str, name: &str) -> Result<(String, String), String> {
    let data = crate::github::graphql(
        token,
        "query($owner: String!, $name: String!) { repository(owner: $owner, name: $name) { defaultBranchRef { name target { oid } } } }",
        json!({ "owner": owner, "name": name }),
    )
    .map_err(|e| e.to_string())?;
    let branch = data["repository"]["defaultBranchRef"]["name"].as_str().ok_or_else(|| format!("{owner}/{name} has no default branch"))?.to_string();
    let commit = data["repository"]["defaultBranchRef"]["target"]["oid"].as_str().ok_or_else(|| format!("{owner}/{name} has no head commit"))?.to_string();
    Ok((branch, commit))
}

fn fetch_tree(token: &str, repo: &str, commit: &str) -> Result<(Vec<String>, bool), String> {
    let path = format!("repos/{repo}/git/trees/{commit}?recursive=1");
    let value = crate::github::rest_get(token, &path).map_err(|(code, msg)| format!("GitHub tree fetch failed ({code}): {msg}"))?;
    let truncated = value["truncated"].as_bool().unwrap_or(false);
    let paths = value["tree"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["type"].as_str() == Some("blob"))
        .filter_map(|e| e["path"].as_str().map(str::to_string))
        .collect();
    Ok((paths, truncated))
}

/// Fetches text blobs in batches of 25 via GraphQL `object(expression:)`.
fn fetch_blobs(token: &str, owner: &str, name: &str, commit: &str, paths: &[String]) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    const BATCH: usize = 25;
    for chunk in paths.chunks(BATCH) {
        let mut decls = vec!["$owner: String!".to_string(), "$name: String!".to_string()];
        let mut selections = Vec::with_capacity(chunk.len());
        let mut vars = serde_json::Map::new();
        vars.insert("owner".into(), json!(owner));
        vars.insert("name".into(), json!(name));
        for (i, path) in chunk.iter().enumerate() {
            decls.push(format!("$e{i}: String!"));
            selections.push(format!("f{i}: object(expression: $e{i}) {{ ... on Blob {{ text }} }}"));
            vars.insert(format!("e{i}"), json!(format!("{commit}:{path}")));
        }
        let query = format!("query({}) {{ repository(owner: $owner, name: $name) {{ {} }} }}", decls.join(", "), selections.join(" "));
        let data = crate::github::graphql(token, &query, Value::Object(vars)).map_err(|e| e.to_string())?;
        if let Some(repo_obj) = data["repository"].as_object() {
            for (i, path) in chunk.iter().enumerate() {
                if let Some(text) = repo_obj.get(&format!("f{i}")).and_then(|v| v["text"].as_str()) {
                    out.insert(path.clone(), text.to_string());
                }
            }
        }
    }
    Ok(out)
}

fn is_ignored_path(path: &str, extra: &[String]) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    for seg in &segments[..segments.len().saturating_sub(1)] {
        if matches!(*seg, "node_modules" | "vendor" | ".git" | "dist" | "build" | ".next" | ".nuxt" | "target" | "testdata" | "__fixtures__" | ".pnpm-store") {
            return true;
        }
    }
    extra.iter().any(|prefix| {
        let p = prefix.trim_matches('/');
        !p.is_empty() && (path == p || path.starts_with(&format!("{p}/")))
    })
}

fn select_interesting_paths(all_paths: &[String]) -> Vec<String> {
    // Identify directories that look like Kubernetes / Kustomize / Helm roots so we
    // only pull YAML files that belong to k8s configs rather than every CI/doc YAML.
    let mut k8s_dirs: HashSet<String> = HashSet::new();
    let mut has_k8s_markers = false;
    for path in all_paths {
        let file = file_name(path);
        if is_kustomization_file(file) || is_chart_file(file) {
            has_k8s_markers = true;
            let dir = parent_dir(path);
            k8s_dirs.insert(dir.to_string());
            if let Some(up) = parent_dir_opt(dir) {
                k8s_dirs.insert(up.to_string());
            }
        }
    }

    let mut wanted = Vec::new();
    let mut k8s_yaml_count = 0usize;
    const MAX_K8S_YAMLS: usize = 350;

    for path in all_paths {
        let file = file_name(path);
        let lower_file = file.to_ascii_lowercase();
        let is_code_file = matches!(
            file,
            "go.mod" | "go.work" | "package.json" | "pnpm-workspace.yaml" | "pnpm-lock.yaml" | "package-lock.json" | "yarn.lock" | ".nvmrc" | ".node-version" | ".goreleaser.yml" | ".goreleaser.yaml"
        ) || lower_file == "dockerfile"
            || lower_file.starts_with("dockerfile.")
            || lower_file == "containerfile"
            || lower_file.starts_with("containerfile.");

        if is_code_file {
            wanted.push(path.clone());
            continue;
        }

        if is_kustomization_file(file) || is_chart_file(file) || is_values_file(path) {
            wanted.push(path.clone());
            continue;
        }

        if (lower_file.ends_with(".yaml") || lower_file.ends_with(".yml")) && !path.starts_with(".github/") && k8s_yaml_count < MAX_K8S_YAMLS {
            let in_k8s_tree = has_k8s_markers
                || is_k8s_path_hint(path)
                || k8s_dirs.iter().any(|d| d.is_empty() || path.starts_with(&format!("{d}/")));
            if in_k8s_tree {
                k8s_yaml_count += 1;
                wanted.push(path.clone());
            }
        }
    }

    wanted.sort();
    wanted.dedup();
    wanted
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map(|(d, _)| d).unwrap_or("")
}

fn parent_dir_opt(dir: &str) -> Option<&str> {
    if dir.is_empty() {
        None
    } else {
        Some(dir.rsplit_once('/').map(|(d, _)| d).unwrap_or(""))
    }
}

fn is_kustomization_file(file: &str) -> bool {
    matches!(file, "kustomization.yaml" | "kustomization.yml" | "Kustomization")
}

fn is_chart_file(file: &str) -> bool {
    matches!(file, "Chart.yaml" | "Chart.yml")
}

fn is_values_file(path: &str) -> bool {
    let file = file_name(path).to_ascii_lowercase();
    (file == "values.yaml" || file == "values.yml" || (file.starts_with("values-") && (file.ends_with(".yaml") || file.ends_with(".yml"))))
        || (path.contains("/values/") && (file.ends_with(".yaml") || file.ends_with(".yml")))
}

fn is_k8s_path_hint(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    ["k8s/", "kubernetes/", "manifests/", "clusters/", "overlays/", "deploy/", "deployments/", "helm/", "charts/", "argocd/", "flux/"]
        .iter()
        .any(|h| lower.starts_with(h) || lower.contains(&format!("/{h}")))
}

// MARK: - Code Repo Analysis (Go + JS/TS + Dockerfiles)

/// Pure analysis entry point (also used directly in unit tests).
pub fn analyze_code_repo(repo: &str, branch: &str, commit: &str, all_paths: &[String], blobs: &HashMap<String, String>, _config: &SbomConfig, warnings: Vec<String>) -> RepoSbom {
    let dockerfiles = collect_dockerfiles(blobs);
    let mut components = Vec::new();

    components.extend(scan_go(repo, all_paths, blobs, &dockerfiles));
    components.extend(scan_js(repo, all_paths, blobs, &dockerfiles));

    components.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.name.cmp(&b.name)));

    let has_pnpm_ws = blobs.contains_key("pnpm-workspace.yaml");
    let has_go_work = blobs.contains_key("go.work");
    let app_count = components.iter().filter(|c| c.kind == ComponentKind::Application).count();
    let role = if has_pnpm_ws || has_go_work || components.len() > 2 || app_count > 1 {
        RepoRole::Monorepo
    } else if !components.is_empty() {
        RepoRole::Code
    } else {
        RepoRole::Unknown
    };

    RepoSbom {
        schema_version: SCHEMA_VERSION,
        repo: repo.to_string(),
        branch: branch.to_string(),
        commit: commit.to_string(),
        scanned_at: Utc::now(),
        role,
        github_dependency_graph: None,
        components,
        warnings,
    }
}

// MARK: - Dockerfile base images

fn collect_dockerfiles(blobs: &HashMap<String, String>) -> HashMap<String, Vec<String>> {
    let mut by_dir: HashMap<String, Vec<String>> = HashMap::new();
    for (path, text) in blobs {
        let lower = file_name(path).to_ascii_lowercase();
        if lower == "dockerfile" || lower.starts_with("dockerfile.") || lower == "containerfile" || lower.starts_with("containerfile.") {
            let images = parse_dockerfile_froms(text);
            if !images.is_empty() {
                let entry = by_dir.entry(parent_dir(path).to_string()).or_default();
                for img in images {
                    if !entry.contains(&img) {
                        entry.push(img);
                    }
                }
            }
        }
    }
    by_dir
}

pub fn parse_dockerfile_froms(text: &str) -> Vec<String> {
    let mut stages: HashSet<String> = HashSet::new();
    let mut images = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.first().is_none_or(|t| !t.eq_ignore_ascii_case("FROM")) {
            continue;
        }
        let mut idx = 1;
        while idx < tokens.len() && tokens[idx].starts_with("--") {
            idx += 1;
        }
        let Some(&image) = tokens.get(idx) else { continue };
        if let Some(as_pos) = tokens.iter().position(|t| t.eq_ignore_ascii_case("AS")) {
            if let Some(&alias) = tokens.get(as_pos + 1) {
                stages.insert(alias.to_lowercase());
            }
        }
        if image.eq_ignore_ascii_case("scratch") || stages.contains(&image.to_lowercase()) || image.starts_with('$') {
            continue;
        }
        if !images.contains(&image.to_string()) {
            images.push(image.to_string());
        }
    }
    images
}

// MARK: - Go Scanner

#[derive(Debug)]
struct ParsedGoMod {
    module: String,
    go_version: Option<String>,
    toolchain: Option<String>,
    /// `(module_path, version)` for direct requires only (non-indirect).
    direct_requires: Vec<(String, String)>,
    /// `old -> (new_path, optional_version)`.
    replaces: HashMap<String, (String, Option<String>)>,
}

fn parse_go_mod(text: &str) -> Option<ParsedGoMod> {
    let mut module = None;
    let mut go_version = None;
    let mut toolchain = None;
    let mut direct_requires = Vec::new();
    let mut replaces = HashMap::new();

    #[derive(Clone, Copy, PartialEq)]
    enum Block {
        None,
        Require,
        Replace,
    }
    let mut block = Block::None;

    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed == ")" {
            block = Block::None;
            continue;
        }
        let (code, comment) = match trimmed.split_once("//") {
            Some((c, cm)) => (c.trim(), cm.trim()),
            None => (trimmed, ""),
        };
        let is_indirect = comment.split_whitespace().any(|w| w == "indirect");

        match block {
            Block::Require => {
                if !is_indirect {
                    let parts: Vec<&str> = code.split_whitespace().collect();
                    if parts.len() >= 2 {
                        direct_requires.push((unquote_go(parts[0]), parts[1].to_string()));
                    }
                }
                continue;
            }
            Block::Replace => {
                parse_go_replace_line(code, &mut replaces);
                continue;
            }
            Block::None => {}
        }

        if let Some(rest) = code.strip_prefix("module ") {
            module = Some(unquote_go(rest.trim()));
        } else if let Some(rest) = code.strip_prefix("go ") {
            go_version = Some(rest.trim().to_string());
        } else if let Some(rest) = code.strip_prefix("toolchain ") {
            toolchain = Some(rest.trim().to_string());
        } else if code.starts_with("require") {
            let rest = code.trim_start_matches("require").trim();
            if rest == "(" {
                block = Block::Require;
            } else if !is_indirect {
                let parts: Vec<&str> = rest.split_whitespace().collect();
                if parts.len() >= 2 {
                    direct_requires.push((unquote_go(parts[0]), parts[1].to_string()));
                }
            }
        } else if code.starts_with("replace") {
            let rest = code.trim_start_matches("replace").trim();
            if rest == "(" {
                block = Block::Replace;
            } else {
                parse_go_replace_line(rest, &mut replaces);
            }
        }
    }

    Some(ParsedGoMod { module: module?, go_version, toolchain, direct_requires, replaces })
}

fn unquote_go(s: &str) -> String {
    s.trim_matches('"').trim_matches('`').to_string()
}

fn parse_go_replace_line(code: &str, out: &mut HashMap<String, (String, Option<String>)>) {
    let Some((lhs, rhs)) = code.split_once("=>") else { return };
    let old_mod = lhs.split_whitespace().next().map(unquote_go).unwrap_or_default();
    let rhs_parts: Vec<&str> = rhs.split_whitespace().collect();
    if !old_mod.is_empty() && !rhs_parts.is_empty() {
        let new_path = unquote_go(rhs_parts[0]);
        let new_ver = rhs_parts.get(1).map(|v| (*v).to_string());
        out.insert(old_mod, (new_path, new_ver));
    }
}

fn scan_go(repo: &str, all_paths: &[String], blobs: &HashMap<String, String>, dockerfiles: &HashMap<String, Vec<String>>) -> Vec<Component> {
    let org = repo.split('/').next().unwrap_or("").to_lowercase();
    let mut go_mods: Vec<&String> = blobs.keys().filter(|p| file_name(p) == "go.mod").collect();
    go_mods.sort();

    let mut out = Vec::new();
    for mod_path in go_mods {
        let Some(text) = blobs.get(mod_path) else { continue };
        let Some(parsed) = parse_go_mod(text) else { continue };
        let mod_dir = parent_dir(mod_path);
        let prefix = if mod_dir.is_empty() { String::new() } else { format!("{mod_dir}/") };

        // Discover runnable cmd/<app>/main.go binaries under this module.
        let mut cmd_apps: BTreeSet<String> = BTreeSet::new();
        let mut has_root_main = false;
        for p in all_paths {
            if !p.starts_with(&prefix) {
                continue;
            }
            let rel = &p[prefix.len()..];
            if rel == "main.go" {
                has_root_main = true;
            } else if let Some(rest) = rel.strip_prefix("cmd/") {
                let parts: Vec<&str> = rest.split('/').collect();
                if parts.len() == 2 && parts[1] == "main.go" {
                    cmd_apps.insert(parts[0].to_string());
                }
            }
        }

        let runtime = match (&parsed.go_version, &parsed.toolchain) {
            (Some(g), Some(tc)) => Some(format!("go {g} ({tc})")),
            (Some(g), None) => Some(format!("go {g}")),
            (None, Some(tc)) => Some(tc.clone()),
            (None, None) => None,
        };

        let mut internal_deps = Vec::new();
        let mut dependencies = Vec::new();
        for (req_mod, req_ver) in &parsed.direct_requires {
            if let Some((new_path, new_ver)) = parsed.replaces.get(req_mod) {
                if new_path.starts_with('.') || new_path.starts_with('/') {
                    internal_deps.push(req_mod.clone());
                    continue;
                }
                let eff_ver = new_ver.as_deref().unwrap_or(req_ver.as_str());
                dependencies.push(Dependency {
                    purl: build_purl(Ecosystem::Go, new_path, Some(eff_ver)),
                    name: new_path.clone(),
                    ecosystem: Ecosystem::Go,
                    declared: Some(req_ver.clone()),
                    resolved: Some(eff_ver.to_string()),
                    scope: DepScope::Runtime,
                    version_conflict: None,
                    provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some(mod_path.clone()), Some(format!("replaced {req_mod}")))],
                });
                continue;
            }
            if !org.is_empty() && req_mod.to_lowercase().starts_with(&format!("github.com/{org}/")) {
                internal_deps.push(req_mod.clone());
            }
            dependencies.push(Dependency {
                purl: build_purl(Ecosystem::Go, req_mod, Some(req_ver)),
                name: req_mod.clone(),
                ecosystem: Ecosystem::Go,
                declared: Some(req_ver.clone()),
                resolved: Some(req_ver.clone()),
                scope: DepScope::Runtime,
                version_conflict: None,
                provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some(mod_path.clone()), None)],
            });
        }
        dependencies.sort_by(|a, b| a.name.cmp(&b.name));
        internal_deps.sort();
        internal_deps.dedup();

        let base_images = dockerfiles.get(mod_dir).cloned().unwrap_or_default();
        let mod_short_name = parsed.module.rsplit('/').next().unwrap_or(&parsed.module).to_string();
        let mod_id = if mod_dir.is_empty() { repo.to_string() } else { format!("{repo}:{mod_dir}") };
        let has_dockerfile = !base_images.is_empty();

        match cmd_apps.len() {
            0 => {
                let kind = if has_root_main || has_dockerfile { ComponentKind::Application } else { ComponentKind::Library };
                let mut frameworks = Vec::new();
                if has_root_main {
                    frameworks.push("go-main".into());
                }
                if has_dockerfile {
                    frameworks.push("dockerfile".into());
                }
                out.push(Component {
                    id: mod_id,
                    name: mod_short_name,
                    kind,
                    ecosystem: Ecosystem::Go,
                    path: mod_dir.to_string(),
                    runtime,
                    frameworks,
                    base_images,
                    internal_dependencies: internal_deps,
                    dependencies,
                    provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some(mod_path.clone()), None)],
                });
            }
            1 => {
                let app = cmd_apps.into_iter().next().unwrap();
                let app_rel = if mod_dir.is_empty() { format!("cmd/{app}") } else { format!("{mod_dir}/cmd/{app}") };
                let mut frameworks = vec!["go-cmd".into()];
                if has_dockerfile {
                    frameworks.push("dockerfile".into());
                }
                let mut app_images = base_images;
                if let Some(sub) = dockerfiles.get(&app_rel) {
                    for img in sub {
                        if !app_images.contains(img) {
                            app_images.push(img.clone());
                        }
                    }
                }
                out.push(Component {
                    id: format!("{repo}:{app_rel}"),
                    name: app,
                    kind: ComponentKind::Application,
                    ecosystem: Ecosystem::Go,
                    path: app_rel,
                    runtime,
                    frameworks,
                    base_images: app_images,
                    internal_dependencies: internal_deps,
                    dependencies,
                    provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some(mod_path.clone()), None)],
                });
            }
            _ => {
                // Multi-binary Go module: keep shared dependencies on the module component
                // and emit one Application component per `cmd/<app>` referencing it.
                out.push(Component {
                    id: mod_id.clone(),
                    name: mod_short_name,
                    kind: ComponentKind::Library,
                    ecosystem: Ecosystem::Go,
                    path: mod_dir.to_string(),
                    runtime: runtime.clone(),
                    frameworks: vec!["go-module".into()],
                    base_images: base_images.clone(),
                    internal_dependencies: internal_deps,
                    dependencies,
                    provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some(mod_path.clone()), None)],
                });
                for app in cmd_apps {
                    let app_rel = if mod_dir.is_empty() { format!("cmd/{app}") } else { format!("{mod_dir}/cmd/{app}") };
                    let app_images = dockerfiles.get(&app_rel).cloned().unwrap_or_default();
                    let mut frameworks = vec!["go-cmd".into()];
                    if !app_images.is_empty() {
                        frameworks.push("dockerfile".into());
                    }
                    out.push(Component {
                        id: format!("{repo}:{app_rel}"),
                        name: app,
                        kind: ComponentKind::Application,
                        ecosystem: Ecosystem::Go,
                        path: app_rel.clone(),
                        runtime: runtime.clone(),
                        frameworks,
                        base_images: app_images,
                        internal_dependencies: vec![mod_id.clone()],
                        dependencies: Vec::new(),
                        provenance: vec![Provenance::new(ProvenanceSource::Manifest, Some(format!("{app_rel}/main.go")), None)],
                    });
                }
            }
        }
    }

    out
}

// MARK: - JS/TS & pnpm Workspaces + Lockfiles Scanner

#[derive(Default, Deserialize)]
struct PnpmWorkspaceFile {
    #[serde(default)]
    packages: Vec<String>,
    #[serde(default)]
    catalog: BTreeMap<String, String>,
    #[serde(default)]
    catalogs: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackageJson {
    name: Option<String>,
    #[serde(default)]
    private: bool,
    package_manager: Option<String>,
    engines: Option<BTreeMap<String, String>>,
    #[serde(default)]
    scripts: BTreeMap<String, String>,
    exports: Option<Value>,
    main: Option<String>,
    workspaces: Option<Value>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
    #[serde(default)]
    dev_dependencies: BTreeMap<String, String>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, String>,
    #[serde(default)]
    peer_dependencies: BTreeMap<String, String>,
}

/// Resolved versions from a JS lockfile, keyed by `(importer_rel_dir, dep_name) -> version`.
/// Importer `"."` or `""` is the lockfile's own directory.
struct LockfileResolution {
    file: String,
    by_importer: HashMap<(String, String), String>,
    fallback: HashMap<String, String>,
}

impl LockfileResolution {
    fn resolve(&self, rel_dir: &str, dep_name: &str) -> Option<String> {
        let key_dir = if rel_dir.is_empty() { "." } else { rel_dir };
        self.by_importer
            .get(&(key_dir.to_string(), dep_name.to_string()))
            .or_else(|| self.fallback.get(dep_name))
            .cloned()
    }
}

/// Parses `pnpm-lock.yaml` (v6 and v9) into per-importer resolved versions.
fn parse_pnpm_lock(path: &str, text: &str) -> Option<LockfileResolution> {
    let doc: serde_yaml_ng::Value = serde_yaml_ng::from_str(text).ok()?;
    let mut by_importer: HashMap<(String, String), String> = HashMap::new();
    let mut fallback: HashMap<String, String> = HashMap::new();

    let extract_dep_map = |mapping: &serde_yaml_ng::Mapping, importer: &str, by_imp: &mut HashMap<(String, String), String>, fb: &mut HashMap<String, String>| {
        for section in ["dependencies", "devDependencies", "optionalDependencies"] {
            let Some(deps) = mapping.get(serde_yaml_ng::Value::String(section.into())).and_then(serde_yaml_ng::Value::as_mapping) else { continue };
            for (k, v) in deps {
                let Some(name) = k.as_str() else { continue };
                let raw_ver = v
                    .as_str()
                    .or_else(|| v.as_mapping().and_then(|m| m.get(serde_yaml_ng::Value::String("version".into()))).and_then(serde_yaml_ng::Value::as_str));
                let Some(ver) = raw_ver.and_then(clean_pnpm_version) else { continue };
                by_imp.insert((importer.to_string(), name.to_string()), ver.clone());
                fb.entry(name.to_string()).or_insert(ver);
            }
        }
    };

    if let Some(importers) = doc.get("importers").and_then(serde_yaml_ng::Value::as_mapping) {
        for (imp_key, imp_val) in importers {
            let (Some(imp), Some(map)) = (imp_key.as_str(), imp_val.as_mapping()) else { continue };
            extract_dep_map(map, imp, &mut by_importer, &mut fallback);
        }
    } else if let Some(root) = doc.as_mapping() {
        // Non-workspace pnpm v6 lockfile has top-level `dependencies`/`devDependencies`.
        extract_dep_map(root, ".", &mut by_importer, &mut fallback);
    }

    Some(LockfileResolution { file: path.to_string(), by_importer, fallback })
}

fn clean_pnpm_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with("link:") || trimmed.starts_with("workspace:") || trimmed.starts_with("file:") {
        return None;
    }
    // Strip peer-dep suffixes like `15.2.3(react@19.0.0)` or `15.2.3_react@19.0.0`.
    let clean = trimmed.split('(').next().unwrap_or(trimmed);
    let clean = clean.split('_').next().unwrap_or(clean);
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

/// Parses npm `package-lock.json` (lockfileVersion 2/3 `packages` and v1 `dependencies`).
fn parse_npm_lock(path: &str, text: &str) -> Option<LockfileResolution> {
    let doc: Value = serde_json::from_str(text).ok()?;
    let mut by_importer: HashMap<(String, String), String> = HashMap::new();
    let mut fallback: HashMap<String, String> = HashMap::new();

    if let Some(packages) = doc.get("packages").and_then(Value::as_object) {
        for (pkg_path, info) in packages {
            let Some(ver) = info.get("version").and_then(Value::as_str) else { continue };
            if let Some((prefix, dep_name)) = pkg_path.rsplit_once("node_modules/") {
                let imp = prefix.trim_end_matches('/');
                let imp_key = if imp.is_empty() { "." } else { imp };
                by_importer.insert((imp_key.to_string(), dep_name.to_string()), ver.to_string());
                if imp.is_empty() {
                    fallback.insert(dep_name.to_string(), ver.to_string());
                } else {
                    fallback.entry(dep_name.to_string()).or_insert_with(|| ver.to_string());
                }
            }
        }
    } else if let Some(deps) = doc.get("dependencies").and_then(Value::as_object) {
        for (name, info) in deps {
            if let Some(ver) = info.get("version").and_then(Value::as_str) {
                by_importer.insert((".".into(), name.clone()), ver.to_string());
                fallback.insert(name.clone(), ver.to_string());
            }
        }
    }

    Some(LockfileResolution { file: path.to_string(), by_importer, fallback })
}

/// Parses classic Yarn v1 & Berry `yarn.lock` into resolved versions.
fn parse_yarn_lock(path: &str, text: &str) -> Option<LockfileResolution> {
    let mut fallback: HashMap<String, String> = HashMap::new();
    let mut current_names: Vec<String> = Vec::new();

    for raw in text.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !raw.starts_with(' ') && !raw.starts_with('\t') && trimmed.ends_with(':') {
            current_names.clear();
            let header = trimmed.trim_end_matches(':');
            for spec in header.split(',') {
                let s = spec.trim().trim_matches('"').trim_matches('\'');
                // Strip `@npm:` (Yarn Berry) or `@<range>` (Yarn v1) while keeping `@scope/name`.
                let name = if let Some(rest) = s.strip_prefix('@') {
                    rest.find('@').map(|i| &s[..i + 1]).unwrap_or(s)
                } else {
                    s.split('@').next().unwrap_or(s)
                };
                if !name.is_empty() {
                    current_names.push(name.to_string());
                }
            }
        } else if !current_names.is_empty() {
            let ver = trimmed
                .strip_prefix("version ")
                .or_else(|| trimmed.strip_prefix("version:"))
                .map(|v| v.trim().trim_matches('"').trim_matches('\''));
            if let Some(v) = ver.filter(|v| !v.is_empty()) {
                for name in &current_names {
                    fallback.entry(name.clone()).or_insert_with(|| v.to_string());
                }
                current_names.clear();
            }
        }
    }

    Some(LockfileResolution { file: path.to_string(), by_importer: HashMap::new(), fallback })
}

fn scan_js(repo: &str, all_paths: &[String], blobs: &HashMap<String, String>, dockerfiles: &HashMap<String, Vec<String>>) -> Vec<Component> {
    let mut pkg_paths: Vec<&String> = blobs.keys().filter(|p| file_name(p) == "package.json").collect();
    pkg_paths.sort();
    if pkg_paths.is_empty() {
        return Vec::new();
    }

    // Parse pnpm workspace file (root, or nested if any).
    let pnpm_ws: Option<(String, PnpmWorkspaceFile)> = blobs
        .iter()
        .filter(|(p, _)| file_name(p) == "pnpm-workspace.yaml")
        .min_by_key(|(p, _)| p.len())
        .and_then(|(p, text)| serde_yaml_ng::from_str::<PnpmWorkspaceFile>(text).ok().map(|ws| (parent_dir(p).to_string(), ws)));

    // Parse the highest-priority lockfile available in the repo.
    let lockfile: Option<(String, LockfileResolution)> = blobs
        .iter()
        .find(|(p, _)| file_name(p) == "pnpm-lock.yaml")
        .and_then(|(p, text)| parse_pnpm_lock(p, text).map(|r| (parent_dir(p).to_string(), r)))
        .or_else(|| {
            blobs
                .iter()
                .find(|(p, _)| file_name(p) == "package-lock.json")
                .and_then(|(p, text)| parse_npm_lock(p, text).map(|r| (parent_dir(p).to_string(), r)))
        })
        .or_else(|| {
            blobs
                .iter()
                .find(|(p, _)| file_name(p) == "yarn.lock")
                .and_then(|(p, text)| parse_yarn_lock(p, text).map(|r| (parent_dir(p).to_string(), r)))
        });

    let node_version_hint = blobs
        .get(".nvmrc")
        .or_else(|| blobs.get(".node-version"))
        .map(|s| s.trim().trim_start_matches('v').to_string())
        .filter(|s| !s.is_empty());

    // Determine workspace glob patterns (pnpm-workspace.yaml or root package.json `workspaces`).
    let root_pkg_parsed = blobs.get("package.json").and_then(|t| serde_json::from_str::<PackageJson>(t).ok());
    let (ws_base, ws_globs): (String, Vec<String>) = if let Some((base, ws)) = &pnpm_ws {
        (base.clone(), ws.packages.clone())
    } else if let Some(root) = &root_pkg_parsed {
        let globs = match &root.workspaces {
            Some(Value::Array(arr)) => arr.iter().filter_map(Value::as_str).map(str::to_string).collect(),
            Some(Value::Object(map)) => map.get("packages").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect(),
            _ => Vec::new(),
        };
        (String::new(), globs)
    } else {
        (String::new(), Vec::new())
    };
    let is_workspace = !ws_globs.is_empty();

    // Pre-collect workspace package names so we can flag internal references even without `workspace:`.
    let mut workspace_pkg_names: HashSet<String> = HashSet::new();
    for p in &pkg_paths {
        if let Some(pkg) = blobs.get(*p).and_then(|t| serde_json::from_str::<PackageJson>(t).ok()) {
            if let Some(name) = pkg.name {
                workspace_pkg_names.insert(name);
            }
        }
    }

    let _ = all_paths; // tree already filtered into blobs
    let mut out = Vec::new();
    for pkg_path in pkg_paths {
        let dir = parent_dir(pkg_path);
        // If this is a workspace repo, include the workspace root plus directories matching workspace globs.
        if is_workspace && dir != ws_base {
            let rel_to_ws = if ws_base.is_empty() {
                dir
            } else if let Some(r) = dir.strip_prefix(&format!("{ws_base}/")) {
                r
            } else {
                continue;
            };
            if !matches_workspace_globs(rel_to_ws, &ws_globs) {
                continue;
            }
        }

        let Some(text) = blobs.get(pkg_path) else { continue };
        let Ok(pkg) = serde_json::from_str::<PackageJson>(text) else { continue };

        let name = pkg.name.clone().unwrap_or_else(|| {
            if dir.is_empty() {
                repo.split('/').last().unwrap_or(repo).to_string()
            } else {
                dir.rsplit('/').next().unwrap_or(dir).to_string()
            }
        });
        let id = if dir.is_empty() { repo.to_string() } else { format!("{repo}:{dir}") };
        let base_images = dockerfiles.get(dir).cloned().unwrap_or_default();

        let frameworks = detect_js_frameworks(&pkg, !base_images.is_empty());
        let kind = classify_js_component(dir, is_workspace && dir == ws_base, &pkg, &frameworks, !base_images.is_empty());

        let runtime = build_js_runtime(&pkg, node_version_hint.as_deref(), pnpm_ws.is_some());

        // Compute relative importer path against lockfile base directory.
        let lock_rel = lockfile.as_ref().and_then(|(lock_base, _)| {
            if lock_base.is_empty() {
                Some(dir)
            } else if dir == lock_base {
                Some("")
            } else {
                dir.strip_prefix(&format!("{lock_base}/"))
            }
        });

        let mut internal_deps = Vec::new();
        let mut dependencies = Vec::new();
        let sections: [(&BTreeMap<String, String>, DepScope); 4] = [
            (&pkg.dependencies, DepScope::Runtime),
            (&pkg.dev_dependencies, DepScope::Dev),
            (&pkg.optional_dependencies, DepScope::Optional),
            (&pkg.peer_dependencies, DepScope::Peer),
        ];

        for (map, scope) in sections {
            for (dep_name, raw_declared) in map {
                if raw_declared.starts_with("workspace:") || raw_declared.starts_with("link:") {
                    internal_deps.push(dep_name.clone());
                    continue;
                }
                if workspace_pkg_names.contains(dep_name) && !dir.is_empty() && pkg.name.as_deref() != Some(dep_name.as_str()) {
                    internal_deps.push(dep_name.clone());
                    continue;
                }
                // Resolve pnpm `catalog:` / `catalog:<name>` references.
                let (declared, catalog_note) = resolve_pnpm_catalog(dep_name, raw_declared, pnpm_ws.as_ref().map(|(_, w)| w));
                let mut prov = vec![Provenance::new(ProvenanceSource::Manifest, Some(pkg_path.clone()), catalog_note)];
                let resolved = lockfile.as_ref().and_then(|(_, lock)| {
                    let v = lock_rel.and_then(|rel| lock.resolve(rel, dep_name))?;
                    prov.push(Provenance::new(ProvenanceSource::Lockfile, Some(lock.file.clone()), None));
                    Some(v)
                });
                let purl_ver = resolved.as_deref().or_else(|| exact_semver_if_pinned(&declared));
                dependencies.push(Dependency {
                    purl: build_purl(Ecosystem::Npm, dep_name, purl_ver),
                    name: dep_name.clone(),
                    ecosystem: Ecosystem::Npm,
                    declared: Some(declared),
                    resolved,
                    scope,
                    version_conflict: None,
                    provenance: prov,
                });
            }
        }
        dependencies.sort_by(|a, b| a.scope.cmp(&b.scope).then_with(|| a.name.cmp(&b.name)));
        internal_deps.sort();
        internal_deps.dedup();

        let mut comp_prov = vec![Provenance::new(ProvenanceSource::Manifest, Some(pkg_path.clone()), None)];
        if pnpm_ws.is_some() && dir != ws_base {
            comp_prov.push(Provenance::new(ProvenanceSource::Manifest, Some("pnpm-workspace.yaml".into()), None));
        }

        out.push(Component {
            id,
            name,
            kind,
            ecosystem: Ecosystem::Npm,
            path: dir.to_string(),
            runtime,
            frameworks,
            base_images,
            internal_dependencies: internal_deps,
            dependencies,
            provenance: comp_prov,
        });
    }

    out
}

fn resolve_pnpm_catalog(dep_name: &str, raw: &str, ws: Option<&PnpmWorkspaceFile>) -> (String, Option<String>) {
    let Some(ws) = ws else { return (raw.to_string(), None) };
    if let Some(cat_name) = raw.strip_prefix("catalog:") {
        let cat_name = cat_name.trim();
        let found = if cat_name.is_empty() || cat_name == "default" {
            ws.catalog.get(dep_name)
        } else {
            ws.catalogs.get(cat_name).and_then(|c| c.get(dep_name))
        };
        if let Some(ver) = found {
            return (ver.clone(), Some(format!("via {raw}")));
        }
    }
    (raw.to_string(), None)
}

fn exact_semver_if_pinned(declared: &str) -> Option<&str> {
    let d = declared.trim();
    if d.starts_with('^') || d.starts_with('~') || d.starts_with('>') || d.starts_with('<') || d.contains('*') || d.contains(' ') || d.is_empty() {
        None
    } else {
        Some(d)
    }
}

fn build_js_runtime(pkg: &PackageJson, nvmrc: Option<&str>, is_pnpm: bool) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(node) = pkg.engines.as_ref().and_then(|e| e.get("node")) {
        parts.push(format!("node {node}"));
    } else if let Some(n) = nvmrc {
        parts.push(format!("node {n}"));
    }
    if let Some(pm) = &pkg.package_manager {
        parts.push(pm.clone());
    } else if is_pnpm {
        parts.push("pnpm".into());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn detect_js_frameworks(pkg: &PackageJson, has_dockerfile: bool) -> Vec<String> {
    let has = |name: &str| pkg.dependencies.contains_key(name) || pkg.dev_dependencies.contains_key(name);
    let mut out = Vec::new();
    for (dep, label) in [
        ("next", "next"),
        ("nuxt", "nuxt"),
        ("astro", "astro"),
        ("@sveltejs/kit", "sveltekit"),
        ("@remix-run/react", "remix"),
        ("vite", "vite"),
        ("react", "react"),
        ("vue", "vue"),
        ("express", "express"),
        ("fastify", "fastify"),
        ("hono", "hono"),
        ("@nestjs/core", "nestjs"),
        ("koa", "koa"),
        ("electron", "electron"),
    ] {
        if has(dep) {
            out.push(label.to_string());
        }
    }
    if has_dockerfile {
        out.push("dockerfile".into());
    }
    out
}

fn classify_js_component(dir: &str, is_ws_root: bool, pkg: &PackageJson, frameworks: &[String], has_dockerfile: bool) -> ComponentKind {
    if is_ws_root {
        return ComponentKind::Repository;
    }
    let lower_dir = dir.to_ascii_lowercase();
    if lower_dir.starts_with("apps/") || lower_dir.starts_with("services/") || lower_dir.starts_with("web/") || lower_dir.starts_with("sites/") || has_dockerfile {
        return ComponentKind::Application;
    }
    if lower_dir.starts_with("packages/") || lower_dir.starts_with("libs/") || lower_dir.starts_with("tooling/") {
        return ComponentKind::Package;
    }
    let app_framework = frameworks
        .iter()
        .any(|f| matches!(f.as_str(), "next" | "nuxt" | "astro" | "sveltekit" | "remix" | "express" | "fastify" | "hono" | "nestjs" | "koa" | "electron" | "vite"));
    let has_run_script = pkg.scripts.contains_key("start") || pkg.scripts.contains_key("serve") || pkg.scripts.contains_key("dev");
    if app_framework || (pkg.private && has_run_script && pkg.exports.is_none() && pkg.main.is_none()) {
        ComponentKind::Application
    } else {
        ComponentKind::Package
    }
}

pub fn matches_workspace_globs(rel_dir: &str, globs: &[String]) -> bool {
    let mut matched = false;
    for raw in globs {
        let g = raw.trim().trim_end_matches('/');
        if let Some(neg) = g.strip_prefix('!') {
            if glob_match(neg.trim_start_matches("./"), rel_dir) {
                matched = false;
            }
        } else if glob_match(g.trim_start_matches("./"), rel_dir) {
            matched = true;
        }
    }
    matched
}

fn glob_match(pattern: &str, path: &str) -> bool {
    let p_segs: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let s_segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    fn rec(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => rec(&p[1..], s) || (!s.is_empty() && rec(p, &s[1..])),
            (Some(&pat), Some(&seg)) => seg_match(pat, seg) && rec(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn seg_match(pat: &str, seg: &str) -> bool {
        if pat == "*" {
            return true;
        }
        let parts: Vec<&str> = pat.split('*').collect();
        if parts.len() == 1 {
            return pat == seg;
        }
        let mut rest = seg;
        for (i, part) in parts.iter().enumerate() {
            if i == 0 {
                let Some(r) = rest.strip_prefix(part) else { return false };
                rest = r;
            } else if i == parts.len() - 1 {
                return rest.ends_with(part);
            } else if let Some(pos) = rest.find(part) {
                rest = &rest[pos + part.len()..];
            } else {
                return false;
            }
        }
        true
    }
    rec(&p_segs, &s_segs)
}

// MARK: - Kubernetes Deployments Scanner (Kustomize + Helm + Raw Manifests)

#[derive(Clone, Default, Debug)]
struct KustomizeImageOverride {
    name: String,
    new_name: Option<String>,
    new_tag: Option<String>,
    digest: Option<String>,
    source_file: String,
}

#[derive(Clone, Default, Debug)]
struct ParsedKustomization {
    file: String,
    dir: String,
    namespace: Option<String>,
    resources: Vec<String>,
    images: Vec<KustomizeImageOverride>,
    helm_charts: Vec<HelmChartRef>,
    /// Strategic-merge patch container image overrides: `((kind, name), Vec<(container_name, image_ref, patch_file)>)`.
    patch_images: HashMap<(String, String), Vec<(Option<String>, String, String)>>,
}

/// Pure k8s analysis entry point (also used directly in unit tests).
pub fn analyze_k8s_repo(repo: &str, branch: &str, commit: &str, _all_paths: &[String], blobs: &HashMap<String, String>, config: &SbomConfig) -> Option<DeploymentSbom> {
    let mut kustomizations: HashMap<String, ParsedKustomization> = HashMap::new();
    let mut chart_files: Vec<String> = Vec::new();
    let mut yaml_docs_by_path: HashMap<String, Vec<Value>> = HashMap::new();

    for (path, text) in blobs {
        let file = file_name(path);
        let lower = file.to_ascii_lowercase();
        if !(lower.ends_with(".yaml") || lower.ends_with(".yml") || file == "Kustomization") {
            continue;
        }
        if is_kustomization_file(file) {
            if let Some(k) = parse_kustomization(path, text, blobs) {
                kustomizations.insert(k.dir.clone(), k);
            }
            continue;
        }
        if is_chart_file(file) {
            chart_files.push(path.clone());
            continue;
        }
        let docs = parse_multi_yaml(text);
        if !docs.is_empty() {
            yaml_docs_by_path.insert(path.clone(), docs);
        }
    }

    let mut workloads = Vec::new();
    let mut warnings = Vec::new();

    // 1. Kustomize: determine leaf overlays (kustomizations not referenced by another kustomization).
    let mut referenced_dirs: HashSet<String> = HashSet::new();
    for k in kustomizations.values() {
        for r in &k.resources {
            let resolved = resolve_rel_path(&k.dir, r);
            if kustomizations.contains_key(&resolved) {
                referenced_dirs.insert(resolved);
            }
        }
    }

    let mut leaf_dirs: Vec<String> = kustomizations.keys().filter(|d| !referenced_dirs.contains(*d)).cloned().collect();
    leaf_dirs.sort();

    let mut consumed_yaml_paths: HashSet<String> = HashSet::new();
    for leaf in &leaf_dirs {
        let env = infer_environment(leaf, &config.environment_rules);
        let mut visited = HashSet::new();
        let (mut k_workloads, k_charts, touched_paths) = evaluate_kustomization(leaf, &kustomizations, &yaml_docs_by_path, &mut visited);
        consumed_yaml_paths.extend(touched_paths);

        for w in &mut k_workloads {
            w.environment = env.clone();
            w.path = leaf.clone();
            w.id = format!(
                "{}/{}/{}/{}",
                env.as_deref().unwrap_or("default"),
                w.namespace.as_deref().unwrap_or("default"),
                w.kind,
                w.name
            );
        }
        workloads.extend(k_workloads);

        if !k_charts.is_empty() {
            let k_file = kustomizations.get(leaf).map(|k| k.file.clone());
            let name = leaf.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("kustomize-helm").to_string();
            workloads.push(WorkloadDeployment {
                id: format!("{}/helm/{}", env.as_deref().unwrap_or("default"), leaf),
                name,
                kind: "HelmCharts".into(),
                tool: DeploymentTool::Kustomize,
                environment: env,
                namespace: kustomizations.get(leaf).and_then(|k| k.namespace.clone()),
                path: leaf.clone(),
                images: Vec::new(),
                charts: k_charts,
                provenance: vec![Provenance::new(ProvenanceSource::Kustomize, k_file, None)],
            });
        }
    }

    // 2. Helm charts (`Chart.yaml` + sibling `values*.yaml`).
    chart_files.sort();
    for chart_path in &chart_files {
        if let Some(text) = blobs.get(chart_path) {
            if let Some(w) = parse_helm_chart(chart_path, text, blobs, &config.environment_rules) {
                workloads.push(w);
            }
        }
    }

    // 3. Standalone k8s manifests / Flux HelmRelease / ArgoCD Application not already pulled into a Kustomize overlay.
    let mut standalone_paths: Vec<&String> = yaml_docs_by_path.keys().filter(|p| !consumed_yaml_paths.contains(*p)).collect();
    standalone_paths.sort();
    for path in standalone_paths {
        let Some(docs) = yaml_docs_by_path.get(path) else { continue };
        for doc in docs {
            if let Some(mut w) = extract_gitops_or_workload(path, doc, DeploymentTool::RawManifest) {
                let dir = parent_dir(path);
                let env = infer_environment(path, &config.environment_rules);
                w.environment = env.clone();
                w.path = dir.to_string();
                w.id = format!(
                    "{}/{}/{}/{}",
                    env.as_deref().unwrap_or("default"),
                    w.namespace.as_deref().unwrap_or("default"),
                    w.kind,
                    w.name
                );
                workloads.push(w);
            }
        }
    }

    if workloads.is_empty() && kustomizations.is_empty() && chart_files.is_empty() {
        return None;
    }

    if workloads.is_empty() {
        warnings.push("Kubernetes files were found, but no workloads or Helm charts were extracted.".into());
    }

    // Deduplicate by ID (keeping the richer entry) and sort deterministically.
    let mut by_id: BTreeMap<String, WorkloadDeployment> = BTreeMap::new();
    for w in workloads {
        by_id
            .entry(w.id.clone())
            .and_modify(|existing| {
                for img in &w.images {
                    if !existing.images.iter().any(|e| e.image == img.image && e.tag == img.tag && e.container == img.container) {
                        existing.images.push(img.clone());
                    }
                }
                for ch in &w.charts {
                    if !existing.charts.iter().any(|e| e.name == ch.name && e.version == ch.version) {
                        existing.charts.push(ch.clone());
                    }
                }
            })
            .or_insert(w);
    }

    Some(DeploymentSbom {
        schema_version: SCHEMA_VERSION,
        repo: repo.to_string(),
        branch: branch.to_string(),
        commit: commit.to_string(),
        scanned_at: Utc::now(),
        workloads: by_id.into_values().collect(),
        warnings,
    })
}

fn parse_multi_yaml(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for doc in serde_yaml_ng::Deserializer::from_str(text) {
        if let Ok(val) = Value::deserialize(doc) {
            if val.is_object() {
                out.push(val);
            }
        }
    }
    out
}

fn parse_kustomization(path: &str, text: &str, blobs: &HashMap<String, String>) -> Option<ParsedKustomization> {
    let doc: Value = serde_yaml_ng::from_str(text).ok()?;
    let obj = doc.as_object()?;
    let dir = parent_dir(path).to_string();
    let namespace = obj.get("namespace").and_then(Value::as_str).map(str::to_string);

    let mut resources = Vec::new();
    for field in ["resources", "bases", "components"] {
        if let Some(arr) = obj.get(field).and_then(Value::as_array) {
            for item in arr {
                if let Some(s) = item.as_str() {
                    resources.push(s.to_string());
                }
            }
        }
    }

    let mut images = Vec::new();
    if let Some(arr) = obj.get("images").and_then(Value::as_array) {
        for item in arr {
            let Some(name) = item.get("name").and_then(Value::as_str) else { continue };
            images.push(KustomizeImageOverride {
                name: name.to_string(),
                new_name: item.get("newName").and_then(Value::as_str).map(str::to_string),
                new_tag: item.get("newTag").and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string()))),
                digest: item.get("digest").and_then(Value::as_str).map(str::to_string),
                source_file: path.to_string(),
            });
        }
    }

    let mut helm_charts = Vec::new();
    if let Some(arr) = obj.get("helmCharts").and_then(Value::as_array) {
        for item in arr {
            let Some(name) = item.get("name").and_then(Value::as_str) else { continue };
            let version = item.get("version").and_then(Value::as_str).map(str::to_string);
            let repo = item.get("repo").and_then(Value::as_str).map(str::to_string);
            let release = item.get("releaseName").and_then(Value::as_str).map(str::to_string);
            helm_charts.push(HelmChartRef {
                purl: build_purl(Ecosystem::Helm, name, version.as_deref()),
                name: name.to_string(),
                version,
                repository: repo,
                release,
                provenance: vec![Provenance::new(ProvenanceSource::Kustomize, Some(path.to_string()), Some("helmCharts".into()))],
            });
        }
    }

    // Collect container image overrides from strategic-merge patches (both inline and file refs).
    let mut patch_images: HashMap<(String, String), Vec<(Option<String>, String, String)>> = HashMap::new();
    for field in ["patches", "patchesStrategicMerge"] {
        let Some(arr) = obj.get(field).and_then(Value::as_array) else { continue };
        for entry in arr {
            if let Some(p) = entry.as_str() {
                let rel = resolve_rel_path(&dir, p);
                if let Some(patch_text) = blobs.get(&rel) {
                    collect_patch_images(patch_text, &rel, &mut patch_images);
                }
            } else if let Some(map) = entry.as_object() {
                if let Some(p) = map.get("path").and_then(Value::as_str) {
                    let rel = resolve_rel_path(&dir, p);
                    if let Some(patch_text) = blobs.get(&rel) {
                        collect_patch_images(patch_text, &rel, &mut patch_images);
                    }
                }
                if let Some(inline) = map.get("patch").and_then(Value::as_str) {
                    collect_patch_images(inline, path, &mut patch_images);
                }
            }
        }
    }

    Some(ParsedKustomization { file: path.to_string(), dir, namespace, resources, images, helm_charts, patch_images })
}

fn collect_patch_images(patch_text: &str, source_file: &str, out: &mut HashMap<(String, String), Vec<(Option<String>, String, String)>>) {
    for doc in parse_multi_yaml(patch_text) {
        let (Some(kind), Some(name)) = (doc["kind"].as_str(), doc["metadata"]["name"].as_str()) else { continue };
        let containers = extract_pod_containers(&doc);
        for (cname, img_ref) in containers {
            out.entry((kind.to_string(), name.to_string())).or_default().push((cname, img_ref, source_file.to_string()));
        }
    }
}

fn evaluate_kustomization(
    dir: &str,
    all_k: &HashMap<String, ParsedKustomization>,
    yamls: &HashMap<String, Vec<Value>>,
    visited: &mut HashSet<String>,
) -> (Vec<WorkloadDeployment>, Vec<HelmChartRef>, HashSet<String>) {
    if !visited.insert(dir.to_string()) {
        return (Vec::new(), Vec::new(), HashSet::new());
    }
    let Some(k) = all_k.get(dir) else { return (Vec::new(), Vec::new(), HashSet::new()) };

    let mut workloads = Vec::new();
    let mut charts = k.helm_charts.clone();
    let mut touched = HashSet::new();

    for res in &k.resources {
        let resolved = resolve_rel_path(&k.dir, res);
        if all_k.contains_key(&resolved) {
            let (sub_w, sub_c, sub_t) = evaluate_kustomization(&resolved, all_k, yamls, visited);
            workloads.extend(sub_w);
            charts.extend(sub_c);
            touched.extend(sub_t);
        } else if let Some(docs) = yamls.get(&resolved) {
            touched.insert(resolved.clone());
            for doc in docs {
                if let Some(w) = extract_gitops_or_workload(&resolved, doc, DeploymentTool::Kustomize) {
                    workloads.push(w);
                }
            }
        }
    }

    // Apply this overlay's namespace, strategic-merge patch images, and `images:` transformers.
    for w in &mut workloads {
        if let Some(ns) = &k.namespace {
            w.namespace = Some(ns.clone());
        }
        let ov_prov = Provenance::new(ProvenanceSource::Kustomize, Some(k.file.clone()), None);
        if !w.provenance.contains(&ov_prov) {
            w.provenance.push(ov_prov);
        }
        if let Some(overrides) = k.patch_images.get(&(w.kind.clone(), w.name.clone())) {
            for (cname, img_ref, pfile) in overrides {
                let parsed = parse_image_ref(img_ref, cname.clone(), Provenance::new(ProvenanceSource::Kustomize, Some(pfile.clone()), Some("patch".into())));
                if let Some(existing) = w.images.iter_mut().find(|e| e.container == *cname && cname.is_some()) {
                    *existing = parsed;
                } else {
                    w.images.push(parsed);
                }
            }
        }
        for img in &mut w.images {
            for rule in &k.images {
                if img.image == rule.name || img.image.ends_with(&format!("/{}", rule.name)) {
                    if let Some(new_name) = &rule.new_name {
                        img.image = new_name.clone();
                    }
                    if let Some(new_tag) = &rule.new_tag {
                        img.tag = Some(new_tag.clone());
                    }
                    if let Some(digest) = &rule.digest {
                        img.digest = Some(digest.clone());
                    }
                    let ver = img.digest.as_deref().or(img.tag.as_deref());
                    img.purl = build_purl(Ecosystem::Oci, &img.image, ver);
                    let prov = Provenance::new(ProvenanceSource::Kustomize, Some(rule.source_file.clone()), Some("images override".into()));
                    if !img.provenance.contains(&prov) {
                        img.provenance.push(prov);
                    }
                }
            }
        }
    }

    (workloads, charts, touched)
}

fn extract_gitops_or_workload(path: &str, doc: &Value, tool: DeploymentTool) -> Option<WorkloadDeployment> {
    let kind = doc.get("kind").and_then(Value::as_str)?;
    let name = doc.get("metadata").and_then(|m| m.get("name")).and_then(Value::as_str).unwrap_or("unnamed").to_string();
    let namespace = doc.get("metadata").and_then(|m| m.get("namespace")).and_then(Value::as_str).map(str::to_string);
    let prov_source = match tool {
        DeploymentTool::Kustomize => ProvenanceSource::Kustomize,
        DeploymentTool::Helm => ProvenanceSource::Helm,
        DeploymentTool::RawManifest => ProvenanceSource::Manifest,
    };

    // Standard Kubernetes workloads & Argo Rollout.
    if matches!(kind, "Deployment" | "StatefulSet" | "DaemonSet" | "CronJob" | "Job" | "Rollout") {
        let containers = extract_pod_containers(doc);
        if containers.is_empty() {
            return None;
        }
        let images = containers
            .into_iter()
            .map(|(cname, img_ref)| parse_image_ref(&img_ref, cname, Provenance::new(prov_source, Some(path.to_string()), None)))
            .collect();
        return Some(WorkloadDeployment {
            id: String::new(),
            name,
            kind: kind.to_string(),
            tool,
            environment: None,
            namespace,
            path: parent_dir(path).to_string(),
            images,
            charts: Vec::new(),
            provenance: vec![Provenance::new(prov_source, Some(path.to_string()), None)],
        });
    }

    // Flux HelmRelease
    if kind == "HelmRelease" {
        let chart_spec = &doc["spec"]["chart"]["spec"];
        let chart_name = chart_spec["chart"].as_str()?;
        let version = chart_spec["version"].as_str().map(str::to_string);
        let chart = HelmChartRef {
            purl: build_purl(Ecosystem::Helm, chart_name, version.as_deref()),
            name: chart_name.to_string(),
            version,
            repository: chart_spec["sourceRef"]["name"].as_str().map(str::to_string),
            release: Some(name.clone()),
            provenance: vec![Provenance::new(ProvenanceSource::Helm, Some(path.to_string()), Some("Flux HelmRelease".into()))],
        };
        let mut images = Vec::new();
        if let Some(vals) = doc.get("spec").and_then(|s| s.get("values")) {
            extract_values_images(vals, path, &mut images);
        }
        return Some(WorkloadDeployment {
            id: String::new(),
            name,
            kind: "HelmRelease".into(),
            tool: DeploymentTool::Helm,
            environment: None,
            namespace,
            path: parent_dir(path).to_string(),
            images,
            charts: vec![chart],
            provenance: vec![Provenance::new(ProvenanceSource::Helm, Some(path.to_string()), None)],
        });
    }

    // ArgoCD Application referencing a Helm chart
    if kind == "Application" && doc["apiVersion"].as_str().is_some_and(|a| a.starts_with("argoproj.io/")) {
        let mut charts = Vec::new();
        let sources: Vec<&Value> = doc["spec"]["sources"].as_array().map(|a| a.iter().collect()).unwrap_or_else(|| vec![&doc["spec"]["source"]]);
        for src in sources {
            if let Some(chart_name) = src["chart"].as_str() {
                let version = src["targetRevision"].as_str().map(str::to_string);
                charts.push(HelmChartRef {
                    purl: build_purl(Ecosystem::Helm, chart_name, version.as_deref()),
                    name: chart_name.to_string(),
                    version,
                    repository: src["repoURL"].as_str().map(str::to_string),
                    release: Some(name.clone()),
                    provenance: vec![Provenance::new(ProvenanceSource::Helm, Some(path.to_string()), Some("ArgoCD Application".into()))],
                });
            }
        }
        if !charts.is_empty() {
            return Some(WorkloadDeployment {
                id: String::new(),
                name,
                kind: "ArgoApplication".into(),
                tool: DeploymentTool::Helm,
                environment: None,
                namespace: doc["spec"]["destination"]["namespace"].as_str().map(str::to_string).or(namespace),
                path: parent_dir(path).to_string(),
                images: Vec::new(),
                charts,
                provenance: vec![Provenance::new(ProvenanceSource::Helm, Some(path.to_string()), None)],
            });
        }
    }

    None
}

fn extract_pod_containers(doc: &Value) -> Vec<(Option<String>, String)> {
    let pod_spec = doc
        .get("spec")
        .and_then(|s| s.get("template").and_then(|t| t.get("spec")).or_else(|| s.get("jobTemplate").and_then(|j| j.get("spec")).and_then(|s2| s2.get("template")).and_then(|t| t.get("spec"))));
    let Some(pod_spec) = pod_spec else { return Vec::new() };
    let mut out = Vec::new();
    for field in ["containers", "initContainers"] {
        if let Some(arr) = pod_spec.get(field).and_then(Value::as_array) {
            for c in arr {
                if let Some(img) = c.get("image").and_then(Value::as_str) {
                    let cname = c.get("name").and_then(Value::as_str).map(str::to_string);
                    out.push((cname, img.to_string()));
                }
            }
        }
    }
    out
}

fn parse_helm_chart(chart_path: &str, text: &str, blobs: &HashMap<String, String>, env_rules: &BTreeMap<String, String>) -> Option<WorkloadDeployment> {
    let doc: Value = serde_yaml_ng::from_str(text).ok()?;
    let name = doc["name"].as_str()?.to_string();
    let dir = parent_dir(chart_path);
    let env = infer_environment(dir, env_rules);

    let mut charts = Vec::new();
    if let Some(deps) = doc["dependencies"].as_array() {
        for dep in deps {
            let Some(dep_name) = dep["name"].as_str() else { continue };
            let version = dep["version"].as_str().map(str::to_string);
            let repository = dep["repository"].as_str().map(str::to_string);
            charts.push(HelmChartRef {
                purl: build_purl(Ecosystem::Helm, dep_name, version.as_deref()),
                name: dep_name.to_string(),
                version,
                repository,
                release: Some(name.clone()),
                provenance: vec![Provenance::new(ProvenanceSource::Helm, Some(chart_path.to_string()), Some("Chart.yaml dependency".into()))],
            });
        }
    }

    // Collect container images from sibling `values.yaml` and `values-*.yaml`.
    let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
    let mut images = Vec::new();
    let mut value_files: Vec<&String> = blobs
        .keys()
        .filter(|p| p.starts_with(&prefix) && is_values_file(p))
        .collect();
    value_files.sort();
    for vf in value_files {
        if let Some(vtext) = blobs.get(vf) {
            if let Ok(vdoc) = serde_yaml_ng::from_str::<Value>(vtext) {
                extract_values_images(&vdoc, vf, &mut images);
            }
        }
    }

    Some(WorkloadDeployment {
        id: format!("{}/helm/{}", env.as_deref().unwrap_or("default"), if dir.is_empty() { &name } else { dir }),
        name,
        kind: "HelmChart".into(),
        tool: DeploymentTool::Helm,
        environment: env,
        namespace: None,
        path: dir.to_string(),
        images,
        charts,
        provenance: vec![Provenance::new(ProvenanceSource::Helm, Some(chart_path.to_string()), None)],
    })
}

/// Recursively finds `image: { repository: ..., tag: ... }` or `image: "repo:tag"` in Helm values.
fn extract_values_images(value: &Value, file: &str, out: &mut Vec<ContainerImage>) {
    let Some(map) = value.as_object() else { return };
    if let Some(img_val) = map.get("image") {
        match img_val {
            Value::Object(im) => {
                if let Some(repo) = im.get("repository").or_else(|| im.get("name")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
                    let tag = im.get("tag").and_then(|v| v.as_str().map(str::to_string).or_else(|| v.as_i64().map(|n| n.to_string()))).filter(|s| !s.is_empty());
                    let digest = im.get("digest").and_then(Value::as_str).map(str::to_string).filter(|s| !s.is_empty());
                    let ref_str = match (&tag, &digest) {
                        (Some(t), Some(d)) => format!("{repo}:{t}@{d}"),
                        (Some(t), None) => format!("{repo}:{t}"),
                        (None, Some(d)) => format!("{repo}@{d}"),
                        (None, None) => repo.to_string(),
                    };
                    let parsed = parse_image_ref(&ref_str, None, Provenance::new(ProvenanceSource::Helm, Some(file.to_string()), None));
                    if !out.iter().any(|e| e.image == parsed.image && e.tag == parsed.tag) {
                        out.push(parsed);
                    }
                }
            }
            Value::String(s) if s.contains(':') || s.contains('/') => {
                let parsed = parse_image_ref(s, None, Provenance::new(ProvenanceSource::Helm, Some(file.to_string()), None));
                if !out.iter().any(|e| e.image == parsed.image && e.tag == parsed.tag) {
                    out.push(parsed);
                }
            }
            _ => {}
        }
    }
    for (k, v) in map {
        if k != "image" {
            extract_values_images(v, file, out);
        }
    }
}

pub fn parse_image_ref(raw: &str, container: Option<String>, prov: Provenance) -> ContainerImage {
    let trimmed = raw.trim();
    let (without_digest, digest) = match trimmed.split_once('@') {
        Some((l, d)) => (l, Some(d.to_string())),
        None => (trimmed, None),
    };
    // Colon only separates a tag if it appears after the last `/` (avoid registry port `localhost:5000/app`).
    let last_slash = without_digest.rfind('/');
    let last_colon = without_digest.rfind(':');
    let (image, tag) = match (last_colon, last_slash) {
        (Some(c), Some(s)) if c > s => (&without_digest[..c], Some(without_digest[c + 1..].to_string())),
        (Some(c), None) => (&without_digest[..c], Some(without_digest[c + 1..].to_string())),
        _ => (without_digest, None),
    };
    let ver = digest.as_deref().or(tag.as_deref());
    let purl = build_purl(Ecosystem::Oci, image, ver);
    ContainerImage { image: image.to_string(), tag, digest, container, purl, linked_component: None, provenance: vec![prov] }
}

fn resolve_rel_path(base_dir: &str, rel: &str) -> String {
    let mut parts: Vec<&str> = if base_dir.is_empty() { Vec::new() } else { base_dir.split('/').collect() };
    for seg in rel.trim().split('/') {
        match seg {
            "" | "." => continue,
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

pub fn infer_environment(path: &str, rules: &BTreeMap<String, String>) -> Option<String> {
    let lower = path.to_ascii_lowercase();
    for (needle, env) in rules {
        if !needle.is_empty() && lower.contains(&needle.to_ascii_lowercase()) {
            return Some(env.clone());
        }
    }
    let segments: Vec<&str> = lower.split('/').collect();
    for seg in segments.iter().rev() {
        match *seg {
            "prod" | "production" | "prd" => return Some("prod".into()),
            "staging" | "stage" | "stg" => return Some("staging".into()),
            "dev" | "development" => return Some("dev".into()),
            "qa" => return Some("qa".into()),
            "uat" => return Some("uat".into()),
            "preview" => return Some("preview".into()),
            "sandbox" => return Some("sandbox".into()),
            "local" => return Some("local".into()),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_go_mod_direct_deps_and_cmd_apps() {
        let mut blobs = HashMap::new();
        blobs.insert(
            "go.mod".into(),
            r#"
module github.com/ctrl-hub/platform

go 1.24.1

require (
    github.com/gin-gonic/gin v1.10.0
    github.com/ctrl-hub/shared v0.4.2
    golang.org/x/sys v0.29.0 // indirect
)
"#
            .into(),
        );
        blobs.insert("Dockerfile".into(), "FROM golang:1.24-alpine AS builder\nFROM alpine:3.21\n".into());
        let all_paths = vec!["go.mod".into(), "Dockerfile".into(), "cmd/api/main.go".into(), "cmd/worker/main.go".into()];

        let sbom = analyze_code_repo("ctrl-hub/platform", "main", "abc", &all_paths, &blobs, &SbomConfig::default(), Vec::new());
        assert_eq!(sbom.role, RepoRole::Monorepo);
        assert_eq!(sbom.components.len(), 3); // module + 2 cmd apps
        let module = sbom.components.iter().find(|c| c.kind == ComponentKind::Library).unwrap();
        assert_eq!(module.dependencies.len(), 2); // indirect excluded
        assert_eq!(module.internal_dependencies, vec!["github.com/ctrl-hub/shared"]);
        assert_eq!(module.base_images, vec!["golang:1.24-alpine", "alpine:3.21"]);
        assert!(sbom.components.iter().any(|c| c.id == "ctrl-hub/platform:cmd/api" && c.kind == ComponentKind::Application));
        assert!(sbom.components.iter().any(|c| c.id == "ctrl-hub/platform:cmd/worker" && c.kind == ComponentKind::Application));
    }

    #[test]
    fn parses_pnpm_workspace_catalog_and_lockfile() {
        let mut blobs = HashMap::new();
        blobs.insert(
            "pnpm-workspace.yaml".into(),
            "packages:\n  - 'apps/*'\n  - 'packages/*'\ncatalog:\n  zod: ^3.24.0\n".into(),
        );
        blobs.insert(
            "package.json".into(),
            r#"{ "name": "ctrl-hub-web", "private": true, "packageManager": "pnpm@9.15.0", "devDependencies": { "typescript": "^5.7.0" } }"#.into(),
        );
        blobs.insert(
            "apps/portal/package.json".into(),
            r#"{ "name": "@ctrl-hub/portal", "private": true, "dependencies": { "next": "^15.2.0", "zod": "catalog:", "@ctrl-hub/ui": "workspace:*" } }"#.into(),
        );
        blobs.insert(
            "packages/ui/package.json".into(),
            r#"{ "name": "@ctrl-hub/ui", "exports": { ".": "./dist/index.js" }, "dependencies": { "clsx": "^2.1.0" } }"#.into(),
        );
        blobs.insert(
            "pnpm-lock.yaml".into(),
            r#"
lockfileVersion: '9.0'
importers:
  .:
    devDependencies:
      typescript:
        specifier: ^5.7.0
        version: 5.7.3
  apps/portal:
    dependencies:
      next:
        specifier: ^15.2.0
        version: 15.2.3(react@19.0.0)
      zod:
        specifier: ^3.24.0
        version: 3.24.2
      '@ctrl-hub/ui':
        specifier: workspace:*
        version: link:../../packages/ui
  packages/ui:
    dependencies:
      clsx:
        specifier: ^2.1.0
        version: 2.1.1
"#
            .into(),
        );
        let all_paths: Vec<String> = blobs.keys().cloned().collect();
        let sbom = analyze_code_repo("ctrl-hub/web", "main", "def", &all_paths, &blobs, &SbomConfig::default(), Vec::new());
        assert_eq!(sbom.role, RepoRole::Monorepo);

        let portal = sbom.components.iter().find(|c| c.id == "ctrl-hub/web:apps/portal").unwrap();
        assert_eq!(portal.kind, ComponentKind::Application);
        assert!(portal.frameworks.contains(&"next".to_string()));
        assert_eq!(portal.internal_dependencies, vec!["@ctrl-hub/ui"]);

        let next = portal.dependencies.iter().find(|d| d.name == "next").unwrap();
        assert_eq!(next.declared.as_deref(), Some("^15.2.0"));
        assert_eq!(next.resolved.as_deref(), Some("15.2.3"));
        assert_eq!(next.purl, "pkg:npm/next@15.2.3");
        assert!(next.provenance.iter().any(|p| p.source == ProvenanceSource::Lockfile));

        let zod = portal.dependencies.iter().find(|d| d.name == "zod").unwrap();
        assert_eq!(zod.declared.as_deref(), Some("^3.24.0"));
        assert_eq!(zod.resolved.as_deref(), Some("3.24.2"));

        let ui = sbom.components.iter().find(|c| c.id == "ctrl-hub/web:packages/ui").unwrap();
        assert_eq!(ui.kind, ComponentKind::Package);
    }

    #[test]
    fn parses_kustomize_overlay_with_image_pins_and_helm() {
        let mut blobs = HashMap::new();
        blobs.insert(
            "base/api/kustomization.yaml".into(),
            "resources:\n  - deployment.yaml\n".into(),
        );
        blobs.insert(
            "base/api/deployment.yaml".into(),
            r#"
apiVersion: apps/v1
kind: Deployment
metadata:
  name: api
spec:
  template:
    spec:
      containers:
        - name: api
          image: ghcr.io/ctrl-hub/api:latest
"#
            .into(),
        );
        blobs.insert(
            "overlays/prod/kustomization.yaml".into(),
            r#"
namespace: ctrl-hub-prod
resources:
  - ../../base/api
images:
  - name: ghcr.io/ctrl-hub/api
    newTag: v2.8.1
helmCharts:
  - name: ingress-nginx
    repo: https://kubernetes.github.io/ingress-nginx
    version: 4.12.0
    releaseName: ingress
"#
            .into(),
        );
        blobs.insert(
            "charts/redis-proxy/Chart.yaml".into(),
            "apiVersion: v2\nname: redis-proxy\nversion: 0.1.0\ndependencies:\n  - name: redis\n    version: 20.3.0\n    repository: oci://registry-1.docker.io/bitnamicharts\n".into(),
        );
        blobs.insert("charts/redis-proxy/values.yaml".into(), "image:\n  repository: ghcr.io/ctrl-hub/redis-proxy\n  tag: '1.2.0'\n".into());

        let all_paths: Vec<String> = blobs.keys().cloned().collect();
        let dep = analyze_k8s_repo("ctrl-hub/infra.k8s", "main", "999", &all_paths, &blobs, &SbomConfig::default()).unwrap();

        let api = dep.workloads.iter().find(|w| w.name == "api").unwrap();
        assert_eq!(api.environment.as_deref(), Some("prod"));
        assert_eq!(api.namespace.as_deref(), Some("ctrl-hub-prod"));
        assert_eq!(api.tool, DeploymentTool::Kustomize);
        assert_eq!(api.images[0].tag.as_deref(), Some("v2.8.1"));
        assert_eq!(api.images[0].purl, "pkg:oci/ghcr.io/ctrl-hub/api@v2.8.1");
        assert!(api.images[0].provenance.iter().any(|p| p.detail.as_deref() == Some("images override")));

        let k_helm = dep.workloads.iter().find(|w| w.kind == "HelmCharts").unwrap();
        assert_eq!(k_helm.charts[0].name, "ingress-nginx");
        assert_eq!(k_helm.charts[0].version.as_deref(), Some("4.12.0"));

        let chart = dep.workloads.iter().find(|w| w.name == "redis-proxy").unwrap();
        assert_eq!(chart.tool, DeploymentTool::Helm);
        assert_eq!(chart.charts[0].name, "redis");
        assert_eq!(chart.images[0].image, "ghcr.io/ctrl-hub/redis-proxy");
        assert_eq!(chart.images[0].tag.as_deref(), Some("1.2.0"));
    }

    #[test]
    fn parses_npm_yarn_lockfiles_and_flux_helm_release() {
        let npm_lock = r#"{ "lockfileVersion": 3, "packages": { "node_modules/express": { "version": "4.21.2" } } }"#;
        let res = parse_npm_lock("package-lock.json", npm_lock).unwrap();
        assert_eq!(res.resolve(".", "express").as_deref(), Some("4.21.2"));

        let yarn_lock = "\"@scope/pkg@^1.2.0\":\n  version \"1.2.9\"\n\nlodash@^4.17.0:\n  version: 4.17.21\n";
        let yres = parse_yarn_lock("yarn.lock", yarn_lock).unwrap();
        assert_eq!(yres.resolve(".", "@scope/pkg").as_deref(), Some("1.2.9"));
        assert_eq!(yres.resolve(".", "lodash").as_deref(), Some("4.17.21"));

        let mut blobs = HashMap::new();
        blobs.insert(
            "clusters/staging/cert-manager.yaml".into(),
            r#"
apiVersion: helm.toolkit.fluxcd.io/v2
kind: HelmRelease
metadata:
  name: cert-manager
  namespace: cert-manager
spec:
  chart:
    spec:
      chart: cert-manager
      version: v1.16.2
      sourceRef:
        name: jetstack
"#
            .into(),
        );
        let all_paths: Vec<String> = blobs.keys().cloned().collect();
        let dep = analyze_k8s_repo("ctrl-hub/infra.k8s", "main", "123", &all_paths, &blobs, &SbomConfig::default()).unwrap();
        assert_eq!(dep.workloads.len(), 1);
        assert_eq!(dep.workloads[0].environment.as_deref(), Some("staging"));
        assert_eq!(dep.workloads[0].charts[0].name, "cert-manager");
        assert_eq!(dep.workloads[0].charts[0].version.as_deref(), Some("v1.16.2"));
    }
}
