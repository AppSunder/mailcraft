// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Saved message-list columns. Geometry is in bounded, whole interface points.

use crate::{CmdResult, Session, SortBy};
use mailcraft_model::MeetingMail;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Column {
    From,
    #[default]
    Subject,
    Date,
    Size,
    Importance,
    Attachments,
    Flag,
    Categories,
    Folder,
    #[serde(other)]
    Unknown,
}

impl Column {
    pub const ALL: [Self; 9] =
        [Self::From, Self::Subject, Self::Date, Self::Size, Self::Importance, Self::Attachments, Self::Flag, Self::Categories, Self::Folder];

    pub fn sort(self) -> Option<SortBy> {
        match self {
            Self::From => Some(SortBy::From),
            Self::Subject => Some(SortBy::Subject),
            Self::Date => Some(SortBy::Date),
            Self::Size => Some(SortBy::Size),
            Self::Importance => Some(SortBy::Importance),
            Self::Attachments => Some(SortBy::Attachments),
            Self::Flag => Some(SortBy::Flag),
            Self::Categories => Some(SortBy::Categories),
            Self::Folder | Self::Unknown => None,
        }
    }

    pub fn width(self) -> u16 {
        match self {
            Self::From => 160,
            Self::Subject => 280,
            Self::Date => 140,
            Self::Size => 90,
            Self::Categories | Self::Folder => 140,
            _ => 48,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedSpec", rename_all = "camelCase")]
pub struct ColumnSpec {
    pub column: Column,
    pub width: u16,
}

/// A column as ui.json has it: one without a width gets its own column's.
#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SavedSpec {
    column: Column,
    width: Option<u16>,
}

impl Default for SavedSpec {
    fn default() -> Self {
        Self { column: Column::Subject, width: None }
    }
}

impl From<SavedSpec> for ColumnSpec {
    fn from(saved: SavedSpec) -> Self {
        Self { column: saved.column, width: saved.width.unwrap_or(saved.column.width()) }
    }
}

impl Default for ColumnSpec {
    fn default() -> Self {
        Self::new(Column::Subject)
    }
}

impl ColumnSpec {
    pub fn new(column: Column) -> Self {
        Self { column, width: column.width() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Columns {
    pub enabled: bool,
    pub items: Vec<ColumnSpec>,
}

impl Default for Columns {
    fn default() -> Self {
        Self {
            enabled: false,
            items: [Column::Importance, Column::Attachments, Column::From, Column::Subject, Column::Date, Column::Flag]
                .into_iter()
                .map(ColumnSpec::new)
                .collect(),
        }
    }
}

impl Columns {
    /// Old/future settings cannot hide every useful field or create unbounded geometry.
    pub fn sanitize(&mut self) {
        let mut seen = Vec::new();
        self.items.truncate(32);
        self.items.retain_mut(|item| {
            if item.column == Column::Unknown || seen.contains(&item.column) {
                return false;
            }
            seen.push(item.column);
            item.width = item.width.clamp(36, 800);
            true
        });
        if !seen.contains(&Column::Subject) {
            self.items.push(ColumnSpec::new(Column::Subject));
        }
    }
}

/// Whether a folder holds mail going out: Sent Items, Drafts and the Outbox. Its rows name who
/// the mail is to, and arranging by From arranges by them.
pub fn is_outgoing(f: &mailcraft_model::Folder) -> bool {
    matches!(f.kind, mailcraft_model::FolderKind::Sent | mailcraft_model::FolderKind::Drafts | mailcraft_model::FolderKind::Outbox)
}

/// What a row of mail going out to nobody yet is headed by, as the row says it.
pub const NO_RECIPIENTS: &str = "(no recipients)";

/// The name a row is arranged by under From, and its heading: the recipients in a folder of
/// mail going out, else the sender.
pub fn person(mb: &mailcraft_model::Mailbox, m: &mailcraft_model::Message) -> String {
    if mb.folder(m.folder).is_some_and(is_outgoing) {
        let names: Vec<&str> = m.to.iter().map(|a| a.display()).collect();
        if names.is_empty() { NO_RECIPIENTS.to_string() } else { names.join("; ") }
    } else {
        m.from.display().to_string()
    }
}

/// [`person`] in lower case, to sort by.
pub fn person_key(mb: &mailcraft_model::Mailbox, m: &mailcraft_model::Message) -> String {
    person(mb, m).to_lowercase()
}

/// Whether a message has files, as its row shows them: what its server says, when it has said
/// ([`server_answer`]); a draft as it sorts ([`sorts_with_files`]); otherwise the calendar part of meeting mail is not one (the row wears the
/// meeting's mark for it), any other calendar file is, and a message not fetched yet goes by the
/// server.
pub fn has_files(m: &mailcraft_model::Message) -> bool {
    if let Some(has) = server_answer(m) {
        return has;
    }
    // A draft as it sorts: its calendar file is written here, and wears no mark either way.
    if m.draft {
        return sorts_with_files(m);
    }
    by_parts(m)
}

/// Whether a message has files by its parts: the calendar part of
/// meeting mail is not one (the row wears the meeting's mark for it), any other calendar file
/// is, and a message not fetched yet goes by the server.
pub(crate) fn by_parts(m: &mailcraft_model::Message) -> bool {
    let index = m.attachments.iter().position(crate::session::is_calendar_part);
    match index.and_then(|i| Some((i, m.attachments.get(i)?))) {
        Some((index, a)) if meeting_mail(a).is_some() => m.listed_attachments().any(|(other, _)| other != index),
        _ => m.has_attachments(),
    }
}

/// Whether a message sorts among those with files (Arrange By Attachments). Opening a message, or
/// letting its parts go again, never moves it in the list (#575 review). A message whose server
/// has said goes by that ([`server_answer`]): a meeting invitation's own calendar part isn't a
/// file, a calendar file attached to a mail is, as the target has it. Any other goes only by its
/// list of parts and their declared types, never by a part's bytes or the HTML; the price there:
/// no calendar part counts, so a plain `.ics` file sorts with the messages without files; an
/// inline part with a `Content-ID` that says it is a picture is taken to be one the HTML shows,
/// as the attachment list takes it while the HTML is kept outside memory, and any other inline
/// part with one (Apple Mail's PDF in place, #575 review) is a file, as the list shows it. So a
/// picture the HTML doesn't show, or one whose bytes aren't a picture, sorts without files while
/// its row wears the paperclip; a part said to be some other type whose bytes are a picture the
/// HTML shows sorts with files while its row has none.
pub fn sorts_with_files(m: &mailcraft_model::Message) -> bool {
    server_answer(m).unwrap_or_else(|| {
        (m.unfetched && m.attachments_on_server)
            || m.attachments.iter().any(|a| {
                !crate::session::is_calendar_part(a) && !(a.inline && !a.content_id.is_empty() && mailcraft_model::shown::declares_picture(a))
            })
    })
}

/// What the message's server last said of whether it has attachments (or, once some were removed
/// here, what its parts said then), while that speaks for it: not for a draft, which is written
/// here and goes up later, so that the server's answer lags behind its files.
/// None to show for one whose server can't say ([`mailcraft_model::Message::parts_sealed`], #1520): its parts
/// are the encrypted message, and say nothing of its files.
fn server_answer(m: &mailcraft_model::Message) -> Option<bool> {
    if m.parts_sealed {
        return Some(false);
    }
    m.attachments_changed_here.or(m.server_attachments).filter(|_| !m.draft)
}

/// What meeting mail an attachment is: by its bytes, or as noted when they were put on disk
/// (they are never read for this). `None` for any other file, and for a part on disk nobody has
/// noted. The row's mark and its paperclip both go by this, so that it wears one or the other.
pub fn meeting_mail(a: &mailcraft_model::Attachment) -> Option<MeetingMail> {
    if !a.is_calendar() {
        return None;
    }
    if a.is_loaded() { read_meeting(&a.data) } else { a.kept_meeting }
}

/// What a calendar part says it is, from its first lines. A glance, not a reading: the part is
/// read when the message is opened.
pub(crate) fn read_meeting(data: &[u8]) -> Option<MeetingMail> {
    let head = data.get(..16 * 1024).unwrap_or(data);
    let method = head.split(|byte| *byte == b'\n').take(400).find_map(|line| {
        let line = line.trim_ascii();
        line.get(..7).filter(|start| start.eq_ignore_ascii_case(b"METHOD:")).and_then(|_| line.get(7..)).map(<[u8]>::trim_ascii)
    })?;
    let is = |word: &[u8]| method.eq_ignore_ascii_case(word);
    if is(b"REQUEST") || is(b"COUNTER") {
        return Some(MeetingMail::Request);
    }
    if is(b"CANCEL") {
        return Some(MeetingMail::Cancelled);
    }
    if !is(b"REPLY") {
        return None;
    }
    // What the one who answers said.
    const SAID: &[u8] = b"PARTSTAT=";
    let said = head.windows(SAID.len()).position(|window| window.eq_ignore_ascii_case(SAID)).and_then(|at| head.get(at + SAID.len()..));
    let said = said.map(|rest| rest.split(|byte| !byte.is_ascii_alphabetic() && *byte != b'-').next().unwrap_or(&[]));
    let answer = |word: &[u8]| said.is_some_and(|said| said.eq_ignore_ascii_case(word));
    Some(if answer(b"ACCEPTED") {
        MeetingMail::Accepted
    } else if answer(b"DECLINED") {
        MeetingMail::Declined
    } else if answer(b"TENTATIVE") {
        MeetingMail::Tentative
    } else {
        MeetingMail::Request
    })
}

/// Query with `{}`; change the view with `enabled` and/or an ordered `items` array.
pub(crate) fn command(s: &mut Session, v: &Value) -> CmdResult {
    use crate::cmd::bad;
    let mut next = s.prefs.columns.clone();
    if let Some(enabled) = v.get("enabled") {
        next.enabled = enabled.as_bool().ok_or_else(|| bad("`enabled` is a boolean"))?;
    }
    if let Some(items) = v.get("items") {
        let items = items
            .as_array()
            .filter(|a| !a.is_empty() && a.len() <= Column::ALL.len())
            .ok_or_else(|| bad("`items` is a nonempty list of at most nine columns"))?;
        let mut out = Vec::new();
        for item in items {
            let spec: ColumnSpec =
                serde_json::from_value(item.clone()).map_err(|_| bad("each item has a column name and a width in whole points"))?;
            if item.get("column").is_none()
                || item.get("width").is_none()
                || spec.column == Column::Unknown
                || out.iter().any(|x: &ColumnSpec| x.column == spec.column)
            {
                return Err(bad("each column must be known and occur once"));
            }
            if !(36..=800).contains(&spec.width) {
                return Err(bad("column width is between 36 and 800 points"));
            }
            out.push(spec);
        }
        if !out.iter().any(|i| i.column == Column::Subject) {
            return Err(bad("the Subject column must remain visible"));
        }
        next.items = out;
    }
    next.sanitize();
    s.prefs.columns = next;
    Ok(json!(s.prefs.columns))
}

#[cfg(test)]
#[path = "columns_tests.rs"]
mod columns_tests;
