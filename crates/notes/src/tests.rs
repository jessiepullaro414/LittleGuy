use super::*;

struct Bench(PathBuf, Notes);

impl Bench {
    fn new(name: &str) -> Bench {
        let d = std::env::temp_dir().join(format!("lg-notes-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let n = Notes::new(&d, "General");
        n.refresh(&Facts::default(), &[], &at("09:00")).unwrap();
        Bench(d, n)
    }

    fn text(&self, name: &str) -> String {
        fs::read_to_string(self.1.dir.join(name)).unwrap_or_default()
    }

    fn put(&self, name: &str, text: &str) {
        fs::write(self.1.dir.join(name), text).unwrap();
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn at(time: &str) -> Stamp {
    Stamp {
        date: "2026-12-11".into(),
        title: "Friday 11 December 2026".into(),
        time: time.into(),
    }
}

fn facts(due: &str) -> Facts {
    let sec = |t: &str, l: &str| Section {
        title: t.into(),
        lines: vec![l.into()],
    };
    Facts {
        now: vec![sec("Today", due)],
        days: vec![Day {
            date: "2026-12-11".into(),
            title: "Friday 11 December 2026".into(),
            sections: vec![sec("Done", "#1 Shipped")],
        }],
        memories: vec!["Sam owns the build box".into()],
    }
}

const TODAY: &str = "daily/2026-12-11.md";

#[test]
fn the_folder_is_made_and_kept_up_to_date() {
    let b = Bench::new("made");
    assert!(b.0.join("AGENTS.md").is_file());
    assert_eq!(fs::read_to_string(b.0.join("CLAUDE.md")).unwrap(), CLAUDE);
    assert!(b.text("NOW.md").contains("Nothing is due."));
    assert!(b.text(TODAY).is_empty(), "nothing happened yet");

    b.1.refresh(&facts("#2 Cert"), &[], &at("10:00")).unwrap();
    assert!(b.text("NOW.md").contains("## Today\n\n- #2 Cert\n"));
    assert!(b.text(TODAY).starts_with("# Friday 11 December 2026\n"));
    assert!(b.text(TODAY).contains("## Done\n\n- #1 Shipped\n"));
    assert!(b.text("MEMORY.md").contains("- Sam owns the build box"));
    let index = b.text("INDEX.md");
    assert!(index.contains("(MEMORY.md)") && index.contains("(daily/2026-12-11.md)"));
    b.1.refresh(&facts("#3 Other"), &[], &at("10:01")).unwrap();
    let now = b.text("NOW.md");
    assert!(now.contains("#3 Other") && !now.contains("#2 Cert"));
}

#[test]
fn nothing_is_written_when_nothing_changes() {
    let b = Bench::new("same");
    b.1.refresh(&facts("x"), &[], &at("10:00")).unwrap();
    let stamp = |n: &str| fs::metadata(b.1.dir.join(n)).unwrap().modified().unwrap();
    let names = ["NOW.md", "INDEX.md", "MEMORY.md", TODAY];
    let was = names.map(stamp);
    std::thread::sleep(std::time::Duration::from_millis(30));
    b.1.refresh(&facts("x"), &[], &at("11:30")).unwrap();
    assert_eq!(names.map(stamp), was);
}

#[test]
fn what_the_user_writes_stays() {
    let b = Bench::new("user");
    b.1.refresh(&facts("one"), &[], &at("10:00")).unwrap();
    let mine = format!("{}\r\nmy own words\r\n", b.text("NOW.md"));
    b.put("NOW.md", &mine);
    fs::write(b.0.join("AGENTS.md"), "mine").unwrap();
    b.1.refresh(&facts("two"), &[], &at("10:05")).unwrap();
    let now = b.text("NOW.md");
    assert!(now.contains("my own words") && now.contains("two"));
    assert_eq!(fs::read_to_string(b.0.join("AGENTS.md")).unwrap(), "mine");
    // Not text: it is left as it is, and says so.
    fs::write(b.1.dir.join("NOW.md"), [0xff, 0xfe, 0]).unwrap();
    assert!(b.1.refresh(&facts("three"), &[], &at("10:06")).is_err());
    assert_eq!(fs::read(b.1.dir.join("NOW.md")).unwrap(), [0xff, 0xfe, 0]);
}

#[test]
fn heads_ups_come_and_go() {
    let b = Bench::new("heads");
    let n = &b.1;
    let w = |t: &str| n.write("now", t, false, &at("10:00")).unwrap();
    assert_eq!(w("- [ ] Cert ends Friday\n- Call Sam"), "Added a heads-up");
    assert_eq!(w("cert ends friday."), "That's listed already");
    let listed = n.heads_up();
    assert_eq!(listed.len(), 2, "{listed:?}");
    assert!(b.text("INDEX.md").contains("(2 heads-ups)"));
    // One ticked in an editor, and one that the user added.
    let t = b.text("NOW.md").replace("- [ ] Call Sam", "- [x] Call Sam");
    b.put("NOW.md", &add_to_section(&t, HEADS_UP, "- [ ] Mine"));
    n.refresh(&Facts::default(), &[], &at("11:00")).unwrap();
    assert!(!b.text("NOW.md").contains("Call Sam"));
    assert!(b.text(TODAY).contains("- 11:00 Dealt with: Call Sam"));
    let listed = n.heads_up();
    assert_eq!(listed.len(), 2, "{listed:?}");
    n.settle(&[listed[1].clone()], &at("11:05")).unwrap();
    assert_eq!(n.heads_up(), listed[..1]);
    assert!(b.text(TODAY).contains("Dealt with: Mine"));
    n.settle(&["no such thing".into()], &at("11:05")).unwrap();
    assert_eq!(n.heads_up().len(), 1);
}

#[test]
fn a_chat_is_filed() {
    let b = Bench::new("chat");
    let n = &b.1;
    n.write("now", "Old thing", false, &at("09:00")).unwrap();
    let shown = n.heads_up();
    let r = recap::parse("HAPPENED: Fixed it\nCARE: Watch it\nDONE: 1, 9\nPROJECT Gate Way: Uses Kong\nPERSON Sam: Owns it");
    for _ in 0..2 {
        n.file(&r, &shown, &at("10:00")).unwrap();
    }
    assert_eq!(b.text(TODAY).matches("10:00 Fixed it").count(), 1);
    let listed = n.heads_up();
    assert!(
        listed.len() == 1 && listed[0].starts_with("Watch it"),
        "{listed:?}"
    );
    let g = b.text("projects/gate-way.md");
    assert!(g.starts_with("---\ntitle: Gate Way\n"), "{g}");
    assert_eq!(g.matches("- 2026-12-11: Uses Kong").count(), 1);
    // The same topic, called something else this time.
    let r = recap::parse("NOTE gate way: Port 8000");
    n.file(&r, &[], &at("10:05")).unwrap();
    assert!(b.text("projects/gate-way.md").contains("Port 8000"));
    assert!(!n.dir.join("notes/gate-way.md").exists());
    let i = b.text("INDEX.md");
    assert!(
        i.contains("- [Gate Way](projects/gate-way.md): Uses Kong _(2026-12-11)_"),
        "{i}"
    );
    assert!(i.contains("## People"));
}

#[test]
fn topics_are_added_to_and_replaced() {
    let b = Bench::new("topic");
    let n = &b.1;
    let w = |name: &str, text: &str, r| n.write(name, text, r, &at("10:00"));
    assert_eq!(
        w("projects/App", "Rust", false).unwrap(),
        "Started projects/app"
    );
    assert_eq!(
        w("app", "And SQLite", false).unwrap(),
        "Added to projects/app"
    );
    assert!(w("App.md", "rust", false).unwrap().contains("already"));
    let t = n.read("projects/app", &at("10:00")).unwrap();
    assert!(
        t.contains("- 2026-12-11: Rust\n- 2026-12-11: And SQLite\n"),
        "{t}"
    );
    w("app", "# App\n\nAll new.\n\n- a list", true).unwrap();
    let t = b.text("projects/app.md");
    assert!(
        t.contains("title: App") && t.contains("# App\n\nAll new.\n\n- a list\n"),
        "{t}"
    );
    assert!(!t.contains("Rust"));
    assert!(b
        .text("archive/projects/app 2026-12-11.md")
        .contains("Rust"));
    w("app", "Newer", true).unwrap();
    assert!(b
        .text("archive/projects/app 2026-12-11 (2).md")
        .contains("All new"));
    // It stays in the folder whatever it is called.
    for bad in [
        "../../x",
        "..",
        "C:\\x",
        "other/x",
        "daily/x",
        "",
        "index",
        "2026-01-01",
    ] {
        match w(bad, "x", true) {
            Err(_) => {}
            Ok(s) => assert!(s.contains("notes/"), "{bad}: {s}"),
        }
    }
    assert!(!b.0.parent().unwrap().join("x.md").exists());
    assert!(w("con", "x", false).unwrap().contains("con-note"));
    assert!(w("app", &"x".repeat(MAX_TEXT + 1), false).is_err());
    assert!(w("app", "  ", false).is_err());
    for i in 0..6 {
        w("big", &format!("{i} {}", "word\n".repeat(2500)), false).unwrap();
    }
    assert!(b.text("notes/big.md").len() <= MAX_TOPIC);
}

#[test]
fn folders_have_names_that_windows_takes() {
    for (name, want) in [
        ("General", "General"),
        ("My: Project?", "My Project"),
        ("..\\..\\x", "x"),
        ("con", "con notes"),
        ("con notes", "con notes"),
        ("Side-note", "Side-note"),
        ("...", "Workspace"),
        ("R&D 2", "R&D 2"),
    ] {
        assert_eq!(folder_name(name), want, "{name}");
        assert_eq!(folder_name(want), want);
    }
}

#[test]
fn pages_are_found() {
    let b = Bench::new("find");
    let n = &b.1;
    n.write("projects/gateway", "The cert is Sam's", false, &at("10:00"))
        .unwrap();
    n.write("today", "Looked at the cert", false, &at("10:00"))
        .unwrap();
    let f = |s: &str| n.read(s, &at("10:00"));
    assert!(f("today").unwrap().contains("Looked at"));
    assert!(f("now").unwrap().starts_with("# Now"));
    let hit = f("cert").unwrap();
    assert!(
        hit.contains("projects/gateway") && hit.contains("daily/2026-12-11"),
        "{hit}"
    );
    assert!(!f("SAM cert").unwrap().contains("daily/"));
    assert!(f("no such thing").is_err());
}

#[test]
fn the_prompt_is_short_and_plain_data() {
    let b = Bench::new("prompt");
    let n = &b.1;
    assert!(n.prompt(2000, false).is_empty());
    assert!(n.prompt(2000, true).contains("notes_write"));
    n.write("now", "Cert \"ends\" Friday", false, &at("10:00"))
        .unwrap();
    for i in 0..60 {
        n.write(
            &format!("notes/topic {i}"),
            &"fact ".repeat(30),
            false,
            &at("10:00"),
        )
        .unwrap();
        n.write("today", &format!("thing {i}"), false, &at("10:00"))
            .unwrap();
    }
    for max in [0, 100, 400, 1000, 2400] {
        let p = n.prompt(max, true);
        assert!(p.chars().count() <= max, "{max}");
    }
    let p = n.prompt(2400, true);
    let doc: Value = serde_json::from_str(p.split_once('\n').unwrap().1).unwrap();
    assert!(doc["heads_up"][0]
        .as_str()
        .unwrap()
        .contains("Cert \"ends\" Friday"));
    assert!(
        doc["lately"][5].as_str().unwrap().contains("thing 59"),
        "{doc}"
    );
    let shown = doc["notes"].as_array().unwrap().len();
    assert!(shown > 3);
    assert_eq!(doc["more_notes"], json!(60 - shown));
}
