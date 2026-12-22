//! Rate a whole library: scan sources, reuse cached results, analyze the rest
//! in parallel. Shared by the `josu` CLI and the desktop app.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::UNIX_EPOCH;

use crate::dan::{DanConfig, DanEngine, DanResult};
use crate::library::{self, ScanCache};
use crate::osu::MapInfo;
use crate::stars;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    /// osu! stable `Songs` folder.
    Stable,
    /// osu! lazer `files` store.
    Lazer,
    /// Etterna / StepMania `Songs` folder (.sm / .ssc).
    Etterna,
    /// Quaver `Songs` folder (.qua).
    Quaver,
}

#[derive(Clone, Debug)]
pub struct Source {
    pub label: String,
    pub path: PathBuf,
    pub kind: SourceKind,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub sources: Vec<Source>,
    /// Only maps with this many keys; 0 = all.
    pub keys: u8,
    pub all_sets: bool,
    pub jobs: usize,
    pub limit: Option<usize>,
    /// Result cache (JSON lines).
    pub cache: PathBuf,
    /// Library scan cache (JSON lines).
    pub scan_cache: PathBuf,
    /// Some = run DanOverlay's Python sidecar instead of the native engine.
    pub sidecar: Option<DanConfig>,
}

pub enum Event {
    /// One source scanned.
    Scanned {
        label: String,
        path: PathBuf,
        maps: usize,
    },
    /// All sources scanned and split into cached / to analyze.
    Planned {
        total: usize,
        cached: usize,
        todo: usize,
    },
    /// Analysis progress.
    Progress { done: usize, total: usize },
    /// Non-fatal problem (e.g. a cache file could not be written).
    Warning(String),
}

pub struct Rated {
    pub map: MapInfo,
    pub result: Result<DanResult, String>,
}

/// Key in the result payload holding osu!'s star rating (null if it failed).
pub const STARS_KEY: &str = "osu_stars";

fn set_stars(d: &mut DanResult, s: Option<f64>) {
    if let Some(o) = d.raw.as_object_mut() {
        o.insert(
            STARS_KEY.into(),
            s.map_or(serde_json::Value::Null, |v| serde_json::json!(v)),
        );
    }
}

/// osu! star rating stored in a result, if any.
pub fn osu_stars(d: &DanResult) -> Option<f64> {
    d.raw.get(STARS_KEY).and_then(|v| v.as_f64())
}

fn cache_key(path: &Path) -> Option<String> {
    let m = fs::metadata(path).ok()?;
    let mtime = m
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some(format!("{}|{}|{}", path.display(), m.len(), mtime))
}

fn load_cache(path: &Path) -> HashMap<String, serde_json::Value> {
    let Ok(f) = fs::File::open(path) else {
        return HashMap::new();
    };
    BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(&l).ok())
        .filter_map(|v| Some((v.get("key")?.as_str()?.to_string(), v.get("raw")?.clone())))
        .collect()
}

