//! Local voice dictation for prompt composers and terminal sessions.
//!
//! Audio capture and speech-to-text run locally on this Mac using Apple's
//! Speech framework (`SFSpeechRecognizer` + `AVAudioEngine`), so dictating
//! works identically for both local and remote SSH LLM sessions: the Mac
//! transcribes speech into text, and the active panel or session sends that
//! text over the local or SSH terminal.

use crate::charts::Theme;
use gpui::{div, prelude::*, px, Context, Entity, Focusable, SharedString, Task, Window};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
static NEXT_GEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Idle,
    Starting,
    Listening,
    Stopping,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub active: bool,
    pub status: Status,
    pub transcript: String,
    pub level: f32,
    pub error: Option<String>,
}

struct SharedState {
    owner: Option<u64>,
    generation: u64,
    status: Status,
    transcript: String,
    level: f32,
    error: Option<String>,
}

impl Default for SharedState {
    fn default() -> Self {
        Self { owner: None, generation: 0, status: Status::Idle, transcript: String::new(), level: 0.0, error: None }
    }
}

static STATE: OnceLock<Mutex<SharedState>> = OnceLock::new();

fn state() -> &'static Mutex<SharedState> {
    STATE.get_or_init(|| {
        platform::init();
        Mutex::new(SharedState::default())
    })
}

/// Allocates a unique owner ID for a composer or session surface.
pub fn new_owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

/// Starts dictation for `owner`, stopping any previous active dictation.
pub fn start(owner: u64) -> u64 {
    let gen = NEXT_GEN.fetch_add(1, Ordering::Relaxed);
    let prev_gen = {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        let prev = (s.status != Status::Idle).then_some(s.generation);
        s.owner = Some(owner);
        s.generation = gen;
        s.status = Status::Starting;
        s.transcript.clear();
        s.level = 0.0;
        s.error = None;
        prev
    };
    if let Some(prev) = prev_gen {
        platform::cancel(prev);
    }
    platform::start(gen);
    gen
}

/// Finishes dictation gracefully so the recognizer can flush its final text.
pub fn stop(owner: u64) {
    let gen = {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        if s.owner != Some(owner) || matches!(s.status, Status::Idle | Status::Stopping) {
            return;
        }
        s.status = Status::Stopping;
        s.level = 0.0;
        s.generation
    };
    platform::stop(gen);
}

/// Cancels dictation immediately without waiting for a final flush.
pub fn cancel(owner: u64) {
    let gen = {
        let mut s = state().lock().unwrap_or_else(|e| e.into_inner());
        if s.owner != Some(owner) {
            return;
        }
        let gen = s.generation;
        s.owner = None;
        s.status = Status::Idle;
        s.level = 0.0;
        gen
    };
    platform::cancel(gen);
}

/// Current dictation state as seen by `owner`.
pub fn snapshot(owner: u64) -> Snapshot {
    let s = state().lock().unwrap_or_else(|e| e.into_inner());
    if s.owner == Some(owner) {
        Snapshot {
            active: s.status != Status::Idle,
            status: s.status,
            transcript: s.transcript.clone(),
            level: s.level,
            error: s.error.clone(),
        }
    } else {
        Snapshot { active: false, status: Status::Idle, transcript: String::new(), level: 0.0, error: None }
    }
}

/// Combines text that was already in a composer before dictation began with the
/// live transcribed speech, inserting a single space when needed.
pub fn merge_text(prefix: &str, spoken: &str) -> String {
    let spoken = spoken.trim();
    if spoken.is_empty() {
        return prefix.to_string();
    }
    if prefix.trim().is_empty() {
        return spoken.to_string();
    }
    if prefix.ends_with(char::is_whitespace) {
        format!("{prefix}{spoken}")
    } else {
        format!("{prefix} {spoken}")
    }
}

/// Per-composer controller that streams live dictation into an `editor::Editor`.
pub struct Dictation {
    owner: u64,
    prefix: String,
    last_written: String,
    status: Status,
    level: f32,
    error: Option<String>,
    _poll: Option<Task<()>>,
}

impl Default for Dictation {
    fn default() -> Self {
        Self::new()
    }
}

