//! Pack loader integration tests. Fixtures are built in a temp dir; nothing is
//! checked in.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use image::{ImageFormat, Rgba, RgbaImage};
use littleguy_character::{discover, AnchorName, AnimationName, CharacterPack, PackError};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("lg-char-test-{}-{n}", std::process::id()));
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

type Files = Vec<(String, Vec<u8>)>;

const MANIFEST: &str = r#"
format = 1
id = "tester"
name = "Tester"
version = "0.1.0"
author = "me"
license = "CC0-1.0"
frame_width = 8
frame_height = 8

[ground]
x = 4
y = 7

[personality]
greeting = "Hi"

[animations.idle]
sheet = "idle.png"
frames = 2
frame_ms = 100

[animations.idle.anchors]
head = [[1, 1], [1, 2]]

[animations.blink]
sheet = "blink.png"
frames = 3
frame_ms = [50, 60, 70]
loop = false
"#;

/// A sheet where frame `i` is filled with red = 40*i + 10.
fn sheet_png(frames: u32, fw: u32, fh: u32) -> Vec<u8> {
    let mut img = RgbaImage::new(frames * fw, fh);
    for (x, _y, px) in img.enumerate_pixels_mut() {
        let i = x / fw;
        *px = Rgba([(40 * i + 10) as u8, 0, 0, 255]);
    }
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

fn base_files(manifest: &str) -> Files {
    vec![
        ("character.toml".into(), manifest.as_bytes().to_vec()),
        ("idle.png".into(), sheet_png(2, 8, 8)),
        ("blink.png".into(), sheet_png(3, 8, 8)),
        ("LICENSE.txt".into(), b"CC0".to_vec()),
    ]
}

fn write_dir(dir: &Path, files: &Files) {
    for (name, data) in files {
        std::fs::write(dir.join(name), data).unwrap();
    }
}

fn make_zip(files: &Files, method: CompressionMethod) -> Vec<u8> {
    let mut zw = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(method);
    for (name, data) in files {
        zw.start_file(name.as_str(), opts).unwrap();
        zw.write_all(data).unwrap();
    }
    zw.finish().unwrap().into_inner()
}

fn stored(files: &Files) -> Vec<u8> {
    make_zip(files, CompressionMethod::Stored)
}

fn load_zip(files: &Files) -> Result<CharacterPack, PackError> {
    CharacterPack::from_zip_bytes(&stored(files))
}

fn load_folder(files: &Files) -> Result<CharacterPack, PackError> {
    let td = TempDir::new();
    write_dir(td.path(), files);
    CharacterPack::load(td.path())
}

fn check_valid(p: &CharacterPack) {
    assert_eq!(p.id(), "tester");
    assert_eq!(p.name(), "Tester");
    assert_eq!(p.frame_size(), (8, 8));
    assert_eq!(p.ground(), (4, 7));
    assert_eq!(p.manifest().personality["greeting"], "Hi");
    assert!(p.has(AnimationName::Idle));
    assert!(p.has(AnimationName::Blink));
    assert!(!p.has(AnimationName::Sleep));
    let idle = p.animation(AnimationName::Idle);
    assert_eq!(idle.frames.len(), 2);
    assert_eq!(idle.frame_ms, vec![100, 100]);
    assert!(idle.looping);
    assert_eq!(idle.anchors[&AnchorName::Head], vec![(1, 1), (1, 2)]);
    assert_eq!(idle.frames[0].width, 8);
    assert_eq!(idle.frames[0].rgba.len(), 8 * 8 * 4);
    assert_eq!(&idle.frames[0].rgba[0..4], &[10, 0, 0, 255]);
    assert_eq!(&idle.frames[1].rgba[0..4], &[50, 0, 0, 255]);
    let blink = p.animation(AnimationName::Blink);
    assert_eq!(blink.frames.len(), 3);
    assert_eq!(blink.frame_ms, vec![50, 60, 70]);
    assert!(!blink.looping);
    assert_eq!(&blink.frames[2].rgba[0..4], &[90, 0, 0, 255]);
}

#[test]
fn valid_folder_pack() {
    check_valid(&load_folder(&base_files(MANIFEST)).unwrap());
}

#[test]
fn valid_zip_pack_root_and_top_folder() {
    check_valid(&load_zip(&base_files(MANIFEST)).unwrap());
    let nested: Files = base_files(MANIFEST)
        .into_iter()
        .map(|(n, d)| (format!("walrus/{n}"), d))
        .collect();
    check_valid(&load_zip(&nested).unwrap());
}

#[test]
fn valid_zip_from_disk_and_discover() {
    let td = TempDir::new();
    let folder = td.path().join("a-folder");
    std::fs::create_dir(&folder).unwrap();
    write_dir(&folder, &base_files(MANIFEST));
    std::fs::write(td.path().join("b.zip"), stored(&base_files(MANIFEST))).unwrap();
    // Not a pack: folder without character.toml, stray file.
    std::fs::create_dir(td.path().join("c-empty")).unwrap();
    std::fs::write(td.path().join("notes.txt"), b"x").unwrap();
    // A broken zip is still reported, with its error.
    std::fs::write(td.path().join("d.zip"), b"not a zip").unwrap();

    let found = discover(td.path());
    assert_eq!(found.len(), 3);
    assert!(found[0].0.ends_with("a-folder"));
    assert!(found[1].0.ends_with("b.zip"));
    assert!(found[2].0.ends_with("d.zip"));
    check_valid(found[0].1.as_ref().unwrap());
    check_valid(found[1].1.as_ref().unwrap());
    assert!(matches!(found[2].1, Err(PackError::Zip(_))));
    check_valid(&CharacterPack::load(&td.path().join("b.zip")).unwrap());
    assert!(discover(&td.path().join("missing")).is_empty());
}

#[test]
fn missing_animations_fall_back_to_idle() {
    let p = load_folder(&base_files(MANIFEST)).unwrap();
    let sleep = p.animation(AnimationName::Sleep);
    let idle = p.animation(AnimationName::Idle);
    assert_eq!(sleep, idle);
    assert!(!p.has(AnimationName::Sleep));
    assert!(p.has(AnimationName::Blink));
}

fn assert_both<F: Fn(&PackError) -> bool>(files: &Files, pred: F, what: &str) {
    match load_folder(files) {
        Err(e) if pred(&e) => {}
        other => panic!("folder, {what}: unexpected {other:?}"),
    }
    match load_zip(files) {
        Err(e) if pred(&e) => {}
        other => panic!("zip, {what}: unexpected {other:?}"),
    }
}

fn manifest_replace(from: &str, to: &str) -> Files {
    assert!(MANIFEST.contains(from), "fixture drift: {from}");
    base_files(&MANIFEST.replace(from, to))
}

#[test]
fn rejects_forbidden_extensions() {
    for name in [
        "evil.exe",
        "evil.dll",
        "run.ps1",
        "x.js",
        "noext",
        "x.PNG.exe",
    ] {
        let mut files = base_files(MANIFEST);
        files.push((name.into(), b"MZ".to_vec()));
        assert_both(
            &files,
            |e| matches!(e, PackError::ForbiddenFile { .. }),
            name,
        );
    }
}

#[test]
fn allowed_extensions_are_case_insensitive() {
    let mut files = base_files(MANIFEST);
    files.push(("README.MD".into(), b"hi".to_vec()));
    assert!(load_folder(&files).is_ok());
    assert!(load_zip(&files).is_ok());
}

#[test]
fn zip_rejects_bad_paths() {
    for name in [
        "../x.png",
        "walrus/../x.png",
        "/abs.png",
        "C:/x.png",
        "C:x.png",
        "back\\slash.png",
        "a/./b.png",
        "nul\0.png",
        "dir//x.png",
    ] {
        let mut files = base_files(MANIFEST);
        files.push((name.into(), sheet_png(1, 8, 8)));
        let r = load_zip(&files);
        assert!(
            matches!(r, Err(PackError::InvalidPath { .. })),
            "{name:?}: {r:?}"
        );
    }
}

#[test]
fn zip_rejects_nested_directories() {
    let mut files = base_files(MANIFEST);
    files.push(("sub/more.png".into(), sheet_png(1, 8, 8)));
    assert!(matches!(
        load_zip(&files),
        Err(PackError::NestedDirectories)
    ));
    // Two different top-level folders.
    let files: Files = vec![
        ("a/character.toml".into(), MANIFEST.as_bytes().to_vec()),
        ("b/idle.png".into(), sheet_png(2, 8, 8)),
    ];
    assert!(matches!(
        load_zip(&files),
        Err(PackError::NestedDirectories)
    ));
    // Two levels deep.
    let files: Files = vec![("a/b/character.toml".into(), MANIFEST.as_bytes().to_vec())];
    assert!(matches!(
        load_zip(&files),
        Err(PackError::NestedDirectories)
    ));
}

#[test]
fn folder_rejects_subdirectories() {
    let td = TempDir::new();
    write_dir(td.path(), &base_files(MANIFEST));
    std::fs::create_dir(td.path().join("sub")).unwrap();
    assert!(matches!(
        CharacterPack::load(td.path()),
        Err(PackError::NestedDirectories)
    ));
}

#[test]
fn folder_rejects_symlinks_when_the_os_allows_creating_them() {
    let td = TempDir::new();
    write_dir(td.path(), &base_files(MANIFEST));
    let target = td.path().join("idle.png");
    let link = td.path().join("linked.png");
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, &link);
    #[cfg(not(any(unix, windows)))]
    let made: std::io::Result<()> = Err(std::io::Error::other("no symlinks"));
    if made.is_err() {
        eprintln!("skipping symlink test: not permitted here");
        return;
    }
    assert!(matches!(
        CharacterPack::load(td.path()),
        Err(PackError::Symlink { .. })
    ));
}

