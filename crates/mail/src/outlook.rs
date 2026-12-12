//! Classic Outlook through its object model. Only reads: nothing here
//! sends, answers, moves, deletes, flags or marks anything, and reading a
//! message's text through the object model doesn't mark it read.

use crate::disp::{b, date as date_arg, filter_date, n, s, Disp, Fail, Res};
use crate::{date, Event, EventDetail, Folder, Mailbox, Message, Query, Summary};
use windows::core::{Interface, PCWSTR};
use windows::Win32::System::Com::{
    CLSIDFromProgID, CoCreateInstance, IDispatch, CLSCTX_LOCAL_SERVER,
};
use windows::Win32::System::Ole::GetActiveObject;
use windows::Win32::System::SystemInformation::GetLocalTime;

const NOT_CLASSIC: &str = "Classic Outlook isn't installed on this computer, and the new \
    Outlook doesn't let other programs read mail. Classic Outlook can be set up with the \
    same account; then mail can be read here.";

/// Most messages looked at for one list (the newest first).
const MAX_SCAN: usize = 3000;
/// Most folders listed, and how deep.
const MAX_FOLDERS: usize = 300;
const MAX_DEPTH: usize = 4;

#[derive(Default)]
pub struct Outlook {
    ns: Option<Disp>,
}

fn words(f: Fail) -> String {
    format!("Outlook said: {}", f.text)
}

fn connect() -> Result<Disp, String> {
    let name: Vec<u16> = "Outlook.Application".encode_utf16().chain([0]).collect();
    let clsid =
        unsafe { CLSIDFromProgID(PCWSTR(name.as_ptr())) }.map_err(|_| NOT_CLASSIC.to_string())?;
    // The copy that's open, if there is one; else Outlook starts in the
    // background (as it does for any program that reads mail).
    let mut running = None;
    let open = unsafe { GetActiveObject(&clsid, None, &mut running) }.is_ok();
    let app: IDispatch = match running.filter(|_| open).and_then(|u| u.cast().ok()) {
        Some(d) => d,
        None => unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }.map_err(|e| {
            format!(
                "I couldn't start Outlook: {}. Open classic Outlook once and set up your account.",
                e.message().trim()
            )
        })?,
    };
    Disp(app).obj("GetNamespace", &[s("MAPI")]).map_err(words)
}

impl Outlook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Run `f` against Outlook, connecting first, and once more if Outlook
    /// was closed since.
    fn with<T>(&mut self, f: impl Fn(&Disp) -> Res<T>) -> Result<T, String> {
        for again in [false, true] {
            if self.ns.is_none() {
                self.ns = Some(connect()?);
            }
            let ns = self.ns.clone().expect("just connected");
            match f(&ns) {
                Ok(v) => return Ok(v),
                Err(e) if e.gone() && !again => self.ns = None,
                Err(e) => return Err(words(e)),
            }
        }
        unreachable!("the second try returns")
    }
}

/// Outlook's own number for a folder name everyone knows, in any language
/// Outlook is set to.
fn known(name: &str) -> Option<i32> {
    Some(match name.trim().to_ascii_lowercase().as_str() {
        "inbox" => 6,
        "sent" | "sent items" | "sent mail" => 5,
        "drafts" => 16,
        "deleted" | "deleted items" | "trash" | "bin" => 3,
        "junk" | "junk email" | "junk e-mail" | "spam" => 23,
        "outbox" => 4,
        _ => return None,
    })
}

fn child(parent: &Disp, name: &str) -> Res<Option<Disp>> {
    let all = parent.obj("Folders", &[])?;
    for i in 1..=all.int("Count")? {
        let f = all.obj("Item", &[n(i)])?;
        if f.text("Name")?.trim().eq_ignore_ascii_case(name.trim()) {
            return Ok(Some(f));
        }
    }
    Ok(None)
}

