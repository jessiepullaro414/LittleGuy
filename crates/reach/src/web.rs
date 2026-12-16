//! Web pages and downloads. Only `https`, never an address on this computer
//! or a bare IP address, and no sign-ins: what anyone could open.

use crate::files;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_TYPE, LOCATION};
use reqwest::redirect::Policy;
use std::path::{Path, PathBuf};
use std::time::Duration;
use url::{Host, Url};

/// Most of a page that is read.
const MAX_PAGE: usize = 1024 * 1024;
/// Largest download.
pub const MAX_FILE: u64 = 4 * 1024 * 1024 * 1024;
const MAX_HOPS: usize = 8;
const CONNECT: Duration = Duration::from_secs(15);
/// How long a page or file may send nothing.
const SILENCE: Duration = Duration::from_secs(60);
const PAGE_TIME: Duration = Duration::from_secs(40);

/// A page's text.
#[derive(Debug)]
pub struct Page {
    pub url: String,
    pub text: String,
}

/// A downloaded file.
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    pub bytes: u64,
}

/// Why something couldn't be fetched.
#[derive(Debug, PartialEq, Eq)]
pub enum WebError {
    /// The server said no, with this HTTP status.
    Status(u16),
    /// The page is at another site, which wasn't asked for.
    Elsewhere(String),
    Other(String),
}

impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WebError::Status(401 | 403) => f.write_str("The site wants you signed in for that."),
            WebError::Status(404) => {
                f.write_str("The site says that isn't there (or that you need to sign in).")
            }
            WebError::Status(n) => write!(f, "The site answered with error {n}."),
            WebError::Elsewhere(u) => write!(f, "That page has moved to {u}."),
            WebError::Other(s) => f.write_str(s),
        }
    }
}

fn other(s: impl Into<String>) -> WebError {
    WebError::Other(s.into())
}

/// A web address that may be opened.
pub fn check(text: &str) -> Result<Url, String> {
    check_with(text.trim(), false)
}

fn check_with(text: &str, testing: bool) -> Result<Url, String> {
    let url = Url::parse(text).map_err(|_| "That isn't a web address.".to_string())?;
    if testing {
        return Ok(url);
    }
    if url.scheme() != "https" {
        return Err("Only https:// addresses can be opened.".into());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Addresses with a name or password in them can't be opened.".into());
    }
    match url.host() {
        Some(Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            if d == "localhost" || d.ends_with(".localhost") {
                return Err("Addresses on this computer can't be opened.".into());
            }
            Ok(url)
        }
        Some(_) => Err("Addresses that are only numbers can't be opened.".into()),
        None => Err("That isn't a web address.".into()),
    }
}

/// The site a (checked) address is on, as it is allowed and shown.
pub fn site(url: &Url) -> String {
    url.host_str()
        .unwrap_or_default()
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// `anywhere`: follow it to another site.
fn client(anywhere: bool, testing: bool) -> Result<reqwest::Client, WebError> {
    let policy = Policy::custom(move |a| {
        if a.previous().len() > MAX_HOPS {
            return a.error("it keeps sending me elsewhere");
        }
        if let Err(e) = check_with(a.url().as_str(), testing) {
            return a.error(e);
        }
        let first = a.previous().first().map(site);
        match anywhere || first.as_deref() == Some(site(a.url()).as_str()) {
            true => a.follow(),
            false => a.stop(),
        }
    });
    reqwest::Client::builder()
        .user_agent("LittleGuy")
        .https_only(!testing)
        .redirect(policy)
        .connect_timeout(CONNECT)
        .read_timeout(SILENCE)
        .build()
        .map_err(|e| other(e.to_string()))
}

fn explain(e: reqwest::Error) -> WebError {
    use std::error::Error;
    if e.is_timeout() {
        return other("The site took too long to answer.");
    }
    // The innermost reason is the one that means something. Not the address:
    // it may hold a key.
    let e = e.without_url();
    let mut why: &dyn Error = &e;
    while let Some(s) = why.source() {
        why = s;
    }
    other(format!("I couldn't reach it: {why}"))
}

/// Run `work`, unless `stop` says otherwise first.
fn run<T>(
    stop: crate::Stop,
    work: impl std::future::Future<Output = Result<T, WebError>>,
) -> Result<T, WebError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| other(e.to_string()))?;
    rt.block_on(async {
        let mut work = std::pin::pin!(work);
        loop {
            match tokio::time::timeout(Duration::from_millis(150), work.as_mut()).await {
                Ok(done) => return done,
                Err(_) if stop() => return Err(other(crate::STOPPED)),
                Err(_) => {}
            }
        }
    })
}

