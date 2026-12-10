//! Markdown (assistant messages only) to a flat list of styled blocks.
//!
//! Nothing is ever interpreted as markup beyond CommonMark + tables: raw HTML
//! (block or inline) and RTF-looking text come out as literal text. Offsets in
//! spans are UTF-16 code units, which is what DirectWrite ranges use.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Code,
    /// Index into `Block::links`.
    Link(usize),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Span {
    pub start: u32,
    pub end: u32,
    pub style: Style,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Paragraph, list item text or heading (`heading` 0 = body text).
    Text {
        heading: u8,
    },
    Code {
        lang: String,
    },
    /// Monospace text table; the first line is the header.
    Table {
        header_len: u32,
    },
    Rule,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gap {
    None,
    Small,
    Normal,
    Large,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Block {
    pub kind: Kind,
    pub text: String,
    pub spans: Vec<Span>,
    pub links: Vec<String>,
    pub list_depth: u8,
    pub marker: Option<String>,
    pub quote: u8,
    pub gap: Gap,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<String>>,
    cell: String,
    head_rows: usize,
    in_head: bool,
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    text: String,
    len16: u32,
    spans: Vec<Span>,
    links: Vec<String>,
    open: Vec<(Style, u32)>,
    quote: u8,
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    heading: u8,
    code: Option<String>,
    table: Option<Table>,
    /// The next block continues a list item (small gap).
    in_item: bool,
}

impl Builder {
    fn push(&mut self, s: &str) {
        if let Some(t) = self.table.as_mut() {
            t.cell.push_str(s);
            return;
        }
        self.text.push_str(s);
        self.len16 += s.encode_utf16().count() as u32;
    }

    fn gap_for(&self, kind: &Kind) -> Gap {
        let Some(prev) = self.blocks.last() else {
            return Gap::None;
        };
        match kind {
            Kind::Text { heading } if *heading > 0 => Gap::Large,
            Kind::Code { .. } | Kind::Table { .. } | Kind::Rule => Gap::Normal,
            _ if matches!(prev.kind, Kind::Text { heading } if heading > 0) => Gap::Small,
            _ if self.in_item && prev.list_depth > 0 => Gap::Small,
            _ => Gap::Normal,
        }
    }

    fn flush(&mut self) {
        if self.text.is_empty() && self.code.is_none() {
            // Open inline styles restart at 0 in the next block.
            for o in &mut self.open {
                o.1 = 0;
            }
            return;
        }
        let mut spans = std::mem::take(&mut self.spans);
        for o in &mut self.open {
            if o.1 < self.len16 {
                spans.push(Span {
                    start: o.1,
                    end: self.len16,
                    style: o.0,
                });
            }
            o.1 = 0;
        }
        let kind = match self.code.as_ref() {
            Some(lang) => Kind::Code { lang: lang.clone() },
            None => Kind::Text {
                heading: self.heading,
            },
        };
        let mut text = std::mem::take(&mut self.text);
        if matches!(kind, Kind::Code { .. }) {
            if text.ends_with('\n') {
                text.pop();
            }
        } else {
            let trimmed = text.trim_end_matches(['\n', ' ']).len();
            text.truncate(trimmed);
        }
        let gap = self.gap_for(&kind);
        self.blocks.push(Block {
            kind,
            text,
            spans,
            links: std::mem::take(&mut self.links),
            list_depth: self.lists.len() as u8,
            marker: self.marker.take(),
            quote: self.quote,
            gap,
        });
        self.len16 = 0;
        self.in_item = !self.lists.is_empty();
    }

    fn close(&mut self, style: Style) {
        if let Some(i) = self
            .open
            .iter()
            .rposition(|o| o.0 == style || matches!((o.0, style), (Style::Link(_), Style::Link(_))))
        {
            let (st, start) = self.open.remove(i);
            if start < self.len16 {
                self.spans.push(Span {
                    start,
                    end: self.len16,
                    style: st,
                });
            }
        }
    }

    fn finish_table(&mut self) {
        let Some(t) = self.table.take() else { return };
        let cols = t.rows.iter().map(Vec::len).max().unwrap_or(0);
        let mut widths = vec![0usize; cols];
        for r in &t.rows {
            for (i, c) in r.iter().enumerate() {
                widths[i] = widths[i].max(c.chars().count());
            }
        }
        let line = |r: &Vec<String>| -> String {
            let mut s = String::new();
            for (i, w) in widths.iter().enumerate() {
                let c = r.get(i).map(String::as_str).unwrap_or("");
                s.push_str(c);
                if i + 1 < cols {
                    s.extend(std::iter::repeat_n(' ', w - c.chars().count() + 3));
                }
            }
            s.trim_end().to_string()
        };
        let mut text = String::new();
        let mut header_len = 0u32;
        for (i, r) in t.rows.iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            text.push_str(&line(r));
            if i + 1 == t.head_rows {
                header_len = text.encode_utf16().count() as u32;
                let total: usize = widths.iter().sum::<usize>() + 3 * cols.saturating_sub(1);
                text.push('\n');
                text.extend(std::iter::repeat_n('\u{2500}', total));
            }
        }
        let kind = Kind::Table { header_len };
        let gap = self.gap_for(&kind);
        self.blocks.push(Block {
            kind,
            text,
            spans: Vec::new(),
            links: Vec::new(),
            list_depth: self.lists.len() as u8,
            marker: None,
            quote: self.quote,
            gap,
        });
    }
}

/// Parse assistant Markdown into blocks. Works on partial (streaming) text too:
/// an unclosed code fence becomes a code block that runs to the end.
pub fn parse(src: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut b = Builder::default();
    for ev in Parser::new_ext(src, opts) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::Paragraph => {}
                Tag::Heading { level, .. } => {
                    b.flush();
                    b.heading = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        _ => 4,
                    };
                }
                Tag::BlockQuote(_) => {
                    b.flush();
                    b.quote += 1;
                }
                Tag::CodeBlock(kind) => {
                    b.flush();
                    b.code = Some(match kind {
                        CodeBlockKind::Fenced(l) => {
                            l.split_whitespace().next().unwrap_or("").to_string()
                        }
                        CodeBlockKind::Indented => String::new(),
                    });
                }
                Tag::HtmlBlock => b.flush(),
                Tag::List(start) => {
                    b.flush();
                    b.lists.push(start);
                }
                Tag::Item => {
                    b.flush();
                    let depth = b.lists.len();
                    b.marker = Some(match b.lists.last_mut() {
                        Some(Some(n)) => {
                            let m = format!("{n}.");
                            *n += 1;
                            m
                        }
                        _ => {
                            ["\u{2022}", "\u{25E6}", "\u{25AA}"][(depth.max(1) - 1) % 3].to_string()
                        }
                    });
                    b.in_item = b.blocks.last().is_some_and(|p| p.list_depth > 0);
                }
                Tag::Table(_) => {
                    b.flush();
                    b.table = Some(Table::default());
                }
                Tag::TableHead => {
                    if let Some(t) = b.table.as_mut() {
                        t.in_head = true;
                        t.rows.push(Vec::new());
                    }
                }
                Tag::TableRow => {
                    if let Some(t) = b.table.as_mut() {
                        t.rows.push(Vec::new());
                    }
                }
                Tag::TableCell => {
                    if let Some(t) = b.table.as_mut() {
                        t.cell.clear();
                    }
                }
                Tag::Emphasis => b.open.push((Style::Italic, b.len16)),
                Tag::Strong => b.open.push((Style::Bold, b.len16)),
                Tag::Strikethrough => b.open.push((Style::Strike, b.len16)),
                Tag::Link { dest_url, .. } => {
                    b.links.push(dest_url.to_string());
                    b.open.push((Style::Link(b.links.len() - 1), b.len16));
                }
                // Images are never loaded: show the alt text in italics.
                Tag::Image { .. } => b.open.push((Style::Italic, b.len16)),
                _ => {}
            },
            Event::End(end) => match end {
                TagEnd::Paragraph => b.flush(),
                TagEnd::Heading(_) => {
                    b.flush();
                    b.heading = 0;
                }
                TagEnd::BlockQuote(_) => {
                    b.flush();
                    b.quote = b.quote.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    b.flush();
                    b.code = None;
                }
                TagEnd::HtmlBlock => b.flush(),
                TagEnd::List(_) => {
                    b.flush();
                    b.lists.pop();
                    b.in_item = !b.lists.is_empty();
                }
                TagEnd::Item => b.flush(),
                TagEnd::Table => b.finish_table(),
                TagEnd::TableHead => {
                    if let Some(t) = b.table.as_mut() {
                        t.in_head = false;
                        t.head_rows = t.rows.len();
                    }
                }
                TagEnd::TableCell => {
                    if let Some(t) = b.table.as_mut() {
                        let c = t.cell.trim().to_string();
                        if let Some(r) = t.rows.last_mut() {
                            r.push(c);
                        }
                    }
                }
                TagEnd::Emphasis | TagEnd::Image => b.close(Style::Italic),
                TagEnd::Strong => b.close(Style::Bold),
                TagEnd::Strikethrough => b.close(Style::Strike),
                TagEnd::Link => b.close(Style::Link(0)),
                _ => {}
            },
            Event::Text(t) => b.push(&t),
            Event::Code(t) => {
                let start = b.len16;
                // Short code spans never wrap inside (`300 s`); long ones may.
                if t.chars().count() <= 24 {
                    b.push(&t.replace(' ', "\u{a0}"));
                } else {
                    b.push(&t);
                }
                if b.table.is_none() && b.len16 > start {
                    b.spans.push(Span {
                        start,
                        end: b.len16,
                        style: Style::Code,
                    });
                }
            }
            // Never interpreted: shown exactly as written.
            Event::Html(t) | Event::InlineHtml(t) => b.push(&t),
            Event::InlineMath(t) | Event::DisplayMath(t) => b.push(&t),
            Event::FootnoteReference(t) => b.push(&format!("[^{t}]")),
            Event::SoftBreak => b.push(" "),
            Event::HardBreak => b.push("\n"),
            Event::Rule => {
                b.flush();
                let gap = b.gap_for(&Kind::Rule);
                b.blocks.push(Block {
                    kind: Kind::Rule,
                    text: String::new(),
                    spans: Vec::new(),
                    links: Vec::new(),
                    list_depth: b.lists.len() as u8,
                    marker: None,
                    quote: b.quote,
                    gap,
                });
            }
            Event::TaskListMarker(done) => b.push(if done { "\u{2611} " } else { "\u{2610} " }),
        }
    }
    if b.table.is_some() {
        b.finish_table();
    }
    b.flush();
    b.blocks
}

