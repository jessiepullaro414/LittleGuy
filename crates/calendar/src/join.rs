//! The link that joins a meeting: Teams, Zoom, Google Meet or Webex.

/// Longest link that is taken.
const MAX_LINK: usize = 2000;

/// The first meeting link in `texts`, looked through in order.
pub fn find(texts: &[&str]) -> Option<String> {
    texts.iter().find_map(|t| links(t).find(|l| is_meeting(l)))
}

/// Every `https://` link in `text`.
fn links(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices("https://").filter_map(move |(i, _)| {
        let rest = &text[i..];
        let end = rest
            .find(|c: char| c.is_whitespace() || "<>\"'`|\\^{}".contains(c))
            .unwrap_or(rest.len());
        let l = rest[..end].trim_end_matches(['.', ',', ';', ':', ')', ']', '!', '?']);
        (l.len() > "https://".len() && l.len() <= MAX_LINK).then(|| l.to_string())
    })
}

/// Whether `link` joins a meeting on one of the services people use.
pub fn is_meeting(link: &str) -> bool {
    let Some(rest) = link.strip_prefix("https://") else {
        return false;
    };
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(cut);
    if host.contains('@') {
        return false;
    }
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    let on = |site: &str| host == site || host.ends_with(&format!(".{site}"));
    let path = path.to_ascii_lowercase();
    let starts = |p: &[&str]| p.iter().any(|x| path.starts_with(x));
    if host == "teams.microsoft.com" {
        return starts(&["/l/meetup-join/", "/meet/", "/l/meet/"]);
    }
    if host == "teams.live.com" {
        return starts(&["/meet/"]);
    }
    if on("zoom.us") || on("zoomgov.com") {
        return starts(&["/j/", "/my/", "/w/", "/s/"]);
    }
    if host == "meet.google.com" {
        return path.len() > 1 && !starts(&["/_meet", "/landing"]);
    }
    if on("webex.com") {
        return starts(&["/meet/", "/join/"]) || path.contains("/j.php");
    }
    false
}

/// The service a link is on, for showing.
pub fn service(link: &str) -> &'static str {
    let l = link.to_ascii_lowercase();
    if l.contains("teams.microsoft.com") || l.contains("teams.live.com") {
        "Teams"
    } else if l.contains("zoom.us") || l.contains("zoomgov.com") {
        "Zoom"
    } else if l.contains("meet.google.com") {
        "Meet"
    } else if l.contains("webex.com") {
        "Webex"
    } else {
        "link"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_meeting_links() {
        let teams = "https://teams.microsoft.com/l/meetup-join/19%3ameeting_abc%40thread.v2/0?context=%7b%7d";
        let outlook = format!("Join the meeting now<{teams}>\nMeeting ID: 123");
        assert_eq!(find(&[&outlook]).as_deref(), Some(teams));
        assert_eq!(
            find(&["Join: https://example.zoom.us/j/123456789?pwd=abc."]).as_deref(),
            Some("https://example.zoom.us/j/123456789?pwd=abc")
        );
        assert_eq!(
            find(&[
                "",
                "Join with Google Meet: https://meet.google.com/abc-defg-hij"
            ])
            .as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );
        assert!(find(&["https://example.webex.com/meet/someone"]).is_some());
        assert_eq!(service("https://meet.google.com/abc-defg-hij"), "Meet");
    }

    #[test]
    fn leaves_other_links_alone() {
        for t in [
            "http://example.zoom.us/j/1",
            "https://zoom.us/pricing",
            "https://teams.microsoft.com/",
            "https://evil.example/teams.microsoft.com/l/meetup-join/x",
            "https://zoom.us.evil.example/j/1",
            "https://user@meet.google.com/abc",
            "see https://example.com/doc",
        ] {
            assert_eq!(find(&[t]), None, "{t}");
        }
    }
}
