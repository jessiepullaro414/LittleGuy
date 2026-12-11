//! One Markdown page: the part Little Guy keeps up to date, the sections and
//! the lines at the top (frontmatter). Everything else in a page is the
//! user's, and comes out of here as it went in.

/// Starts the part that is rewritten. Found by its first words, so the rest
/// may change.
const START: &str =
    "<!-- little-guy: kept up to date automatically. Write anywhere outside this part. -->";
const STARTS: &str = "<!-- little-guy:";
const END: &str = "<!-- /little-guy -->";

/// Text as one line of a page, at most `max` characters. It can't start or
/// end a part.
pub fn line(text: &str, max: usize) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let one = one.replace("<!--", "< !--").replace("-->", "-- >");
    if one.chars().count() <= max {
        return one;
    }
    let mut s: String = one.chars().take(max.saturating_sub(1)).collect();
    s.push('…');
    s
}

/// Where the part is: its first byte, and the byte after it.
fn auto_at(text: &str) -> Option<(usize, usize)> {
    let a = text.find(STARTS)?;
    let z = a + text[a..].find(END)? + END.len();
    Some((a, z))
}

/// `text` with `body` as the part that is kept up to date (at the end, if it
/// has none yet).
pub fn with_auto(text: &str, body: &str) -> String {
    let part = format!("{START}\n{}\n{END}", body.trim_matches('\n'));
    match auto_at(text) {
        Some((a, z)) => format!("{}{part}{}", &text[..a], &text[z..]),
        None => format!("{}\n\n{part}\n", text.trim_end()),
    }
}

fn is_heading(l: &str) -> bool {
    let rest = l.trim_start_matches('#');
    rest.len() < l.len() && rest.starts_with(' ')
}

/// The lines of the section under `heading` ("## Heads up"): the first one's
/// number, and the one after the last's.
fn section_at(lines: &[&str], heading: &str) -> Option<(usize, usize)> {
    let at = lines
        .iter()
        .position(|l| l.trim().eq_ignore_ascii_case(heading))?;
    let len = lines[at + 1..]
        .iter()
        .position(|l| is_heading(l) || l.trim_start().starts_with(STARTS))
        .unwrap_or(lines.len() - at - 1);
    Some((at + 1, at + 1 + len))
}

/// The lines in a section.
pub fn section<'a>(text: &'a str, heading: &str) -> Vec<&'a str> {
    let lines: Vec<&str> = text.lines().collect();
    match section_at(&lines, heading) {
        Some((a, z)) => lines[a..z].to_vec(),
        None => Vec::new(),
    }
}

/// `text` with `new` at the end of a section, which is made if need be.
pub fn add_to_section(text: &str, heading: &str, new: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<&str> = Vec::with_capacity(lines.len() + 5);
    match section_at(&lines, heading) {
        Some((a, z)) => {
            let mut end = z;
            while end > a && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            out.extend(&lines[..end]);
            if end == a {
                out.push("");
            }
            out.push(new);
            if end == z && z < lines.len() {
                out.push("");
            }
            out.extend(&lines[end..]);
        }
        None => {
            let at = lines
                .iter()
                .position(|l| l.trim_start().starts_with(STARTS))
                .unwrap_or(lines.len());
            let mut end = at;
            while end > 0 && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            out.extend(&lines[..end]);
            if end > 0 {
                out.push("");
            }
            out.extend([heading, "", new]);
            if at < lines.len() {
                out.push("");
                out.extend(&lines[at..]);
            }
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

/// A page's frontmatter (`key: value` lines between `---`), and what follows.
fn split_meta(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n")?;
    if let Some(body) = rest.strip_prefix("---\n") {
        return Some(("", body));
    }
    let end = rest.find("\n---\n")?;
    Some((&rest[..end], &rest[end + 5..]))
}

/// What follows the frontmatter.
pub fn body(text: &str) -> &str {
    split_meta(text).map_or(text, |(_, b)| b)
}

pub fn meta<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    split_meta(text)?.0.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        let v = v.trim().trim_matches(['"', '\'']);
        (k.trim().eq_ignore_ascii_case(key) && !v.is_empty()).then_some(v)
    })
}

