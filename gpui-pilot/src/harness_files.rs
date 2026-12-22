//! Browse, upload, download and copy session-ready paths for files in the
//! connected harness — whether on this Mac or on a remote server over SSH.
//!
//! Includes a gitignored `.gannin-cache/uploads` shortcut so scratch files
//! transferred between machines never dirty the harness checkout, while still
//! letting you browse and upload anywhere in the harness (including
//! `.worktrees/<branch>/files/`).

use crate::charts::Theme;
use crate::launch::quote;
use crate::servers::Server;
use chrono::Datelike;
use gpui::{div, prelude::*, px, ClickEvent, Context, Entity, Focusable, FontWeight, SharedString, Subscription, Window};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Gitignored scratch folder inside a harness for transferring files between
/// machines without dirtying git status.
pub const UPLOADS_DIR: &str = ".gannin-cache/uploads";
const MAX_PREVIEW_BYTES: usize = 64 * 1024;

/// The harness folder this browser is connected to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HarnessTarget {
    /// Absolute path to the harness root on `server` (or this Mac if `None`).
    pub root: PathBuf,
    /// Remote server, or `None` when on this Mac.
    pub server: Option<Server>,
    /// Short display label (repo name or folder name).
    pub label: String,
}

impl HarnessTarget {
    pub fn place_label(&self) -> String {
        let path = self.root.display().to_string();
        match &self.server {
            Some(server) => format!("{}: {path}", server.name()),
            None => {
                let home = std::env::var("HOME").unwrap_or_default();
                if !home.is_empty() && path.starts_with(&home) {
                    format!("~{}", &path[home.len()..])
                } else {
                    path
                }
            }
        }
    }

    /// Full path on the target machine for a relative path inside the harness.
    pub fn abs_path(&self, rel: &str) -> String {
        let base = self.root.display().to_string();
        let base = base.trim_end_matches('/');
        if rel.is_empty() {
            base.to_string()
        } else {
            format!("{base}/{rel}")
        }
    }
}

/// One entry in a directory listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub rel_path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
}

/// Preview content for a selected file.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Preview {
    Loading,
    Text { body: String, truncated: bool },
    Binary { kind: &'static str },
    Error(String),
}

#[derive(Clone, Debug)]
struct Banner {
    message: String,
    is_error: bool,
    /// Optional path ready to copy in one click (e.g. just-uploaded file).
    copy_path: Option<String>,
    /// Optional local path to reveal in Finder (e.g. just-downloaded file).
    reveal_path: Option<PathBuf>,
}

// MARK: - Path helpers

/// Normalizes a relative path inside the harness, rejecting `..` or null bytes.
pub fn sanitize_rel_path(rel: &str) -> Option<String> {
    if rel.contains('\0') || rel.contains('\\') {
        return None;
    }
    let mut parts = Vec::new();
    for part in rel.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

/// Joins a relative directory path and a single child filename safely.
pub fn join_rel(dir: &str, name: &str) -> Option<String> {
    let dir = sanitize_rel_path(dir)?;
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return None;
    }
    Some(if dir.is_empty() { trimmed.to_string() } else { format!("{dir}/{trimmed}") })
}

fn parent_rel(rel: &str) -> String {
    match rel.rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

fn format_time(unix_secs: i64) -> String {
    let Some(dt) = chrono::DateTime::from_timestamp(unix_secs, 0) else {
        return String::new();
    };
    let local = dt.with_timezone(&chrono::Local);
    let now = chrono::Local::now();
    let diff = now.signed_duration_since(local);
    if diff.num_seconds() < 60 && diff.num_seconds() >= 0 {
        "just now".into()
    } else if diff.num_minutes() < 60 && diff.num_minutes() >= 0 {
        format!("{}m ago", diff.num_minutes())
    } else if diff.num_hours() < 24 && local.date_naive() == now.date_naive() {
        format!("{}h ago", diff.num_hours())
    } else if local.year_ce() == now.year_ce() {
        local.format("%-d %b %H:%M").to_string()
    } else {
        local.format("%-d %b %Y").to_string()
    }
}

fn is_text_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "readme" | "license" | "makefile" | "dockerfile" | ".gitignore" | ".env" | ".env.example" | "claude.md" | "agents.md"
    ) {
        return true;
    }
    let Some((_, ext)) = lower.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext,
        "md" | "markdown"
            | "txt"
            | "json"
            | "jsonl"
            | "yaml"
            | "yml"
            | "toml"
            | "csv"
            | "tsv"
            | "log"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "sql"
            | "sh"
            | "bash"
            | "zsh"
            | "rs"
            | "swift"
            | "py"
            | "rb"
            | "go"
            | "js"
            | "jsx"
            | "ts"
            | "tsx"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "java"
            | "kt"
            | "ini"
            | "cfg"
            | "conf"
            | "diff"
            | "patch"
            | "svg"
            | "env"
    )
}

fn is_image_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some((_, ext)) = lower.rsplit_once('.') else {
        return false;
    };
    matches!(ext, "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "heic" | "ico" | "tiff")
}

// MARK: - Local & remote filesystem operations (blocking: call off main thread)

fn ensure_uploads_dir(target: &HarnessTarget) -> Result<(), String> {
    let cache_dir = target.abs_path(".gannin-cache");
    let uploads_dir = target.abs_path(UPLOADS_DIR);
    let ignore = "# Gannin's synced GitHub data, session folders, and uploaded files.\n*\n";
    match &target.server {
        None => {
            std::fs::create_dir_all(&uploads_dir).map_err(|e| format!("Couldn't create uploads folder: {e}"))?;
            let gitignore = Path::new(&cache_dir).join(".gitignore");
            if !gitignore.exists() {
                let _ = std::fs::write(gitignore, ignore);
            }
            Ok(())
        }
        Some(server) => {
            let cmd = format!(
                "mkdir -p {uploads} && ([ -e {ignore_path} ] || printf '%s' {ignore_body} > {ignore_path})",
                uploads = quote(&uploads_dir),
                ignore_path = quote(&format!("{cache_dir}/.gitignore")),
                ignore_body = quote(ignore),
            );
            crate::servers::command_within(server, &cmd, None, Some(crate::servers::READ_TIMEOUT)).map(|_| ())
        }
    }
}