/// Split `sample.md` into (is_user, text) messages.
pub fn split_sample(src: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    for line in src.lines() {
        match line.trim_end() {
            "--- user" => out.push((true, String::new())),
            "--- assistant" => out.push((false, String::new())),
            _ => {
                if let Some(m) = out.last_mut() {
                    if !m.1.is_empty() {
                        m.1.push('\n');
                    }
                    m.1.push_str(line);
                }
            }
        }
    }
    for m in &mut out {
        let t = m.1.trim_end().len();
        m.1.truncate(t);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slice(b: &Block, s: &Span) -> String {
        let u: Vec<u16> = b.text.encode_utf16().collect();
        String::from_utf16_lossy(&u[s.start as usize..s.end as usize])
    }

    #[test]
    fn sample_splits_into_four() {
        let m = split_sample(include_str!("../../sample.md"));
        assert_eq!(m.len(), 4);
        assert!(m[0].0 && !m[1].0 && m[2].0 && !m[3].0);
        assert!(m[3].1.ends_with('\u{2705}'));
    }

    #[test]
    fn raw_html_and_rtf_stay_literal() {
        let b = parse(
            "Raw: <script>alert('x')</script> <img src=x onerror=alert(1)>\n\n{\\rtf1\\ansi x}",
        );
        let all: String = b
            .iter()
            .map(|b| b.text.as_str())
            .collect::<Vec<_>>()
            .join("|");
        assert!(all.contains("<script>alert('x')</script>"), "{all}");
        assert!(all.contains("<img src=x onerror=alert(1)>"), "{all}");
        assert!(
            all.contains("{\\rtf1\\ansi x}") || all.contains("{rtf1"),
            "{all}"
        );
    }

    #[test]
    fn styles_links_and_code() {
        let b = parse("A **b** *i* `c` [l](https://x.invalid/y).");
        assert_eq!(b.len(), 1);
        let st: Vec<(String, Style)> = b[0]
            .spans
            .iter()
            .map(|s| (slice(&b[0], s), s.style))
            .collect();
        assert!(st.contains(&("b".into(), Style::Bold)));
        assert!(st.contains(&("i".into(), Style::Italic)));
        assert!(st.contains(&("c".into(), Style::Code)));
        assert!(st.contains(&("l".into(), Style::Link(0))));
        assert_eq!(b[0].links, vec!["https://x.invalid/y".to_string()]);
    }

    #[test]
    fn lists_quotes_tables_code() {
        let b = parse("1. one\n2. two\n\n> q\n\n| a | b |\n|---|---|\n| 1 | 22 |\n\n```rust\nfn x() {}\n```\n- dot");
        assert_eq!(b[0].marker.as_deref(), Some("1."));
        assert_eq!(b[1].marker.as_deref(), Some("2."));
        assert_eq!(b[2].quote, 1);
        assert!(matches!(b[3].kind, Kind::Table { .. }));
        assert!(b[3].text.starts_with("a   b"), "{:?}", b[3].text);
        assert_eq!(
            b[4].kind,
            Kind::Code {
                lang: "rust".into()
            }
        );
        assert_eq!(b[4].text, "fn x() {}");
        assert_eq!(b[5].marker.as_deref(), Some("\u{2022}"));
    }

    #[test]
    fn unclosed_fence_is_code() {
        let b = parse("Here:\n\n```rust\nfn back");
        assert_eq!(
            b.last().unwrap().kind,
            Kind::Code {
                lang: "rust".into()
            }
        );
        assert_eq!(b.last().unwrap().text, "fn back");
    }
}
