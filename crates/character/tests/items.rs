//! Wardrobe item loading. Fixtures are built in temp dirs.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use image::{ImageFormat, Rgba, RgbaImage};
use littleguy_character::{load_items, AnchorName, Item, ItemError, PackError, Slot};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("lg-item-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba([200, 0, 0, 255]));
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

const TOML: &str = r#"format = 1
id = "hat"
name = "Hat"
slot = "head"
image = "item.png"
pivot = [2, 3]

[packs.dog]
offset = [0, 2]
image = "dog.png"
pivot = [1, 1]

[packs.cat]
offset = [1, 0]
"#;

fn write_item(dir: &Path, toml: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("item.toml"), toml).unwrap();
    std::fs::write(dir.join("item.png"), png(4, 4)).unwrap();
    std::fs::write(dir.join("dog.png"), png(2, 2)).unwrap();
}

fn load(toml: &str) -> Result<Item, ItemError> {
    let td = TempDir::new();
    write_item(&td.path().join("hat"), toml);
    Item::load(&td.path().join("hat"))
}

#[test]
fn loads_an_item_with_per_pack_fits() {
    let item = load(TOML).unwrap();
    assert_eq!((item.id.as_str(), item.name.as_str()), ("hat", "Hat"));
    assert_eq!(item.slot, Slot::Head);
    assert_eq!(item.anchor, AnchorName::Head);
    assert_eq!(
        (item.art.width, item.art.height, item.art.pivot),
        (4, 4, (2, 3))
    );
    let (art, off) = item.fit_for("dog");
    assert_eq!((art.width, art.pivot, off), (2, (1, 1), (0, 2)));
    let (art, off) = item.fit_for("cat");
    assert_eq!((art.width, off), (4, (1, 0)));
    let (art, off) = item.fit_for("walrus");
    assert_eq!((art.width, off), (4, (0, 0)));
}

#[test]
fn anchor_can_differ_from_the_slot() {
    let t = TOML.replace("slot = \"head\"", "slot = \"waist\"\nanchor = \"face\"");
    let item = load(&t).unwrap();
    assert_eq!((item.slot, item.anchor), (Slot::Waist, AnchorName::Face));
}

#[test]
fn body_items_sit_on_the_waist_and_keep_in_front_colours() {
    let t = TOML.replace("slot = \"head\"", "slot = \"body\"").replace(
        "[packs.cat]\n",
        "[packs.cat]\nin_front = [\"#1C1F25\", \"#8a93a6\"]\n",
    );
    let item = load(&t).unwrap();
    assert_eq!((item.slot, item.anchor), (Slot::Body, AnchorName::Waist));
    assert_eq!(
        item.in_front_for("cat"),
        &[[0x1c, 0x1f, 0x25], [0x8a, 0x93, 0xa6]]
    );
    assert!(item.in_front_for("dog").is_empty());
    assert!(item.in_front_for("walrus").is_empty());
}

#[test]
fn rejects_bad_items() {
    let cases: Vec<(String, &str)> = vec![
        (
            TOML.replace("[packs.cat]\n", "[packs.cat]\nin_front = [\"red\"]\n"),
            "in_front colour",
        ),
        (TOML.replace("slot = \"head\"", "slot = \"tail\""), "slot"),
        (TOML.replace("format = 1", "format = 2"), "format"),
        (TOML.replace("id = \"hat\"", "id = \"Hat!\""), "id"),
        (TOML.replace("name = \"Hat\"", "name = \"\""), "name"),
        (TOML.replace("item.png", "item.exe"), "image type"),
        (TOML.replace("item.png", "../item.png"), "image path"),
        (TOML.replace("item.png", "missing.png"), "missing image"),
        (TOML.replace("pivot = [2, 3]", "pivot = [500, 3]"), "pivot"),
        (
            TOML.replace("offset = [0, 2]", "offset = [0, 99]"),
            "offset",
        ),
        (TOML.replace("pivot = [1, 1]\n", ""), "image without pivot"),
        (TOML.replace("[packs.cat]", "[packs.\"Bad Id\"]"), "pack id"),
        (format!("{TOML}\nsurprise = 1\n"), "unknown key"),
        (
            TOML.replace("slot = \"head\"", "slot = \"head\"\nanchor = \"tail\""),
            "anchor",
        ),
    ];
    for (toml, what) in cases {
        assert!(load(&toml).is_err(), "{what} should be rejected");
    }
}

#[test]
fn rejects_oversized_drawings() {
    let td = TempDir::new();
    let dir = td.path().join("hat");
    write_item(&dir, TOML);
    std::fs::write(dir.join("item.png"), png(65, 4)).unwrap();
    assert!(matches!(
        Item::load(&dir),
        Err(ItemError::Pack(PackError::Png { .. }))
    ));
}

#[test]
fn load_items_lists_folders_with_an_item_toml() {
    let td = TempDir::new();
    write_item(&td.path().join("a"), TOML);
    write_item(
        &td.path().join("b"),
        &TOML.replace("format = 1", "format = 9"),
    );
    std::fs::create_dir_all(td.path().join("not-an-item")).unwrap();
    std::fs::write(td.path().join("LICENSE.txt"), "CC0").unwrap();
    let found = load_items(td.path());
    assert_eq!(found.len(), 2);
    assert!(found[0].1.is_ok());
    assert!(found[1].1.is_err());
    assert!(load_items(&td.path().join("nope")).is_empty());
}

#[test]
fn bundled_items_load() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packs/items");
    let found = load_items(&dir);
    assert!(found.len() >= 8, "{}", found.len());
    for (p, r) in found {
        let item = r.unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        assert!(item.art.width <= 48 && item.art.height <= 22, "{}", item.id);
    }
}