pub fn list_dir(target: &HarnessTarget, rel_dir: &str, create_if_uploads: bool) -> Result<Vec<Entry>, String> {
    let rel_dir = sanitize_rel_path(rel_dir).ok_or_else(|| "Invalid folder path.".to_string())?;
    if create_if_uploads && rel_dir == UPLOADS_DIR {
        ensure_uploads_dir(target)?;
    }
    let mut entries = match &target.server {
        None => list_dir_local(&target.root, &rel_dir)?,
        Some(server) => list_dir_remote(server, &target.root, &rel_dir)?,
    };
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    Ok(entries)
}

fn list_dir_local(root: &Path, rel_dir: &str) -> Result<Vec<Entry>, String> {
    let dir = if rel_dir.is_empty() { root.to_path_buf() } else { root.join(rel_dir) };
    let read = std::fs::read_dir(&dir).map_err(|e| format!("Couldn't read {}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for item in read.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if name == ".git" {
            continue;
        }
        let path = item.path();
        let meta = std::fs::metadata(&path).or_else(|_| std::fs::symlink_metadata(&path));
        let (is_dir, size, modified) = match meta {
            Ok(m) => {
                let is_dir = m.is_dir();
                let size = if is_dir { 0 } else { m.len() };
                let modified = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
                (is_dir, size, modified)
            }
            Err(_) => (false, 0, None),
        };
        let Some(rel_path) = join_rel(rel_dir, &name) else { continue };
        out.push(Entry { name, rel_path, is_dir, size, modified });
    }
    Ok(out)
}

fn list_dir_remote(server: &Server, root: &Path, rel_dir: &str) -> Result<Vec<Entry>, String> {
    let py = r#"
import json, os, sys
root = os.path.normpath(sys.argv[1])
rel = sys.argv[2]
target = os.path.normpath(os.path.join(root, rel)) if rel else root
if target != root and not target.startswith(root + os.sep):
    sys.stderr.write("Path escapes harness root\n")
    sys.exit(2)
out = []
with os.scandir(target) as it:
    for e in it:
        if e.name == ".git":
            continue
        try:
            st = e.stat(follow_symlinks=True)
            is_dir = e.is_dir(follow_symlinks=True)
            out.append({"name": e.name, "is_dir": is_dir, "size": 0 if is_dir else st.st_size, "modified": int(st.st_mtime)})
        except OSError:
            try:
                st = e.stat(follow_symlinks=False)
                out.append({"name": e.name, "is_dir": False, "size": st.st_size, "modified": int(st.st_mtime)})
            except OSError:
                pass
print(json.dumps(out))
"#;
    let cmd = format!(
        "python3 -c {} {} {}",
        quote(py),
        quote(&root.display().to_string()),
        quote(rel_dir),
    );
    let raw = crate::servers::command_within(server, &cmd, None, Some(crate::servers::READ_TIMEOUT))?;
    let parsed: Vec<serde_json::Value> = serde_json::from_slice(&raw).map_err(|e| format!("Couldn't parse directory listing from {}: {e}", server.name()))?;
    let mut out = Vec::with_capacity(parsed.len());
    for item in parsed {
        let Some(name) = item["name"].as_str() else { continue };
        let Some(rel_path) = join_rel(rel_dir, name) else { continue };
        out.push(Entry {
            name: name.to_string(),
            rel_path,
            is_dir: item["is_dir"].as_bool().unwrap_or(false),
            size: item["size"].as_u64().unwrap_or(0),
            modified: item["modified"].as_i64(),
        });
    }
    Ok(out)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("Couldn't create {}: {e}", dst.display()))?;
    for entry in std::fs::read_dir(src).map_err(|e| format!("Couldn't read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else {
            std::fs::copy(&from, &to).map_err(|e| format!("Couldn't copy {}: {e}", from.display()))?;
        }
    }
    Ok(())
}

/// Uploads local files or folders from this Mac into `target`'s `rel_dir`.
/// Returns the relative paths (inside the harness) of each uploaded item.
pub fn upload_paths(target: &HarnessTarget, rel_dir: &str, sources: &[PathBuf]) -> Result<Vec<String>, String> {
    let rel_dir = sanitize_rel_path(rel_dir).ok_or_else(|| "Invalid destination folder.".to_string())?;
    if rel_dir == UPLOADS_DIR || rel_dir.starts_with(&format!("{UPLOADS_DIR}/")) {
        ensure_uploads_dir(target)?;
    }
    let dest_abs = target.abs_path(&rel_dir);
    let mut uploaded = Vec::new();
    for src in sources {
        let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| format!("Invalid path: {}", src.display()))?;
        let rel_dest = join_rel(&rel_dir, &name).ok_or_else(|| format!("Invalid filename: {name}"))?;
        let item_abs = target.abs_path(&rel_dest);
        match &target.server {
            None => {
                std::fs::create_dir_all(&dest_abs).map_err(|e| format!("Couldn't create {dest_abs}: {e}"))?;
                let dst = PathBuf::from(&item_abs);
                if src.canonicalize().ok() == dst.canonicalize().ok() && dst.exists() {
                    uploaded.push(rel_dest);
                    continue;
                }
                if src.is_dir() {
                    copy_dir_recursive(src, &dst)?;
                } else {
                    std::fs::copy(src, &dst).map_err(|e| format!("Couldn't copy {name}: {e}"))?;
                }
            }
            Some(server) => {
                if src.is_dir() {
                    let parent = src.parent().ok_or_else(|| format!("Couldn't locate parent of {}", src.display()))?;
                    let out = Command::new("tar")
                        .env("COPYFILE_DISABLE", "1")
                        .arg("-C")
                        .arg(parent)
                        .args(["-cf", "-", &name])
                        .stdin(Stdio::null())
                        .stdout(Stdio::piped())
                        .stderr(Stdio::piped())
                        .output()
                        .map_err(|e| format!("Couldn't pack {name}: {e}"))?;
                    if !out.status.success() {
                        return Err(format!("Couldn't pack {name}: {}", String::from_utf8_lossy(&out.stderr).trim()));
                    }
                    let cmd = format!("mkdir -p {} && tar -C {} -xf -", quote(&dest_abs), quote(&dest_abs));
                    crate::servers::command(server, &cmd, Some(&out.stdout))?;
                } else {
                    let bytes = std::fs::read(src).map_err(|e| format!("Couldn't read {}: {e}", src.display()))?;
                    let cmd = format!("mkdir -p {} && cat > {}", quote(&dest_abs), quote(&item_abs));
                    crate::servers::command(server, &cmd, Some(&bytes))?;
                }
            }
        }
        uploaded.push(rel_dest);
    }
    Ok(uploaded)
}

