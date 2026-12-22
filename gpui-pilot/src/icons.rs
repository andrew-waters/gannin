//! The app's assets: Zed's, with a few icons of our own in front for what
//! Zed's set has no shape for (an issue), drawn in the same 16px, 1.2
//! stroke style so they sit beside Zed's.

use gpui::{AssetSource, SharedString};
use std::borrow::Cow;

/// An open issue: a ring with a dot, as issues are drawn everywhere.
pub const ISSUE: &str = "icons/gannin_issue.svg";
/// A closed issue: a ring with a tick (Zed's).
pub const ISSUE_CLOSED: &str = "icons/todo_complete.svg";
pub const PULL: &str = "icons/pull_request.svg";
/// Merged: GitHub's git-merge mark (Octicons, MIT), a branch joining
/// the line it came from.
pub const MERGE: &str = "icons/gannin_merge.svg";
/// A commit: GitHub's git-commit mark (Octicons, MIT), a ring on a line.
pub const COMMIT: &str = "icons/gannin_commit.svg";
/// Tabs down a column on the left: a window with its left strip filled.
pub const TABS_LEFT: &str = "icons/gannin_tabs_left.svg";
/// Tabs across the top: a window with its top strip filled.
pub const TABS_TOP: &str = "icons/gannin_tabs_top.svg";
/// A note: a page of text (Zed's).
pub const NOTE: &str = "icons/file_text_outlined.svg";
/// Security: a shield with a tick, in the same 1.2 stroke.
pub const SHIELD: &str = "icons/gannin_shield.svg";
/// Microphone for voice dictation, in the same 1.2 stroke.
pub const MIC: &str = "icons/gannin_mic.svg";
/// Speaker for spoken voice replies, in the same 1.2 stroke.
pub const SPEAKER: &str = "icons/gannin_speaker.svg";

const OWN: &[(&str, &str)] = &[
    (
        SHIELD,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M8 2L3 4v3.6c0 3 2.1 5.4 5 6.4 2.9-1 5-3.4 5-6.4V4L8 2Z" stroke="black" stroke-width="1.2" stroke-linejoin="round"/><path d="M5.8 8.1l1.6 1.6 2.9-3.1" stroke="black" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round"/></svg>"#,
    ),
    (
        MIC,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg"><rect x="5.75" y="2" width="4.5" height="7.5" rx="2.25" stroke="black" stroke-width="1.2"/><path d="M3.75 7.75a4.25 4.25 0 0 0 8.5 0M8 12v2M5.75 14h4.5" stroke="black" stroke-width="1.2" stroke-linecap="round"/></svg>"#,
    ),
    (
        SPEAKER,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg"><path d="M2.5 6.25h2.4l3.35-2.75v9L4.9 9.75H2.5a.5.5 0 0 1-.5-.5v-2.5a.5.5 0 0 1 .5-.5Z" stroke="black" stroke-width="1.2" stroke-linejoin="round"/><path d="M10.8 5.6a3.4 3.4 0 0 1 0 4.8M12.7 3.8a6 6 0 0 1 0 8.4" stroke="black" stroke-width="1.2" stroke-linecap="round"/></svg>"#,
    ),
    (
        COMMIT,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg"><path fill="black" d="M11.93 8.5a4.002 4.002 0 0 1-7.86 0H.75a.75.75 0 0 1 0-1.5h3.32a4.002 4.002 0 0 1 7.86 0h3.32a.75.75 0 0 1 0 1.5Zm-1.43-.75a2.5 2.5 0 1 0-5 0 2.5 2.5 0 0 0 5 0Z"/></svg>"#,
    ),
    (
        TABS_LEFT,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg"><rect x="2" y="3" width="12" height="10" rx="1.5" stroke="black" stroke-width="1.2"/><rect x="2.6" y="3.6" width="3.9" height="8.8" rx="0.9" fill="black"/></svg>"#,
    ),
    (
        TABS_TOP,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg"><rect x="2" y="3" width="12" height="10" rx="1.5" stroke="black" stroke-width="1.2"/><rect x="2.6" y="3.6" width="10.8" height="2.8" rx="0.9" fill="black"/></svg>"#,
    ),
    (
        ISSUE,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" fill="none" xmlns="http://www.w3.org/2000/svg"><circle cx="8" cy="8" r="5" stroke="black" stroke-width="1.2"/><circle cx="8" cy="8" r="1.3" fill="black"/></svg>"#,
    ),
    (
        MERGE,
        r#"<svg width="16" height="16" viewBox="0 0 16 16" xmlns="http://www.w3.org/2000/svg"><path fill="black" d="M5.45 5.154A4.25 4.25 0 0 0 9.25 7.5h1.378a2.251 2.251 0 1 1 0 1.5H9.25A5.734 5.734 0 0 1 5 7.123v3.505a2.25 2.25 0 1 1-1.5 0V5.372a2.25 2.25 0 1 1 1.95-.218ZM4.25 13.5a.75.75 0 1 0 0-1.5.75.75 0 0 0 0 1.5Zm8.5-4.5a.75.75 0 1 0 0-1.5.75.75 0 0 0 0 1.5ZM5 3.25a.75.75 0 1 0-1.5 0 .75.75 0 0 0 1.5 0Z"/></svg>"#,
    ),
];

/// An issue's icon by whether it's open.
pub fn issue(open: bool) -> &'static str {
    if open { ISSUE } else { ISSUE_CLOSED }
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match OWN.iter().find(|(p, _)| *p == path) {
            Some((_, svg)) => Ok(Some(Cow::Borrowed(svg.as_bytes()))),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut found = assets::Assets.list(path)?;
        found.extend(OWN.iter().filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)));
        Ok(found)
    }
}