/// The text of the page at `url`. If it has moved to another site, that is
/// an error saying where.
pub fn fetch(url: &Url, stop: crate::Stop) -> Result<Page, WebError> {
    fetch_with(url, stop, false)
}

pub(crate) fn fetch_with(url: &Url, stop: crate::Stop, testing: bool) -> Result<Page, WebError> {
    let client = client(false, testing)?;
    run(stop, async {
        let ask = client.get(url.clone()).timeout(PAGE_TIME);
        let mut r = ask.send().await.map_err(explain)?;
        if r.status().is_redirection() {
            let to = r.headers().get(LOCATION).and_then(|v| v.to_str().ok());
            let to = to.and_then(|t| r.url().join(t).ok());
            return Err(match to {
                Some(u) => WebError::Elsewhere(u.to_string()),
                None => WebError::Status(r.status().as_u16()),
            });
        }
        if !r.status().is_success() {
            return Err(WebError::Status(r.status().as_u16()));
        }
        let kind = r
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let wordy = ["text/", "json", "xml", "javascript", "yaml", "toml", "csv"];
        if !kind.is_empty() && !wordy.iter().any(|w| kind.contains(w)) {
            let kind: String = kind.chars().take(60).collect();
            return Err(other(format!(
                "That's a file ({kind}), not a page; download it instead."
            )));
        }
        let at = r.url().to_string();
        let mut body: Vec<u8> = Vec::new();
        while let Some(b) = r.chunk().await.map_err(explain)? {
            body.extend_from_slice(&b);
            if body.len() >= MAX_PAGE {
                body.truncate(MAX_PAGE);
                break;
            }
        }
        let text = String::from_utf8_lossy(&body);
        let html = kind.contains("html") || text.trim_start().starts_with("<!");
        Ok(Page {
            url: at,
            text: match html {
                true => page_text(&text),
                false => text.into_owned(),
            },
        })
    })
}

/// A calendar's text from its link (`webcal://` is read as `https://`),
/// refused if bigger than `max` bytes. A calendar's link is a secret, so no
/// error names it, or where it was sent.
pub fn calendar(link: &str, stop: crate::Stop, max: usize) -> Result<String, String> {
    calendar_with(link, stop, max, false)
}

