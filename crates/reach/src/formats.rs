//! Readers for the files Little Guy can open besides plain text and PDF:
//! office documents, spreadsheets and slides, RTF, web pages, email,
//! ebooks, notebooks and zip listings. Each gives plain text for a model.
//! None of them runs anything in the file: no macros, no scripts, no links
//! followed, nothing unpacked to disk.
//!
//! Every reader takes a `budget` in bytes and stops soon after its text
//! passes it, so a huge workbook is not turned into text only to be cut.

use std::io::{Cursor, Read};

use encoding_rs::{Encoding, UTF_8, WINDOWS_1252};

use crate::files::size;

/// At most this much of one part of a zip is unpacked (bytes).
pub(crate) const MAX_PART: u64 = 32 * 1024 * 1024;
/// Rows of a zip listing shown.
const ZIP_SHOWN: usize = 400;

type Zip<'a> = zip::ZipArchive<Cursor<&'a [u8]>>;

fn open_zip(bytes: &[u8]) -> Option<Zip<'_>> {
    zip::ZipArchive::new(Cursor::new(bytes)).ok()
}

/// One part of a zip as text, at most `MAX_PART` bytes of it.
fn zip_part(z: &mut Zip, name: &str) -> Option<String> {
    let part = z.by_name(name).ok()?;
    let mut buf = Vec::new();
    part.take(MAX_PART).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

// ---------------------------------------------------------------- XML bits

/// `&amp;`, `&#65;` and the like, decoded; anything else left as it is.
pub(crate) fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => ent
                .strip_prefix("#x")
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| ent.strip_prefix('#').and_then(|d| d.parse().ok()))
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

/// The insides of every start tag `<name ...>` in `xml`, in order.
fn start_tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find(&open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find('>') else { break };
        if after.starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>') {
            found.push(after[..j].trim_end_matches('/'));
        }
        rest = &after[j..];
    }
    found
}

/// The value of attribute `name` in the inside of a start tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name).map(|i| i + from) {
        from = i + name.len();
        let starts = i == 0 || tag.as_bytes()[i - 1].is_ascii_whitespace();
        let Some(v) = tag[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        let v = v.trim_start();
        let Some(q) = v.chars().next().filter(|q| *q == '"' || *q == '\'') else {
            continue;
        };
        if starts {
            let end = v[1..].find(q)?;
            return Some(unescape(&v[1..1 + end]));
        }
    }
    None
}

/// The text between `<name ...>` and `</name>`, the first time.
fn element_text(xml: &str, name: &str) -> Option<String> {
    let i = xml.find(&format!("<{name}"))?;
    let start = i + xml[i..].find('>')? + 1;
    let end = start + xml[start..].find(&format!("</{name}>"))?;
    Some(unescape(xml[start..end].trim()))
}

/// `target` (a path inside a zip, maybe relative and %-escaped) seen from
/// the folder `dir`.
fn resolve(dir: &str, target: &str) -> String {
    let target = target.split('#').next().unwrap_or("");
    let target = percent_encoding::percent_decode_str(target).decode_utf8_lossy();
    let (mut parts, target): (Vec<&str>, &str) = match target.strip_prefix('/') {
        Some(t) => (Vec::new(), t),
        None => (dir.split('/').filter(|p| !p.is_empty()).collect(), &target),
    };
    for p in target.split('/') {
        match p {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// Which tags carry the words in one Office Open XML vocabulary.
struct Ooxml {
    /// The element whose content is text.
    text: &'static str,
    /// The end tag of a paragraph.
    para: &'static str,
    breaks: &'static [&'static str],
    tab: &'static str,
    /// Elements left out with all they hold: copies of the same text for
    /// old programs, and settings that look like text (tab stops).
    skip: &'static [&'static str],
}

const WORD: Ooxml = Ooxml {
    text: "w:t",
    para: "/w:p",
    breaks: &["w:br", "w:cr"],
    tab: "w:tab",
    skip: &["mc:Fallback", "w:pPr"],
};
/// Slides and speaker notes. Fields (the slide number, the date) are left
/// out: they are layout, and say the same on every slide.
const SLIDE: Ooxml = Ooxml {
    text: "a:t",
    para: "/a:p",
    breaks: &["a:br"],
    tab: "",
    skip: &["mc:Fallback", "a:fld"],
};

fn ooxml_text(xml: &str, m: &Ooxml) -> String {
    let close_text = format!("</{}>", m.text);
    let mut out = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        let Some(j) = rest[i..].find('>') else { break };
        let tag = &rest[i + 1..i + j];
        rest = &rest[i + j + 1..];
        let closed = tag.ends_with('/');
        let name = tag
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        if name == m.text && !closed {
            let end = rest.find(&close_text).unwrap_or(rest.len());
            out.push_str(&unescape(&rest[..end]));
            rest = &rest[end..];
        } else if !closed && m.skip.contains(&name) {
            rest = rest
                .find(&format!("</{name}>"))
                .map_or("", |e| &rest[e + name.len() + 3..]);
        } else if name == m.tab && !m.tab.is_empty() {
            out.push('\t');
        } else if name == m.para || m.breaks.contains(&name) {
            out.push('\n');
        }
    }
    out
}

// ------------------------------------------------------------ Word, slides

/// The words of a .docx: its `word/document.xml`, paragraphs as lines.
pub(crate) fn docx(bytes: &[u8]) -> Result<String, String> {
    let bad = || "I can't read that Word document.".to_string();
    let mut z = open_zip(bytes).ok_or_else(bad)?;
    let xml = zip_part(&mut z, "word/document.xml").ok_or_else(bad)?;
    Ok(ooxml_text(&xml, &WORD))
}

/// The relationships of one part (`Id` to `Target`).
fn rels(xml: &str) -> Vec<(String, String)> {
    start_tags(xml, "Relationship")
        .into_iter()
        .filter_map(|t| Some((attr(t, "Id")?, attr(t, "Target")?)))
        .collect()
}

/// The slides of a .pptx in the order they are shown, with their speaker
/// notes. Hidden slides are marked.
pub(crate) fn pptx(bytes: &[u8], budget: usize) -> Result<String, String> {
    let bad = || "I can't read that PowerPoint file.".to_string();
    let mut z = open_zip(bytes).ok_or_else(bad)?;
    let order: Vec<String> = match (
        zip_part(&mut z, "ppt/presentation.xml"),
        zip_part(&mut z, "ppt/_rels/presentation.xml.rels"),
    ) {
        (Some(p), Some(r)) => {
            let rels = rels(&r);
            start_tags(&p, "p:sldId")
                .into_iter()
                .filter_map(|t| attr(t, "r:id"))
                .filter_map(|id| rels.iter().find(|(i, _)| *i == id))
                .map(|(_, target)| resolve("ppt", target))
                .collect()
        }
        _ => Vec::new(),
    };
    let order = if order.is_empty() {
        // No list of slides: their file numbers will do.
        let mut n: Vec<(u32, String)> = z
            .file_names()
            .filter_map(|n| {
                let n = n.ok()?;
                let num = n.strip_prefix("ppt/slides/slide")?.strip_suffix(".xml")?;
                Some((num.parse().ok()?, n.to_string()))
            })
            .collect();
        n.sort();
        n.into_iter().map(|(_, n)| n).collect()
    } else {
        order
    };
    if order.is_empty() {
        return Err(bad());
    }
    let mut out = String::new();
    for (k, path) in order.iter().enumerate() {
        if out.len() > budget {
            out.push_str(&format!("\n\n({} more slides not read)", order.len() - k));
            break;
        }
        let xml = zip_part(&mut z, path).unwrap_or_default();
        let hidden = start_tags(&xml, "p:sld")
            .first()
            .and_then(|t| attr(t, "show"))
            .is_some_and(|v| v == "0" || v == "false");
        out.push_str(&format!(
            "\n\n## Slide {}{}\n",
            k + 1,
            if hidden { " (hidden)" } else { "" }
        ));
        out.push_str(&ooxml_text(&xml, &SLIDE));
        let (dir, file) = path.rsplit_once('/').unwrap_or(("", path));
        let notes = zip_part(&mut z, &format!("{dir}/_rels/{file}.rels"))
            .and_then(|r| {
                rels(&r)
                    .into_iter()
                    .find(|(_, t)| t.contains("notesSlide"))
                    .map(|(_, t)| resolve(dir, &t))
            })
            .and_then(|n| zip_part(&mut z, &n))
            .map(|x| ooxml_text(&x, &SLIDE));
        if let Some(notes) = notes.filter(|n| !n.trim().is_empty()) {
            out.push_str("\nSpeaker notes: ");
            out.push_str(notes.trim());
        }
    }
    Ok(out)
}