/// Scan and rate. `cancel` stops analysis early (already-finished maps are kept).
pub fn run(opts: &Options, on_event: &(dyn Fn(Event) + Sync), cancel: &AtomicBool) -> Vec<Rated> {
    // 1. Scan.
    let mut scan_cache = ScanCache::load(&opts.scan_cache);
    let mut maps: Vec<MapInfo> = Vec::new();
    for s in &opts.sources {
        let found = match s.kind {
            SourceKind::Stable => library::scan_stable_cached(&s.path, &mut scan_cache),
            SourceKind::Lazer => library::scan_lazer_cached(&s.path, &mut scan_cache),
            // Converted charts go next to the scan cache (e.g. %APPDATA%\josu\etterna).
            SourceKind::Etterna => {
                library::scan_etterna(&s.path, &opts.scan_cache.with_file_name("etterna"))
            }
            SourceKind::Quaver => {
                library::scan_quaver(&s.path, &opts.scan_cache.with_file_name("quaver"))
            }
        };
        let mania: Vec<_> = found
            .into_iter()
            .filter(|m| m.is_mania() && (opts.keys == 0 || m.keys == opts.keys))
            .collect();
        on_event(Event::Scanned {
            label: s.label.clone(),
            path: s.path.clone(),
            maps: mania.len(),
        });
        maps.extend(mania);
    }
    if let Err(e) = scan_cache.save(&opts.scan_cache) {
        on_event(Event::Warning(format!(
            "could not write {}: {e}",
            opts.scan_cache.display()
        )));
    }
    if let Some(n) = opts.limit {
        maps.truncate(n);
    }

    // 2. Cached / to-do.
    let cache = load_cache(&opts.cache);
    let mut results: Vec<Option<Result<DanResult, String>>> = vec![None; maps.len()];
    let mut todo = Vec::new();
    for (i, m) in maps.iter().enumerate() {
        match cache_key(&m.path).and_then(|k| cache.get(&k)) {
            Some(raw) => results[i] = Some(Ok(DanResult::from_payload(raw.clone()))),
            None => todo.push(i),
        }
    }
    drop(cache);

    // Results cached before osu! stars were added: compute just the stars and
    // append the updated entry (later lines win when the cache is loaded).
    let missing: Vec<usize> = results
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r, Some(Ok(d)) if d.raw.get(STARS_KEY).is_none()))
        .map(|(i, _)| i)
        .collect();
    if !missing.is_empty() {
        let threads = opts.jobs.clamp(1, 32);
        let chunk = missing.len().div_ceil(threads);
        let maps_ref = &maps;
        let found: Vec<(usize, Option<f64>)> = std::thread::scope(|s| {
            let handles: Vec<_> = missing
                .chunks(chunk)
                .map(|part| {
                    s.spawn(move || {
                        part.iter()
                            .map(|&i| {
                                crate::pause::wait();
                                (i, stars::osu_stars(&maps_ref[i].path))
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
        let mut out = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&opts.cache)
            .ok();
        for (i, s) in found {
            if let Some(Ok(d)) = results[i].as_mut() {
                set_stars(d, s);
                if let (Some(f), Some(key)) = (out.as_mut(), cache_key(&maps[i].path)) {
                    let _ = writeln!(f, "{}", serde_json::json!({ "key": key, "raw": d.raw }));
                }
            }
        }
    }

    let total = todo.len();
    on_event(Event::Planned {
        total: maps.len(),
        cached: maps.len() - total,
        todo: total,
    });

    // 3. Analyze in parallel (one engine per worker thread).
    if total > 0 {
        if let Some(dir) = opts.cache.parent().filter(|d| !d.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(dir);
        }
        let queue = Arc::new(Mutex::new(todo.into_iter()));
        let done = AtomicUsize::new(0);
        let (tx, rx) = mpsc::channel::<(usize, Result<DanResult, String>)>();
        let paths: Vec<PathBuf> = maps.iter().map(|m| m.path.clone()).collect();
        std::thread::scope(|scope| {
            for _ in 0..opts.jobs.max(1).min(total) {
                let (queue, tx, paths, done) = (queue.clone(), tx.clone(), &paths, &done);
                scope.spawn(move || {
                    let started = match &opts.sidecar {
                        Some(cfg) => DanEngine::start(cfg),
                        None => Ok(DanEngine::native()),
                    };
                    let mut engine = match started {
                        Ok(e) => e,
                        Err(e) => {
                            on_event(Event::Warning(e.to_string()));
                            return;
                        }
                    };
                    while !cancel.load(Ordering::Relaxed) {
                        crate::pause::wait();
                        let Some(i) = queue.lock().unwrap().next() else {
                            break;
                        };
                        let r = if opts.all_sets {
                            engine.analyze_all_sets(&paths[i], 1.0)
                        } else {
                            engine.analyze(&paths[i], 1.0)
                        };
                        let r = r.map(|mut d| {
                            set_stars(&mut d, stars::osu_stars(&paths[i]));
                            d
                        });
                        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                        on_event(Event::Progress { done: n, total });
                        if tx.send((i, r.map_err(|e| e.to_string()))).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            let mut cache_out = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&opts.cache)
                .ok();
            for (i, r) in rx {
                if let (Ok(d), Some(f), Some(key)) =
                    (&r, cache_out.as_mut(), cache_key(&maps[i].path))
                {
                    let _ = writeln!(f, "{}", serde_json::json!({ "key": key, "raw": d.raw }));
                }
                results[i] = Some(r);
            }
        });
    }

    maps.into_iter()
        .zip(results)
        .map(|(map, r)| Rated {
            map,
            result: r.unwrap_or_else(|| Err("not analyzed".into())),
        })
        .collect()
}

fn csv(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// CSV of the rated maps, sorted by dan position.
pub fn to_csv(rated: &[Rated]) -> String {
    let mut rows: Vec<(&MapInfo, &DanResult)> = rated
        .iter()
        .filter_map(|r| r.result.as_ref().ok().map(|d| (&r.map, d)))
        .collect();
    rows.sort_by(|a, b| a.1.dp.unwrap_or(-1.0).total_cmp(&b.1.dp.unwrap_or(-1.0)));
    let mut out = String::from("reform,dp,confidence,celestial,signicial,shoegazer,ln_course,role,keys,ln_ratio,osu_stars,msd,artist,title,version,path\n");
    for (m, d) in &rows {
        let o = |s: &Option<String>| csv(s.as_deref().unwrap_or(""));
        let f = |x: Option<f64>| x.map(|v| format!("{v:.2}")).unwrap_or_default();
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{:.2},{},{},{},{},{},{}\n",
            o(&d.reform),
            f(d.dp),
            f(d.confidence),
            o(&d.celestial),
            o(&d.signicial),
            o(&d.shoegazer),
            o(&d.ln_course),
            o(&d.primary_role),
            m.keys,
            m.ln_ratio(),
            f(osu_stars(d)),
            f(d.overall_msd),
            csv(&m.artist),
            csv(&m.title),
            csv(&m.version),
            csv(&m.path.display().to_string()),
        ));
    }
    out
}

/// Maps per Reform dan, in dan order: (label, count).
pub fn summary(rated: &[Rated]) -> Vec<(String, usize)> {
    let mut rows: Vec<&DanResult> = rated
        .iter()
        .filter_map(|r| r.result.as_ref().ok())
        .collect();
    rows.sort_by(|a, b| a.dp.unwrap_or(-1.0).total_cmp(&b.dp.unwrap_or(-1.0)));
    let mut order: Vec<(String, usize)> = Vec::new();
    for d in rows {
        let Some(label) = &d.reform else { continue };
        match order.iter_mut().find(|(l, _)| l == label) {
            Some(e) => e.1 += 1,
            None => order.push((label.clone(), 1)),
        }
    }
    order
}
