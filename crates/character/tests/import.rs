//! Pack import: installs, collisions and every refusal. Fixtures are built in
//! temp dirs; nothing is checked in.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use image::{ImageFormat, Rgba, RgbaImage};
use littleguy_character::{
    discover, import_pack, CharacterPack, ImportError, ImportOutcome, PackError, STAGING_DIR,
};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let p = std::env::temp_dir().join(format!("lg-import-test-{}-{n}", std::process::id()));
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

fn manifest(id: &str, name: &str) -> String {
    format!(
        r#"format = 1
id = "{id}"
name = "{name}"
frame_width = 8
frame_height = 8

[ground]
x = 4
y = 7

[animations.idle]
sheet = "idle.png"
frames = 1
frame_ms = 100
"#
    )
}

fn png(fill: u8) -> Vec<u8> {
    let img = RgbaImage::from_pixel(8, 8, Rgba([fill, 0, 0, 255]));
    let mut buf = Vec::new();
    img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Png)
        .unwrap();
    buf
}

fn pack_files(id: &str, name: &str) -> Files {
    vec![
        ("character.toml".into(), manifest(id, name).into_bytes()),
        ("idle.png".into(), png(10)),
        ("LICENSE".into(), b"CC0".to_vec()),
        ("notes.txt".into(), b"hello".to_vec()),
    ]
}

fn write_dir(dir: &Path, files: &Files) {
    std::fs::create_dir_all(dir).unwrap();
    for (name, data) in files {
        std::fs::write(dir.join(name), data).unwrap();
    }
}

fn zip_bytes(files: &Files, method: CompressionMethod) -> Vec<u8> {
    let mut zw = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(method);
    for (name, data) in files {
        zw.start_file(name.as_str(), opts).unwrap();
        zw.write_all(data).unwrap();
    }
    zw.finish().unwrap().into_inner()
}

/// Writes `bytes` as `<dir>/<name>` and returns the path.
fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn import_zip(files: &Files, method: CompressionMethod) -> Result<ImportOutcome, ImportError> {
    let src = TempDir::new();
    let user = TempDir::new();
    let zip = put(src.path(), "pack.zip", &zip_bytes(files, method));
    let r = import_pack(&zip, user.path(), &["walrus"], false);
    if r.is_err() {
        assert_user_dir_untouched(user.path());
    }
    r
}

fn import_folder(files: &Files) -> Result<ImportOutcome, ImportError> {
    let src = TempDir::new();
    let user = TempDir::new();
    write_dir(&src.path().join("pack"), files);
    let r = import_pack(&src.path().join("pack"), user.path(), &["walrus"], false);
    if r.is_err() {
        assert_user_dir_untouched(user.path());
    }
    r
}

/// After a refusal the user dir holds nothing (no pack, no staging leftovers).
fn assert_user_dir_untouched(user: &Path) {
    let left: Vec<_> = std::fs::read_dir(user)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(left.is_empty(), "left behind: {left:?}");
}

fn rejected(r: Result<ImportOutcome, ImportError>, what: &str, pred: impl Fn(&PackError) -> bool) {
    match r {
        Err(ImportError::Rejected(e)) if pred(&e) => {}
        other => panic!("{what}: unexpected {other:?}"),
    }
}

#[test]
fn installs_from_a_folder() {
    let src = TempDir::new();
    let user = TempDir::new();
    write_dir(&src.path().join("whatever"), &pack_files("sam", "Sam"));
    let out = import_pack(
        &src.path().join("whatever"),
        user.path(),
        &["walrus"],
        false,
    )
    .unwrap();
    let ImportOutcome::Installed {
        id,
        name,
        path,
        replaced,
    } = out
    else {
        panic!("{out:?}")
    };
    assert_eq!(
        (id.as_str(), name.as_str(), replaced),
        ("sam", "Sam", false)
    );
    assert_eq!(path, user.path().join("sam"));
    let p = CharacterPack::load(&path).unwrap();
    assert_eq!(p.id(), "sam");
    assert!(path.join("LICENSE").is_file());
    assert!(!user.path().join(STAGING_DIR).exists());
    let found = discover(user.path());
    assert_eq!(found.len(), 1);
}