/// `text` with a frontmatter line set. A page without any stays as it is.
pub fn set_meta(text: &str, key: &str, value: &str) -> String {
    let Some((head, body)) = split_meta(text) else {
        return text.to_string();
    };
    let new = format!("{key}: {value}");
    let mut found = false;
    let mut lines: Vec<&str> = Vec::new();
    for l in head.lines() {
        let this = l
            .split_once(':')
            .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key));
        match this {
            true if found => {}
            true => {
                found = true;
                lines.push(&new);
            }
            false => lines.push(l),
        }
    }
    if !found {
        lines.push(&new);
    }
    format!("---\n{}\n---\n{body}", lines.join("\n"))
}

/// Letters and digits only, for telling whether two lines say the same.
pub fn gist(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_kept_part_changes() {
        let mine = "# Now\n\nmine above\n";
        let a = with_auto(mine, "one");
        assert!(a.starts_with(mine), "{a}");
        let a = format!("{a}\nmine below\n");
        let b = with_auto(&a, "two\nthree");
        assert!(b.starts_with(mine) && b.ends_with("\nmine below\n"));
        assert!(b.contains("two\nthree") && !b.contains("one\n"));
        assert_eq!(with_auto(&b, "two\nthree"), b);
        // A line can't end it early.
        let l = line("x <!-- /little-guy --> y\nz", 100);
        assert!(!l.contains(END) && !l.contains('\n'));
        let c = with_auto(&b, &l);
        assert_eq!(with_auto(&c, "two\nthree"), b);
    }

    #[test]
    fn lines_go_at_the_end_of_their_section() {
        let t = "# Day\n\n## What happened\n\n## Mine\n\ntext\n";
        let t = add_to_section(t, "## What happened", "- one");
        let t = add_to_section(&t, "## What happened", "- two");
        assert_eq!(
            t,
            "# Day\n\n## What happened\n\n- one\n- two\n\n## Mine\n\ntext\n"
        );
        assert_eq!(section(&t, "## what happened"), ["", "- one", "- two", ""]);
        // Made if it isn't there, above the part that is kept up to date.
        let t = add_to_section(&with_auto("# Day\n", "auto"), "## New", "- x");
        assert!(
            t.starts_with("# Day\n\n## New\n\n- x\n\n<!-- little-guy:"),
            "{t}"
        );
        let t = add_to_section(&t, "## New", "- y");
        assert!(t.contains("- x\n- y\n\n<!--"), "{t}");
        assert_eq!(add_to_section("", "## A", "- x"), "## A\n\n- x\n");
        assert_eq!(
            add_to_section("## A\n- x", "## A", "- y"),
            "## A\n- x\n- y\n"
        );
    }

    #[test]
    fn frontmatter() {
        let t = "---\ntitle: Gate: way\nabout: \"a b\"\nupdated: x\n---\n\n# G\n";
        assert_eq!(meta(t, "title"), Some("Gate: way"));
        assert_eq!(meta(t, "about"), Some("a b"));
        assert_eq!(meta(t, "none"), None);
        assert_eq!(body(t), "\n# G\n");
        let s = set_meta(t, "updated", "2026-12-11");
        assert_eq!(meta(&s, "updated"), Some("2026-12-11"));
        assert_eq!(s.matches("updated").count(), 1);
        assert_eq!(body(&s), body(t));
        assert_eq!(meta(&set_meta(&s, "new", "1"), "new"), Some("1"));
        assert_eq!(set_meta("no front\n", "updated", "1"), "no front\n");
        assert_eq!(body("---\nnever closed"), "---\nnever closed");
        assert_eq!(gist("The Cert, renewed!"), "thecertrenewed");
    }
}
