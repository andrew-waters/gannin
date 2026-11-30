//! Security scans: hosts the team scans with open-source scanners run in a
//! throwaway container on this machine, as HostedScan runs them on its own.
//!
//! - **Targets** are the harness's `.gannin/security/targets.json`, so
//!   everyone with the harness as a project sees and can run the same ones.
//! - **Runs** are committed to the harness, one file per run, at
//!   `.gannin/security/runs/<target>/<started>.json`: what each scanner
//!   found, normalised into findings with a severity. Raw scanner output
//!   stays out of git (SSLyze's JSON alone is hundreds of KB).
//! - **Scanners** run in `gannin-scanner:<hash>`, built from [`CONTAINERFILE`]
//!   the first time (the tag changes when the file does). Apple `container`
//!   on a Mac, Docker elsewhere. Each scan is its own `run --rm` with only an
//!   empty output folder mounted and no credentials passed in; scanners run
//!   as an unprivileged user, so Nmap does a connect scan (`-sT`).
//!
//! Nothing here touches the UI; it runs git, the container CLI and the
//! network, so call it off the main thread.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const TARGETS_PATH: &str = ".gannin/security/targets.json";
pub const RUNS_PREFIX: &str = ".gannin/security/runs/";

/// The label everything Gannin makes in `container` carries, so cleanup can
/// find it and touch nothing else (as `SandboxImages.label`).
const LABEL: &str = "dev.andon.gannin=1";

// MARK: - Scanners

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scanner {
    Sslyze,
    Nmap,
}

impl Scanner {
    pub const ALL: [Scanner; 2] = [Scanner::Sslyze, Scanner::Nmap];

    pub fn title(self) -> &'static str {
        match self {
            Scanner::Sslyze => "SSLyze",
            Scanner::Nmap => "Nmap",
        }
    }

    /// What it checks, for its toggle's tooltip.
    pub fn about(self) -> &'static str {
        match self {
            Scanner::Sslyze => "TLS versions, ciphers, known TLS flaws and the certificate's trust and expiry",
            Scanner::Nmap => "The 1000 most common TCP ports, and what answers on each one open",
        }
    }
}

// MARK: - Findings

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    High,
    Medium,
    Low,
    Info,
}

impl Severity {
    pub const ALL: [Severity; 4] = [Severity::High, Severity::Medium, Severity::Low, Severity::Info];

    pub fn title(self) -> &'static str {
        match self {
            Severity::High => "High",
            Severity::Medium => "Medium",
            Severity::Low => "Low",
            Severity::Info => "Info",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Finding {
    /// Stable across runs (`nmap:port:53/tcp`, `sslyze:cert-expiry`), so a
    /// run can say what's new since the one before.
    pub id: String,
    pub severity: Severity,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
}

fn finding(id: impl Into<String>, severity: Severity, title: impl Into<String>, detail: impl Into<String>) -> Finding {
    Finding { id: id.into(), severity, title: title.into(), detail: detail.into() }
}

// MARK: - Targets

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Target {
    /// A slug of the address when made; never changes, as runs are filed by it.
    pub id: String,
    pub name: String,
    /// A host name, or a URL (its host and port are used).
    pub address: String,
    pub scanners: Vec<Scanner>,
}

impl Target {
    /// The host alone: `https://api.example.com:8443/x` → `api.example.com`.
    pub fn host(&self) -> String {
        host_and_port(&self.address).0
    }

    /// `host:port` for TLS: a URL's port, else 443.
    pub fn tls_endpoint(&self) -> String {
        let (host, port) = host_and_port(&self.address);
        format!("{host}:{}", port.unwrap_or(443))
    }
}

/// The host and any port in an address typed as a host, `host:port` or a URL.
pub fn host_and_port(address: &str) -> (String, Option<u16>) {
    let text = address.trim();
    let text = text.split_once("://").map(|(_, rest)| rest).unwrap_or(text);
    let text = text.split(['/', '?', '#']).next().unwrap_or(text);
    let text = text.rsplit_once('@').map(|(_, rest)| rest).unwrap_or(text);
    match text.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => match port.parse() {
            Ok(port) => (host.to_lowercase(), Some(port)),
            Err(_) => (text.to_lowercase(), None),
        },
        _ => (text.to_lowercase(), None),
    }
}

/// Whether a host is one a scanner can be pointed at: letters, digits,
/// dots and hyphens (an IPv4 address included). Keeps anything that could
/// read as a scanner's option off its command line.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 253 && !host.starts_with(['-', '.']) && host.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
}