/// The folder at `path` (`None`: the inbox), or why not.
fn folder(ns: &Disp, path: Option<&str>) -> Res<Result<Disp, String>> {
    let path = path.unwrap_or("inbox");
    let parts: Vec<&str> = path
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    let Some(first) = parts.first() else {
        return Ok(Ok(ns.obj("GetDefaultFolder", &[n(6)])?));
    };
    let (mut at, rest) = if let Some(id) = known(first) {
        (ns.obj("GetDefaultFolder", &[n(id)])?, &parts[1..])
    } else {
        // A mailbox's name first, or a folder beside the inbox.
        let stores = ns.obj("Folders", &[])?;
        let mut mailbox = None;
        if parts.len() > 1 {
            for i in 1..=stores.int("Count")? {
                let root = stores.obj("Item", &[n(i)])?;
                if root.text("Name")?.trim().eq_ignore_ascii_case(first) {
                    mailbox = Some(root);
                    break;
                }
            }
        }
        match mailbox {
            Some(root) => (root, &parts[1..]),
            None => (
                ns.obj("GetDefaultFolder", &[n(6)])?.obj("Parent", &[])?,
                &parts[..],
            ),
        }
    };
    for p in rest {
        match child(&at, p)? {
            Some(f) => at = f,
            None => {
                return Ok(Err(format!(
                    "There's no folder called {path}. mail_folders lists them."
                )))
            }
        }
    }
    Ok(Ok(at))
}

/// Outlook's search filter (DASL) for mail with every word of `text` in
/// its subject, sender's name or text.
pub fn search_filter(text: &str) -> String {
    let words: Vec<String> = text
        .split_whitespace()
        .take(8)
        .map(|w| w.replace('\'', "''").replace(['%', '"'], ""))
        .filter(|w| !w.is_empty())
        .collect();
    let each: Vec<String> = words
        .iter()
        .map(|w| {
            format!(
                "(\"urn:schemas:httpmail:subject\" LIKE '%{w}%' OR \
                 \"urn:schemas:httpmail:fromname\" LIKE '%{w}%' OR \
                 \"urn:schemas:httpmail:textdescription\" LIKE '%{w}%')"
            )
        })
        .collect();
    format!("@SQL={}", each.join(" AND "))
}

fn kind(class: i32) -> Option<&'static str> {
    match class {
        43 => None,
        53..=57 => Some("meeting"),
        46 => Some("delivery report"),
        48..=52 => Some("task"),
        _ => Some("other"),
    }
}

fn summary(it: &Disp, store: &str, received: f64) -> Res<Summary> {
    Ok(Summary {
        entry: it.text("EntryID")?,
        store: store.to_string(),
        received,
        from: it.text("SenderName").unwrap_or_default(),
        subject: it.text("Subject").unwrap_or_default(),
        unread: it.flag("UnRead").unwrap_or(false),
        attachments: it
            .obj("Attachments", &[])
            .and_then(|a| a.int("Count"))
            .unwrap_or(0)
            .max(0) as u32,
        kind: kind(it.int("Class").unwrap_or(43)),
    })
}

fn list(ns: &Disp, q: &Query, now: f64) -> Res<Result<(String, Vec<Summary>), String>> {
    let f = match folder(ns, q.folder.as_deref())? {
        Ok(f) => f,
        Err(e) => return Ok(Err(e)),
    };
    let name = f.text("Name")?;
    let store = f.text("StoreID").unwrap_or_default();
    let mut items = f.obj("Items", &[])?;
    if q.unread_only {
        items = items.obj("Restrict", &[s("[UnRead] = True")])?;
    }
    if let Some(t) = &q.search {
        items = items.obj("Restrict", &[s(&search_filter(t))])?;
    }
    items.call("Sort", &[s("[ReceivedTime]"), b(true)])?;
    let since = now - q.days as f64;
    let from = q.from.as_ref().map(|f| f.to_lowercase());
    let mut found = Vec::new();
    let mut item = items.maybe("GetFirst")?;
    let mut seen = 0;
    while let Some(it) = item {
        seen += 1;
        if seen > MAX_SCAN {
            break;
        }
        let received = it.date("ReceivedTime").unwrap_or(0.0);
        if received > 0.0 && received < since {
            break;
        }
        let wanted = match &from {
            None => true,
            Some(want) => {
                let name = it.text("SenderName").unwrap_or_default().to_lowercase();
                name.contains(want.as_str())
                    || it
                        .text("SenderEmailAddress")
                        .unwrap_or_default()
                        .to_lowercase()
                        .contains(want.as_str())
            }
        };
        if wanted {
            found.push(summary(&it, &store, received)?);
            if found.len() >= q.max {
                break;
            }
        }
        item = items.maybe("GetNext")?;
    }
    Ok(Ok((name, found)))
}