/// Downloads a file from the harness (local or remote) to `dest` on this Mac.
pub fn download_file(target: &HarnessTarget, rel_path: &str, dest: &Path) -> Result<(), String> {
    let rel_path = sanitize_rel_path(rel_path).filter(|p| !p.is_empty()).ok_or_else(|| "Invalid file path.".to_string())?;
    let abs = target.abs_path(&rel_path);
    match &target.server {
        None => {
            std::fs::copy(&abs, dest).map_err(|e| format!("Couldn't copy file: {e}"))?;
            Ok(())
        }
        Some(server) => {
            let bytes = crate::servers::command(server, &format!("cat {}", quote(&abs)), None)?;
            std::fs::write(dest, bytes).map_err(|e| format!("Couldn't save {}: {e}", dest.display()))
        }
    }
}

pub fn make_dir(target: &HarnessTarget, rel_path: &str) -> Result<(), String> {
    let rel_path = sanitize_rel_path(rel_path).filter(|p| !p.is_empty()).ok_or_else(|| "Invalid folder name.".to_string())?;
    let abs = target.abs_path(&rel_path);
    match &target.server {
        None => std::fs::create_dir_all(&abs).map_err(|e| format!("Couldn't create folder: {e}")),
        Some(server) => crate::servers::command_within(server, &format!("mkdir -p {}", quote(&abs)), None, Some(crate::servers::READ_TIMEOUT)).map(|_| ()),
    }
}

pub fn delete_entry(target: &HarnessTarget, rel_path: &str, is_dir: bool) -> Result<(), String> {
    let rel_path = sanitize_rel_path(rel_path).filter(|p| !p.is_empty()).ok_or_else(|| "Refusing to delete harness root.".to_string())?;
    let abs = target.abs_path(&rel_path);
    match &target.server {
        None => {
            if is_dir {
                std::fs::remove_dir_all(&abs).map_err(|e| format!("Couldn't delete folder: {e}"))
            } else {
                std::fs::remove_file(&abs).map_err(|e| format!("Couldn't delete file: {e}"))
            }
        }
        Some(server) => {
            let cmd = if is_dir { format!("rm -rf {}", quote(&abs)) } else { format!("rm -f {}", quote(&abs)) };
            crate::servers::command_within(server, &cmd, None, Some(crate::servers::READ_TIMEOUT)).map(|_| ())
        }
    }
}

fn read_preview(target: &HarnessTarget, entry: &Entry) -> Preview {
    if entry.is_dir {
        return Preview::Binary { kind: "Folder" };
    }
    if is_image_name(&entry.name) {
        return Preview::Binary { kind: "Image" };
    }
    if !is_text_name(&entry.name) && entry.size > MAX_PREVIEW_BYTES as u64 {
        return Preview::Binary { kind: "Binary file" };
    }
    let abs = target.abs_path(&entry.rel_path);
    let read_result: Result<Vec<u8>, String> = match &target.server {
        None => {
            use std::io::Read;
            std::fs::File::open(&abs)
                .and_then(|mut f| {
                    let mut buf = vec![0u8; MAX_PREVIEW_BYTES + 1];
                    let n = f.read(&mut buf)?;
                    buf.truncate(n);
                    Ok(buf)
                })
                .map_err(|e| e.to_string())
        }
        Some(server) => crate::servers::command_within(server, &format!("head -c {} {}", MAX_PREVIEW_BYTES + 1, quote(&abs)), None, Some(crate::servers::READ_TIMEOUT)),
    };
    match read_result {
        Ok(mut bytes) => {
            let truncated = bytes.len() > MAX_PREVIEW_BYTES;
            if truncated {
                bytes.truncate(MAX_PREVIEW_BYTES);
            }
            if bytes.contains(&0) {
                return Preview::Binary { kind: "Binary file" };
            }
            match String::from_utf8(bytes) {
                Ok(body) => Preview::Text { body, truncated },
                Err(_) => Preview::Binary { kind: "Binary file" },
            }
        }
        Err(e) => Preview::Error(e),
    }
}

// MARK: - GPUI Page

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FileSort {
    Name,
    Size,
    Modified,
}

impl FileSort {
    fn default_descending(self) -> bool {
        matches!(self, FileSort::Size | FileSort::Modified)
    }
}

fn compare_entries(a: &Entry, b: &Entry, column: FileSort, descending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let flip = |ord: Ordering| if descending { ord.reverse() } else { ord };
    let name_cmp = || a.name.to_lowercase().cmp(&b.name.to_lowercase());
    match column {
        FileSort::Name => b.is_dir.cmp(&a.is_dir).then_with(|| flip(name_cmp())),
        FileSort::Size => a.is_dir.cmp(&b.is_dir).then_with(|| {
            if a.is_dir {
                name_cmp()
            } else {
                flip(a.size.cmp(&b.size)).then_with(name_cmp)
            }
        }),
        FileSort::Modified => match (a.modified, b.modified) {
            (Some(ma), Some(mb)) => flip(ma.cmp(&mb)).then_with(name_cmp),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => name_cmp(),
        },
    }
}

pub struct HarnessFilesPage {
    target: Option<HarnessTarget>,
    dir: String,
    entries: Vec<Entry>,
    sort: (FileSort, bool),
    selected: Option<String>,
    preview: Option<Preview>,
    loading: bool,
    busy: Option<String>,
    show_hidden: bool,
    creating_dir: bool,
    banner: Option<Banner>,
    copied: Option<(String, Instant)>,
    filter: Entity<editor::Editor>,
    folder_name: Entity<editor::Editor>,
    generation: u64,
    preview_generation: u64,
    _subs: Vec<Subscription>,
}