// ------------------------------------------------------------ OpenDocument

/// The words of an OpenDocument text or presentation (.odt, .odp).
pub(crate) fn odf(bytes: &[u8]) -> Result<String, String> {
    let bad = || "I can't read that OpenDocument file.".to_string();
    let mut z = open_zip(bytes).ok_or_else(bad)?;
    let xml = zip_part(&mut z, "content.xml").ok_or_else(bad)?;
    Ok(odf_text(&xml))
}

/// Text inside paragraphs and headings; tables as tab-separated rows;
/// slides and their notes marked. Comments and tracked deletions are left
/// out.
fn odf_text(xml: &str) -> String {
    let body = xml.find("<office:body").map_or(xml, |i| &xml[i..]);
    let mut out = String::new();
    let (mut inside, mut cells, mut slide) = (0usize, 0usize, 0usize);
    let mut rest = body;
    while let Some(i) = rest.find('<') {
        if inside > 0 {
            // Runs of white space in a paragraph are one space; `text:s`
            // says when there are more.
            for c in unescape(&rest[..i]).chars() {
                let c = if c.is_whitespace() { ' ' } else { c };
                if !(c == ' ' && out.ends_with(' ')) {
                    out.push(c);
                }
            }
        }
        let Some(j) = rest[i..].find('>') else { break };
        let tag = &rest[i + 1..i + j];
        rest = &rest[i + j + 1..];
        let closed = tag.ends_with('/');
        let name = tag
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        match name {
            "office:annotation" | "text:tracked-changes" if !closed => {
                rest = rest
                    .find(&format!("</{name}>"))
                    .map_or("", |e| &rest[e + name.len() + 3..]);
            }
            "text:p" | "text:h" if !closed => inside += 1,
            "/text:p" | "/text:h" => {
                inside = inside.saturating_sub(1);
                out.push(if cells > 0 { ' ' } else { '\n' });
            }
            "text:p" | "text:h" => out.push('\n'),
            "text:tab" => out.push('\t'),
            "text:line-break" => out.push('\n'),
            "text:s" => {
                let n = attr(tag, "text:c")
                    .and_then(|c| c.parse().ok())
                    .unwrap_or(1);
                out.extend(std::iter::repeat_n(' ', n.min(64)));
            }
            "table:table-cell" | "table:covered-table-cell" if !closed => cells += 1,
            "/table:table-cell" | "/table:covered-table-cell" => {
                cells = cells.saturating_sub(1);
                out.push('\t');
            }
            "table:table-cell" | "table:covered-table-cell" => out.push('\t'),
            "/table:table-row" => out.push('\n'),
            "draw:page" if !closed => {
                slide += 1;
                out.push_str(&format!("\n\n## Slide {slide}\n"));
            }
            "presentation:notes" if !closed => out.push_str("\nSpeaker notes: "),
            _ => {}
        }
    }
    out
}

// ------------------------------------------------------------ spreadsheets

/// `A`, `B`, ... `Z`, `AA` for a column counted from 0.
fn column(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn cell(d: &calamine::Data) -> String {
    use calamine::Data;
    match d {
        Data::DateTime(t) if t.is_datetime() => {
            let (y, mo, d, h, mi, s, _) = t.to_ymd_hms_milli();
            match (h, mi, s) {
                (0, 0, 0) => format!("{y:04}-{mo:02}-{d:02}"),
                (_, _, 0) => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}"),
                _ => format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}"),
            }
        }
        // OpenDocument dates come as ISO text.
        Data::DateTimeIso(s) => s.trim_end_matches("T00:00:00").replacen('T', " ", 1),
        Data::String(s) => s.replace(['\t', '\r', '\n'], " "),
        d => d.to_string(),
    }
}