#[test]
fn installs_from_a_zip_at_root_or_in_one_folder() {
    let files = pack_files("sam", "Sam");
    assert!(matches!(
        import_zip(&files, CompressionMethod::Deflated),
        Ok(ImportOutcome::Installed { .. })
    ));
    let nested: Files = files
        .iter()
        .map(|(n, d)| (format!("sam-pack/{n}"), d.clone()))
        .collect();
    assert!(matches!(
        import_zip(&nested, CompressionMethod::Stored),
        Ok(ImportOutcome::Installed { .. })
    ));
}

#[test]
fn refuses_zip_slip_and_absolute_paths() {
    for bad in [
        "../evil.txt",
        "a/../../evil.txt",
        "/abs.txt",
        "C:/evil.txt",
        "a\\..\\evil.txt",
    ] {
        let mut files = pack_files("sam", "Sam");
        files.push((bad.into(), b"x".to_vec()));
        rejected(import_zip(&files, CompressionMethod::Stored), bad, |e| {
            matches!(
                e,
                PackError::InvalidPath { .. } | PackError::NestedDirectories
            )
        });
    }
}

#[test]
fn refuses_symlinks_in_a_zip() {
    let mut zw = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default();
    for (name, data) in pack_files("sam", "Sam") {
        zw.start_file(name.as_str(), opts).unwrap();
        zw.write_all(&data).unwrap();
    }
    zw.add_symlink("link.txt", "../../secret.txt", opts)
        .unwrap();
    let bytes = zw.finish().unwrap().into_inner();
    let src = TempDir::new();
    let user = TempDir::new();
    let zip = put(src.path(), "pack.zip", &bytes);
    rejected(import_pack(&zip, user.path(), &[], false), "symlink", |e| {
        matches!(e, PackError::Symlink { .. })
    });
    assert_user_dir_untouched(user.path());
}

#[test]
fn refuses_symlinks_in_a_folder_when_the_os_allows_creating_them() {
    let src = TempDir::new();
    let user = TempDir::new();
    let dir = src.path().join("pack");
    write_dir(&dir, &pack_files("sam", "Sam"));
    let target = src.path().join("outside.txt");
    std::fs::write(&target, b"secret").unwrap();
    #[cfg(unix)]
    let made = std::os::unix::fs::symlink(&target, dir.join("link.txt"));
    #[cfg(windows)]
    let made = std::os::windows::fs::symlink_file(&target, dir.join("link.txt"));
    #[cfg(not(any(unix, windows)))]
    let made: std::io::Result<()> = Err(std::io::Error::other("no symlinks"));
    if made.is_err() {
        eprintln!("skipping folder symlink test: not permitted here");
        return;
    }
    rejected(
        import_pack(&dir, user.path(), &[], false),
        "folder symlink",
        |e| matches!(e, PackError::Symlink { .. }),
    );
    assert_user_dir_untouched(user.path());
}

#[test]
fn refuses_unexpected_file_types() {
    for name in [
        "evil.exe",
        "evil.dll",
        "run.ps1",
        "x.js",
        "x.bat",
        "README.md",
        "noext",
        "x.png.exe",
    ] {
        let mut files = pack_files("sam", "Sam");
        files.push((name.into(), b"MZ".to_vec()));
        rejected(import_zip(&files, CompressionMethod::Stored), name, |e| {
            matches!(e, PackError::ForbiddenFile { .. })
        });
        rejected(import_folder(&files), name, |e| {
            matches!(e, PackError::ForbiddenFile { .. })
        });
    }
}

#[test]
fn refuses_a_file_that_is_too_large() {
    let mut files = pack_files("sam", "Sam");
    let mut x = 7u32;
    let big: Vec<u8> = (0..4 * 1024 * 1024 + 1)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect();
    files.push(("big.txt".into(), big));
    rejected(import_zip(&files, CompressionMethod::Stored), "zip", |e| {
        matches!(e, PackError::EntryTooLarge { .. })
    });
    rejected(import_folder(&files), "folder", |e| {
        matches!(e, PackError::EntryTooLarge { .. })
    });
}