#[test]
fn zip_bomb_ratio_rejected() {
    let mut files = base_files(MANIFEST);
    files.push(("bomb.txt".into(), vec![0u8; 3 * 1024 * 1024]));
    let bytes = make_zip(&files, CompressionMethod::Deflated);
    assert!(matches!(
        CharacterPack::from_zip_bytes(&bytes),
        Err(PackError::CompressionRatio { .. })
    ));
}

#[test]
fn zip_too_many_entries() {
    let mut files = base_files(MANIFEST);
    for i in 0..70 {
        files.push((format!("f{i}.txt"), b"x".to_vec()));
    }
    assert!(matches!(
        load_zip(&files),
        Err(PackError::TooManyEntries { .. })
    ));
    let td = TempDir::new();
    write_dir(td.path(), &files);
    assert!(matches!(
        CharacterPack::load(td.path()),
        Err(PackError::TooManyEntries { .. })
    ));
}

#[test]
fn oversize_entry_and_total() {
    let mut files = base_files(MANIFEST);
    files.push(("big.txt".into(), vec![b'a'; 4 * 1024 * 1024 + 1]));
    assert_both(
        &files,
        |e| matches!(e, PackError::EntryTooLarge { .. }),
        "oversize",
    );

    // Five 3.5 MiB incompressible-ish files: each under 4 MiB, total over 16 MiB.
    let mut files = base_files(MANIFEST);
    let mut x = 0x1234_5678_u32;
    for i in 0..5 {
        let data: Vec<u8> = (0..3_670_016)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (x >> 24) as u8
            })
            .collect();
        files.push((format!("f{i}.txt"), data));
    }
    assert_both(
        &files,
        |e| matches!(e, PackError::TotalTooLarge { .. }),
        "total",
    );
}