impl HarnessFilesPage {
    pub fn new(target: Option<HarnessTarget>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter = cx.new(|cx| {
            let mut e = editor::Editor::single_line(window, cx);
            e.set_placeholder_text("Filter files", window, cx);
            e
        });
        let folder_name = cx.new(|cx| {
            let mut e = editor::Editor::single_line(window, cx);
            e.set_placeholder_text("New folder name", window, cx);
            e
        });
        let subs = vec![cx.observe(&filter, |_, _, cx| cx.notify()), cx.observe(&folder_name, |_, _, cx| cx.notify())];
        let mut page = Self {
            target,
            dir: String::new(),
            entries: Vec::new(),
            sort: (FileSort::Name, false),
            selected: None,
            preview: None,
            loading: false,
            busy: None,
            show_hidden: false,
            creating_dir: false,
            banner: None,
            copied: None,
            filter,
            folder_name,
            generation: 0,
            preview_generation: 0,
            _subs: subs,
        };
        page.reload(false, cx);
        page
    }

    pub fn set_target(&mut self, target: Option<HarnessTarget>, cx: &mut Context<Self>) {
        if self.target == target {
            return;
        }
        self.target = target;
        self.dir.clear();
        self.entries.clear();
        self.selected = None;
        self.preview = None;
        self.banner = None;
        self.creating_dir = false;
        self.reload(false, cx);
    }

