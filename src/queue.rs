//! Turns dropped files and folders into a play queue.
use std::path::{Path, PathBuf};

const MEDIA: &[&str] = &[
    "3gp", "avi", "flv", "m2ts", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "mts", "ogv", "ts",
    "vob", "webm", "wmv", "aac", "aif", "aiff", "ape", "flac", "m4a", "mka", "mp3", "oga", "ogg",
    "opus", "wav", "wma", "wv",
];

pub fn is_media(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| MEDIA.contains(&e.to_ascii_lowercase().as_str()))
}

/// Sort key that puts "2.mkv" before "10.mkv" and ignores case.
fn natural(name: &str) -> Vec<(String, u64)> {
    let mut parts = vec![];
    let mut rest = name;
    while !rest.is_empty() {
        let start = rest
            .find(|c: char| c.is_ascii_digit())
            .unwrap_or(rest.len());
        let (text, tail) = rest.split_at(start);
        let end = tail
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(tail.len());
        let (number, tail) = tail.split_at(end);
        parts.push((text.to_lowercase(), number.parse().unwrap_or(u64::MAX)));
        rest = tail;
    }
    parts
}

fn scan(dir: &Path, found: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => return eprintln!("{}  {e}", dir.display()),
    };
    let mut entries: Vec<_> = entries
        .flatten()
        .filter(|e| !e.file_name().as_encoded_bytes().starts_with(b"."))
        .collect();
    entries.sort_by_cached_key(|e| natural(&e.file_name().to_string_lossy()));
    for entry in entries {
        let path = entry.path();
        // Links to folders are skipped, because they can form a loop.
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            scan(&path, found);
        } else if (is_media(&path) || crate::picture::supported(&path)) && path.is_file() {
            found.push(path);
        }
    }
}

/// Replace every folder with the media files inside it, subfolders included.
/// Among several paths other files are dropped, but a single file is always
/// kept, so that formats missing from the list can still be opened.
pub fn expand(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut found = vec![];
    let single = paths.len() == 1;
    for path in paths {
        if path.is_dir() {
            let mut folder = Vec::new();
            scan(&path, &mut folder);
            // Keep album art out of music queues, while allowing photo folders.
            if folder.iter().any(|file| is_media(file)) {
                folder.retain(|file| is_media(file));
            }
            found.extend(folder);
        } else if single || is_media(&path) || crate::picture::supported(&path) {
            found.push(path);
        }
    }
    found
}

#[test]
fn folders() -> crate::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    std::fs::create_dir(root.join("Season 2"))?;
    for name in [
        "10.mkv",
        "2.MKV",
        "cover.jpg",
        ".hidden.mp4",
        "Season 2/e1.webm",
    ] {
        std::fs::write(root.join(name), "")?;
    }
    std::os::unix::fs::symlink(root, root.join("loop"))?;
    let odd = PathBuf::from("/tmp/any.name");
    assert_eq!(expand(vec![odd.clone()]), std::slice::from_ref(&odd));
    let song = PathBuf::from("/tmp/song.mp3");
    let config = PathBuf::from("/tmp/.claude.json");
    assert_eq!(
        expand(vec![song.clone(), config, odd, root.into()]),
        [
            song,
            root.join("2.MKV"),
            root.join("10.mkv"),
            root.join("Season 2/e1.webm")
        ]
    );
    Ok(())
}

#[test]
fn photo_folder() -> crate::Result<()> {
    let dir = tempfile::tempdir()?;
    let paths = ["2.PNG", "10.jpg"].map(|name| dir.path().join(name));
    for path in &paths {
        std::fs::write(path, [])?;
    }
    assert_eq!(expand(vec![dir.path().to_owned()]), paths);
    assert_eq!(expand(paths.to_vec()), paths);
    Ok(())
}