#[test]
fn encrypted_entry_rejected() {
    let mut bytes = stored(&base_files(MANIFEST));
    // Set the "encrypted" bit (bit 0 of the general purpose flag) in every
    // local header (offset 6) and central directory header (offset 8).
    for i in 0..bytes.len().saturating_sub(10) {
        if bytes[i..i + 4] == [0x50, 0x4b, 0x03, 0x04] {
            bytes[i + 6] |= 1;
        } else if bytes[i..i + 4] == [0x50, 0x4b, 0x01, 0x02] {
            bytes[i + 8] |= 1;
        }
    }
    assert!(matches!(
        CharacterPack::from_zip_bytes(&bytes),
        Err(PackError::Encrypted { .. })
    ));
}

#[test]
fn rejects_wrong_sheet_width_and_height() {
    let mut files = base_files(MANIFEST);
    files[1].1 = sheet_png(3, 8, 8); // idle declares 2 frames
    assert_both(
        &files,
        |e| matches!(e, PackError::SheetSize { .. }),
        "width",
    );
    let mut files = base_files(MANIFEST);
    files[1].1 = sheet_png(2, 8, 9);
    assert_both(
        &files,
        |e| matches!(e, PackError::SheetSize { .. }),
        "height",
    );
}

#[test]
fn rejects_non_png_and_missing_sheet() {
    let mut files = base_files(MANIFEST);
    files[1].1 = b"definitely not a png".to_vec();
    assert_both(&files, |e| matches!(e, PackError::Png { .. }), "not png");
    let mut files = base_files(MANIFEST);
    files.remove(1);
    assert_both(
        &files,
        |e| matches!(e, PackError::MissingFile { .. }),
        "missing",
    );
}

