//! Finds .osu files in an osu! stable Songs folder or an osu! lazer file store.
//!
//! Scans can use a [`ScanCache`] so re-runs open almost nothing: lazer names
//! every file by the hash of its contents, so a file's verdict (map or not)
//! never changes; stable maps are keyed by path, size and mtime. Cache misses
//! are read in parallel.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde_json::{json, Value};

use crate::osu::{self, MapInfo};

/// lazer: skip anything this big without opening it (audio, video).
const MAX_OSU_BYTES: u64 = 8 * 1024 * 1024;

/// Remembers which files are maps (with their metadata) and which are not.
#[derive(Default)]
pub struct ScanCache {
    entries: HashMap<String, Option<MapInfo>>,
    dirty: bool,
}

impl ScanCache {
    /// Load from a JSON-lines file; a missing or unreadable file gives an empty cache.
    pub fn load(path: &Path) -> Self {
        let mut c = ScanCache::default();
        let Ok(f) = fs::File::open(path) else {
            return c;
        };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let Some(k) = v.get("k").and_then(Value::as_str) else {
                continue;
            };
            let m = match v.get("m") {
                Some(Value::Null) | None => None,
                Some(m) => match serde_json::from_value::<MapInfo>(m.clone()) {
                    // Mania maps cached before these measures: read again.
                    Ok(m)
                        if m.is_mania()
                            && (m.sv.is_none()
                                || m.sv_ver != osu::SV_VER
                                || m.run_gap.is_none()) =>
                    {
                        continue
                    }
                    Ok(m) => Some(m),
                    Err(_) => continue,
                },
            };
            c.entries.insert(k.to_string(), m);
        }
        c
    }

    /// Write the cache back if anything changed.
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let tmp = path.with_extension("tmp");
        {
            let mut w = BufWriter::new(fs::File::create(&tmp)?);
            for (k, m) in &self.entries {
                writeln!(w, "{}", json!({ "k": k, "m": m }))?;
            }
            w.flush()?;
        }
        fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

struct FileRef {
    path: PathBuf,
    key: String,
}

/// Recursively collect every `*.osu` under a stable `Songs` folder.
pub fn scan_stable(songs: &Path) -> Vec<MapInfo> {
    scan_stable_cached(songs, &mut ScanCache::default())
}

pub fn scan_stable_cached(songs: &Path, cache: &mut ScanCache) -> Vec<MapInfo> {
    let mut files = Vec::new();
    walk(songs, &mut |p, meta| {
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("osu")) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            files.push(FileRef {
                key: format!("stable:{}|{}|{}", p.display(), meta.len(), mtime),
                path: p.to_path_buf(),
            });
        }
    });
    resolve(files, cache, |p| osu::read(p))
}

/// Lazer stores files by hash with no extension (`files/a/a1/a1b2...`), so sniff each file's header.
pub fn scan_lazer(files_dir: &Path) -> Vec<MapInfo> {
    scan_lazer_cached(files_dir, &mut ScanCache::default())
}

pub fn scan_lazer_cached(files_dir: &Path, cache: &mut ScanCache) -> Vec<MapInfo> {
    let mut files = Vec::new();
    walk(files_dir, &mut |p, meta| {
        if meta.len() > MAX_OSU_BYTES {
            return;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            return;
        };
        files.push(FileRef {
            key: format!("lazer:{name}"),
            path: p.to_path_buf(),
        });
    });
    resolve(files, cache, |p| {
        let mut head = [0u8; 32];
        let mut f = fs::File::open(p).ok()?;
        let n = f.read(&mut head).unwrap_or(0);
        if osu::sniff(&head[..n]) {
            osu::read(p)
        } else {
            None
        }
    })
}