pub(crate) fn calendar_with(
    link: &str,
    stop: crate::Stop,
    max: usize,
    testing: bool,
) -> Result<String, String> {
    let link = link.trim();
    let link = match link.get(..9) {
        Some(w) if w.eq_ignore_ascii_case("webcal://") => format!("https://{}", &link[9..]),
        _ => link.to_string(),
    };
    let url = check_with(&link, testing).map_err(|e| e.replace("opened", "used"))?;
    let client = client(false, testing).map_err(|e| e.to_string())?;
    let got = run(stop, async {
        let mut r = client
            .get(url)
            .timeout(PAGE_TIME)
            .send()
            .await
            .map_err(explain)?;
        if !r.status().is_success() {
            return Err(match r.status().is_redirection() {
                true => other("The calendar's link sends me to another site."),
                false => WebError::Status(r.status().as_u16()),
            });
        }
        let mut body: Vec<u8> = Vec::new();
        while let Some(b) = r.chunk().await.map_err(explain)? {
            body.extend_from_slice(&b);
            if body.len() > max {
                return Err(other(format!(
                    "The calendar is bigger than {} MB.",
                    max / (1024 * 1024)
                )));
            }
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    });
    got.map_err(|e| match e {
        WebError::Elsewhere(_) => "The calendar's link sends me to another site.".to_string(),
        e => e.to_string(),
    })
}

/// Save what is at `url` in `folder`, under its own name (a new one if that
/// is taken). It may come from another site than `url`'s.
pub fn download(url: &Url, folder: &Path, stop: crate::Stop) -> Result<Saved, WebError> {
    download_with(url, folder, stop, false)
}

pub(crate) fn download_with(
    url: &Url,
    folder: &Path,
    stop: crate::Stop,
    testing: bool,
) -> Result<Saved, WebError> {
    use std::io::Write;
    let cant = |e: std::io::Error| other(format!("I can't save in {}: {e}", folder.display()));
    let client = client(true, testing)?;
    // Its own name once it is whole.
    let part = files::free_name(folder, &format!("download-{}.part", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part)
        .map_err(cant)?;
    let got = run(stop, async {
        let mut r = client.get(url.clone()).send().await.map_err(explain)?;
        if !r.status().is_success() {
            return Err(WebError::Status(r.status().as_u16()));
        }
        let given = r.headers().get(CONTENT_DISPOSITION);
        let name = given
            .and_then(|v| v.to_str().ok())
            .and_then(disposition_name)
            .or_else(|| url_name(url))
            .unwrap_or_else(|| "download".into());
        let mut bytes = 0u64;
        while let Some(b) = r.chunk().await.map_err(explain)? {
            bytes += b.len() as u64;
            if bytes > MAX_FILE {
                return Err(other("It's bigger than 4 GB, so I stopped."));
            }
            file.write_all(&b).map_err(cant)?;
        }
        Ok((name, bytes))
    });
    let synced = file.sync_all();
    drop(file);
    let saved = got.and_then(|(name, bytes)| {
        synced.map_err(cant)?;
        let path = files::free_name(folder, &name);
        std::fs::rename(&part, &path).map_err(cant)?;
        files::mark_downloaded(&path);
        Ok(Saved { path, bytes })
    });
    if saved.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    saved
}

fn unescape(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// The last part of an address, as a file name.
fn url_name(url: &Url) -> Option<String> {
    let last = url.path_segments()?.next_back()?;
    file_name(&unescape(last))
}

/// The file name in a Content-Disposition header.
fn disposition_name(header: &str) -> Option<String> {
    let mut plain = None;
    for part in header.split(';').skip(1) {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        let v = v.trim().trim_matches('"');
        match k.trim().to_ascii_lowercase().as_str() {
            // The better of the two: utf-8''a%20b.zip
            "filename*" => {
                let v = v.rsplit("''").next().unwrap_or(v);
                if let Some(n) = file_name(&unescape(v)) {
                    return Some(n);
                }
            }
            "filename" => plain = file_name(v),
            _ => {}
        }
    }
    plain
}

/// `name`, as a file name and nothing more.
pub(crate) fn file_name(name: &str) -> Option<String> {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            // Turns the letters after it around, so an .exe can look like a .txt.
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '_',
            c => c,
        })
        .collect();
    let clean = clean.trim().trim_end_matches(['.', ' ']);
    let mut clean: String = match clean.chars().count() {
        0 => return None,
        n if n > 120 => clean.chars().skip(n - 120).collect(),
        _ => clean.to_string(),
    };
    if files::is_device(&clean) {
        clean.insert(0, '_');
    }
    Some(clean)
}

/// A page's words, without its markup.
pub(crate) fn page_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.find("-->").map_or("", |i| &r[i + 3..]);
            continue;
        }
        let name: String = rest[1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '/')
            .collect::<String>()
            .to_ascii_lowercase();
        if name.is_empty() && !rest.starts_with("<!") && !rest.starts_with("<?") {
            // Not a tag.
            out.push('<');
            rest = &rest[1..];
            continue;
        }
        rest = rest.find('>').map_or("", |i| &rest[i + 1..]);
        match name.as_str() {
            "script" | "style" | "noscript" | "svg" | "template" => {
                rest = skip_past(rest, &format!("</{name}"));
            }
            "br" | "p" | "/p" | "div" | "/div" | "tr" | "/tr" | "ul" | "/ul" | "ol" | "/ol"
            | "/title" | "/h1" | "/h2" | "/h3" | "/h4" | "/h5" | "/h6" | "section" | "/section"
            | "article" | "header" | "/header" | "footer" | "nav" | "/nav" | "pre" | "/pre" => {
                out.push('\n');
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => out.push_str("\n\n# "),
            "li" => out.push_str("\n- "),
            "td" | "th" => out.push_str(" | "),
            _ => {}
        }
    }
    out.push_str(rest);
    tidy(&entities(&out))
}