#[test]
fn rejects_huge_png() {
    let mut files = base_files(MANIFEST);
    let img = RgbaImage::new(4097, 8);
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    files[1].1 = buf;
    assert_both(&files, |e| matches!(e, PackError::Png { .. }), "huge");
}

#[test]
fn rejects_anchor_problems() {
    let files = manifest_replace("head = [[1, 1], [1, 2]]", "head = [[1, 1]]");
    assert_both(
        &files,
        |e| matches!(e, PackError::AnchorCount { .. }),
        "count",
    );
    let files = manifest_replace("head = [[1, 1], [1, 2]]", "head = [[1, 1], [8, 2]]");
    assert_both(
        &files,
        |e| matches!(e, PackError::AnchorOutside { .. }),
        "outside",
    );
    let files = manifest_replace("head = [[1, 1], [1, 2]]", "head = [[1, 1], [1, 8]]");
    assert_both(
        &files,
        |e| matches!(e, PackError::AnchorOutside { .. }),
        "outside y",
    );
    let files = manifest_replace("head = [[1, 1], [1, 2]]", "tail = [[1, 1], [1, 2]]");
    assert_both(
        &files,
        |e| matches!(e, PackError::UnknownAnchor { .. }),
        "anchor name",
    );
}

#[test]
fn rejects_unknown_keys_and_animations() {
    let files = manifest_replace(
        "license = \"CC0-1.0\"",
        "license = \"CC0-1.0\"\nscript = \"x\"",
    );
    assert_both(
        &files,
        |e| matches!(e, PackError::ManifestParse(_)),
        "top key",
    );
    let files = manifest_replace("loop = false", "loop = false\nspeed = 2");
    assert_both(
        &files,
        |e| matches!(e, PackError::ManifestParse(_)),
        "anim key",
    );
    let files = manifest_replace("[animations.blink]", "[animations.moonwalk]");
    assert_both(
        &files,
        |e| matches!(e, PackError::UnknownAnimation(n) if n == "moonwalk"),
        "unknown animation",
    );
}

