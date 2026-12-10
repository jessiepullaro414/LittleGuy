//! Markdown -> a small block tree (pulldown-cmark). Raw HTML is kept as literal text.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::rc::Rc;

#[derive(Clone, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<Rc<str>>,
}

impl Span {
    pub fn plain(t: &str) -> Self {
        Span {
            text: t.to_string(),
            ..Default::default()
        }
    }
}

pub enum Block {
    Para(Vec<Span>),
    Heading(u8, Vec<Span>),
    Code {
        lang: String,
        text: String,
    },
    List {
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    Quote(Vec<Block>),
    Table {
        head: Vec<Vec<Span>>,
        rows: Vec<Vec<Vec<Span>>>,
    },
    Rule,
}

enum Container {
    Root(Vec<Block>),
    Quote(Vec<Block>),
    Item(Vec<Block>),
    List(Option<u64>, Vec<Vec<Block>>),
}

type Row = Vec<Vec<Span>>;
/// head row, body rows, the row being filled
type TableB = (Row, Vec<Row>, Row);

#[derive(Default)]
struct Builder {
    stack: Vec<Container>,
    inline: Vec<Span>,
    bold: u32,
    italic: u32,
    strike: u32,
    links: Vec<Rc<str>>,
    code: Option<(String, String)>,
    table: Option<TableB>,
}

impl Builder {
    fn push_block(&mut self, b: Block) {
        if let Some(Container::Root(v) | Container::Quote(v) | Container::Item(v)) =
            self.stack.last_mut()
        {
            v.push(b);
        }
    }

    fn flush(&mut self) {
        if self.inline.is_empty() {
            return;
        }
        let mut spans = std::mem::take(&mut self.inline);
        if let Some(last) = spans.last_mut() {
            while last.text.ends_with('\n') {
                last.text.pop();
            }
        }
        self.push_block(Block::Para(spans));
    }

    fn text(&mut self, t: &str, code: bool) {
        self.inline.push(Span {
            text: t.to_string(),
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            code,
            link: self.links.last().cloned(),
        });
    }

    fn event(&mut self, ev: Event<'_>) {
        match ev {
            Event::Start(tag) => match tag {
                Tag::BlockQuote(_) => {
                    self.flush();
                    self.stack.push(Container::Quote(Vec::new()));
                }
                Tag::CodeBlock(kind) => {
                    self.flush();
                    let lang = match kind {
                        pulldown_cmark::CodeBlockKind::Fenced(l) => {
                            l.split_whitespace().next().unwrap_or("").to_string()
                        }
                        _ => String::new(),
                    };
                    self.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    self.flush();
                    self.stack.push(Container::List(start, Vec::new()));
                }
                Tag::Item => self.stack.push(Container::Item(Vec::new())),
                Tag::Emphasis => self.italic += 1,
                Tag::Strong => self.bold += 1,
                Tag::Strikethrough => self.strike += 1,
                Tag::Link { dest_url, .. } => self.links.push(Rc::from(&*dest_url)),
                Tag::Table(_) => self.table = Some((Vec::new(), Vec::new(), Vec::new())),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph | TagEnd::HtmlBlock => self.flush(),
                TagEnd::Heading(level) => {
                    let spans = std::mem::take(&mut self.inline);
                    let n = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                    self.push_block(Block::Heading(n, spans));
                }
                TagEnd::BlockQuote(_) => {
                    self.flush();
                    if let Some(Container::Quote(v)) = self.stack.pop() {
                        self.push_block(Block::Quote(v));
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, mut text)) = self.code.take() {
                        while text.ends_with('\n') {
                            text.pop();
                        }
                        self.push_block(Block::Code { lang, text });
                    }
                }
                TagEnd::Item => {
                    self.flush();
                    if let Some(Container::Item(v)) = self.stack.pop() {
                        if let Some(Container::List(_, items)) = self.stack.last_mut() {
                            items.push(v);
                        }
                    }
                }
                TagEnd::List(_) => {
                    if let Some(Container::List(start, items)) = self.stack.pop() {
                        self.push_block(Block::List { start, items });
                    }
                }
                TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
                TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
                TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
                TagEnd::Link => {
                    self.links.pop();
                }
                TagEnd::TableCell => {
                    let cell = std::mem::take(&mut self.inline);
                    if let Some(t) = &mut self.table {
                        t.2.push(cell);
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = &mut self.table {
                        t.0 = std::mem::take(&mut t.2);
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = &mut self.table {
                        let row = std::mem::take(&mut t.2);
                        t.1.push(row);
                    }
                }
                TagEnd::Table => {
                    if let Some((head, rows, _)) = self.table.take() {
                        self.push_block(Block::Table { head, rows });
                    }
                }
                _ => {}
            },
            Event::Text(t) => match &mut self.code {
                Some((_, buf)) => buf.push_str(&t),
                None => self.text(&t, false),
            },
            Event::Code(t) => self.text(&t, true),
            // Never interpreted: raw HTML is shown as the text it is.
            Event::Html(t) | Event::InlineHtml(t) => self.text(&t, false),
            Event::SoftBreak => self.text(" ", false),
            Event::HardBreak => self.text("\n", false),
            Event::Rule => self.push_block(Block::Rule),
            Event::TaskListMarker(done) => self.text(if done { "[x] " } else { "[ ] " }, false),
            Event::InlineMath(t) | Event::DisplayMath(t) => self.text(&t, true),
            _ => {}
        }
    }
}

pub fn parse(src: &str) -> Vec<Block> {
    let mut b = Builder::default();
    b.stack.push(Container::Root(Vec::new()));
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for ev in Parser::new_ext(src, opts) {
        b.event(ev);
    }
    // A dangling inline (e.g. cut off mid-stream) still shows.
    b.flush();
    // Unclosed code fence at the end of a stream.
    if let Some((lang, text)) = b.code.take() {
        b.push_block(Block::Code { lang, text });
    }
    match b.stack.into_iter().next() {
        Some(Container::Root(v)) => v,
        _ => Vec::new(),
    }
}