impl Dictation {
    pub fn new() -> Self {
        Self {
            owner: new_owner(),
            prefix: String::new(),
            last_written: String::new(),
            status: Status::Idle,
            level: 0.0,
            error: None,
            _poll: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.status != Status::Idle
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn level(&self) -> f32 {
        self.level
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn clear_error(&mut self) {
        self.error = None;
    }

    /// Starts or stops dictation targeting `editor`.
    pub fn toggle<V: 'static>(
        &mut self,
        editor: Entity<editor::Editor>,
        window: &mut Window,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Dictation,
    ) {
        if self.is_active() {
            self.stop();
            cx.notify();
            return;
        }
        self.start(editor, window, cx, get);
    }

    /// Starts dictating into `editor`, preserving any text already typed.
    pub fn start<V: 'static>(
        &mut self,
        editor: Entity<editor::Editor>,
        window: &mut Window,
        cx: &mut Context<V>,
        get: fn(&mut V) -> &mut Dictation,
    ) {
        let existing = editor.read(cx).text(cx);
        self.prefix = existing.clone();
        self.last_written = existing;
        self.error = None;
        self.status = Status::Starting;
        self.level = 0.0;
        let owner = self.owner;
        start(owner);
        window.focus(&editor.focus_handle(cx), cx);
        let handle = window.window_handle();
        self._poll = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(75)).await;
            let snap = snapshot(owner);
            let done = cx
                .update_window(handle, |_, window, cx| {
                    this.update(cx, |view, cx| {
                        let d = get(view);
                        d.status = snap.status;
                        d.level = snap.level;
                        if let Some(err) = snap.error.clone() {
                            d.error = Some(err);
                        }
                        if !snap.transcript.is_empty() {
                            let merged = merge_text(&d.prefix, &snap.transcript);
                            if merged != d.last_written {
                                d.last_written = merged.clone();
                                editor.update(cx, |ed, cx| ed.set_text(merged, window, cx));
                            }
                        }
                        if !snap.active {
                            d._poll = None;
                        }
                        cx.notify();
                        !snap.active
                    })
                    .unwrap_or(true)
                })
                .unwrap_or(true);
            if done {
                break;
            }
        }));
        cx.notify();
    }

    /// Stops recording gracefully (allowing the final transcript to flush).
    pub fn stop(&mut self) {
        if self.is_active() {
            self.status = Status::Stopping;
            self.level = 0.0;
            stop(self.owner);
        }
    }

    /// Cancels recording immediately (e.g. when sending or closing).
    pub fn cancel(&mut self) {
        if self.is_active() {
            cancel(self.owner);
            self.status = Status::Idle;
            self.level = 0.0;
            self._poll = None;
        }
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        if self.is_active() {
            cancel(self.owner);
        }
    }
}

/// Compact microphone button for composer bars and session headers.
pub fn mic_button(
    id: impl Into<SharedString>,
    active: bool,
    status: Status,
    level: f32,
    enabled: bool,
    compact_round: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let tip = if active {
        "Stop dictation (⌘⇧D)"
    } else {
        "Dictate prompt (⌘⇧D)"
    };
    let label = match status {
        Status::Starting => "Starting…",
        Status::Listening => "Listening",
        Status::Stopping => "Finishing…",
        Status::Idle => "",
    };
    let dot_size = px(6. + level.clamp(0.0, 1.0) * 4.);
    let base = div()
        .id(gpui::ElementId::Name(id.into()))
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .gap_1p5()
        .border_1()
        .when(compact_round && !active, |d| d.size(px(28.)).rounded_full())
        .when(!compact_round || active, |d| d.px_2().py_0p5().rounded_md())
        .map(|d| {
            if active {
                d.bg(theme.critical().opacity(0.15))
                    .border_color(theme.critical())
                    .text_color(theme.critical())
            } else {
                d.border_color(theme.border).text_color(theme.secondary)
            }
        })
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(theme.row_selected).text_color(theme.fg)))
        .when(!enabled, |d| d.opacity(0.4))
        .tooltip(move |_, cx| cx.new(|_| crate::issues::Tooltip(tip.into())).into());

    if active {
        base.child(div().size(dot_size).rounded_full().bg(theme.critical()))
            .child(div().text_xs().child(label))
    } else {
        base.child(
            gpui::svg()
                .path(crate::icons::MIC)
                .size(px(14.))
                .flex_none()
                .text_color(theme.secondary),
        )
    }
}