#[test]
fn refuses_a_total_that_is_too_large() {
    let mut files = pack_files("sam", "Sam");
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
    rejected(import_zip(&files, CompressionMethod::Stored), "zip", |e| {
        matches!(e, PackError::TotalTooLarge { .. })
    });
    rejected(import_folder(&files), "folder", |e| {
        matches!(e, PackError::TotalTooLarge { .. })
    });
}

#[test]
fn refuses_too_many_entries() {
    let mut files = pack_files("sam", "Sam");
    for i in 0..70 {
        files.push((format!("f{i}.txt"), b"x".to_vec()));
    }
    rejected(import_zip(&files, CompressionMethod::Stored), "zip", |e| {
        matches!(e, PackError::TooManyEntries { .. })
    });
    rejected(import_folder(&files), "folder", |e| {
        matches!(e, PackError::TooManyEntries { .. })
    });
}

#[test]
fn refuses_a_zip_bomb_by_ratio() {
    let mut files = pack_files("sam", "Sam");
    files.push(("bomb.txt".into(), vec![0u8; 3 * 1024 * 1024]));
    rejected(
        import_zip(&files, CompressionMethod::Deflated),
        "ratio",
        |e| matches!(e, PackError::CompressionRatio { .. }),
    );
}

/// Rewrites the uncompressed size of `name` in its local and central headers.
fn lie_about_size(zip: &mut [u8], name: &str, size: u32) {
    let n = name.as_bytes();
    let mut patched = 0;
    for i in 0..zip.len().saturating_sub(46) {
        let sig = u32::from_le_bytes([zip[i], zip[i + 1], zip[i + 2], zip[i + 3]]);
        let (name_len_at, name_at, size_at) = match sig {
            0x0403_4b50 => (i + 26, i + 30, i + 22),
            0x0201_4b50 => (i + 28, i + 46, i + 24),
            _ => continue,
        };
        let len = u16::from_le_bytes([zip[name_len_at], zip[name_len_at + 1]]) as usize;
        if zip.get(name_at..name_at + len) == Some(n) {
            zip[size_at..size_at + 4].copy_from_slice(&size.to_le_bytes());
            patched += 1;
        }
    }
    assert_eq!(patched, 2, "local and central header");
}

#[test]
fn refuses_a_zip_bomb_whose_headers_lie() {
    // 8 MiB of zeros deflates to a few KiB; the headers claim 1000 bytes, so
    // only the sizes measured while inflating can catch it: ours, or the zip
    // library's own check, which since zip 9 often gets there first.
    let mut files = pack_files("sam", "Sam");
    files.push(("bomb.txt".into(), vec![0u8; 8 * 1024 * 1024]));
    let mut bytes = zip_bytes(&files, CompressionMethod::Deflated);
    lie_about_size(&mut bytes, "bomb.txt", 1000);
    let src = TempDir::new();
    let user = TempDir::new();
    let zip = put(src.path(), "pack.zip", &bytes);
    rejected(
        import_pack(&zip, user.path(), &[], false),
        "lying bomb",
        |e| {
            matches!(
                e,
                PackError::CompressionRatio { .. } | PackError::EntryTooLarge { .. }
            ) || matches!(e, PackError::Zip(m) if m.contains("larger than its declared"))
        },
    );
    assert_user_dir_untouched(user.path());
}

#[test]
fn refuses_a_pack_that_does_not_load() {
    let mut files = pack_files("sam", "Sam");
    files.retain(|(n, _)| n != "idle.png");
    rejected(
        import_zip(&files, CompressionMethod::Stored),
        "missing sheet",
        |e| matches!(e, PackError::MissingFile { .. }),
    );
}

