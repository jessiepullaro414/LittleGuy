//! Teams messages come as HTML; models want plain text.

/// Plain text from a Teams message's HTML: line breaks kept, `@mentions`
/// and emoji kept as text, quotes of earlier messages marked, every other
/// tag dropped and entities decoded.
pub fn text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(i) = rest.find('<') {
        out.push_str(&decode(&rest[..i]));
        let next = rest[i + 1..].chars().next();
        if !next.is_some_and(|c| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            // "a < b": not a tag.
            out.push('<');
            rest = &rest[i + 1..];
            continue;
        }
        let Some(j) = rest[i..].find('>') else {
            // A stray "<": keep it as text.
            out.push_str(&decode(&rest[i..]));
            rest = "";
            break;
        };
        let tag = &rest[i + 1..i + j];
        rest = &rest[i + j + 1..];
        let lower = tag.to_ascii_lowercase();
        let name: String = lower
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let closing = lower.starts_with('/');
        match (name.as_str(), closing) {
            ("br", _) => out.push('\n'),
            ("p" | "div" | "tr" | "h1" | "h2" | "h3" | "h4" | "pre", true) => out.push('\n'),
            ("li", false) => out.push_str("\n- "),
            ("ul" | "ol" | "table", true) => out.push('\n'),
            ("td" | "th", true) => out.push_str("  "),
            ("at", false) => out.push('@'),
            ("blockquote", false) => out.push_str("\n> (quoting) "),
            ("blockquote", true) => out.push('\n'),
            ("img" | "emoji", false) => {
                let alt = attr(tag, "alt").unwrap_or_default();
                if lower.contains("emoji") && !alt.is_empty() {
                    out.push_str(&alt);
                } else if alt.is_empty() {
                    out.push_str("[picture]");
                } else {
                    out.push_str(&format!("[picture: {alt}]"));
                }
            }
            _ => {}
        }
    }
    out.push_str(&decode(rest));
    // Lines trimmed, runs of blank lines squeezed.
    let mut tidy = String::with_capacity(out.len());
    let mut blank = 0;
    for line in out.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            if blank == 1 && !tidy.is_empty() {
                tidy.push('\n');
            }
            continue;
        }
        blank = 0;
        tidy.push_str(line);
        tidy.push('\n');
    }
    tidy.trim().to_string()
}

/// The value of attribute `name` in a tag's text.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let after = lower[from..].trim_start();
        if !before_ok || !after.starts_with('=') {
            continue;
        }
        let value_at = tag.len() - after.len() + 1;
        let v = tag[value_at..].trim_start();
        let (q, body) = match v.chars().next()? {
            c @ ('"' | '\'') => (Some(c), &v[1..]),
            _ => (None, v),
        };
        let end = match q {
            Some(c) => body.find(c).unwrap_or(body.len()),
            None => body.find(char::is_whitespace).unwrap_or(body.len()),
        };
        return Some(decode(&body[..end]));
    }
    None
}

/// `&amp;`, `&#39;`, `&#x1F600;` and the like.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[..rest.len().min(12)].find(';');
        let Some(end) = end else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => name
                .strip_prefix("#x")
                .or_else(|| name.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| name.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_from_teams_html() {
        let html = "<p>Hi <at id=\"0\">Sam Lee</at>,</p><p>Can you check&nbsp;the <b>Q4</b> numbers?<br>Thanks &amp; cheers</p>";
        assert_eq!(
            text(html),
            "Hi @Sam Lee,\nCan you check the Q4 numbers?\nThanks & cheers"
        );
    }

    #[test]
    fn lists_quotes_and_pictures() {
        let html = "<blockquote itemtype=\"http://schema.skype.com/Reply\">old words</blockquote>\
                    <p>Agreed <emoji id=\"like\" alt=\"&#128077;\" title=\"Like\"></emoji></p>\
                    <ul><li>one</li><li>two</li></ul><img src=\"x\" alt=\"chart.png\"><img src=\"y\">";
        assert_eq!(
            text(html),
            "> (quoting) old words\nAgreed \u{1F44D}\n\n- one\n- two\n[picture: chart.png][picture]"
        );
    }

    #[test]
    fn stray_brackets_and_entities() {
        assert_eq!(text("a < b and c > d"), "a < b and c > d");
        assert_eq!(
            decode("x &lt;y&gt; &#39;z&#x27; &bogus; & done"),
            "x <y> 'z' &bogus; & done"
        );
        assert_eq!(
            attr("img alt='hi there' src=x", "alt").as_deref(),
            Some("hi there")
        );
        assert_eq!(attr("img data-alt=no src=x", "alt"), None);
    }
}
