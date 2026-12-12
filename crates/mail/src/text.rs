//! Making mail text short and plain for a model: fewer tokens, same meaning.

/// A message body, tidied: no Windows line ends, no trailing spaces, no runs
/// of blank lines, no `[cid:...]` picture stubs, and long links (Safe Links
/// and tracking addresses are hundreds of characters) cut down to their site.
pub fn tidy(body: &str) -> String {
    let body = body.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(body.len());
    let mut blank = 0;
    for line in body.lines() {
        let line = shorten_links(&drop_picture_stubs(line));
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
            out.push('\n');
            continue;
        }
        blank = 0;
        out.push_str(line);
        out.push('\n');
    }
    out.trim().to_string()
}

fn drop_picture_stubs(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(i) = rest.find("[cid:") {
        out.push_str(&rest[..i]);
        match rest[i..].find(']') {
            Some(j) => rest = &rest[i + j + 1..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Links longer than this are cut to their site.
const LONG_LINK: usize = 80;

fn shorten_links(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    loop {
        let at = [rest.find("https://"), rest.find("http://")]
            .into_iter()
            .flatten()
            .min();
        let Some(i) = at else { break };
        out.push_str(&rest[..i]);
        let link_len = rest[i..]
            .find(|c: char| c.is_whitespace() || matches!(c, '>' | '"' | ')' | ']'))
            .unwrap_or(rest.len() - i);
        let link = &rest[i..i + link_len];
        if link.len() > LONG_LINK {
            out.push_str(&format!("[link to {}]", site(link)));
        } else {
            out.push_str(link);
        }
        rest = &rest[i + link_len..];
    }
    out.push_str(rest);
    out
}

/// The site a link really goes to. Outlook's Safe Links wrap the real
/// address in `url=`; that one is the site shown.
fn site(link: &str) -> String {
    let after_scheme = link.split_once("://").map_or(link, |(_, r)| r);
    let host = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if host.ends_with("safelinks.protection.outlook.com") {
        if let Some((_, q)) = link.split_once("url=") {
            let inner = unescape(q.split('&').next().unwrap_or(""));
            if inner.starts_with("http") && !inner.contains("safelinks.protection") {
                return site(&inner);
            }
        }
    }
    host.to_ascii_lowercase()
}

/// Sites whose links join an online meeting.
const MEETING_SITES: [&str; 6] = [
    "teams.microsoft.com",
    "teams.live.com",
    "zoom.us",
    "meet.google.com",
    "webex.com",
    "gotomeeting.com",
];

/// The first link in `text` that joins an online meeting, whole (Safe
/// Links unwrapped), for clicking.
pub fn join_link(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(i) = rest.find("https://") {
        let len = rest[i..]
            .find(|c: char| c.is_whitespace() || matches!(c, '>' | '<' | '"' | ')' | ']'))
            .unwrap_or(rest.len() - i);
        let mut link = rest[i..i + len].to_string();
        if site(&link) != link_host(&link) {
            // Safe Links: the real address is inside.
            if let Some((_, q)) = link.clone().split_once("url=") {
                link = unescape(q.split('&').next().unwrap_or(""));
            }
        }
        let host = link_host(&link);
        if MEETING_SITES
            .iter()
            .any(|s| host == *s || host.ends_with(&format!(".{s}")))
        {
            return Some(link);
        }
        rest = &rest[i + len..];
    }
    None
}

fn link_host(link: &str) -> String {
    let after = link.split_once("://").map_or(link, |(_, r)| r);
    after
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// `%3A%2F%2F` and the like.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok();
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// At most `max` characters of `text` from character `start`, cut at a
/// line end or space when one is near, and whether more follows.
pub fn slice(text: &str, start: usize, max: usize) -> (String, Option<usize>) {
    let chars: Vec<char> = text.chars().collect();
    if start >= chars.len() {
        return (String::new(), None);
    }
    let mut end = (start + max).min(chars.len());
    if end < chars.len() {
        // Back up to a line end, or failing that a space, in the last fifth.
        let floor = start + max * 4 / 5;
        if let Some(i) = (floor..end).rev().find(|&i| chars[i] == '\n') {
            end = i + 1;
        } else if let Some(i) = (floor..end).rev().find(|&i| chars[i] == ' ') {
            end = i + 1;
        }
    }
    let part: String = chars[start..end].iter().collect();
    (part, (end < chars.len()).then_some(end))
}

/// One line, at most `max` characters, for lists.
pub fn one_line(s: &str, max: usize) -> String {
    let flat: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let mut cut: String = flat.chars().take(max.saturating_sub(3)).collect();
    cut.push_str("...");
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_cleans_up() {
        let body = "Hi Sam,\r\n\r\n\r\n\r\nSee [cid:image001.png@01DB0000.00000000] below.   \r\nThanks\r\n\r\n";
        assert_eq!(tidy(body), "Hi Sam,\n\nSee  below.\nThanks");
    }

    #[test]
    fn long_links_become_their_site() {
        let safe = format!(
            "Open <https://nam12.safelinks.protection.outlook.com/?url=https%3A%2F%2Fdocs.example.com%2Fa%2Fb&data={}> now",
            "x".repeat(120)
        );
        assert_eq!(tidy(&safe), "Open <[link to docs.example.com]> now");
        let tracking = format!("https://click.example.net/t/{}", "y".repeat(100));
        assert_eq!(tidy(&tracking), "[link to click.example.net]");
        assert_eq!(
            tidy("Short: https://example.com/a and http://x.example/b."),
            "Short: https://example.com/a and http://x.example/b."
        );
    }

    #[test]
    fn slices_cut_at_line_ends() {
        let text = "one two three\nfour five six\nseven";
        let (a, more) = slice(text, 0, 16);
        assert_eq!(a, "one two three\n");
        let (b, more2) = slice(text, more.unwrap(), 16);
        assert_eq!(b, "four five six\n");
        let (c, end) = slice(text, more2.unwrap(), 16);
        assert_eq!((c.as_str(), end), ("seven", None));
        assert_eq!(slice(text, 999, 20), (String::new(), None));
        // No break anywhere near: a hard cut.
        assert_eq!(slice("abcdefghij", 0, 4), ("abcd".to_string(), Some(4)));
    }

    #[test]
    fn finds_join_links() {
        let teams =
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=x";
        let body = format!("Agenda\n________\nJoin the meeting now<{teams}>\nMeeting ID: 1");
        assert_eq!(join_link(&body).as_deref(), Some(teams));
        let zoom = "Dial in or https://acme.zoom.us/j/123456?pwd=abc";
        assert_eq!(
            join_link(zoom).as_deref(),
            Some("https://acme.zoom.us/j/123456?pwd=abc")
        );
        let safe = "<https://eur01.safelinks.protection.outlook.com/?url=https%3A%2F%2Fmeet.google.com%2Fabc-defg-hij&data=1>";
        assert_eq!(
            join_link(safe).as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert_eq!(join_link("See https://example.com/notzoom.us/x"), None);
        assert_eq!(join_link("no links"), None);
    }

    #[test]
    fn one_line_squeezes() {
        assert_eq!(one_line("  Budget\n review  ", 40), "Budget review");
        assert_eq!(one_line("abcdefghij", 6), "abc...");
    }
}