/// Every sheet of a workbook (.xlsx, .xlsm, .xlsb, .xls, .ods) as rows of
/// tab-separated values, with row numbers and column letters so a model can
/// name a cell. Values only: what the formulas last worked out to.
pub(crate) fn workbook(bytes: &[u8], budget: usize) -> Result<String, String> {
    use calamine::Reader;
    let mut wb = calamine::open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|_| {
        "I can't read that spreadsheet. If it's locked with a password, that's why.".to_string()
    })?;
    let names = wb.sheet_names();
    let mut out = String::new();
    for (k, name) in names.iter().enumerate() {
        if out.len() > budget {
            out.push_str(&format!("\n\n({} more sheets not read)", names.len() - k));
            break;
        }
        let Ok(range) = wb.worksheet_range(name) else {
            continue;
        };
        let (rows, cols) = range.get_size();
        out.push_str(&format!("\n\n## Sheet \"{name}\""));
        let Some((r0, c0)) = range.start().filter(|_| !range.is_empty()) else {
            out.push_str(" (empty)\n");
            continue;
        };
        out.push_str(&format!(" ({rows} rows, {cols} columns)\nrow"));
        for c in 0..cols as u32 {
            out.push('\t');
            out.push_str(&column(c0 + c));
        }
        out.push('\n');
        for (i, row) in range.rows().enumerate() {
            let Some(last) = row
                .iter()
                .rposition(|d| !matches!(d, calamine::Data::Empty))
            else {
                continue;
            };
            out.push_str(&(r0 as usize + i + 1).to_string());
            for d in &row[..=last] {
                out.push('\t');
                out.push_str(&cell(d));
            }
            out.push('\n');
            if out.len() > budget {
                out.push_str(&format!("({} more rows not read)\n", rows - i - 1));
                break;
            }
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------- RTF

/// Control words whose group is not text: tables of fonts and colours,
/// pictures, field codes, headers, footnotes and the like.
const RTF_SKIP: &[&[u8]] = &[
    b"fonttbl",
    b"colortbl",
    b"stylesheet",
    b"info",
    b"pict",
    b"object",
    b"themedata",
    b"colorschememapping",
    b"datastore",
    b"latentstyles",
    b"listtable",
    b"listoverridetable",
    b"rsidtbl",
    b"generator",
    b"xmlnstbl",
    b"mmathPr",
    b"fldinst",
    b"filetbl",
    b"revtbl",
    b"pgdsctbl",
    b"header",
    b"headerl",
    b"headerr",
    b"headerf",
    b"footer",
    b"footerl",
    b"footerr",
    b"footerf",
    b"footnote",
    b"annotation",
    b"shpinst",
    b"nonshppict",
    b"bkmkstart",
    b"bkmkend",
    b"xe",
    b"tc",
];

/// Text built from bytes in a code page and characters given outright.
struct Decoded {
    out: String,
    bytes: Vec<u8>,
    enc: &'static Encoding,
}

impl Decoded {
    fn flush(&mut self) {
        if !self.bytes.is_empty() {
            self.out
                .push_str(&self.enc.decode_without_bom_handling(&self.bytes).0);
            self.bytes.clear();
        }
    }
    fn ch(&mut self, c: char) {
        self.flush();
        self.out.push(c);
    }
}

/// The words of a Rich Text Format file.
pub(crate) fn rtf(bytes: &[u8]) -> Result<String, String> {
    if !bytes.starts_with(b"{\\rtf") {
        return Err("That doesn't look like an RTF file.".into());
    }
    #[derive(Clone, Copy)]
    struct Group {
        skip: bool,
        uc: usize,
    }
    let mut groups = vec![Group { skip: false, uc: 1 }];
    let mut text = Decoded {
        out: String::new(),
        bytes: Vec::new(),
        enc: WINDOWS_1252,
    };
    let mut fallback = 0usize; // characters still to drop after `\uN`
    let mut high: Option<u16> = None; // first half of a surrogate pair
    let b = bytes;
    let mut i = 0;
    while i < b.len() {
        let top = *groups.last().unwrap_or(&Group { skip: false, uc: 1 });
        match b[i] {
            b'{' => {
                groups.push(top);
                i += 1;
            }
            b'}' => {
                if groups.len() > 1 {
                    groups.pop();
                }
                fallback = 0;
                i += 1;
            }
            b'\r' | b'\n' => i += 1,
            b'\\' => {
                i += 1;
                let Some(&n) = b.get(i) else { break };
                if n.is_ascii_alphabetic() {
                    let start = i;
                    while i < b.len() && b[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    let word = &b[start..i];
                    let p = i;
                    if b.get(i) == Some(&b'-') {
                        i += 1;
                    }
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                    let param: Option<i32> = std::str::from_utf8(&b[p..i])
                        .ok()
                        .and_then(|s| s.parse().ok());
                    if param.is_none() {
                        i = p;
                    }
                    if b.get(i) == Some(&b' ') {
                        i += 1;
                    }
                    if fallback > 0 {
                        fallback -= 1;
                        continue;
                    }
                    let g = groups.last_mut().expect("never empty");
                    if RTF_SKIP.contains(&word) {
                        g.skip = true;
                    }
                    if g.skip {
                        continue;
                    }
                    match word {
                        b"par" | b"line" | b"sect" | b"page" | b"row" => text.ch('\n'),
                        b"tab" | b"cell" => text.ch('\t'),
                        b"emdash" => text.ch('\u{2014}'),
                        b"endash" => text.ch('\u{2013}'),
                        b"bullet" => text.ch('\u{2022}'),
                        b"lquote" => text.ch('\u{2018}'),
                        b"rquote" => text.ch('\u{2019}'),
                        b"ldblquote" => text.ch('\u{201c}'),
                        b"rdblquote" => text.ch('\u{201d}'),
                        b"emspace" | b"enspace" | b"qmspace" => text.ch(' '),
                        b"uc" => g.uc = param.unwrap_or(1).clamp(0, 8) as usize,
                        b"ansicpg" => {
                            text.flush();
                            text.enc = param
                                .and_then(|p| u16::try_from(p).ok())
                                .and_then(codepage::to_encoding)
                                .unwrap_or(WINDOWS_1252);
                        }
                        b"u" => {
                            if let Some(p) = param {
                                let unit = if p < 0 { p + 65536 } else { p } as u16;
                                match (high.take(), unit) {
                                    (None, 0xD800..=0xDBFF) => high = Some(unit),
                                    (Some(h), 0xDC00..=0xDFFF) => {
                                        text.flush();
                                        text.out.push_str(&String::from_utf16_lossy(&[h, unit]));
                                    }
                                    (_, u) => {
                                        text.flush();
                                        text.out.push_str(&String::from_utf16_lossy(&[u]));
                                    }
                                }
                                fallback = g.uc;
                            }
                        }
                        _ => {}
                    }
                } else {
                    i += 1;
                    let byte = match n {
                        b'\'' => {
                            let hex = b.get(i..i + 2).and_then(|h| std::str::from_utf8(h).ok());
                            i += 2;
                            hex.and_then(|h| u8::from_str_radix(h, 16).ok())
                        }
                        b'\\' | b'{' | b'}' => Some(n),
                        _ => None,
                    };
                    if fallback > 0 {
                        fallback -= 1;
                        continue;
                    }
                    let g = groups.last_mut().expect("never empty");
                    if n == b'*' {
                        g.skip = true;
                    }
                    if g.skip {
                        continue;
                    }
                    match (n, byte) {
                        (_, Some(byte)) => text.bytes.push(byte),
                        (b'~', _) => text.ch('\u{a0}'),
                        (b'_', _) => text.ch('-'),
                        (b'\n' | b'\r', _) => text.ch('\n'),
                        _ => {}
                    }
                }
            }
            c => {
                i += 1;
                if fallback > 0 {
                    fallback -= 1;
                } else if !top.skip {
                    text.bytes.push(c);
                }
            }
        }
    }
    text.flush();
    Ok(text.out)
}

// --------------------------------------------------------- old Word (.doc)

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn cfb_stream(c: &mut cfb::CompoundFile<Cursor<&[u8]>>, path: &str) -> Option<Vec<u8>> {
    let s = c.open_stream(path).ok()?;
    let mut buf = Vec::new();
    s.take(MAX_PART).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// The words of a Word 97-2003 document (.doc). Word sometimes saves RTF
/// with a .doc name; that is read as RTF.
pub(crate) fn doc(bytes: &[u8]) -> Result<String, String> {
    if bytes.starts_with(b"{\\rtf") {
        return rtf(bytes);
    }
    let bad = || {
        "I can't read that old Word document. Saving it as .docx in Word and dropping that would work."
            .to_string()
    };
    let mut c = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| bad())?;
    let wd = cfb_stream(&mut c, "/WordDocument").ok_or_else(bad)?;
    if u16_at(&wd, 0) != Some(0xA5EC) {
        return Err(bad());
    }
    let flags = u16_at(&wd, 0x0A).ok_or_else(bad)?;
    if flags & 0x0100 != 0 {
        return Err("That Word document is locked with a password, so I can't read it.".into());
    }
    let table = if flags & 0x0200 != 0 {
        "/1Table"
    } else {
        "/0Table"
    };
    let table = cfb_stream(&mut c, table).ok_or_else(bad)?;
    let units = doc_units(&wd, &table).ok_or_else(bad)?;
    Ok(word_marks(&String::from_utf16_lossy(&units)))
}

/// The main text of a .doc as UTF-16, put together from its pieces
/// (the piece table in the table stream says where each run of text is in
/// the WordDocument stream, and whether it is one byte a character).
fn doc_units(wd: &[u8], table: &[u8]) -> Option<Vec<u16>> {
    let ccp_text = u32_at(wd, 0x4C)? as usize;
    let fc_clx = u32_at(wd, 0x1A2)? as usize;
    let lcb_clx = u32_at(wd, 0x1A6)? as usize;
    let clx = table.get(fc_clx..fc_clx.checked_add(lcb_clx)?)?;
    let mut k = 0;
    while clx.get(k) == Some(&1) {
        k += 3 + u16_at(clx, k + 1)? as usize;
    }
    if clx.get(k) != Some(&2) {
        return None;
    }
    let lcb = u32_at(clx, k + 1)? as usize;
    let plc = clx.get(k + 5..(k + 5).checked_add(lcb)?)?;
    if lcb < 4 || !(lcb - 4).is_multiple_of(12) {
        return None;
    }
    let n = (lcb - 4) / 12;
    let mut units: Vec<u16> = Vec::new();
    for p in 0..n {
        let cp0 = u32_at(plc, 4 * p)? as usize;
        let cp1 = u32_at(plc, 4 * (p + 1))? as usize;
        if cp0 >= ccp_text || units.len() > MAX_PART as usize / 2 {
            break;
        }
        let len = cp1.min(ccp_text).saturating_sub(cp0);
        let fc = u32_at(plc, 4 * (n + 1) + 8 * p + 2)?;
        if fc & 0x4000_0000 != 0 {
            let at = ((fc & 0x3FFF_FFFF) / 2) as usize;
            let raw = wd.get(at..at.checked_add(len)?)?;
            units.extend(
                WINDOWS_1252
                    .decode_without_bom_handling(raw)
                    .0
                    .encode_utf16(),
            );
        } else {
            let at = fc as usize;
            let raw = wd.get(at..at.checked_add(len.checked_mul(2)?)?)?;
            units.extend(
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c)),
            );
        }
    }
    Some(units)
}

/// Word's own marks in its text made plain: paragraph and cell ends,
/// fields shown as their result rather than their code, anchors of
/// pictures and footnotes dropped.
fn word_marks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut fields: Vec<bool> = Vec::new(); // per open field: still in its code
    let mut after_cell = false;
    for ch in s.chars() {
        let cell = ch == '\u{07}';
        match ch {
            '\u{13}' => fields.push(true),
            '\u{14}' => {
                if let Some(f) = fields.last_mut() {
                    *f = false;
                }
            }
            '\u{15}' => {
                fields.pop();
            }
            _ if fields.iter().any(|f| *f) => {}
            '\r' | '\u{0b}' | '\u{0c}' => out.push('\n'),
            // A cell ends with a mark; a row ends with one more.
            '\u{07}' if after_cell => {
                out.pop();
                out.push('\n');
            }
            '\u{07}' => out.push('\t'),
            '\u{1e}' => out.push('-'),
            '\u{00}'..='\u{08}' | '\u{1f}' => {}
            c => out.push(c),
        }
        after_cell = cell && !after_cell;
    }
    out
}