/// What follows the tag that starts with `end` (any case).
fn skip_past<'a>(s: &'a str, end: &str) -> &'a str {
    let (b, e) = (s.as_bytes(), end.as_bytes());
    let Some(at) = b.windows(e.len()).position(|w| w.eq_ignore_ascii_case(e)) else {
        return "";
    };
    s[at..].find('>').map_or("", |i| &s[at + i + 1..])
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        "ndash" | "mdash" => '-',
        "hellip" => '…',
        _ => {
            let n = name.strip_prefix('#')?;
            let code = match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.parse().ok()?,
            };
            return char::from_u32(code);
        }
    })
}

fn entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        match end.and_then(|e| Some((entity(&rest[1..e])?, e))) {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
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

/// Single spaces, and at most one blank line.
fn tidy(s: &str) -> String {
    let mut out = String::new();
    let mut blank = true;
    for l in s.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() || l == "-" || l == "#" || l == "|" {
            if !blank {
                out.push('\n');
            }
            blank = true;
        } else {
            out.push_str(&l);
            out.push('\n');
            blank = false;
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn only_ordinary_web_addresses() {
        for bad in [
            "http://example.invalid/",
            "file:///C:/a.txt",
            "example.invalid",
            "https://me:pw@example.invalid/",
            "https://localhost/x",
            "https://a.localhost./x",
            "https://127.0.0.1/",
            "https://2130706433/",
            "https://0x7f.1/",
            "https://[::1]/",
            "https://169.254.169.254/latest",
            "ftp://example.invalid/a",
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
        let u = check(" https://Example.Invalid/a?b=c ").unwrap();
        assert_eq!(site(&u), "example.invalid");
    }

    #[test]
    fn names_are_only_names() {
        let f = |s: &str| file_name(s).unwrap_or_default();
        assert_eq!(f(r"..\..\evil.exe"), "evil.exe");
        assert_eq!(f("a:b*.zip"), "a_b_.zip");
        assert_eq!(f("con.txt"), "_con.txt");
        assert_eq!(f("x\u{202e}txt.exe"), "x_txt.exe");
        assert_eq!(f("trailing. . "), "trailing");
        assert_eq!(f(".."), "");
        assert_eq!(f("a/"), "");
        assert!(f(&format!("{}.zip", "a".repeat(400))).ends_with(".zip"));
        let d = |s: &str| disposition_name(s).unwrap_or_default();
        assert_eq!(d("attachment; filename=\"a b.zip\""), "a b.zip");
        assert_eq!(
            d("attachment; filename=x.zip; filename*=UTF-8''na%C3%AFve.zip"),
            "naïve.zip"
        );
        assert_eq!(d("attachment; filename=\"../../a.zip\""), "a.zip");
        assert_eq!(d("inline"), "");
        let u = Url::parse("https://x.invalid/d/my%20file%2Fa.txt?x=1").unwrap();
        assert_eq!(url_name(&u).unwrap(), "a.txt");
    }

    #[test]
    fn pages_become_text() {
        let t = page_text(
            "<!DOCTYPE html><html><head><title>Hi &amp; bye</title><style>p{x:1}</style>\
             <SCRIPT>if (a<b) {}</Script></head><body><!-- no --><h1>Top</h1>\
             <p>One\n  two &lt;b&gt; 3 < 4 &#65;&#x42; &unknown; AT&T</p><ul><li>a<li>b</ul></body>",
        );
        assert_eq!(
            t,
            "Hi & bye\n\n# Top\n\nOne\ntwo <b> 3 < 4 AB &unknown; AT&T\n\n- a\n- b"
        );
        assert_eq!(page_text("<script>never closed"), "");
        assert_eq!(page_text("é<b>ü</b>&"), "éü&");
    }

    /// Answers each request with what `f` says for its path.
    fn serve(f: impl Fn(&str) -> String + Send + 'static) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                let _ = s.write_all(f(&path).as_bytes());
            }
        });
        at
    }

    fn answer(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn reads_a_calendar_without_naming_its_link() {
        let at = serve(|p| match p {
            "/secret-cal.ics" => answer(
                "200 OK",
                "Content-Type: text/calendar\r\n",
                "BEGIN:VCALENDAR",
            ),
            "/big.ics" => answer("200 OK", "", &"x".repeat(3000)),
            "/away.ics" => answer(
                "302 Found",
                "Location: https://other.invalid/secret2\r\n",
                "",
            ),
            _ => answer("404 Not Found", "", ""),
        });
        let get = |p: &str, max| calendar_with(&format!("{at}{p}"), &|| false, max, true);
        assert_eq!(get("/secret-cal.ics", 1000).unwrap(), "BEGIN:VCALENDAR");
        assert!(get("/big.ics", 1000).unwrap_err().contains("bigger"));
        for p in ["/away.ics", "/gone.ics"] {
            let e = get(p, 1000).unwrap_err();
            assert!(!e.contains("secret") && !e.contains("127.0.0.1"), "{e}");
        }
        // webcal:// is https://, and plain http isn't taken.
        let e = calendar("webcal://localhost/x.ics", &|| false, 1000).unwrap_err();
        assert!(e.contains("this computer"), "{e}");
        assert!(calendar("http://example.invalid/x.ics", &|| false, 1000).is_err());
    }

    #[test]
    fn fetches_and_downloads() {
        let at = serve(|p| match p {
            "/page" => answer("200 OK", "Content-Type: text/html\r\n", "<p>Hello</p>"),
            "/hop" => answer("302 Found", "Location: /page\r\n", ""),
            "/away" => answer("302 Found", "Location: https://other.invalid/x?y\r\n", ""),
            "/pic" => answer("200 OK", "Content-Type: image/png\r\n", "x"),
            "/f.bin" => answer("200 OK", "", "some bytes"),
            "/named" => answer(
                "200 OK",
                "Content-Disposition: attachment; filename=\"..\\\\n.zip\"\r\n",
                "zip",
            ),
            "/short" => "HTTP/1.1 200 OK\r\nContent-Length: 99\r\n\r\ncut".into(),
            "/slow" => {
                std::thread::sleep(Duration::from_secs(2));
                answer("200 OK", "", "late")
            }
            _ => answer("404 Not Found", "", ""),
        });
        let u = |p: &str| Url::parse(&format!("{at}{p}")).unwrap();
        let get = |p| fetch_with(&u(p), &|| false, true);
        assert_eq!(get("/page").unwrap().text, "Hello");
        let p = get("/hop").unwrap();
        assert!(p.url.ends_with("/page"), "{}", p.url);
        assert_eq!(
            get("/away").unwrap_err(),
            WebError::Elsewhere("https://other.invalid/x?y".into())
        );
        assert_eq!(get("/no").unwrap_err(), WebError::Status(404));
        assert!(get("/pic").unwrap_err().to_string().contains("image/png"));

        let d = std::env::temp_dir().join(format!("lg-down-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let down = |p| download_with(&u(p), &d, &|| false, true);
        for name in ["f.bin", "f (2).bin"] {
            assert_eq!(
                down("/f.bin").unwrap(),
                Saved {
                    path: d.join(name),
                    bytes: 10
                }
            );
        }
        let mark = std::fs::read_to_string(d.join("f.bin:Zone.Identifier")).unwrap();
        assert!(mark.contains("ZoneId=3"));
        assert_eq!(down("/named").unwrap().path, d.join("n.zip"));
        assert_eq!(down("/no").unwrap_err(), WebError::Status(404));
        assert!(down("/short").is_err(), "cut off");
        let t = std::time::Instant::now();
        let e = download_with(&u("/slow"), &d, &|| true, true).unwrap_err();
        assert_eq!(e.to_string(), crate::STOPPED);
        assert!(t.elapsed() < Duration::from_secs(1));
        // Only what is whole stays.
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 3);
        let _ = std::fs::remove_dir_all(&d);
    }
}