#[test]
fn refuses_a_source_that_is_not_a_pack() {
    let src = TempDir::new();
    let user = TempDir::new();
    let txt = put(src.path(), "pack.txt", b"hello");
    assert!(matches!(
        import_pack(&txt, user.path(), &[], false),
        Err(ImportError::NotAPack)
    ));
    let garbage = put(src.path(), "pack.zip", b"not a zip");
    rejected(
        import_pack(&garbage, user.path(), &[], false),
        "garbage zip",
        |e| matches!(e, PackError::Zip(_)),
    );
    assert_user_dir_untouched(user.path());
}

#[test]
fn refuses_to_shadow_a_bundled_pack() {
    let files = pack_files("walrus", "Fake walrus");
    assert!(matches!(
        import_zip(&files, CompressionMethod::Stored),
        Err(ImportError::BundledId(id)) if id == "walrus"
    ));
}

#[test]
fn refuses_a_reserved_device_name_as_id() {
    let files = pack_files("con", "Con");
    assert!(matches!(
        import_zip(&files, CompressionMethod::Stored),
        Err(ImportError::ReservedId(_))
    ));
}

#[test]
fn a_user_pack_collision_asks_before_replacing() {
    let src = TempDir::new();
    let user = TempDir::new();
    let first = src.path().join("v1");
    write_dir(&first, &pack_files("sam", "Sam"));
    import_pack(&first, user.path(), &[], false).unwrap();
    std::fs::write(user.path().join("sam").join("old.txt"), b"old").unwrap();

    let second = src.path().join("v2");
    write_dir(&second, &pack_files("sam", "Sam two"));
    let out = import_pack(&second, user.path(), &[], false).unwrap();
    assert_eq!(
        out,
        ImportOutcome::ConfirmReplace {
            id: "sam".into(),
            name: "Sam two".into(),
            existing: user.path().join("sam"),
        }
    );
    // Nothing changed yet.
    assert!(user.path().join("sam").join("old.txt").is_file());
    assert_eq!(
        CharacterPack::load(&user.path().join("sam"))
            .unwrap()
            .name(),
        "Sam"
    );

    let out = import_pack(&second, user.path(), &[], true).unwrap();
    assert!(matches!(
        out,
        ImportOutcome::Installed { replaced: true, .. }
    ));
    assert!(!user.path().join("sam").join("old.txt").exists());
    assert_eq!(
        CharacterPack::load(&user.path().join("sam"))
            .unwrap()
            .name(),
        "Sam two"
    );
    let names: Vec<_> = std::fs::read_dir(user.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["sam".to_string()]);
}

#[test]
fn replacing_removes_an_older_zip_with_the_same_id() {
    let src = TempDir::new();
    let user = TempDir::new();
    put(
        user.path(),
        "sam-old.zip",
        &zip_bytes(&pack_files("sam", "Sam"), CompressionMethod::Stored),
    );
    let new = src.path().join("new");
    write_dir(&new, &pack_files("sam", "Sam new"));
    let out = import_pack(&new, user.path(), &[], false).unwrap();
    assert!(
        matches!(&out, ImportOutcome::ConfirmReplace { existing, .. } if existing.ends_with("sam-old.zip"))
    );
    import_pack(&new, user.path(), &[], true).unwrap();
    assert!(!user.path().join("sam-old.zip").exists());
    let found = discover(user.path());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].1.as_ref().unwrap().name(), "Sam new");
}

#[test]
fn stale_staging_folders_are_never_listed_as_packs() {
    let src = TempDir::new();
    let user = TempDir::new();
    // A crashed import left a complete pack in staging.
    write_dir(
        &user.path().join(STAGING_DIR).join("left-over"),
        &pack_files("ghost", "Ghost"),
    );
    assert!(discover(user.path()).is_empty());
    let dir = src.path().join("p");
    write_dir(&dir, &pack_files("sam", "Sam"));
    import_pack(&dir, user.path(), &[], false).unwrap();
    let ids: Vec<String> = discover(user.path())
        .into_iter()
        .map(|(_, r)| r.unwrap().id().to_string())
        .collect();
    assert_eq!(ids, vec!["sam".to_string()]);
}