// ------------------------------------------------------------------- email

/// `secs` since 1970 as a UTC date and time.
fn utc(secs: i64) -> String {
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Days to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3600,
        rem % 3600 / 60
    )
}

/// The headers that matter, then the body: plain text when there is some,
/// else the HTML's words. Attachments are named, not opened.
fn email_out(heads: &[(&str, String)], files: &[String], body: &str) -> String {
    let mut out = String::new();
    for (label, v) in heads {
        if !v.trim().is_empty() {
            out.push_str(&format!("{label}: {}\n", v.trim()));
        }
    }
    if !files.is_empty() {
        out.push_str(&format!("Attachments (not opened): {}\n", files.join(", ")));
    }
    out.push('\n');
    out.push_str(body);
    out
}

/// A message saved as a file (.eml), or a web page saved as one (.mht).
pub(crate) fn eml(bytes: &[u8]) -> Result<String, String> {
    let (head, body) = split_head(bytes);
    let headers = parse_headers(head);
    if headers.is_empty() {
        return Err("That doesn't look like an email.".into());
    }
    let mut found = Found::default();
    mime_walk(&headers, body, &mut found, 0);
    let text = match (found.text, found.html) {
        (Some(t), _) => t,
        (None, Some(h)) => crate::web::page_text(&h),
        _ => String::new(),
    };
    let heads: Vec<(&str, String)> = [
        ("Subject", "subject"),
        ("From", "from"),
        ("To", "to"),
        ("Cc", "cc"),
        ("Date", "date"),
    ]
    .into_iter()
    .filter_map(|(label, key)| Some((label, words(header(&headers, key)?))))
    .collect();
    Ok(email_out(&heads, &found.files, &text))
}

#[derive(Default)]
struct Found {
    text: Option<String>,
    html: Option<String>,
    files: Vec<String>,
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    hay.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|i| i + from)
}

/// A message's (or part's) headers and body, split at the first blank line.
fn split_head(b: &[u8]) -> (&[u8], &[u8]) {
    let crlf = find(b, b"\r\n\r\n", 0).map(|i| (i, i + 4));
    let lf = find(b, b"\n\n", 0).map(|i| (i, i + 2));
    match (crlf, lf) {
        (Some(c), Some(l)) if l.0 < c.0 => (&b[..l.0], &b[l.1..]),
        (Some(c), _) => (&b[..c.0], &b[c.1..]),
        (None, Some(l)) => (&b[..l.0], &b[l.1..]),
        (None, None) => (b, &[]),
    }
}