/// Look every file up in the cache; read the misses in parallel and remember
/// them. Results keep the walk order.
fn resolve(
    files: Vec<FileRef>,
    cache: &mut ScanCache,
    read: impl Fn(&Path) -> Option<MapInfo> + Sync,
) -> Vec<MapInfo> {
    let mut slots: Vec<Option<MapInfo>> = vec![None; files.len()];
    let mut misses: Vec<usize> = Vec::new();
    for (i, f) in files.iter().enumerate() {
        match cache.entries.get(&f.key) {
            Some(Some(m)) => {
                let mut m = m.clone();
                m.path = f.path.clone(); // the store may have moved
                slots[i] = Some(m);
            }
            Some(None) => {}
            None => misses.push(i),
        }
    }
    if !misses.is_empty() {
        let threads = std::thread::available_parallelism()
            .map_or(4, |n| n.get())
            .clamp(1, 16);
        let chunk = misses.len().div_ceil(threads);
        let (read, files_ref) = (&read, &files);
        let found: Vec<(usize, Option<MapInfo>)> = std::thread::scope(|s| {
            let handles: Vec<_> = misses
                .chunks(chunk)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|&i| {
                                crate::pause::wait();
                                (i, read(&files_ref[i].path))
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for (i, m) in found {
            cache.entries.insert(files[i].key.clone(), m.clone());
            slots[i] = m;
        }
        cache.dirty = true;
    }
    slots.into_iter().flatten().collect()
}

/// Every chart in an Etterna / StepMania `Songs` folder, converted to .osu
/// files in `out_dir` (rewritten only when the chart changed, so their
/// ratings stay cached). A song folder with both .ssc and .sm uses the .ssc.
pub fn scan_etterna(songs: &Path, out_dir: &Path) -> Vec<MapInfo> {
    let mut files: Vec<PathBuf> = Vec::new();
    walk(songs, &mut |p, _| {
        if p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("sm") || e.eq_ignore_ascii_case("ssc"))
        {
            files.push(p.to_path_buf());
        }
    });
    let has_ssc: std::collections::HashSet<PathBuf> = files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ssc")))
        .filter_map(|p| p.parent().map(Path::to_path_buf))
        .collect();
    files.retain(|p| {
        p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ssc"))
            || !p.parent().is_some_and(|d| has_ssc.contains(d))
    });
    if files.is_empty() || fs::create_dir_all(out_dir).is_err() {
        return Vec::new();
    }
    convert_all(&files, out_dir, |p| {
        let Some(sf) = crate::sm::read(p) else {
            return Vec::new();
        };
        sf.charts
            .iter()
            .enumerate()
            .map(|(i, c)| (format!("{}#{i}", p.display()), crate::sm::to_osu(&sf, c, p)))
            .collect()
    })
}

/// Every chart in a Quaver `Songs` folder, converted to .osu files in
/// `out_dir` like [`scan_etterna`].
pub fn scan_quaver(songs: &Path, out_dir: &Path) -> Vec<MapInfo> {
    let mut files: Vec<PathBuf> = Vec::new();
    walk(songs, &mut |p, _| {
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("qua")) {
            files.push(p.to_path_buf());
        }
    });
    if files.is_empty() || fs::create_dir_all(out_dir).is_err() {
        return Vec::new();
    }
    convert_all(&files, out_dir, |p| {
        crate::qua::read(p)
            .map(|q| vec![(p.display().to_string(), crate::qua::to_osu(&q, p))])
            .unwrap_or_default()
    })
}

/// Converts `files` in parallel: `convert` gives (unique key, .osu text) per
/// chart. Outputs are named by the key's hash and written only when changed.
fn convert_all(
    files: &[PathBuf],
    out_dir: &Path,
    convert: impl Fn(&Path) -> Vec<(String, String)> + Sync,
) -> Vec<MapInfo> {
    let threads = std::thread::available_parallelism()
        .map_or(4, |n| n.get())
        .clamp(1, 16);
    let chunk = files.len().div_ceil(threads).max(1);
    let convert = &convert;
    std::thread::scope(|s| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    let mut out = Vec::new();
                    for p in part {
                        crate::pause::wait();
                        for (key, text) in convert(p) {
                            let dest = out_dir.join(format!("{:016x}.osu", crate::sm::fnv(&key)));
                            if fs::read(&dest).ok().as_deref() != Some(text.as_bytes())
                                && fs::write(&dest, &text).is_err()
                            {
                                continue;
                            }
                            let mut m = osu::parse(dest, &text);
                            m.source = Some(p.clone());
                            out.push(m);
                        }
                    }
                    out
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    })
}