fn read(ns: &Disp, entry: &str, store: &str) -> Res<Message> {
    let it = match store {
        "" => ns.obj("GetItemFromID", &[s(entry)])?,
        _ => ns.obj("GetItemFromID", &[s(entry), s(store)])?,
    };
    let received = it.date("ReceivedTime").unwrap_or(0.0);
    let summary = summary(&it, store, received)?;
    let mut address = it.text("SenderEmailAddress").unwrap_or_default();
    if address.to_ascii_lowercase().starts_with("/o=") {
        // An Exchange address; the readable one is on the sender's entry.
        address = it
            .obj("Sender", &[])
            .and_then(|x| x.obj("GetExchangeUser", &[]))
            .and_then(|u| u.text("PrimarySmtpAddress"))
            .unwrap_or_default();
    }
    let mut attachments = Vec::new();
    if let Ok(all) = it.obj("Attachments", &[]) {
        for i in 1..=all.int("Count").unwrap_or(0).min(30) {
            if let Ok(a) = all.obj("Item", &[n(i)]) {
                attachments.push(a.text("FileName").unwrap_or_default());
            }
        }
    }
    Ok(Message {
        summary,
        address,
        to: it.text("To").unwrap_or_default(),
        cc: it.text("CC").unwrap_or_default(),
        body: it.text("Body").unwrap_or_default(),
        attachments,
        important: it.int("Importance").unwrap_or(1) == 2,
        categories: it.text("Categories").unwrap_or_default(),
    })
}

fn walk(f: &Disp, path: &str, depth: usize, out: &mut Vec<Folder>) -> Res<()> {
    let subs = f.obj("Folders", &[])?;
    for i in 1..=subs.int("Count")? {
        if out.len() >= MAX_FOLDERS {
            return Ok(());
        }
        let sub = subs.obj("Item", &[n(i)])?;
        // Mail folders only, not the calendar, contacts and the like.
        if sub.int("DefaultItemType").unwrap_or(0) != 0 {
            continue;
        }
        let here = format!("{path}/{}", sub.text("Name")?);
        out.push(Folder {
            path: here.clone(),
            unread: sub.int("UnReadItemCount").unwrap_or(0).max(0) as u32,
            total: sub
                .obj("Items", &[])
                .and_then(|x| x.int("Count"))
                .unwrap_or(0)
                .max(0) as u32,
        });
        if depth + 1 < MAX_DEPTH {
            walk(&sub, &here, depth + 1, out)?;
        }
    }
    Ok(())
}

/// What you answered, in words ("" for your own appointment).
fn response(meeting: i32, answer: i32) -> &'static str {
    match (meeting, answer) {
        (0, _) => "",
        (5 | 7, _) => "cancelled",
        (_, 1) => "organizer",
        (_, 2) => "tentative",
        (_, 3) => "accepted",
        (_, 4) => "declined",
        _ => "not answered",
    }
}

/// How the time shows to others, in words ("" for busy).
fn show_as(busy: i32) -> &'static str {
    match busy {
        0 => "free",
        1 => "tentative",
        3 => "out of office",
        4 => "working elsewhere",
        _ => "",
    }
}

fn event_of(it: &Disp, store: &str) -> Res<Event> {
    Ok(Event {
        entry: it.text("EntryID")?,
        store: store.to_string(),
        start: it.date("Start")?,
        end: it.date("End")?,
        subject: it.text("Subject").unwrap_or_default(),
        location: it.text("Location").unwrap_or_default(),
        all_day: it.flag("AllDayEvent").unwrap_or(false),
        recurring: it.flag("IsRecurring").unwrap_or(false),
        response: response(
            it.int("MeetingStatus").unwrap_or(0),
            it.int("ResponseStatus").unwrap_or(0),
        ),
        show_as: show_as(it.int("BusyStatus").unwrap_or(2)),
    })
}

fn events(ns: &Disp, from: f64, to: f64, max: usize) -> Res<Vec<Event>> {
    let cal = ns.obj("GetDefaultFolder", &[n(9)])?;
    let store = cal.text("StoreID").unwrap_or_default();
    let items = cal.obj("Items", &[])?;
    // Outlook's order: sort, take each occurrence of repeating entries, then
    // keep the window. Without the window the occurrences never end.
    items.call("Sort", &[s("[Start]")])?;
    items.put("IncludeRecurrences", b(true))?;
    let filter = format!(
        "[Start] < '{}' AND [End] > '{}'",
        filter_date(to)?,
        filter_date(from)?
    );
    let found = items.obj("Restrict", &[s(&filter)])?;
    let mut out = Vec::new();
    let mut item = found.maybe("GetFirst")?;
    let mut seen = 0;
    while let Some(it) = item {
        seen += 1;
        if seen > MAX_SCAN {
            break;
        }
        let e = event_of(&it, &store)?;
        if e.start >= to {
            break;
        }
        // The filter is read in this computer's date format; check it again.
        if e.end > from {
            out.push(e);
            if out.len() >= max {
                break;
            }
        }
        item = found.maybe("GetNext")?;
    }
    Ok(out)
}