/// Headers as (lower-case name, value), folded lines joined.
fn parse_headers(head: &[u8]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in String::from_utf8_lossy(head).lines() {
        if line.starts_with([' ', '\t']) {
            if let Some((_, v)) = out.last_mut() {
                v.push(' ');
                v.push_str(line.trim());
            }
        } else if let Some((k, v)) = line.split_once(':') {
            if !k.is_empty() && !k.contains(' ') {
                out.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
            }
        }
    }
    out
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// A parameter of a header such as `Content-Type: text/plain; charset=x`,
/// including the `name*=utf-8''...` form.
fn param(value: &str, name: &str) -> Option<String> {
    for p in value.split(';').skip(1) {
        let Some((k, v)) = p.split_once('=') else {
            continue;
        };
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().trim_matches('"');
        if k == name {
            return Some(words(v));
        }
        if k == format!("{name}*") {
            let (charset, text) = v.split_once("''").unwrap_or(("utf-8", v));
            let raw: Vec<u8> = percent_encoding::percent_decode_str(text).collect();
            return Some(in_charset(charset, &raw));
        }
    }
    None
}

fn in_charset(charset: &str, b: &[u8]) -> String {
    Encoding::for_label(charset.trim().as_bytes())
        .unwrap_or(UTF_8)
        .decode(b)
        .0
        .into_owned()
}

/// A header with its `=?charset?B?...?=` words decoded.
fn words(v: &str) -> String {
    let mut out = String::new();
    let mut rest = v;
    let mut last_encoded = false;
    while let Some(i) = rest.find("=?") {
        let decoded = (|| {
            let w = &rest[i + 2..];
            let (charset, w) = w.split_once('?')?;
            let (enc, w) = w.split_once('?')?;
            let end = w.find("?=")?;
            let data = &w[..end];
            let bytes = match enc.to_ascii_uppercase().as_str() {
                "B" => b64(data.as_bytes())?,
                "Q" => quoted(&data.replace('_', " ").into_bytes(), false),
                _ => return None,
            };
            let used = i + 2 + charset.len() + enc.len() + 2 + end + 2;
            Some((in_charset(charset, &bytes), used))
        })();
        match decoded {
            Some((text, used)) => {
                let gap = &rest[..i];
                if !(last_encoded && gap.trim().is_empty()) {
                    out.push_str(gap);
                }
                out.push_str(&text);
                rest = &rest[used..];
                last_encoded = true;
            }
            None => {
                out.push_str(&rest[..i + 2]);
                rest = &rest[i + 2..];
                last_encoded = false;
            }
        }
    }
    out.push_str(rest);
    out
}

fn b64(data: &[u8]) -> Option<Vec<u8>> {
    use base64::engine::{general_purpose, DecodePaddingMode, Engine, GeneralPurpose};
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        general_purpose::PAD.with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let clean: Vec<u8> = data
        .iter()
        .copied()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    LENIENT.decode(clean).ok()
}

/// Quoted-printable; `soft` lines (`=` at the end) are joined.
fn quoted(data: &[u8], soft: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut i = 0;
    while i < data.len() {
        if data[i] == b'=' {
            let hex = data
                .get(i + 1..i + 3)
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            if let Some(b) = hex {
                out.push(b);
                i += 3;
                continue;
            }
            if soft && data.get(i + 1) == Some(&b'\n') {
                i += 2;
                continue;
            }
            if soft && data.get(i + 1..i + 3) == Some(b"\r\n") {
                i += 3;
                continue;
            }
        }
        out.push(data[i]);
        i += 1;
    }
    out
}

fn mime_walk(headers: &[(String, String)], body: &[u8], found: &mut Found, depth: usize) {
    if depth > 8 {
        return;
    }
    let ctype = header(headers, "content-type").unwrap_or("text/plain");
    let mime = ctype
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime.starts_with("multipart/") {
        let Some(boundary) = param(ctype, "boundary") else {
            return;
        };
        let delim = format!("--{boundary}").into_bytes();
        let mut at = find(body, &delim, 0);
        while let Some(start) = at {
            let after = start + delim.len();
            if body.get(after..after + 2) == Some(b"--") {
                break;
            }
            let line_end = find(body, b"\n", after).map_or(body.len(), |i| i + 1);
            let next = find(body, &delim, line_end);
            let part = &body[line_end.min(body.len())..next.unwrap_or(body.len())];
            let (h, b) = split_head(part);
            mime_walk(&parse_headers(h), b, found, depth + 1);
            at = next;
        }
        return;
    }
    let disposition = header(headers, "content-disposition").unwrap_or("");
    let name = param(disposition, "filename").or_else(|| param(ctype, "name"));
    let attached = disposition
        .trim_start()
        .to_ascii_lowercase()
        .starts_with("attachment")
        || (name.is_some() && !mime.starts_with("text/"))
        || mime == "message/rfc822";
    if attached {
        found.files.push(name.unwrap_or(mime));
        return;
    }
    let data = match header(headers, "content-transfer-encoding")
        .map(|e| e.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("base64") => b64(body).unwrap_or_default(),
        Some("quoted-printable") => quoted(body, true),
        _ => body.to_vec(),
    };
    let text = || in_charset(&param(ctype, "charset").unwrap_or_default(), &data);
    if mime == "text/plain" && found.text.is_none() {
        found.text = Some(text());
    } else if mime == "text/html" && found.html.is_none() {
        found.html = Some(text());
    }
}

/// A message saved from Outlook (.msg): a compound file with one stream per
/// property.
pub(crate) fn msg(bytes: &[u8]) -> Result<String, String> {
    let bad = || "I can't read that Outlook message.".to_string();
    let mut c = cfb::CompoundFile::open(Cursor::new(bytes)).map_err(|_| bad())?;
    let prop = |c: &mut cfb::CompoundFile<Cursor<&[u8]>>, dir: &str, id: &str| {
        if let Some(b) = cfb_stream(c, &format!("{dir}/__substg1.0_{id}001F")) {
            let units: Vec<u16> = b
                .as_chunks::<2>()
                .0
                .iter()
                .map(|u| u16::from_le_bytes(*u))
                .collect();
            return Some(
                String::from_utf16_lossy(&units)
                    .trim_end_matches('\0')
                    .to_string(),
            );
        }
        cfb_stream(c, &format!("{dir}/__substg1.0_{id}001E")).map(|b| {
            WINDOWS_1252
                .decode_without_bom_handling(&b)
                .0
                .trim_end_matches('\0')
                .to_string()
        })
    };
    let subject = prop(&mut c, "", "0037");
    let name = prop(&mut c, "", "0C1A");
    let address = prop(&mut c, "", "5D01").or_else(|| prop(&mut c, "", "0C1F"));
    if subject.is_none() && name.is_none() && address.is_none() {
        return Err(bad());
    }
    let from = match (name, address.filter(|a| a.contains('@'))) {
        (Some(n), Some(a)) if n != a => format!("{n} <{a}>"),
        (n, a) => n.or(a).unwrap_or_default(),
    };
    // The sent time sits in the property table: 16-byte entries after a
    // 32-byte header, a FILETIME for tag 0x00390040.
    let date = cfb_stream(&mut c, "/__properties_version1.0").and_then(|p| {
        p.get(32..)?
            .as_chunks::<16>()
            .0
            .iter()
            .find(|e| u32_at(&e[..], 0) == Some(0x0039_0040))
            .and_then(|e| Some(u64::from_le_bytes(e[8..16].try_into().ok()?)))
            .map(|ft| utc((ft / 10_000_000) as i64 - 11_644_473_600))
    });
    let body = match prop(&mut c, "", "1000") {
        Some(b) if !b.trim().is_empty() => b,
        _ => cfb_stream(&mut c, "/__substg1.0_10130102")
            .map(|h| crate::web::page_text(&String::from_utf8_lossy(&h)))
            .unwrap_or_default(),
    };
    let storages: Vec<String> = c
        .read_root_storage()
        .filter(|e| e.is_storage() && e.name().starts_with("__attach_version1.0_"))
        .map(|e| e.path().to_string_lossy().replace('\\', "/"))
        .collect();
    let files: Vec<String> = storages
        .iter()
        .filter_map(|s| prop(&mut c, s, "3707").or_else(|| prop(&mut c, s, "3704")))
        .collect();
    let heads = [
        ("Subject", subject.unwrap_or_default()),
        ("From", from),
        ("To", prop(&mut c, "", "0E04").unwrap_or_default()),
        ("Cc", prop(&mut c, "", "0E03").unwrap_or_default()),
        ("Date", date.unwrap_or_default()),
    ];
    Ok(email_out(&heads, &files, &body))
}

// ---------------------------------------------------- ebooks and notebooks

/// The chapters of an EPUB ebook in reading order.
pub(crate) fn epub(bytes: &[u8], budget: usize) -> Result<String, String> {
    let bad = || "I can't read that ebook.".to_string();
    let mut z = open_zip(bytes).ok_or_else(bad)?;
    if let Some(enc) = zip_part(&mut z, "META-INF/encryption.xml") {
        if start_tags(&enc, "enc:CipherReference")
            .into_iter()
            .chain(start_tags(&enc, "CipherReference"))
            .filter_map(|t| attr(t, "URI"))
            .any(|u| u.contains("htm"))
        {
            return Err("That ebook is copy-protected, so I can't read it.".into());
        }
    }
    let container = zip_part(&mut z, "META-INF/container.xml").ok_or_else(bad)?;
    let opf_path = start_tags(&container, "rootfile")
        .first()
        .and_then(|t| attr(t, "full-path"))
        .ok_or_else(bad)?;
    let opf = zip_part(&mut z, &opf_path).ok_or_else(bad)?;
    let dir = opf_path.rsplit_once('/').map_or("", |(d, _)| d);
    let items: Vec<(String, String)> = start_tags(&opf, "item")
        .into_iter()
        .chain(start_tags(&opf, "opf:item"))
        .filter_map(|t| Some((attr(t, "id")?, attr(t, "href")?)))
        .collect();
    let mut chapters: Vec<String> = start_tags(&opf, "itemref")
        .into_iter()
        .chain(start_tags(&opf, "opf:itemref"))
        .filter_map(|t| attr(t, "idref"))
        .filter_map(|id| items.iter().find(|(i, _)| *i == id))
        .map(|(_, href)| resolve(dir, href))
        .collect();
    if chapters.is_empty() {
        chapters = z
            .file_names()
            .filter_map(|n| n.ok().map(|n| n.into_owned()))
            .filter(|n| n.ends_with(".xhtml") || n.ends_with(".html") || n.ends_with(".htm"))
            .collect();
        chapters.sort();
    }
    let mut out = String::new();
    if let Some(title) = element_text(&opf, "dc:title") {
        out.push_str(&format!("# {title}\n"));
    }
    for (k, path) in chapters.iter().enumerate() {
        if out.len() > budget {
            out.push_str(&format!(
                "\n\n({} more chapters not read)",
                chapters.len() - k
            ));
            break;
        }
        if let Some(html) = zip_part(&mut z, path) {
            out.push_str("\n\n");
            out.push_str(&crate::web::page_text(&html));
        }
    }
    Ok(out)
}

/// A Jupyter notebook's cells, with the text its code printed (pictures and
/// other outputs left out).
pub(crate) fn notebook(bytes: &[u8]) -> Result<String, String> {
    let bad = || "I can't read that notebook.".to_string();
    let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    let cells = v["cells"].as_array().ok_or_else(bad)?;
    let joined = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().filter_map(|s| s.as_str()).collect(),
        _ => String::new(),
    };
    let lang = v["metadata"]["kernelspec"]["language"]
        .as_str()
        .or(v["metadata"]["language_info"]["name"].as_str())
        .unwrap_or("code");
    let mut out = String::new();
    let mut n = 0;
    for c in cells {
        let src = joined(&c["source"]);
        if c["cell_type"] != "code" {
            out.push_str(&format!("{}\n\n", src.trim_end()));
            continue;
        }
        n += 1;
        out.push_str(&format!("--- {lang} cell {n} ---\n{}\n", src.trim_end()));
        let mut printed = String::new();
        for o in c["outputs"].as_array().into_iter().flatten() {
            match o["output_type"].as_str() {
                Some("stream") => printed.push_str(&joined(&o["text"])),
                Some("execute_result" | "display_data") => {
                    printed.push_str(&joined(&o["data"]["text/plain"]));
                    printed.push('\n');
                }
                Some("error") => printed.push_str(&format!(
                    "{}: {}\n",
                    o["ename"].as_str().unwrap_or("Error"),
                    o["evalue"].as_str().unwrap_or("")
                )),
                _ => {}
            }
        }
        let printed = printed.trim_end();
        if !printed.is_empty() {
            let short: String = printed.chars().take(1500).collect();
            let more = if short.len() < printed.len() {
                "\n(...)"
            } else {
                ""
            };
            out.push_str(&format!("--- output ---\n{short}{more}\n"));
        }
        out.push('\n');
    }
    Ok(out)
}