/// Quaver `Songs` folders: Steam libraries on every drive.
pub fn detect_quaver() -> Vec<PathBuf> {
    let mut libs: Vec<PathBuf> = Vec::new();
    for d in b'C'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", d as char));
        for p in [
            root.join("Program Files (x86)").join("Steam"),
            root.join("Program Files").join("Steam"),
            root.join("Steam"),
            root.join("SteamLibrary"),
            root.join("Games").join("Steam"),
            root.join("Games").join("SteamLibrary"),
        ] {
            libs.push(p);
        }
        libs.push(root.join("Games").join("Quaver"));
        libs.push(root.join("Quaver"));
    }
    // Steam lists its other libraries in libraryfolders.vdf ("path" "F:\x").
    for l in libs.clone() {
        if let Ok(t) = fs::read_to_string(l.join("steamapps").join("libraryfolders.vdf")) {
            for line in t.lines() {
                let parts: Vec<&str> = line.split('"').collect();
                if parts.len() >= 4 && parts[1] == "path" {
                    libs.push(PathBuf::from(parts[3].replace("\\\\", "\\")));
                }
            }
        }
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for l in libs {
        for p in [
            l.join("steamapps")
                .join("common")
                .join("Quaver")
                .join("Songs"),
            l.join("Songs"),
        ] {
            let game = p.parent().is_some_and(|g| g.join("Quaver.dll").is_file());
            if game && p.is_dir() && !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

/// Etterna `Songs` folders in the usual install places on every drive.
pub fn detect_etterna() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in b'C'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", d as char));
        for p in [
            root.join("Games").join("Etterna").join("Songs"),
            root.join("Etterna").join("Songs"),
            root.join("Program Files").join("Etterna").join("Songs"),
            root.join("Program Files (x86)")
                .join("Etterna")
                .join("Songs"),
        ] {
            if p.is_dir() {
                out.push(p);
            }
        }
    }
    out
}

/// Default library locations on Windows. Returns (label, path, is_lazer).
pub fn default_locations() -> Vec<(String, PathBuf, bool)> {
    let mut out = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let songs = PathBuf::from(&local).join("osu!").join("Songs");
        if songs.is_dir() {
            out.push(("osu! stable".into(), songs, false));
        }
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        let base = PathBuf::from(roaming).join("osu");
        // Lazer may have moved its data; storage.ini holds `FullPath = <dir>`.
        let base = fs::read_to_string(base.join("storage.ini"))
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == "FullPath"))
                    .map(|(_, v)| PathBuf::from(v.trim()))
            })
            .unwrap_or(base);
        let files = base.join("files");
        if files.is_dir() {
            out.push(("osu! lazer".into(), files, true));
        }
    }
    out
}

/// `default_locations` plus a search of other drives for relocated installs
/// (e.g. `F:\Users\<you>\AppData\Local\osu!\Songs`, `D:\osu!\Songs`).
pub fn detect_locations() -> Vec<(String, PathBuf, bool)> {
    let mut out = default_locations();
    let user = std::env::var("USERNAME").unwrap_or_default();
    for d in b'C'..=b'Z' {
        let root = PathBuf::from(format!("{}:\\", d as char));
        let stable = [
            root.join("Users")
                .join(&user)
                .join("AppData")
                .join("Local")
                .join("osu!")
                .join("Songs"),
            root.join("osu!").join("Songs"),
            root.join("Games").join("osu!").join("Songs"),
            root.join("Program Files").join("osu!").join("Songs"),
        ];
        for p in stable {
            if p.is_dir() {
                out.push(("osu! stable".into(), p, false));
            }
        }
        let lazer = root
            .join("Users")
            .join(&user)
            .join("AppData")
            .join("Roaming")
            .join("osu")
            .join("files");
        if lazer.is_dir() {
            out.push(("osu! lazer".into(), lazer, true));
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|(_, p, _)| seen.insert(fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
    out
}

/// Depth-first walk; `f` gets each file with its metadata (from the directory
/// listing on Windows, so no extra open per file).
fn walk(dir: &Path, f: &mut dyn FnMut(&Path, &fs::Metadata)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name()); // stable order regardless of the filesystem
    for entry in entries {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&path, f),
            Ok(t) if t.is_file() => {
                if let Ok(meta) = entry.metadata() {
                    f(&path, &meta);
                }
            }
            _ => {}
        }
    }
}