/// True for the app-wide dictation toggle keystroke (`⌘⇧D` on macOS, `Ctrl+Shift+D` on Linux).
pub fn is_toggle_keystroke(event: &gpui::KeyDownEvent) -> bool {
    let m = &event.keystroke.modifiers;
    #[cfg(target_os = "macos")]
    let primary = m.platform && !m.control && !m.alt;
    #[cfg(not(target_os = "macos"))]
    let primary = m.control && !m.platform && !m.alt;
    primary && m.shift && event.keystroke.key.eq_ignore_ascii_case("d")
}

#[cfg(target_os = "macos")]
mod platform {
    use super::{state, Status};
    use std::ffi::{c_char, CStr};

    extern "C" {
        fn gannin_dictate_set_callbacks(
            text_cb: extern "C" fn(u64, *const c_char, i32),
            level_cb: extern "C" fn(u64, f32),
            state_cb: extern "C" fn(u64, i32, *const c_char),
        );
        fn gannin_dictate_start(gen: u64);
        fn gannin_dictate_stop(gen: u64);
        fn gannin_dictate_cancel(gen: u64);
    }

    extern "C" fn on_text(gen: u64, text: *const c_char, is_final: i32) {
        if text.is_null() {
            return;
        }
        let spoken = unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned();
        if let Ok(mut s) = state().lock() {
            if s.generation == gen {
                s.transcript = spoken;
                if is_final != 0 {
                    s.status = Status::Idle;
                    s.level = 0.0;
                }
            }
        }
    }

    extern "C" fn on_level(gen: u64, level: f32) {
        if let Ok(mut s) = state().lock() {
            if s.generation == gen && s.status == Status::Listening {
                s.level = level.clamp(0.0, 1.0);
            }
        }
    }

    extern "C" fn on_state(gen: u64, code: i32, error: *const c_char) {
        let err = if error.is_null() {
            None
        } else {
            let msg = unsafe { CStr::from_ptr(error) }.to_string_lossy().trim().to_string();
            (!msg.is_empty()).then_some(msg)
        };
        if let Ok(mut s) = state().lock() {
            if s.generation == gen {
                match code {
                    1 => {
                        s.status = Status::Listening;
                        s.error = None;
                    }
                    2 => {
                        s.status = Status::Idle;
                        s.level = 0.0;
                        s.error = err.or_else(|| Some("Voice dictation failed.".into()));
                    }
                    _ => {
                        s.status = Status::Idle;
                        s.level = 0.0;
                    }
                }
            }
        }
    }

    pub fn init() {
        unsafe {
            gannin_dictate_set_callbacks(on_text, on_level, on_state);
        }
    }

    pub fn start(gen: u64) {
        unsafe {
            gannin_dictate_start(gen);
        }
    }

    pub fn stop(gen: u64) {
        unsafe {
            gannin_dictate_stop(gen);
        }
    }

    pub fn cancel(gen: u64) {
        unsafe {
            gannin_dictate_cancel(gen);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{state, Status};

    pub fn init() {}

    pub fn start(gen: u64) {
        if let Ok(mut s) = state().lock() {
            if s.generation == gen {
                s.status = Status::Idle;
                s.level = 0.0;
                s.error = Some("Voice dictation is currently available on macOS.".into());
            }
        }
    }

    pub fn stop(_gen: u64) {}
    pub fn cancel(_gen: u64) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_prefix_and_dictated_speech_cleanly() {
        assert_eq!(merge_text("", "fix the bug"), "fix the bug");
        assert_eq!(merge_text("   ", "  fix the bug  "), "fix the bug");
        assert_eq!(merge_text("please", "fix the bug"), "please fix the bug");
        assert_eq!(merge_text("please ", "fix the bug"), "please fix the bug");
        assert_eq!(merge_text("line one\n", "line two"), "line one\nline two");
        assert_eq!(merge_text("existing text", "   "), "existing text");
    }
}