/// A target's ID from its address, unique among `taken`.
pub fn new_id(address: &str, taken: &[String]) -> String {
    let base: String = host_and_port(address).0.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let base = base.trim_matches('-').to_string();
    let base = if base.is_empty() { "target".to_string() } else { base };
    let mut id = base.clone();
    let mut n = 2;
    while taken.iter().any(|t| t == &id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

#[derive(Default, Serialize, Deserialize)]
struct TargetsFile {
    #[serde(default)]
    targets: Vec<Target>,
}

pub fn parse_targets(text: Option<&str>) -> Vec<Target> {
    text.and_then(|t| serde_json::from_str::<TargetsFile>(t).ok()).map(|f| f.targets).unwrap_or_default()
}

/// The targets file with `target` put in (replacing one with its ID) or,
/// for `remove`, taken out; other people's targets as the harness has them.
pub fn targets_file(existing: Option<&str>, target: &Target, remove: bool) -> String {
    let mut targets = parse_targets(existing);
    let at = targets.iter().position(|t| t.id == target.id);
    match (at, remove) {
        (Some(i), true) => {
            targets.remove(i);
        }
        (Some(i), false) => targets[i] = target.clone(),
        (None, false) => targets.push(target.clone()),
        (None, true) => {}
    }
    let mut text = serde_json::to_string_pretty(&TargetsFile { targets }).unwrap_or_default();
    text.push('\n');
    text
}

// MARK: - Runs

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Queued,
    Running,
    Completed,
    Failed,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ScanResult {
    pub scanner: Scanner,
    pub status: Status,
    #[serde(default)]
    pub took_secs: f64,
    /// One line on what it saw ("3 open ports: 53, 80, 443").
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub findings: Vec<Finding>,
}

impl ScanResult {
    pub fn waiting(scanner: Scanner) -> Self {
        ScanResult { scanner, status: Status::Queued, took_secs: 0., summary: String::new(), error: None, findings: Vec::new() }
    }

    fn failed(scanner: Scanner, took: f64, error: String) -> Self {
        ScanResult { scanner, status: Status::Failed, took_secs: took, summary: String::new(), error: Some(error), findings: Vec::new() }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Run {
    pub target: String,
    /// The address as it was scanned, in case the target changes later.
    pub address: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    /// Who ran it, by GitHub login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    pub results: Vec<ScanResult>,
}

impl Run {
    pub fn findings(&self) -> impl Iterator<Item = &Finding> {
        self.results.iter().flat_map(|r| r.findings.iter())
    }

    pub fn count(&self, severity: Severity) -> usize {
        self.findings().filter(|f| f.severity == severity).count()
    }

    /// The run's state as a whole: running while any scanner is to go,
    /// failed when every one failed.
    pub fn status(&self) -> Status {
        if self.results.iter().any(|r| matches!(r.status, Status::Queued | Status::Running)) {
            Status::Running
        } else if !self.results.is_empty() && self.results.iter().all(|r| r.status == Status::Failed) {
            Status::Failed
        } else {
            Status::Completed
        }
    }

    /// Where it's committed in the harness.
    pub fn path(&self) -> String {
        format!("{RUNS_PREFIX}{}/{}.json", self.target, self.started_at.format("%Y%m%dT%H%M%SZ"))
    }

    pub fn file(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }
}

/// What the harness holds: its targets, and every run, newest first.
#[derive(Default, Clone)]
pub struct Book {
    pub targets: Vec<Target>,
    pub runs: Vec<Run>,
}

impl Book {
    pub fn runs_for<'a>(&'a self, target: &'a str) -> impl Iterator<Item = &'a Run> + 'a {
        self.runs.iter().filter(move |r| r.target == target)
    }
}

/// Reads the harness's targets and runs from its default branch on GitHub.
/// Fetches with git: off the main thread.
pub fn load(org: &str, harness: &str) -> Result<Book, String> {
    let snapshot = crate::harness_git::snapshot(org, harness).ok_or_else(|| format!("Couldn't read {harness} with git."))?;
    let targets = parse_targets(snapshot.file(TARGETS_PATH));
    let mut runs: Vec<Run> = snapshot.under(RUNS_PREFIX).filter_map(|(_, text)| serde_json::from_str(text).ok()).collect();
    runs.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    Ok(Book { targets, runs })
}

/// Commits the targets file with `target` saved or removed. A pull
/// request's address when the harness takes changes only through one.
pub fn save_target(org: &str, harness: &str, target: &Target, remove: bool) -> Result<Option<String>, String> {
    let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
    let headline = if remove { format!("Stop scanning {}", target.name) } else { format!("Scan target {}", target.name) };
    let result = crate::review_record::commit_file(&token, harness, TARGETS_PATH, &headline, &|existing| Some(targets_file(existing, target, remove)));
    crate::harness_git::refetch(org, harness);
    result
}

/// Commits a finished run to the harness.
pub fn save_run(org: &str, harness: &str, run: &Run) -> Result<Option<String>, String> {
    let token = crate::auth::token().ok_or("Sign in to GitHub first.")?;
    let text = run.file();
    let headline = format!("Security scan of {}: {}", run.address, run_summary(run));
    let result = crate::review_record::commit_file(&token, harness, &run.path(), &headline, &|_| Some(text.clone()));
    crate::harness_git::refetch(org, harness);
    result
}

/// "1 high, 2 low", or "nothing found".
pub fn run_summary(run: &Run) -> String {
    let parts: Vec<String> = Severity::ALL.iter().filter(|s| **s != Severity::Info).filter_map(|s| {
        let n = run.count(*s);
        (n > 0).then(|| format!("{n} {}", s.title().to_lowercase()))
    }).collect();
    if parts.is_empty() { "nothing found".into() } else { parts.join(", ") }
}

/// Whether a finding wasn't in the run before `run` of the same target.
pub fn is_new(book: &Book, run: &Run, finding: &Finding) -> bool {
    let earlier = book.runs_for(&run.target).filter(|r| r.started_at < run.started_at && r.status() != Status::Failed).max_by_key(|r| r.started_at);
    earlier.is_some_and(|e| !e.findings().any(|f| f.id == finding.id))
}

// MARK: - Container

/// The scanners' image. Changing it changes the tag, so it's built again.
const CONTAINERFILE: &str = "\
# Gannin's security scanner image: Nmap and SSLyze, run as an unprivileged user.
FROM python:3.12-slim
RUN apt-get update && apt-get install -y --no-install-recommends nmap ca-certificates \\
 && rm -rf /var/lib/apt/lists/* \\
 && pip install --no-cache-dir sslyze \\
 && useradd -m scanner
USER scanner
WORKDIR /out
";

/// The container CLI: Apple `container` on a Mac; Docker elsewhere, else
/// Podman (which takes the same commands).
fn runtime() -> &'static str {
    if cfg!(target_os = "macos") {
        "container"
    } else if find_binary("docker").is_some() || find_binary("podman").is_none() {
        "docker"
    } else {
        "podman"
    }
}

/// A binary in the usual places, as GUI apps don't get the shell's PATH.
fn find_binary(name: &str) -> Option<PathBuf> {
    let path_dirs = std::env::var("PATH").unwrap_or_default();
    let dirs = ["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin", "/bin"].into_iter().map(PathBuf::from).chain(path_dirs.split(':').filter(|d| !d.is_empty()).map(PathBuf::from));
    dirs.map(|d| d.join(name)).find(|p| p.exists())
}

fn runtime_binary() -> String {
    let name = runtime();
    find_binary(name).map(|p| p.display().to_string()).unwrap_or_else(|| name.to_string())
}

/// The output folder's mount. On Linux `:z` relabels it so SELinux
/// (Fedora, RHEL) lets the container write it; elsewhere it's ignored.
fn mount_arg(dir: &Path) -> String {
    if cfg!(target_os = "macos") { format!("{}:/out", dir.display()) } else { format!("{}:/out:z", dir.display()) }
}

pub fn image() -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(CONTAINERFILE.as_bytes());
    let short: String = hash.iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("gannin-scanner:{short}")
}

fn scanner_dir() -> PathBuf {
    crate::paths::app_dir().join("scanner")
}

fn run_cli(args: &[&str]) -> Result<std::process::Output, String> {
    Command::new(runtime_binary()).args(args).stdin(Stdio::null()).output().map_err(|e| format!("Couldn't run {}: {e}. Install it to run scans.", runtime()))
}

fn stderr_line(output: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string()
}

/// Starts the container service when it's stopped (a Mac's only), and
/// builds the scanner image when it isn't there. Can take minutes the
/// first time.
pub fn prepare(progress: &dyn Fn(&str)) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let running = run_cli(&["system", "status"])?.status.success();
        if !running {
            progress("Starting Apple container");
            let out = run_cli(&["system", "start", "--disable-kernel-install", "--timeout", "60"])?;
            if !out.status.success() {
                return Err(format!("Apple container's service didn't start: {}. Run container system start to see why.", stderr_line(&out)));
            }
        }
    } else {
        let out = run_cli(&["info"])?;
        if !out.status.success() {
            return Err(format!("{} isn't running, or this user can't reach it (Docker needs the user in the docker group): {}", runtime(), stderr_line(&out)));
        }
    }
    let image = image();
    if run_cli(&["image", "inspect", &image])?.status.success() {
        return Ok(());
    }
    progress("Building the scanner image");
    let dir = scanner_dir().join("build");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("Containerfile"), CONTAINERFILE).map_err(|e| e.to_string())?;
    let dir_text = dir.display().to_string();
    let file = dir.join("Containerfile").display().to_string();
    let out = run_cli(&["build", "--label", LABEL, "-t", &image, "-f", &file, &dir_text])?;
    if !out.status.success() {
        return Err(format!("The scanner image didn't build: {}", stderr_line(&out)));
    }
    Ok(())
}

/// Runs one scanner against the target in its own container and reads
/// what it found. Never fails outright: a failure is a result.
pub fn scan(scanner: Scanner, target: &Target) -> ScanResult {
    let started = std::time::Instant::now();
    let took = || started.elapsed().as_secs_f64();
    let host = target.host();
    if !valid_host(&host) {
        return ScanResult::failed(scanner, 0., format!("{host:?} isn't a host name or address."));
    }
    let out_dir = scanner_dir().join("out").join(uuid::Uuid::new_v4().to_string());
    if let Err(e) = std::fs::create_dir_all(&out_dir) {
        return ScanResult::failed(scanner, 0., e.to_string());
    }
    // The scanner's user isn't this one: let it write.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&out_dir, std::fs::Permissions::from_mode(0o777));
    }
    let mount = mount_arg(&out_dir);
    let image = image();
    let endpoint = target.tls_endpoint();
    let command: Vec<&str> = match scanner {
        Scanner::Sslyze => vec!["sslyze", "--json_out=/out/result.json", &endpoint],
        Scanner::Nmap => vec!["nmap", "-sT", "-sV", "--top-ports", "1000", "-T4", "--host-timeout", "15m", "-oX", "/out/result.xml", &host],
    };
    let mut args = vec!["run", "--rm", "--label", LABEL, "-v", &mount, &image];
    args.extend(command);
    let output = run_cli(&args);
    let result_file = out_dir.join(if scanner == Scanner::Nmap { "result.xml" } else { "result.json" });
    let written = std::fs::read_to_string(&result_file).ok();
    let _ = std::fs::remove_dir_all(&out_dir);
    let output = match output {
        Ok(output) => output,
        Err(e) => return ScanResult::failed(scanner, took(), e),
    };
    // SSLyze exits 1 when the server isn't compliant with Mozilla's
    // configuration: that's a finding, not a failure.
    let Some(text) = written else {
        let why = stderr_line(&output);
        return ScanResult::failed(scanner, took(), if why.is_empty() { format!("{} wrote nothing.", scanner.title()) } else { why });
    };
    let parsed = match scanner {
        Scanner::Nmap => parse_nmap(&text),
        Scanner::Sslyze => parse_sslyze(&text, &String::from_utf8_lossy(&output.stdout), Utc::now()),
    };
    match parsed {
        Ok((summary, findings)) => ScanResult { scanner, status: Status::Completed, took_secs: took(), summary, error: None, findings },
        Err(error) => ScanResult::failed(scanner, took(), error),
    }
}

// MARK: - Nmap

/// Ports that shouldn't face the internet: databases, caches, remote
/// desktops, unencrypted logins, Docker's API.
fn risky_port(port: u16) -> Option<&'static str> {
    Some(match port {
        21 => "FTP sends logins unencrypted",
        23 => "Telnet sends logins unencrypted",
        445 | 139 => "Windows file sharing",
        1433 => "SQL Server",
        2375 => "Docker's API, unauthenticated",
        3306 => "MySQL",
        3389 => "Remote Desktop",
        5432 => "PostgreSQL",
        5900 => "VNC",
        6379 => "Redis",
        9200 => "Elasticsearch",
        11211 => "Memcached",
        27017 => "MongoDB",
        _ => return None,
    })
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let key = format!(" {name}=\"");
    let start = tag.find(&key)? + key.len();
    let end = tag[start..].find('"')? + start;
    Some(xml_text(&tag[start..end]))
}

fn xml_text(text: &str) -> String {
    text.replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// Nmap's XML: each open port a finding; web ports are expected, so info.
pub fn parse_nmap(xml: &str) -> Result<(String, Vec<Finding>), String> {
    if !xml.contains("<nmaprun") {
        return Err("Nmap's output couldn't be read.".into());
    }
    if xml.contains("<hosts up=\"0\"") {
        return Ok(("The host didn't answer".into(), vec![finding("nmap:down", Severity::Info, "The host didn't answer", "Nmap had no reply from it: it's down, or drops every probe.")]));
    }
    let mut findings = Vec::new();
    let mut open = Vec::new();
    for chunk in xml.split("<port ").skip(1) {
        // Put back the space `<port ` took, so its attributes read like the rest.
        let chunk = format!(" {}", chunk.split("</port>").next().unwrap_or(chunk));
        let chunk = chunk.as_str();
        let state = chunk.find("<state ").map(|i| &chunk[i..]).and_then(|s| attr(s, "state"));
        if state.as_deref() != Some("open") {
            continue;
        }
        let protocol = attr(chunk, "protocol").unwrap_or_else(|| "tcp".into());
        let Some(port) = attr(chunk, "portid").and_then(|p| p.parse::<u16>().ok()) else { continue };
        let service = chunk.find("<service ").map(|i| &chunk[i..]);
        let name = service.and_then(|s| attr(s, "name")).unwrap_or_default();
        let product = [service.and_then(|s| attr(s, "product")), service.and_then(|s| attr(s, "version")), service.and_then(|s| attr(s, "extrainfo")).map(|e| format!("({e})"))]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ");
        open.push(port.to_string());
        let what = if name.is_empty() { String::new() } else { format!(": {name}") };
        let (severity, why) = match (port, risky_port(port)) {
            (_, Some(why)) => (Severity::Medium, format!("{why}; it shouldn't be reachable from the internet.")),
            (80 | 443, _) => (Severity::Info, "Expected for a web service.".to_string()),
            _ => (Severity::Low, "Check it's meant to be reachable.".to_string()),
        };
        let detail = if product.is_empty() { why } else { format!("{product}. {why}") };
        findings.push(finding(format!("nmap:port:{port}/{protocol}"), severity, format!("Port {port}/{protocol} open{what}"), detail));
    }
    let summary = match open.len() {
        0 => "No open ports in the top 1000".to_string(),
        1 => format!("1 open port: {}", open[0]),
        n => format!("{n} open ports: {}", open.join(", ")),
    };
    Ok((summary, findings))
}

// MARK: - SSLyze

/// JSON with every number of more than 18 digits (outside strings) made 0.
/// SSLyze writes keys' moduli and serials as bare integers, past what
/// serde_json reads; nothing here reads them.
fn small_numbers(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let (mut in_string, mut escaped) = (false, false);
    let mut chars = json.chars().peekable();
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => in_string = false,
                _ => {}
            }
        } else if c.is_ascii_digit() {
            let mut number = String::from(c);
            while let Some(&d) = chars.peek() {
                if !(d.is_ascii_digit() || matches!(d, '.' | 'e' | 'E' | '+' | '-')) {
                    break;
                }
                number.push(d);
                chars.next();
            }
            out.push_str(if number.chars().filter(char::is_ascii_digit).count() > 18 { "0" } else { &number });
        } else {
            in_string = c == '"';
            out.push(c);
        }
    }
    out
}

/// SSLyze's JSON, and its stdout for the compliance check (which isn't in
/// the JSON).
pub fn parse_sslyze(json: &str, stdout: &str, now: DateTime<Utc>) -> Result<(String, Vec<Finding>), String> {
    let value: Value = serde_json::from_str(&small_numbers(json)).map_err(|e| format!("SSLyze's output couldn't be read: {e}"))?;
    let Some(server) = value["server_scan_results"].as_array().and_then(|a| a.first()) else {
        return Err("SSLyze scanned nothing.".into());
    };
    if server["scan_status"].as_str() != Some("COMPLETED") {
        let why = server["connectivity_error_trace"].as_str().or(server["connectivity_status"].as_str()).unwrap_or("it couldn't connect");
        return Err(format!("SSLyze couldn't connect: {}", why.lines().last().unwrap_or(why)));
    }
    let result = &server["scan_result"];
    let ok = |key: &str| result[key]["status"].as_str() == Some("COMPLETED");
    let r = |key: &str| &result[key]["result"];
    let mut findings = Vec::new();

    // Versions.
    let accepted = |key: &str| r(key)["accepted_cipher_suites"].as_array().map_or(0, |a| a.len());
    let mut versions = Vec::new();
    for (key, name, severity) in [
        ("ssl_2_0_cipher_suites", "SSL 2.0", Some(Severity::High)),
        ("ssl_3_0_cipher_suites", "SSL 3.0", Some(Severity::High)),
        ("tls_1_0_cipher_suites", "TLS 1.0", Some(Severity::Medium)),
        ("tls_1_1_cipher_suites", "TLS 1.1", Some(Severity::Medium)),
        ("tls_1_2_cipher_suites", "TLS 1.2", None),
        ("tls_1_3_cipher_suites", "TLS 1.3", None),
    ] {
        if !ok(key) || accepted(key) == 0 {
            continue;
        }
        versions.push(name);
        if let Some(severity) = severity {
            let id = format!("sslyze:version:{}", name.to_lowercase().replace([' ', '.'], ""));
            findings.push(finding(id, severity, format!("{name} accepted"), format!("{} cipher suites accepted. It's deprecated and has known weaknesses; turn it off.", accepted(key))));
        }
    }

    // The certificate.
    let mut expiry = String::new();
    if ok("certificate_info") {
        let deployment = &r("certificate_info")["certificate_deployments"][0];
        let trusted = deployment["path_validation_results"].as_array().is_some_and(|p| !p.is_empty() && p.iter().all(|v| v["was_validation_successful"].as_bool() == Some(true)));
        if !trusted {
            findings.push(finding("sslyze:cert-untrusted", Severity::High, "Certificate isn't trusted", "It doesn't validate against the usual trust stores: self-signed, an incomplete chain, or the wrong name."));
        }
        if let Some(after) = deployment["received_certificate_chain"][0]["not_valid_after"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()) {
            let days = (after.with_timezone(&Utc) - now).num_days();
            expiry = if days < 0 { "certificate expired".into() } else { format!("certificate expires in {days} days") };
            let date = after.format("%-d %B %Y");
            let flagged = match days {
                d if d < 0 => Some((Severity::High, "Certificate expired".to_string())),
                d if d < 14 => Some((Severity::Medium, format!("Certificate expires in {d} days"))),
                d if d < 30 => Some((Severity::Low, format!("Certificate expires in {d} days"))),
                _ => None,
            };
            if let Some((severity, title)) = flagged {
                findings.push(finding("sslyze:cert-expiry", severity, title, format!("It's valid until {date}. Check it renews automatically.")));
            }
        }
    }

    // Known flaws.
    let flag = |findings: &mut Vec<Finding>, key: &str, field: &str, bad: bool, id: &str, severity: Severity, title: &str, detail: &str| {
        if ok(key) && r(key)[field].as_bool() == Some(bad) {
            findings.push(finding(id, severity, title, detail));
        }
    };
    flag(&mut findings, "heartbleed", "is_vulnerable_to_heartbleed", true, "sslyze:heartbleed", Severity::High, "Vulnerable to Heartbleed", "CVE-2014-0160: the server's memory can be read remotely.");
    flag(&mut findings, "openssl_ccs_injection", "is_vulnerable_to_ccs_injection", true, "sslyze:ccs", Severity::High, "Vulnerable to OpenSSL CCS injection", "CVE-2014-0224.");
    flag(&mut findings, "tls_compression", "supports_compression", true, "sslyze:compression", Severity::Medium, "TLS compression on", "Open to CRIME: turn compression off.");
    flag(&mut findings, "tls_fallback_scsv", "supports_fallback_scsv", false, "sslyze:fallback-scsv", Severity::Low, "No downgrade protection", "TLS_FALLBACK_SCSV isn't supported.");
    flag(&mut findings, "session_renegotiation", "is_vulnerable_to_client_renegotiation_dos", true, "sslyze:renegotiation-dos", Severity::Low, "Client renegotiation allowed", "Clients can start renegotiation, which can be used to tie the server up.");
    if ok("robot") && r("robot")["robot_result"].as_str().is_some_and(|v| v.starts_with("VULNERABLE")) {
        findings.push(finding("sslyze:robot", Severity::High, "Vulnerable to ROBOT", "RSA key exchange can be attacked to decrypt traffic."));
    }

    // Mozilla's intermediate configuration, from stdout.
    let mut failing = Vec::new();
    let mut in_failure = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.contains("FAILED - Not compliant") {
            in_failure = true;
        } else if in_failure && trimmed.starts_with("* ") {
            failing.push(trimmed.trim_start_matches("* ").to_string());
        } else if in_failure && !trimmed.is_empty() {
            in_failure = false;
        }
    }
    if !failing.is_empty() {
        findings.push(finding("sslyze:mozilla-intermediate", Severity::Info, "Not Mozilla intermediate compliant", failing.join("\n")));
    }

    let mut summary = if versions.is_empty() { "No TLS versions accepted".to_string() } else { versions.join(", ") };
    if !expiry.is_empty() {
        summary.push_str(&format!("; {expiry}"));
    }
    findings.sort_by_key(|f| f.severity);
    Ok((summary, findings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_read_as_hosts_and_ports() {
        assert_eq!(host_and_port("api.ctrl-hub.dev"), ("api.ctrl-hub.dev".into(), None));
        assert_eq!(host_and_port("https://API.example.com:8443/x?y"), ("api.example.com".into(), Some(8443)));
        assert_eq!(host_and_port("example.com:22"), ("example.com".into(), Some(22)));
        let t = Target { id: "a".into(), name: "A".into(), address: "https://a.dev/path".into(), scanners: vec![] };
        assert_eq!(t.tls_endpoint(), "a.dev:443");
    }

    #[test]
    fn only_plain_hosts_are_scanned() {
        assert!(valid_host("api.ctrl-hub.dev"));
        assert!(valid_host("10.0.0.1"));
        assert!(!valid_host("-oX"));
        assert!(!valid_host("a b"));
        assert!(!valid_host("a;rm"));
        assert!(!valid_host(""));
    }

    #[test]
    fn ids_are_unique_slugs() {
        assert_eq!(new_id("https://api.ctrl-hub.dev/", &[]), "api-ctrl-hub-dev");
        assert_eq!(new_id("api.ctrl-hub.dev", &["api-ctrl-hub-dev".into()]), "api-ctrl-hub-dev-2");
    }

    #[test]
    fn targets_file_keeps_others() {
        let a = Target { id: "a".into(), name: "A".into(), address: "a.dev".into(), scanners: vec![Scanner::Nmap] };
        let b = Target { id: "b".into(), name: "B".into(), address: "b.dev".into(), scanners: vec![Scanner::Sslyze] };
        let one = targets_file(None, &a, false);
        let two = targets_file(Some(&one), &b, false);
        assert_eq!(parse_targets(Some(&two)).len(), 2);
        let renamed = Target { name: "A2".into(), ..a.clone() };
        let three = targets_file(Some(&two), &renamed, false);
        assert_eq!(parse_targets(Some(&three))[0].name, "A2");
        let four = targets_file(Some(&three), &a, true);
        assert_eq!(parse_targets(Some(&four)), vec![b]);
    }

    const NMAP: &str = r#"<?xml version="1.0"?><nmaprun scanner="nmap"><host><ports>
<port protocol="tcp" portid="53"><state state="open" reason="syn-ack" reason_ttl="0"/><service name="domain" product="NLnet Labs NSD" method="probed" conf="10"><cpe>cpe:/a:nlnetlabs:nsd</cpe></service></port>
<port protocol="tcp" portid="443"><state state="open" reason="syn-ack" reason_ttl="0"/><service name="http" product="Golang net/http server" extrainfo="Go-IPFS json-rpc or InfluxDB API" tunnel="ssl" method="probed" conf="10"></service></port>
<port protocol="tcp" portid="5432"><state state="open" reason="syn-ack" reason_ttl="0"/><service name="postgresql" method="probed" conf="10"/></port>
<port protocol="tcp" portid="8080"><state state="closed" reason="conn-refused" reason_ttl="0"/><service name="http-proxy" method="table" conf="3"/></port>
</ports></host><runstats><hosts up="1" down="0" total="1"/></runstats></nmaprun>"#;

    #[test]
    fn nmap_open_ports_become_findings() {
        let (summary, findings) = parse_nmap(NMAP).unwrap();
        assert_eq!(summary, "3 open ports: 53, 443, 5432");
        assert_eq!(findings.len(), 3);
        assert_eq!(findings[0].id, "nmap:port:53/tcp");
        assert_eq!(findings[0].severity, Severity::Low);
        assert!(findings[0].detail.starts_with("NLnet Labs NSD."));
        assert_eq!(findings[1].severity, Severity::Info);
        assert_eq!(findings[2].severity, Severity::Medium);
        assert!(parse_nmap("nonsense").is_err());
    }

    #[test]
    fn nmap_host_down() {
        let (summary, findings) = parse_nmap(r#"<nmaprun><runstats><hosts up="0" down="1" total="1"/></runstats></nmaprun>"#).unwrap();
        assert_eq!(summary, "The host didn't answer");
        assert_eq!(findings[0].severity, Severity::Info);
    }

    fn sslyze_json(tls10: usize, not_after: &str, trusted: bool, heartbleed: bool) -> String {
        let suites = |n: usize| serde_json::json!({ "status": "COMPLETED", "result": { "accepted_cipher_suites": vec![serde_json::json!({}); n] } });
        serde_json::json!({ "server_scan_results": [{ "scan_status": "COMPLETED", "scan_result": {
            "certificate_info": { "status": "COMPLETED", "result": { "certificate_deployments": [{
                "received_certificate_chain": [{ "not_valid_after": not_after }],
                "path_validation_results": [{ "was_validation_successful": trusted }]
            }] } },
            "ssl_2_0_cipher_suites": suites(0), "ssl_3_0_cipher_suites": suites(0),
            "tls_1_0_cipher_suites": suites(tls10), "tls_1_1_cipher_suites": suites(0),
            "tls_1_2_cipher_suites": suites(3), "tls_1_3_cipher_suites": suites(3),
            "heartbleed": { "status": "COMPLETED", "result": { "is_vulnerable_to_heartbleed": heartbleed } },
            "tls_fallback_scsv": { "status": "COMPLETED", "result": { "supports_fallback_scsv": true } },
            "robot": { "status": "COMPLETED", "result": { "robot_result": "NOT_VULNERABLE_RSA_NOT_SUPPORTED" } }
        } }] })
        .to_string()
    }

    #[test]
    fn sslyze_clean_server_with_a_cert_due() {
        let now = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").unwrap().with_timezone(&Utc);
        let stdout = "    api.ctrl-hub.dev:443: FAILED - Not compliant.\n        * tls_curves: TLS curves {'secp521r1'} are supported, but should be rejected.\n\n";
        let (summary, findings) = parse_sslyze(&sslyze_json(0, "2026-12-23T12:03:21Z", true, false), stdout, now).unwrap();
        assert_eq!(summary, "TLS 1.2, TLS 1.3; certificate expires in 23 days");
        let ids: Vec<&str> = findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, vec!["sslyze:cert-expiry", "sslyze:mozilla-intermediate"]);
        assert_eq!(findings[0].severity, Severity::Low);
        assert!(findings[1].detail.starts_with("tls_curves"));
    }

    #[test]
    fn huge_numbers_are_read_as_zero() {
        let json = r#"{"n": 123456789012345678901234567890, "s": "12345678901234567890123 \"x\"", "f": -1.5e3, "k": 42}"#;
        let v: Value = serde_json::from_str(&small_numbers(json)).unwrap();
        assert_eq!(v["n"], 0);
        assert_eq!(v["s"], "12345678901234567890123 \"x\"");
        assert_eq!(v["f"], -1500.0);
        assert_eq!(v["k"], 42);
    }

    #[test]
    fn sslyze_bad_server() {
        let now = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").unwrap().with_timezone(&Utc);
        let (_, findings) = parse_sslyze(&sslyze_json(5, "2026-11-01T00:00:00Z", false, true), "", now).unwrap();
        let high: Vec<&str> = findings.iter().filter(|f| f.severity == Severity::High).map(|f| f.id.as_str()).collect();
        assert_eq!(high, vec!["sslyze:cert-untrusted", "sslyze:cert-expiry", "sslyze:heartbleed"]);
        assert!(findings.iter().any(|f| f.id == "sslyze:version:tls10" && f.severity == Severity::Medium));
    }

    #[test]
    fn runs_say_what_is_new() {
        let at = |s: &str| DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc);
        let port = |p: u16| finding(format!("nmap:port:{p}/tcp"), Severity::Low, "", "");
        let run = |time: &str, ports: &[u16]| Run {
            target: "a".into(),
            address: "a.dev".into(),
            started_at: at(time),
            finished_at: None,
            by: None,
            results: vec![ScanResult { scanner: Scanner::Nmap, status: Status::Completed, took_secs: 1., summary: String::new(), error: None, findings: ports.iter().map(|p| port(*p)).collect() }],
        };
        let older = run("2026-11-01T00:00:00Z", &[53]);
        let newer = run("2026-11-30T00:00:00Z", &[53, 22]);
        let book = Book { targets: vec![], runs: vec![newer.clone(), older.clone()] };
        assert!(!is_new(&book, &newer, &port(53)));
        assert!(is_new(&book, &newer, &port(22)));
        assert!(!is_new(&book, &older, &port(53)));
        assert_eq!(run_summary(&newer), "2 low");
        assert_eq!(newer.path(), ".gannin/security/runs/a/20261130T000000Z.json");
    }
}

/// A real scan through the container, for checking by hand:
/// `SCAN_HOST=example.com cargo test --release security::live -- --ignored --nocapture`.
/// Builds the image when it isn't there; commits nothing.
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn scan_a_host() {
        let host = std::env::var("SCAN_HOST").expect("SCAN_HOST");
        prepare(&|stage| eprintln!("{stage}")).unwrap();
        let target = Target { id: "live".into(), name: host.clone(), address: host, scanners: Scanner::ALL.to_vec() };
        for scanner in Scanner::ALL {
            let result = scan(scanner, &target);
            eprintln!("{}", serde_json::to_string_pretty(&result).unwrap());
            assert_eq!(result.status, Status::Completed, "{:?}", result.error);
        }
    }
}