    pub fn reload(&mut self, create_if_uploads: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        let Some(target) = self.target.clone() else {
            self.entries.clear();
            self.loading = false;
            cx.notify();
            return;
        };
        let dir = self.dir.clone();
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let loaded = cx.background_executor().spawn(async move { list_dir(&target, &dir, create_if_uploads) }).await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.loading = false;
                match loaded {
                    Ok(entries) => {
                        this.entries = entries;
                        if let Some(sel) = this.selected.as_deref() {
                            if !this.entries.iter().any(|e| e.rel_path == sel) {
                                this.selected = None;
                                this.preview = None;
                            }
                        }
                    }
                    Err(err) => {
                        this.entries.clear();
                        this.banner = Some(Banner { message: err, is_error: true, copy_path: None, reveal_path: None });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn navigate_to(&mut self, rel: String, create_if_uploads: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(clean) = sanitize_rel_path(&rel) else { return };
        self.dir = clean;
        self.selected = None;
        self.preview = None;
        self.creating_dir = false;
        self.filter.update(cx, |e, cx| e.set_text("", window, cx));
        self.reload(create_if_uploads, cx);
    }

    fn select_entry(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        if entry.is_dir {
            self.navigate_to(entry.rel_path, false, window, cx);
            return;
        }
        self.selected = Some(entry.rel_path.clone());
        self.preview = Some(Preview::Loading);
        self.preview_generation += 1;
        let generation = self.preview_generation;
        let Some(target) = self.target.clone() else { return };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let preview = cx.background_executor().spawn(async move { read_preview(&target, &entry) }).await;
            this.update(cx, |this, cx| {
                if this.preview_generation != generation {
                    return;
                }
                this.preview = Some(preview);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn copy_text(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        let at = Instant::now();
        self.copied = Some((key.clone(), at));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                if this.copied.as_ref().is_some_and(|(k, t)| k == &key && *t == at) {
                    this.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn prompt_upload(&mut self, cx: &mut Context<Self>) {
        if self.target.is_none() || self.busy.is_some() {
            return;
        }
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: true,
            multiple: true,
            prompt: Some("Upload to Harness".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            if paths.is_empty() {
                return;
            }
            this.update(cx, |this, cx| this.upload(paths, cx)).ok();
        })
        .detach();
    }

    fn upload(&mut self, sources: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else { return };
        if sources.is_empty() {
            return;
        }
        let count = sources.len();
        let dir = self.dir.clone();
        self.busy = Some(format!("Uploading {count} item{}…", if count == 1 { "" } else { "s" }));
        self.banner = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let target_bg = target.clone();
            let dir_bg = dir.clone();
            let result = cx.background_executor().spawn(async move { upload_paths(&target_bg, &dir_bg, &sources) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match result {
                    Ok(uploaded) => {
                        let first_abs = uploaded.first().map(|r| target.abs_path(r));
                        let msg = if uploaded.len() == 1 {
                            format!("Uploaded {}", uploaded[0])
                        } else {
                            format!("Uploaded {} items to {}", uploaded.len(), if dir.is_empty() { "harness root" } else { &dir })
                        };
                        this.banner = Some(Banner { message: msg, is_error: false, copy_path: first_abs, reveal_path: None });
                        this.reload(false, cx);
                    }
                    Err(err) => {
                        this.banner = Some(Banner { message: err, is_error: true, copy_path: None, reveal_path: None });
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn download(&mut self, entry: Entry, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else { return };
        if entry.is_dir || self.busy.is_some() {
            return;
        }
        let default_dir = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_else(|| PathBuf::from("."));
        let save = cx.prompt_for_new_path(&default_dir, Some(&entry.name));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(dest))) = save.await else { return };
            let name = entry.name.clone();
            let rel = entry.rel_path.clone();
            this.update(cx, |this, cx| {
                this.busy = Some(format!("Downloading {name}…"));
                this.banner = None;
                cx.notify();
            })
            .ok();
            let dest_bg = dest.clone();
            let res = cx.background_executor().spawn(async move { download_file(&target, &rel, &dest_bg) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match res {
                    Ok(()) => {
                        this.banner = Some(Banner {
                            message: format!("Saved {name} to {}", dest.display()),
                            is_error: false,
                            copy_path: None,
                            reveal_path: Some(dest),
                        });
                    }
                    Err(err) => {
                        this.banner = Some(Banner { message: err, is_error: true, copy_path: None, reveal_path: None });
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn create_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else { return };
        let name = self.folder_name.read(cx).text(cx).trim().to_string();
        let Some(rel) = join_rel(&self.dir, &name) else {
            self.banner = Some(Banner { message: "Enter a valid folder name (no slashes).".into(), is_error: true, copy_path: None, reveal_path: None });
            cx.notify();
            return;
        };
        self.creating_dir = false;
        self.folder_name.update(cx, |e, cx| e.set_text("", window, cx));
        self.busy = Some(format!("Creating {name}…"));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let rel_bg = rel.clone();
            let res = cx.background_executor().spawn(async move { make_dir(&target, &rel_bg) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match res {
                    Ok(()) => {
                        this.banner = None;
                        this.reload(false, cx);
                    }
                    Err(err) => {
                        this.banner = Some(Banner { message: err, is_error: true, copy_path: None, reveal_path: None });
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn confirm_delete(&mut self, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else { return };
        let kind = if entry.is_dir { "folder" } else { "file" };
        let detail = format!("Delete `{}` from {}? This cannot be undone.", entry.rel_path, target.place_label());
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Delete {kind} \"{}\"?", entry.name), Some(&detail), &["Delete", "Cancel"], cx);
        cx.spawn(async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let rel = entry.rel_path.clone();
            let is_dir = entry.is_dir;
            let name = entry.name.clone();
            this.update(cx, |this, cx| {
                this.busy = Some(format!("Deleting {name}…"));
                cx.notify();
            })
            .ok();
            let res = cx.background_executor().spawn(async move { delete_entry(&target, &rel, is_dir) }).await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match res {
                    Ok(()) => {
                        if this.selected.as_deref() == Some(entry.rel_path.as_str()) {
                            this.selected = None;
                            this.preview = None;
                        }
                        this.banner = Some(Banner { message: format!("Deleted {name}"), is_error: false, copy_path: None, reveal_path: None });
                        this.reload(false, cx);
                    }
                    Err(err) => {
                        this.banner = Some(Banner { message: err, is_error: true, copy_path: None, reveal_path: None });
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn chip(id: impl Into<SharedString>, label: impl Into<SharedString>, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id(gpui::ElementId::Name(id.into()))
            .flex_none()
            .px_2()
            .py_0p5()
            .rounded_md()
            .text_sm()
            .cursor_pointer()
            .border_1()
            .border_color(if on { theme.selected } else { theme.border })
            .when(on, |d| d.bg(theme.selected.opacity(0.15)).text_color(theme.selected))
            .hover(|s| s.bg(theme.row_selected))
            .child(label.into())
    }
}

impl Render for HarnessFilesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_window(window);
        let Some(target) = self.target.clone() else {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .bg(theme.bg)
                .child(gpui::svg().path("icons/folder.svg").size(px(28.)).text_color(theme.tertiary))
                .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).child("No harness connected"))
                .child(div().text_sm().text_color(theme.secondary).child("Open a local or remote harness folder from the title bar to browse and upload files."))
                .into_any_element();
        };

        let is_remote = target.server.is_some();
        let host_badge = match &target.server {
            Some(s) => (true, s.name()),
            None => (false, if cfg!(target_os = "macos") { "This Mac" } else { "This Machine" }.to_string()),
        };

        // Toolbar
        let toolbar = div()
            .flex_none()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.sidebar)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_0p5()
                    .rounded_md()
                    .bg(if host_badge.0 { theme.selected.opacity(0.15) } else { theme.tile })
                    .text_xs()
                    .text_color(if host_badge.0 { theme.selected } else { theme.secondary })
                    .child(gpui::svg().path(if host_badge.0 { "icons/server.svg" } else { "icons/folder.svg" }).size(px(12.)).text_color(if host_badge.0 { theme.selected } else { theme.secondary }))
                    .child(host_badge.1),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child(target.label.clone()))
            .child(div().text_xs().text_color(theme.secondary).truncate().child(target.place_label()))
            .child(div().flex_1())
            .child(
                Self::chip("hf-upload", "Upload…", true, &theme).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.prompt_upload(cx);
                })),
            )
            .child(
                Self::chip("hf-new-folder", "New Folder", self.creating_dir, &theme).on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.creating_dir = !this.creating_dir;
                    if this.creating_dir {
                        this.folder_name.update(cx, |e, cx| e.set_text("", window, cx));
                        let handle = this.folder_name.read(cx).focus_handle(cx);
                        window.focus(&handle, cx);
                    }
                    cx.notify();
                })),
            )
            .child(
                Self::chip("hf-hidden", "Hidden", self.show_hidden, &theme).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.show_hidden = !this.show_hidden;
                    cx.notify();
                })),
            )
            .child(
                div()
                    .id("hf-refresh")
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.row_selected))
                    .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Refresh".into())).into())
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.reload(false, cx)))
                    .child(gpui::svg().path("icons/rotate_cw.svg").size(px(14.)).text_color(theme.secondary)),
            );

        // Quick-jump & Breadcrumbs + Filter bar
        let mut crumbs = div().flex().flex_row().flex_wrap().items_center().gap_1().text_sm();
        crumbs = crumbs.child(
            div()
                .id("crumb-root")
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .cursor_pointer()
                .font_weight(if self.dir.is_empty() { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if self.dir.is_empty() { theme.fg } else { theme.secondary })
                .hover(|s| s.bg(theme.row_selected))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.navigate_to(String::new(), false, window, cx)))
                .child(target.label.clone()),
        );
        if !self.dir.is_empty() {
            let mut acc = String::new();
            let segments: Vec<&str> = self.dir.split('/').collect();
            for (i, seg) in segments.iter().enumerate() {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(seg);
                let target_dir = acc.clone();
                let last = i + 1 == segments.len();
                crumbs = crumbs.child(div().text_color(theme.tertiary).child("/")).child(
                    div()
                        .id(SharedString::from(format!("crumb-{i}")))
                        .px_1p5()
                        .py_0p5()
                        .rounded_md()
                        .cursor_pointer()
                        .font_weight(if last { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(if last { theme.fg } else { theme.secondary })
                        .hover(|s| s.bg(theme.row_selected))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.navigate_to(target_dir.clone(), false, window, cx)))
                        .child((*seg).to_string()),
                );
            }
        }

        let nav_bar = div()
            .flex_none()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(theme.border)
            .child(
                Self::chip("jump-root", "Root", self.dir.is_empty(), &theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.navigate_to(String::new(), false, window, cx))),
            )
            .child(
                Self::chip("jump-uploads", "Uploads (gitignored)", self.dir == UPLOADS_DIR, &theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.navigate_to(UPLOADS_DIR.to_string(), true, window, cx))),
            )
            .child(
                Self::chip("jump-worktrees", "Worktrees", self.dir == ".worktrees" || self.dir.starts_with(".worktrees/"), &theme)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.navigate_to(".worktrees".to_string(), false, window, cx))),
            )
            .child(div().w(px(1.)).h(px(16.)).bg(theme.border))
            .child(div().flex_1().min_w(px(160.)).child(crumbs))
            .child(div().w(px(200.)).px_2().py_0p5().rounded_md().border_1().border_color(theme.border).bg(theme.bg).text_sm().child(self.filter.clone()));

        // Inline New Folder bar
        let new_folder_bar = self.creating_dir.then(|| {
            div()
                .flex_none()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(div().text_sm().text_color(theme.secondary).child("New folder:"))
                .child(div().w(px(260.)).px_2().py_0p5().rounded_md().border_1().border_color(theme.border).bg(theme.bg).text_sm().child(self.folder_name.clone()))
                .child(Self::chip("hf-create-go", "Create", true, &theme).on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.create_folder(window, cx))))
                .child(Self::chip("hf-create-cancel", "Cancel", false, &theme).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.creating_dir = false;
                    cx.notify();
                })))
        });

        // Busy / Status banner
        let banner_el = if let Some(busy) = &self.busy {
            Some(
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(theme.selected.opacity(0.1))
                    .text_sm()
                    .text_color(theme.selected)
                    .child(busy.clone())
                    .into_any_element(),
            )
        } else {
            self.banner.as_ref().map(|b| {
                let tint = if b.is_error { theme.critical() } else { theme.good() };
                let copy_copied = b.copy_path.as_ref().is_some_and(|_| self.copied.as_ref().is_some_and(|(k, _)| k == "banner"));
                div()
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .bg(tint.opacity(0.12))
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().text_color(tint).child(b.message.clone()))
                    .when_some(b.copy_path.clone(), |d, path| {
                        d.child(
                            Self::chip("hf-banner-copy", if copy_copied { "✓ Copied" } else { "Copy path" }, true, &theme).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.copy_text("banner".into(), path.clone(), cx);
                            })),
                        )
                    })
                    .when_some(b.reveal_path.clone(), |d, path| {
                        d.child(
                            Self::chip("hf-banner-reveal", if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in Files" }, false, &theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                                cx.reveal_path(&path);
                            })),
                        )
                    })
                    .child(
                        div()
                            .id("hf-banner-dismiss")
                            .px_1p5()
                            .py_0p5()
                            .rounded_md()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(theme.secondary)
                            .hover(|s| s.bg(theme.row_selected))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.banner = None;
                                cx.notify();
                            }))
                            .child("×"),
                    )
                    .into_any_element()
            })
        };

        // Filtered and sorted rows
        let query = self.filter.read(cx).text(cx).trim().to_lowercase();
        let (sort_col, sort_desc) = self.sort;
        let mut visible: Vec<Entry> = self
            .entries
            .iter()
            .filter(|e| {
                if !self.show_hidden && e.name.starts_with('.') {
                    return false;
                }
                if query.is_empty() {
                    return true;
                }
                query.split_whitespace().all(|w| e.name.to_lowercase().contains(w))
            })
            .cloned()
            .collect();
        visible.sort_by(|a, b| compare_entries(a, b, sort_col, sort_desc));

        let col_header = |id: &'static str, title: &'static str, col: FileSort, width: Option<f32>, right: bool, cx: &mut Context<Self>| {
            let active = sort_col == col;
            let marker = if active { if sort_desc { " ↓" } else { " ↑" } } else { "" };
            div()
                .id(id)
                .when_some(width, |d, w| d.w(px(w)).flex_none())
                .when(width.is_none(), |d| d.flex_1().min_w_0())
                .when(right, |d| d.text_right())
                .rounded_sm()
                .cursor_pointer()
                .when(active, |d| d.text_color(theme.fg))
                .hover(|s| s.text_color(theme.fg))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.sort = if this.sort.0 == col { (col, !this.sort.1) } else { (col, col.default_descending()) };
                    cx.notify();
                }))
                .child(div().truncate().child(format!("{title}{marker}")))
        };
        let list_header = div()
            .flex_none()
            .h(px(28.))
            .px_4()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.secondary)
            .child(div().w(px(14.)).flex_none())
            .child(col_header("hf-sort-name", "Name", FileSort::Name, None, false, cx))
            .child(col_header("hf-sort-size", "Size", FileSort::Size, Some(74.), true, cx))
            .child(col_header("hf-sort-modified", "Modified", FileSort::Modified, Some(110.), true, cx))
            .child(div().w(px(108.)).flex_none());

        let mut list = div().id("hf-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();

        if !self.dir.is_empty() {
            let up = parent_rel(&self.dir);
            list = list.child(
                div()
                    .id("hf-row-up")
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.grid)
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.row_selected.opacity(0.6)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.navigate_to(up.clone(), false, window, cx)))
                    .child(gpui::svg().path("icons/arrow_left.svg").size(px(14.)).text_color(theme.secondary))
                    .child(div().text_sm().text_color(theme.secondary).child("..")),
            );
        }

        if self.loading && visible.is_empty() {
            list = list.child(div().p_6().text_sm().text_color(theme.secondary).child(if is_remote { "Reading remote folder…" } else { "Reading folder…" }));
        } else if visible.is_empty() {
            list = list.child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .p_8()
                    .child(gpui::svg().path("icons/folder.svg").size(px(24.)).text_color(theme.tertiary))
                    .child(div().text_sm().text_color(theme.secondary).child(if query.is_empty() {
                        "Drop files or folders here, or click Upload… to add files."
                    } else {
                        "No files match the filter."
                    })),
            );
        } else {
            for (i, entry) in visible.into_iter().enumerate() {
                let is_selected = self.selected.as_deref() == Some(entry.rel_path.as_str());
                let icon = if entry.is_dir {
                    "icons/folder.svg"
                } else if is_text_name(&entry.name) {
                    "icons/file_text_outlined.svg"
                } else {
                    "icons/file.svg"
                };
                let abs = target.abs_path(&entry.rel_path);
                let copy_key = format!("row-{}", entry.rel_path);
                let copied = self.copied.as_ref().is_some_and(|(k, _)| k == &copy_key);
                let click_entry = entry.clone();
                let dl_entry = entry.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(format!("hf-row-{i}")))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .px_4()
                        .py_1p5()
                        .border_b_1()
                        .border_color(theme.grid)
                        .cursor_pointer()
                        .when(is_selected, |d| d.bg(theme.selected.opacity(0.14)))
                        .when(!is_selected, |d| d.hover(|s| s.bg(theme.row_selected.opacity(0.6))))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.select_entry(click_entry.clone(), window, cx)))
                        .child(gpui::svg().path(icon).size(px(14.)).flex_none().text_color(if entry.is_dir { theme.selected } else { theme.secondary }))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(if entry.is_dir { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                .child(entry.name.clone()),
                        )
                        .child(div().w(px(74.)).flex_none().text_right().text_xs().text_color(theme.secondary).child(if entry.is_dir { String::new() } else { format_size(entry.size) }))
                        .child(div().w(px(110.)).flex_none().text_right().text_xs().text_color(theme.tertiary).child(entry.modified.map(format_time).unwrap_or_default()))
                        .child(
                            div()
                                .w(px(108.))
                                .flex_none()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_end()
                                .gap_1p5()
                                .child(
                                    div()
                                        .id(SharedString::from(format!("hf-copy-{i}")))
                                        .flex_none()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_1()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_md()
                                        .border_1()
                                        .border_color(if copied { theme.good() } else { theme.border })
                                        .text_xs()
                                        .text_color(if copied { theme.good() } else { theme.secondary })
                                        .hover(|s| s.bg(theme.row_selected))
                                        .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip("Copy path to paste into a session".into())).into())
                                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                            cx.stop_propagation();
                                            this.copy_text(copy_key.clone(), abs.clone(), cx);
                                        }))
                                        .child(gpui::svg().path(if copied { "icons/check.svg" } else { "icons/copy.svg" }).size(px(12.)).text_color(if copied { theme.good() } else { theme.secondary }))
                                        .child(if copied { "Copied" } else { "Copy" }),
                                )
                                .when(!entry.is_dir, |d| {
                                    d.child(
                                        div()
                                            .id(SharedString::from(format!("hf-dl-{i}")))
                                            .flex_none()
                                            .px_1p5()
                                            .py_0p5()
                                            .rounded_md()
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_xs()
                                            .text_color(theme.secondary)
                                            .hover(|s| s.bg(theme.row_selected))
                                            .tooltip(|_, cx| cx.new(|_| crate::issues::Tooltip(if cfg!(target_os = "macos") { "Download a copy to this Mac" } else { "Save a copy locally" }.into())).into())
                                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.download(dl_entry.clone(), cx);
                                            }))
                                            .child("Save"),
                                    )
                                }),
                        ),
                );
            }
        }

        // Right detail / preview pane when a file is selected
        let selected_entry = self.selected.as_deref().and_then(|sel| self.entries.iter().find(|e| e.rel_path == sel)).cloned();
        let detail_pane = selected_entry.map(|entry| {
            let abs = target.abs_path(&entry.rel_path);
            let rel = entry.rel_path.clone();
            let copied_abs = self.copied.as_ref().is_some_and(|(k, _)| k == "detail-abs");
            let copied_rel = self.copied.as_ref().is_some_and(|(k, _)| k == "detail-rel");
            let dl_entry = entry.clone();
            let del_entry = entry.clone();
            let local_open = (!is_remote).then(|| PathBuf::from(&abs));

            let preview_el = match self.preview.as_ref() {
                None | Some(Preview::Loading) => div().text_xs().text_color(theme.secondary).child("Loading preview…").into_any_element(),
                Some(Preview::Text { body, truncated }) => div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .when(*truncated, |d| d.child(div().text_xs().text_color(theme.orange()).child("Showing first 64 KB.")))
                    .child(
                        div()
                            .id("hf-preview-text")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .p_2()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.bg)
                            .text_xs()
                            .font_family(crate::zed::MONO)
                            .child(body.clone()),
                    )
                    .into_any_element(),
                Some(Preview::Binary { kind }) => div()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.bg)
                    .text_xs()
                    .text_color(theme.secondary)
                    .child(format!("{kind} ({}) — download or copy its path to share with a session.", format_size(entry.size)))
                    .into_any_element(),
                Some(Preview::Error(err)) => div().text_xs().text_color(theme.critical()).child(format!("Couldn't preview: {err}")).into_any_element(),
            };

            div()
                .w(px(360.))
                .flex_none()
                .h_full()
                .flex()
                .flex_col()
                .gap_3()
                .p_4()
                .border_l_1()
                .border_color(theme.border)
                .bg(theme.sidebar)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(entry.name.clone()))
                                .child(div().text_xs().text_color(theme.secondary).child(match entry.modified.map(format_time) {
                                    Some(t) if !t.is_empty() => format!("{} · {t}", format_size(entry.size)),
                                    _ => format_size(entry.size),
                                })),
                        )
                        .child(
                            div()
                                .id("hf-detail-close")
                                .px_1p5()
                                .py_0p5()
                                .rounded_md()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(theme.secondary)
                                .hover(|s| s.bg(theme.row_selected))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.selected = None;
                                    this.preview = None;
                                    cx.notify();
                                }))
                                .child("×"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().text_xs().text_color(theme.secondary).child("Path for sessions"))
                        .child(div().p_2().rounded_md().border_1().border_color(theme.border).bg(theme.bg).text_xs().font_family(crate::zed::MONO).child(abs.clone()))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap_1p5()
                                .child(
                                    Self::chip("hf-detail-copy-abs", if copied_abs { "✓ Copied Path" } else { "Copy Path" }, true, &theme).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.copy_text("detail-abs".into(), abs.clone(), cx);
                                    })),
                                )
                                .child(
                                    Self::chip("hf-detail-copy-rel", if copied_rel { "✓ Copied Relative" } else { "Copy Relative" }, false, &theme).on_click(cx.listener(
                                        move |this, _: &ClickEvent, _, cx| {
                                            this.copy_text("detail-rel".into(), rel.clone(), cx);
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_1p5()
                        .child(
                            Self::chip("hf-detail-download", "Download…", false, &theme).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.download(dl_entry.clone(), cx);
                            })),
                        )
                        .when_some(local_open.clone(), |d, path| {
                            let reveal = path.clone();
                            d.child(Self::chip("hf-detail-open", "Open", false, &theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.open_with_system(&path))))
                                .child(Self::chip("hf-detail-reveal", "Reveal", false, &theme).on_click(cx.listener(move |_, _: &ClickEvent, _, cx| cx.reveal_path(&reveal))))
                        })
                        .child(
                            Self::chip("hf-detail-delete", "Delete", false, &theme)
                                .text_color(theme.critical())
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.confirm_delete(del_entry.clone(), window, cx))),
                        ),
                )
                .child(preview_el)
        });

        let over_bg = theme.selected.opacity(0.08);
        let over_border = theme.selected;
        div()
            .id("harness-files-page")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .border_2()
            .border_color(gpui::transparent_black())
            .drag_over::<gpui::ExternalPaths>(move |s, _, _, _| s.bg(over_bg).border_color(over_border))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                let files: Vec<PathBuf> = paths.paths().to_vec();
                this.upload(files, cx);
            }))
            .child(toolbar)
            .child(nav_bar)
            .when_some(new_folder_bar, |d, bar| d.child(bar))
            .when_some(banner_el, |d, b| d.child(b))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(div().flex_1().min_w_0().h_full().flex().flex_col().child(list_header).child(list))
                    .when_some(detail_pane, |d, pane| d.child(pane)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_sanitization_rejects_traversal() {
        assert_eq!(sanitize_rel_path(""), Some(String::new()));
        assert_eq!(sanitize_rel_path("/plans//foo.md/"), Some("plans/foo.md".into()));
        assert_eq!(sanitize_rel_path("./.gannin-cache/uploads"), Some(".gannin-cache/uploads".into()));
        assert_eq!(sanitize_rel_path("../secret"), None);
        assert_eq!(sanitize_rel_path("plans/../../etc/passwd"), None);
        assert_eq!(sanitize_rel_path("a\0b"), None);

        assert_eq!(join_rel("", "a.txt"), Some("a.txt".into()));
        assert_eq!(join_rel("plans", "a.txt"), Some("plans/a.txt".into()));
        assert_eq!(join_rel("plans", "../a.txt"), None);
        assert_eq!(join_rel("plans", "sub/a.txt"), None);
        assert_eq!(join_rel("plans", ""), None);
    }

    #[test]
    fn local_upload_list_download_and_delete() {
        let root = std::env::temp_dir().join(format!("gannin-hf-test-{}", uuid::Uuid::new_v4()));
        let src_dir = std::env::temp_dir().join(format!("gannin-hf-src-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&src_dir).unwrap();
        let src_file = src_dir.join("notes.txt");
        std::fs::write(&src_file, "hello harness").unwrap();

        let target = HarnessTarget { root: root.clone(), server: None, label: "harness".into() };
        let uploaded = upload_paths(&target, UPLOADS_DIR, &[src_file]).unwrap();
        assert_eq!(uploaded, vec![".gannin-cache/uploads/notes.txt"]);
        assert!(root.join(".gannin-cache/.gitignore").exists());

        let entries = list_dir(&target, UPLOADS_DIR, false).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "notes.txt");
        assert_eq!(entries[0].size, 13);

        let dl = src_dir.join("downloaded.txt");
        download_file(&target, ".gannin-cache/uploads/notes.txt", &dl).unwrap();
        assert_eq!(std::fs::read_to_string(&dl).unwrap(), "hello harness");

        assert_eq!(
            read_preview(&target, &entries[0]),
            Preview::Text { body: "hello harness".into(), truncated: false }
        );

        make_dir(&target, ".gannin-cache/uploads/sub").unwrap();
        assert!(root.join(".gannin-cache/uploads/sub").is_dir());

        delete_entry(&target, ".gannin-cache/uploads/notes.txt", false).unwrap();
        assert!(!root.join(".gannin-cache/uploads/notes.txt").exists());
        assert!(delete_entry(&target, "", true).is_err());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&src_dir);
    }

    #[test]
    fn compare_entries_sorts_by_name_size_and_modified() {
        let dir = Entry { name: "prompts".into(), rel_path: "prompts".into(), is_dir: true, size: 0, modified: Some(200) };
        let small_new = Entry { name: "b.md".into(), rel_path: "b.md".into(), is_dir: false, size: 10, modified: Some(300) };
        let big_old = Entry { name: "a.md".into(), rel_path: "a.md".into(), is_dir: false, size: 500, modified: Some(100) };
        let undated = Entry { name: "c.md".into(), rel_path: "c.md".into(), is_dir: false, size: 50, modified: None };

        let order = |col: FileSort, desc: bool| -> Vec<&str> {
            let mut items = [&dir, &small_new, &big_old, &undated];
            items.sort_by(|a, b| compare_entries(a, b, col, desc));
            items.into_iter().map(|e| e.name.as_str()).collect()
        };

        assert_eq!(order(FileSort::Name, false), vec!["prompts", "a.md", "b.md", "c.md"]);
        assert_eq!(order(FileSort::Name, true), vec!["prompts", "c.md", "b.md", "a.md"]);
        assert_eq!(order(FileSort::Size, true), vec!["a.md", "c.md", "b.md", "prompts"]);
        assert_eq!(order(FileSort::Size, false), vec!["b.md", "c.md", "a.md", "prompts"]);
        assert_eq!(order(FileSort::Modified, true), vec!["b.md", "prompts", "a.md", "c.md"]);
        assert_eq!(order(FileSort::Modified, false), vec!["a.md", "prompts", "b.md", "c.md"]);
    }
}