fn event(ns: &Disp, e: &Event) -> Res<EventDetail> {
    let mut it = match e.store.as_str() {
        "" => ns.obj("GetItemFromID", &[s(&e.entry)])?,
        store => ns.obj("GetItemFromID", &[s(&e.entry), s(store)])?,
    };
    if e.recurring {
        // The id is the whole series; this occurrence may have been moved
        // or given its own text.
        let one = it
            .obj("GetRecurrencePattern", &[])
            .and_then(|p| p.obj("GetOccurrence", &[date_arg(e.start)]));
        if let Ok(one) = one {
            it = one;
        }
    }
    let mut event = e.clone();
    if let Ok(fresh) = event_of(&it, &e.store) {
        event = Event {
            entry: e.entry.clone(),
            ..fresh
        };
    }
    Ok(EventDetail {
        event,
        organizer: it.text("Organizer").unwrap_or_default(),
        required: it.text("RequiredAttendees").unwrap_or_default(),
        optional: it.text("OptionalAttendees").unwrap_or_default(),
        body: it.text("Body").unwrap_or_default(),
        categories: it.text("Categories").unwrap_or_default(),
    })
}

impl Mailbox for Outlook {
    fn folders(&mut self) -> Result<Vec<Folder>, String> {
        self.with(|ns| {
            let mut out = Vec::new();
            let stores = ns.obj("Folders", &[])?;
            for i in 1..=stores.int("Count")?.min(12) {
                let root = stores.obj("Item", &[n(i)])?;
                let name = root.text("Name")?;
                walk(&root, &name, 0, &mut out)?;
            }
            Ok(out)
        })
    }

    fn list(&mut self, q: &Query) -> Result<(String, Vec<Summary>), String> {
        let now = self.now();
        self.with(|ns| list(ns, q, now))?
    }

    fn read(&mut self, entry: &str, store: &str) -> Result<Message, String> {
        self.with(|ns| read(ns, entry, store))
            .map_err(|e| format!("{e} (It may have been moved or deleted since.)"))
    }

    fn events(&mut self, from: f64, to: f64, max: usize) -> Result<Vec<Event>, String> {
        self.with(|ns| events(ns, from, to, max))
    }

    fn event(&mut self, e: &Event) -> Result<EventDetail, String> {
        self.with(|ns| event(ns, e))
            .map_err(|x| format!("{x} (It may have been moved or deleted since.)"))
    }

    fn now(&self) -> f64 {
        let t = unsafe { GetLocalTime() };
        date::ole(
            t.wYear as i64,
            t.wMonth as u32,
            t.wDay as u32,
            t.wHour as u32,
            t.wMinute as u32,
            t.wSecond as u32,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_filter_needs_every_word_and_is_escaped() {
        let f = search_filter("O'Neil  budget% \"q4\"");
        assert!(f.starts_with("@SQL=("));
        assert_eq!(f.matches(" AND ").count(), 2);
        assert!(f.contains("LIKE '%O''Neil%'"));
        assert!(f.contains("LIKE '%budget%'"));
        assert!(f.contains("LIKE '%q4%'"));
        assert!(!f.contains("budget%%"));
    }

    #[test]
    fn known_folders() {
        assert_eq!(known(" Inbox "), Some(6));
        assert_eq!(known("Sent Items"), Some(5));
        assert_eq!(known("Projects"), None);
        assert_eq!(kind(43), None);
        assert_eq!(kind(53), Some("meeting"));
        assert_eq!(response(0, 3), "");
        assert_eq!(response(1, 3), "accepted");
        assert_eq!(response(7, 3), "cancelled");
        assert_eq!(response(1, 5), "not answered");
        assert_eq!(show_as(2), "");
        assert_eq!(show_as(3), "out of office");
    }

    #[test]
    fn filter_dates_use_this_computers_format() {
        let d = crate::date::ole(2026, 12, 14, 9, 30, 0);
        let text = filter_date(d).unwrap();
        assert!(text.contains("2026") && text.contains("14"), "{text}");
    }
}