/// What a zip holds: names and sizes, read from its table of contents
/// without unpacking anything.
pub(crate) fn zip_list(bytes: &[u8]) -> Result<String, String> {
    let mut z = open_zip(bytes).ok_or_else(|| "I can't open that zip file.".to_string())?;
    let (mut files, mut total, mut lines) = (0usize, 0u64, Vec::new());
    for i in 0..z.len() {
        let Ok(f) = z.by_index_raw(i) else { continue };
        if f.is_dir() {
            continue;
        }
        files += 1;
        total = total.saturating_add(f.size());
        if lines.len() < ZIP_SHOWN {
            let locked = if f.encrypted() { ", locked" } else { "" };
            let name = f.name().map(|n| n.into_owned()).unwrap_or_default();
            lines.push(format!("{name}  ({}{locked})", size(f.size())));
        }
    }
    let mut out = format!(
        "A zip file holding {files} files, {} unpacked. This is its list of contents; nothing in it was opened.\n\n{}",
        size(total),
        lines.join("\n")
    );
    if files > lines.len() {
        out.push_str(&format!("\n({} more not listed)", files - lines.len()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A zip in memory holding `parts`.
    fn zip_of(parts: &[(&str, &str)]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in parts {
            z.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn entities_and_stray_ampersands() {
        assert_eq!(
            unescape("a &lt;b&gt; &quot;c&apos; &#65; & d &bogus; e"),
            "a <b> \"c' A & d &bogus; e"
        );
    }

    #[test]
    fn attributes_and_paths() {
        let t = r#"Id="rId2" Type="x/notesSlide" Target='../notesSlides/notesSlide1.xml'"#;
        assert_eq!(attr(t, "Id").as_deref(), Some("rId2"));
        assert_eq!(
            attr(t, "Target").as_deref(),
            Some("../notesSlides/notesSlide1.xml")
        );
        assert_eq!(attr(t, "Type").as_deref(), Some("x/notesSlide"));
        assert_eq!(attr("rId=\"a\" Id=\"b\"", "Id").as_deref(), Some("b"));
        assert_eq!(attr(t, "Mode"), None);
        assert_eq!(
            resolve("ppt/slides", "../notesSlides/n1.xml"),
            "ppt/notesSlides/n1.xml"
        );
        assert_eq!(
            resolve("OEBPS", "Text/Chapter%201.xhtml#p3"),
            "OEBPS/Text/Chapter 1.xhtml"
        );
        assert_eq!(resolve("a/b", "/c.xml"), "c.xml");
        assert_eq!(column(0), "A");
        assert_eq!(column(25), "Z");
        assert_eq!(column(26), "AA");
        assert_eq!(column(27 * 26), "AAA");
    }

    #[test]
    fn word_leaves_out_tab_stops_and_old_copies() {
        let xml = r#"<w:p><w:pPr><w:tabs><w:tab w:val="left" w:pos="720"/></w:tabs></w:pPr><w:r><w:t>Box:</w:t></w:r><mc:AlternateContent><mc:Choice><w:t>in box</w:t></mc:Choice><mc:Fallback><w:t>in box</w:t></mc:Fallback></mc:AlternateContent><w:r><w:tab/><w:t>end</w:t></w:r></w:p>"#;
        assert_eq!(ooxml_text(xml, &WORD), "Box:in box\tend\n");
    }

    #[test]
    fn slides_in_shown_order_with_notes() {
        let slide = |t: &str, show: &str| {
            format!(
                r#"<p:sld {show}><p:cSld><a:p><a:r><a:t>{t}</a:t></a:r></a:p><a:p><a:r><a:t>second line</a:t></a:r></a:p></p:cSld></p:sld>"#
            )
        };
        let s1 = slide("Intro", "");
        let s2 = slide("Costs", r#"show="0""#);
        let b = zip_of(&[
            (
                "ppt/presentation.xml",
                r#"<p:presentation><p:sldIdLst><p:sldId id="257" r:id="rId3"/><p:sldId id="256" r:id="rId2"/></p:sldIdLst></p:presentation>"#,
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                r#"<Relationships><Relationship Id="rId2" Target="slides/slide1.xml"/><Relationship Id="rId3" Target="slides/slide2.xml"/></Relationships>"#,
            ),
            ("ppt/slides/slide1.xml", &s1),
            ("ppt/slides/slide2.xml", &s2),
            (
                "ppt/slides/_rels/slide2.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Type="http://x/notesSlide" Target="../notesSlides/notesSlide7.xml"/></Relationships>"#,
            ),
            (
                "ppt/notesSlides/notesSlide7.xml",
                r#"<p:notes><a:p><a:r><a:t>Say the price twice.</a:t></a:r></a:p><a:p><a:fld type="slidenum"><a:t>2</a:t></a:fld></a:p></p:notes>"#,
            ),
        ]);
        let t = pptx(&b, 10_000).unwrap();
        assert_eq!(
            t.trim(),
            "## Slide 1 (hidden)\nCosts\nsecond line\n\nSpeaker notes: Say the price twice.\n\n## Slide 2\nIntro\nsecond line"
        );
        assert!(pptx(&b, 10).unwrap().contains("(1 more slides not read)"));
        assert!(pptx(b"nope", 10).is_err());
    }

    #[test]
    fn opendocument_text_tables_and_slides() {
        let xml = r#"<office:document-content><office:automatic-styles><style:style style:name="P1"/></office:automatic-styles><office:body><office:text>
  <text:h text:outline-level="1">Service   notes</text:h>
  <text:p>Gap<text:s text:c="3"/>here<text:tab/>tab<text:line-break/>next <text:span>line</text:span><office:annotation><dc:creator>A</dc:creator><text:p>a comment</text:p></office:annotation></text:p>
  <table:table><table:table-row><table:table-cell><text:p>Part</text:p></table:table-cell><table:table-cell><text:p>Qty</text:p></table:table-cell></table:table-row><table:table-row><table:table-cell><text:p>Bolt</text:p></table:table-cell><table:table-cell><text:p>4</text:p></table:table-cell></table:table-row></table:table>
  <draw:page><draw:frame><draw:text-box><text:p>Slide words</text:p></draw:text-box></draw:frame><presentation:notes><draw:frame><draw:text-box><text:p>A note</text:p></draw:text-box></draw:frame></presentation:notes></draw:page>
</office:text></office:body></office:document-content>"#;
        let t = odf_text(xml);
        assert!(
            t.starts_with("Service notes\nGap   here\ttab\nnext line\n"),
            "{t:?}"
        );
        assert!(t.contains("Part \tQty \t\nBolt \t4 \t\n"), "{t:?}");
        assert!(
            t.contains("## Slide 1\nSlide words\n\nSpeaker notes: A note\n"),
            "{t:?}"
        );
        assert!(!t.contains("comment"));
        let b = zip_of(&[("content.xml", xml)]);
        assert_eq!(odf(&b).unwrap(), t);
    }

    #[test]
    fn rtf_text_without_the_markup() {
        let r = br"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0 Arial;}}{\colortbl;\red0\green0\blue0;}{\*\generator Riched20;}{\info{\title Secret title}}
\pard\f0\fs20 Caf\'e9 \b bold\b0\par
Line\tab two\line three \{braces\}\par
\uc1\u8364?5 and \u-10179?\u-8704? done{\field{\*\fldinst HYPERLINK x}{\fldrslt link text}}\par
{\pict\pngblip 89504e47}}";
        assert_eq!(
            rtf(r).unwrap(),
            "Caf\u{e9} bold\nLine\ttwo\nthree {braces}\n\u{20ac}5 and \u{1f600} donelink text\n"
        );
        assert!(rtf(b"hello").is_err());
    }

    /// A Word 97 file: the text in two pieces, one a byte a character and
    /// one UTF-16, with a field and a table row in it.
    fn tiny_doc(encrypted: bool) -> Vec<u8> {
        let one = "Hello \u{13} HYPERLINK \"x\" \u{14}World\u{15}\r";
        let two = "\u{20ac}9\u{07}ok\u{07}\u{07}end\r";
        let (n1, n2) = (one.chars().count(), two.chars().count());
        let mut wd = vec![0u8; 0x600];
        wd[0..2].copy_from_slice(&0xA5ECu16.to_le_bytes());
        let flags: u16 = 0x0200 | if encrypted { 0x0100 } else { 0 };
        wd[0x0A..0x0C].copy_from_slice(&flags.to_le_bytes());
        wd[0x4C..0x50].copy_from_slice(&((n1 + n2) as u32).to_le_bytes());
        let lcb_clx = 1 + 4 + 4 * 3 + 8 * 2;
        wd[0x1A2..0x1A6].copy_from_slice(&0u32.to_le_bytes());
        wd[0x1A6..0x1AA].copy_from_slice(&(lcb_clx as u32).to_le_bytes());
        let one_bytes: Vec<u8> = one.chars().map(|c| c as u8).collect();
        wd[0x400..0x400 + n1].copy_from_slice(&one_bytes);
        let two_units: Vec<u8> = two.encode_utf16().flat_map(u16::to_le_bytes).collect();
        wd[0x500..0x500 + two_units.len()].copy_from_slice(&two_units);
        let mut clx = vec![2u8];
        clx.extend_from_slice(&((4 * 3 + 8 * 2) as u32).to_le_bytes());
        for cp in [0, n1, n1 + n2] {
            clx.extend_from_slice(&(cp as u32).to_le_bytes());
        }
        for fc in [(0x400u32 * 2) | 0x4000_0000, 0x500] {
            clx.extend_from_slice(&[0, 0]);
            clx.extend_from_slice(&fc.to_le_bytes());
            clx.extend_from_slice(&[0, 0]);
        }
        let mut c = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        c.create_stream("/WordDocument")
            .unwrap()
            .write_all(&wd)
            .unwrap();
        c.create_stream("/1Table").unwrap().write_all(&clx).unwrap();
        c.flush().unwrap();
        c.into_inner().into_inner()
    }

    #[test]
    fn old_word_documents() {
        assert_eq!(
            doc(&tiny_doc(false)).unwrap(),
            "Hello World\n\u{20ac}9\tok\nend\n"
        );
        assert!(doc(&tiny_doc(true)).unwrap_err().contains("password"));
        assert!(doc(b"not a doc").unwrap_err().contains(".docx"));
        assert_eq!(doc(br"{\rtf1 Hi\par}").unwrap(), "Hi\n");
    }

    #[test]
    fn emails_with_parts_and_encodings() {
        let mail = "From: =?UTF-8?B?Sm/Dq2w=?= <joel@example.com>\r\nTo: shop@example.com\r\nSubject: =?iso-8859-1?Q?Caf=E9?= =?utf-8?Q?_order?=\r\n long line\r\nDate: Tue, 15 Dec 2026 10:00:00 +0000\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\npreamble\r\n--outer\r\nContent-Type: multipart/alternative; boundary=inner\r\n\r\n--inner\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nThe part is =E2=82=AC40, soft=\r\nbreak.\r\n--inner\r\nContent-Type: text/html\r\n\r\n<p>html copy</p>\r\n--inner--\r\n--outer\r\nContent-Type: application/pdf; name=\"quote.pdf\"\r\nContent-Disposition: attachment; filename*=utf-8''r%C3%A9sum%C3%A9.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nJVBERi0=\r\n--outer--\r\n";
        let t = eml(mail.as_bytes()).unwrap();
        assert_eq!(
            t,
            "Subject: Caf\u{e9} order long line\nFrom: Jo\u{eb}l <joel@example.com>\nTo: shop@example.com\nDate: Tue, 15 Dec 2026 10:00:00 +0000\nAttachments (not opened): r\u{e9}sum\u{e9}.pdf\n\nThe part is \u{20ac}40, softbreak.\r\n"
        );
        let html_only = "Subject: x\nContent-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: base64\n\nPHA+SGk8L3A+\n";
        assert!(eml(html_only.as_bytes()).unwrap().ends_with("\n\nHi"));
        assert!(eml(b"no headers here").is_err());
    }

    fn msg_stream(c: &mut cfb::CompoundFile<Cursor<Vec<u8>>>, path: &str, text: &str) {
        let b: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        c.create_stream(path).unwrap().write_all(&b).unwrap();
    }

    #[test]
    fn outlook_messages() {
        let mut c = cfb::CompoundFile::create(Cursor::new(Vec::new())).unwrap();
        msg_stream(&mut c, "/__substg1.0_0037001F", "Parts list");
        msg_stream(&mut c, "/__substg1.0_0C1A001F", "Sam Shop");
        msg_stream(&mut c, "/__substg1.0_5D01001F", "sam@example.com");
        msg_stream(&mut c, "/__substg1.0_0E04001F", "Me");
        msg_stream(&mut c, "/__substg1.0_1000001F", "Two gaskets, please.\0");
        let mut props = vec![0u8; 32];
        props.extend_from_slice(&0x0039_0040u32.to_le_bytes());
        props.extend_from_slice(&[0; 4]);
        // 2026-12-15 10:30 UTC as a FILETIME.
        let ft = (1_797_330_600u64 + 11_644_473_600) * 10_000_000;
        props.extend_from_slice(&ft.to_le_bytes());
        c.create_stream("/__properties_version1.0")
            .unwrap()
            .write_all(&props)
            .unwrap();
        c.create_storage("/__attach_version1.0_#00000000").unwrap();
        msg_stream(
            &mut c,
            "/__attach_version1.0_#00000000/__substg1.0_3707001F",
            "gasket.pdf",
        );
        c.flush().unwrap();
        let b = c.into_inner().into_inner();
        assert_eq!(
            msg(&b).unwrap(),
            "Subject: Parts list\nFrom: Sam Shop <sam@example.com>\nTo: Me\nDate: 2026-12-15 10:30 UTC\nAttachments (not opened): gasket.pdf\n\nTwo gaskets, please."
        );
        assert!(msg(b"nope").is_err());
    }

    #[test]
    fn dates_from_seconds() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00 UTC");
        assert_eq!(utc(-86_400), "1969-12-31 00:00 UTC");
    }

    #[test]
    fn ebooks_in_spine_order() {
        let b = zip_of(&[
            ("mimetype", "application/epub+zip"),
            (
                "META-INF/container.xml",
                r#"<container><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            ),
            (
                "OEBPS/content.opf",
                r#"<package><metadata><dc:title>Shop Manual</dc:title></metadata><manifest><item id="c1" href="Text/one.xhtml"/><item id="c2" href="Text/two%20b.xhtml"/></manifest><spine><itemref idref="c2"/><itemref idref="c1"/></spine></package>"#,
            ),
            (
                "OEBPS/Text/one.xhtml",
                "<html><body><h1>One</h1><p>First.</p></body></html>",
            ),
            (
                "OEBPS/Text/two b.xhtml",
                "<html><body><p>Second &amp; last.</p></body></html>",
            ),
        ]);
        let t = epub(&b, 10_000).unwrap();
        assert!(t.starts_with("# Shop Manual\n"), "{t:?}");
        let (second, first) = (t.find("Second & last.").unwrap(), t.find("First.").unwrap());
        assert!(second < first, "{t:?}");
        let locked = zip_of(&[(
            "META-INF/encryption.xml",
            r#"<encryption><EncryptedData><CipherData><CipherReference URI="OEBPS/Text/one.xhtml"/></CipherData></EncryptedData></encryption>"#,
        )]);
        assert!(epub(&locked, 100).unwrap_err().contains("copy-protected"));
    }

    #[test]
    fn notebooks_give_cells_and_printed_text() {
        let nb = r##"{"metadata":{"kernelspec":{"language":"python"}},"cells":[
            {"cell_type":"markdown","source":["# Fuel\n","Notes"]},
            {"cell_type":"code","source":"print(2+2)","outputs":[{"output_type":"stream","text":["4\n"]},{"output_type":"display_data","data":{"image/png":"iVBOR","text/plain":["<Figure>"]}}]},
            {"cell_type":"code","source":"1/0","outputs":[{"output_type":"error","ename":"ZeroDivisionError","evalue":"division by zero"}]}]}"##;
        assert_eq!(
            notebook(nb.as_bytes()).unwrap(),
            "# Fuel\nNotes\n\n--- python cell 1 ---\nprint(2+2)\n--- output ---\n4\n<Figure>\n\n--- python cell 2 ---\n1/0\n--- output ---\nZeroDivisionError: division by zero\n\n"
        );
        assert!(notebook(b"{}").is_err());
    }

    /// A workbook with a sheet starting at B2, a shared string, a number,
    /// a date and an empty sheet.
    fn tiny_xlsx() -> Vec<u8> {
        zip_of(&[
            (
                "[Content_Types].xml",
                r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/></Types>"#,
            ),
            (
                "_rels/.rels",
                r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/></Relationships>"#,
            ),
            (
                "xl/workbook.xml",
                r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Parts" sheetId="1" r:id="rId1"/><sheet name="Blank" sheetId="2" r:id="rId2"/></sheets></workbook>"#,
            ),
            (
                "xl/_rels/workbook.xml.rels",
                r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings" Target="sharedStrings.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/></Relationships>"#,
            ),
            (
                "xl/sharedStrings.xml",
                r#"<?xml version="1.0"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>Gasket</t></si><si><t>Bought</t></si></sst>"#,
            ),
            (
                "xl/styles.xml",
                r#"<?xml version="1.0"?><styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>"#,
            ),
            (
                "xl/worksheets/sheet1.xml",
                r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="2"><c r="B2" t="s"><v>0</v></c><c r="C2"><v>4.5</v></c></row><row r="4"><c r="B4" t="s"><v>1</v></c><c r="C4" s="1"><v>46371</v></c></row></sheetData></worksheet>"#,
            ),
            (
                "xl/worksheets/sheet2.xml",
                r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#,
            ),
        ])
    }

    #[test]
    fn workbooks_as_rows_with_cell_names() {
        let t = workbook(&tiny_xlsx(), 10_000).unwrap();
        assert_eq!(
            t,
            "\n\n## Sheet \"Parts\" (3 rows, 2 columns)\nrow\tB\tC\n2\tGasket\t4.5\n4\tBought\t2026-12-15\n\n\n## Sheet \"Blank\" (empty)\n"
        );
        let short = workbook(&tiny_xlsx(), 10).unwrap();
        assert!(
            short.contains("2\tGasket\t4.5\n(2 more rows not read)\n"),
            "{short}"
        );
        assert!(short.ends_with("(1 more sheets not read)"), "{short}");
        assert!(workbook(b"a,b\n1,2\n", 100).is_err());
    }

    #[test]
    fn zips_are_listed_not_opened() {
        let b = zip_of(&[("docs/a.txt", "hello"), ("b.bin", "12345678")]);
        let t = zip_list(&b).unwrap();
        assert!(
            t.starts_with("A zip file holding 2 files, 13 B unpacked."),
            "{t}"
        );
        assert!(
            t.contains("docs/a.txt  (5 B)") && t.contains("b.bin  (8 B)"),
            "{t}"
        );
    }
}