#[test]
fn rejects_missing_idle_and_missing_manifest() {
    let manifest = MANIFEST
        .replace("[animations.idle.anchors]\nhead = [[1, 1], [1, 2]]\n", "")
        .replace("[animations.idle]", "[animations.sleep]");
    let files = base_files(&manifest);
    assert_both(&files, |e| matches!(e, PackError::MissingIdle), "idle");
    let mut files = base_files(MANIFEST);
    files.remove(0);
    assert_both(
        &files,
        |e| matches!(e, PackError::ManifestMissing),
        "no manifest",
    );
}

#[test]
fn rejects_bad_ids_and_fields() {
    for id in ["Walrus", "wal rus", "", "a/b", "wälrus", &"a".repeat(33)] {
        let files = manifest_replace("id = \"tester\"", &format!("id = \"{id}\""));
        assert_both(
            &files,
            |e| matches!(e, PackError::Manifest { field, .. } if field == "id"),
            id,
        );
    }
    let ok_id = manifest_replace("id = \"tester\"", "id = \"a_b-9\"");
    assert!(load_folder(&ok_id).is_ok());

    let cases: [(&str, &str, &str); 8] = [
        ("format = 1", "format = 2", "format"),
        ("frame_width = 8", "frame_width = 7", "frame_width"),
        ("frame_height = 8", "frame_height = 300", "frame_height"),
        ("x = 4", "x = 8", "ground"),
        ("frames = 2", "frames = 0", "animations.idle.frames"),
        (
            "frame_ms = 100",
            "frame_ms = 15",
            "animations.idle.frame_ms",
        ),
        (
            "frame_ms = [50, 60, 70]",
            "frame_ms = [50, 60]",
            "animations.blink.frame_ms",
        ),
        (
            "frame_ms = [50, 60, 70]",
            "frame_ms = [50, 60, 10001]",
            "animations.blink.frame_ms",
        ),
    ];
    for (from, to, field) in cases {
        let files = manifest_replace(from, to);
        assert_both(
            &files,
            |e| matches!(e, PackError::Manifest { field: f, .. } if f == field),
            from,
        );
    }
    let long = format!("name = \"{}\"", "n".repeat(49));
    let files = manifest_replace("name = \"Tester\"", &long);
    assert_both(
        &files,
        |e| matches!(e, PackError::Manifest { .. }),
        "name length",
    );
}

#[test]
fn rejects_sheet_path_tricks_in_manifest() {
    for sheet in [
        "../idle.png",
        "/idle.png",
        "C:idle.png",
        "sub\\idle.png",
        "idle.exe",
    ] {
        let files = manifest_replace(
            "sheet = \"idle.png\"",
            &format!("sheet = \"{}\"", sheet.replace('\\', "\\\\")),
        );
        let r = load_folder(&files);
        assert!(r.is_err(), "{sheet}: {r:?}");
    }
}

#[test]
fn oversize_manifest_rejected() {
    let big = format!("{MANIFEST}\n# {}\n", "x".repeat(70 * 1024));
    let files = base_files(&big);
    assert_both(
        &files,
        |e| matches!(e, PackError::ManifestTooLarge { .. }),
        "manifest size",
    );
}

#[test]
fn error_messages_name_the_problem() {
    let files = manifest_replace("frames = 2", "frames = 0");
    let msg = load_folder(&files).unwrap_err().to_string();
    assert!(msg.contains("animations.idle.frames"), "{msg}");
    let mut files = base_files(MANIFEST);
    files.push(("evil.exe".into(), vec![]));
    let msg = load_zip(&files).unwrap_err().to_string();
    assert!(msg.contains("evil.exe"), "{msg}");
}

#[test]
fn name_enums_round_trip() {
    for n in AnimationName::ALL {
        assert_eq!(n.as_str().parse::<AnimationName>().unwrap(), n);
    }
    assert_eq!(AnimationName::ALL.len(), 12);
    assert!("Idle".parse::<AnimationName>().is_err());
    for a in AnchorName::ALL {
        assert_eq!(a.as_str().parse::<AnchorName>().unwrap(), a);
    }
    assert!("tail".parse::<AnchorName>().is_err());
}
