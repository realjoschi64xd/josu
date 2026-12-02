use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::Instant;

use josu_core::batch::{self, Event, Options, Source, SourceKind};
use josu_core::dan::DanConfig;
use josu_core::library;

const USAGE: &str = "\
josu dans - estimate dans for every osu!mania map (DanOverlay's estimator)

USAGE:
  josu dans [OPTIONS]

OPTIONS:
  --songs <DIR>    osu! stable Songs folder (repeatable)
  --lazer <DIR>    osu! lazer `files` folder (repeatable)
  --etterna <DIR>  Etterna / StepMania `Songs` folder (.sm, .ssc; repeatable)
  --quaver <DIR>   Quaver `Songs` folder (.qua; repeatable)
  --keys <N>       only N-key maps (default 4; 0 = all)
  --jobs <N>       maps to analyze in parallel (default: CPU count)
  --limit <N>      only analyze the first N maps
  --out <FILE>     CSV output (default dans.csv), sorted by dan
  --cache <FILE>   result cache (default dans_cache.jsonl)
  --scan-cache <FILE>  which library files are maps (default josu_scan_cache.jsonl);
                   makes re-scans near-instant
  --engine <E>     native (default: Rust port, no Python) or sidecar (runs
                   DanOverlay's Python code; needs Python + numpy)
  --python <EXE>   Python interpreter for the sidecar (default: python, or $JOSU_PYTHON)
  --all-sets       also fill Signicial / Shoegazer / LN Course on 4K maps
                   (runs DanOverlay's legacy engine too)

With no --songs/--lazer/--etterna/--quaver, the default osu! locations are used.";

struct Args {
    songs: Vec<PathBuf>,
    lazer: Vec<PathBuf>,
    etterna: Vec<PathBuf>,
    quaver: Vec<PathBuf>,
    keys: u8,
    jobs: usize,
    limit: Option<usize>,
    out: PathBuf,
    cache: PathBuf,
    scan_cache: PathBuf,
    python: Option<PathBuf>,
    all_sets: bool,
    sidecar: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    match it.next().as_deref() {
        Some("dans") => {}
        Some("-h" | "--help") | None => return Err(USAGE.into()),
        Some(other) => return Err(format!("unknown command `{other}`\n\n{USAGE}")),
    }
    let mut a = Args {
        songs: vec![],
        lazer: vec![],
        etterna: vec![],
        quaver: vec![],
        keys: 4,
        jobs: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4),
        limit: None,
        out: "dans.csv".into(),
        cache: "dans_cache.jsonl".into(),
        scan_cache: "josu_scan_cache.jsonl".into(),
        python: None,
        all_sets: false,
        sidecar: false,
    };
    while let Some(flag) = it.next() {
        let mut val = || it.next().ok_or_else(|| format!("{flag} needs a value"));
        let num = |s: String| {
            s.parse::<usize>()
                .map_err(|_| format!("{flag}: not a number: {s}"))
        };
        match flag.as_str() {
            "--songs" => a.songs.push(val()?.into()),
            "--lazer" => a.lazer.push(val()?.into()),
            "--etterna" => a.etterna.push(val()?.into()),
            "--quaver" => a.quaver.push(val()?.into()),
            "--keys" => a.keys = num(val()?)? as u8,
            "--jobs" => a.jobs = num(val()?)?.max(1),
            "--limit" => a.limit = Some(num(val()?)?),
            "--out" => a.out = val()?.into(),
            "--cache" => a.cache = val()?.into(),
            "--scan-cache" => a.scan_cache = val()?.into(),
            "--python" => a.python = Some(val()?.into()),
            "--all-sets" => a.all_sets = true,
            "--engine" => match val()?.as_str() {
                "native" => a.sidecar = false,
                "sidecar" | "python" => a.sidecar = true,
                other => {
                    return Err(format!(
                        "--engine: expected native or sidecar, got `{other}`"
                    ))
                }
            },
            "-h" | "--help" => return Err(USAGE.into()),
            _ => return Err(format!("unknown option `{flag}`\n\n{USAGE}")),
        }
    }
    Ok(a)
}

/// Folder holding `sidecar/` and `third_party/`: $JOSU_ROOT, else walk up from the exe, else cwd.
fn josu_root() -> PathBuf {
    if let Some(r) = std::env::var_os("JOSU_ROOT") {
        return r.into();
    }
    let has = |p: &Path| p.join("sidecar").join("dan_sidecar.py").is_file();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(found) = exe.ancestors().find(|p| has(p)) {
            return found.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_default()
}

fn main() {
    let mut args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };
    let mut sources: Vec<Source> = args
        .songs
        .iter()
        .map(|p| Source {
            label: "stable".into(),
            path: p.clone(),
            kind: SourceKind::Stable,
        })
        .chain(args.lazer.iter().map(|p| Source {
            label: "lazer".into(),
            path: p.clone(),
            kind: SourceKind::Lazer,
        }))
        .chain(args.etterna.iter().map(|p| Source {
            label: "etterna".into(),
            path: p.clone(),
            kind: SourceKind::Etterna,
        }))
        .chain(args.quaver.iter().map(|p| Source {
            label: "quaver".into(),
            path: p.clone(),
            kind: SourceKind::Quaver,
        }))
        .collect();
    if sources.is_empty() {
        sources = library::default_locations()
            .into_iter()
            .map(|(label, path, lazer)| Source {
                label,
                path,
                kind: if lazer {
                    SourceKind::Lazer
                } else {
                    SourceKind::Stable
                },
            })
            .collect();
    }
    if sources.is_empty() {
        eprintln!("no osu! library found; pass --songs <DIR> or --lazer <DIR>");
        std::process::exit(1);
    }
    if args.all_sets && args.cache == Path::new("dans_cache.jsonl") {
        args.cache = "dans_cache_all.jsonl".into();
    }
    let sidecar = args.sidecar.then(|| {
        let mut cfg = DanConfig::from_root(&josu_root());
        if let Some(py) = &args.python {
            cfg.python = py.clone();
        }
        cfg
    });
    let opts = Options {
        sources,
        keys: args.keys,
        all_sets: args.all_sets,
        jobs: args.jobs,
        limit: args.limit,
        cache: args.cache.clone(),
        scan_cache: args.scan_cache.clone(),
        sidecar,
    };

    let t0 = Instant::now();
    let t1 = Mutex::new(Instant::now());
    let on_event = |e: Event| match e {
        Event::Scanned { label, path, maps } => {
            eprintln!("{label}: {maps} mania maps in {}", path.display())
        }
        Event::Planned {
            total,
            cached,
            todo,
        } => {
            eprintln!(
                "scanned in {:.1}s, {total} maps to rate",
                t0.elapsed().as_secs_f32()
            );
            eprintln!("{cached} cached, {todo} to analyze with {} jobs", args.jobs);
            *t1.lock().unwrap() = Instant::now();
        }
        Event::Progress { done, total } => {
            if done % 25 == 0 || done == total {
                eprint!("\r  {done}/{total}");
            }
            if done == total {
                eprintln!(
                    "\n  analyzed in {:.1}s",
                    t1.lock().unwrap().elapsed().as_secs_f32()
                );
            }
        }
        Event::Warning(w) => eprintln!("{w}"),
    };
    let rated = batch::run(&opts, &on_event, &AtomicBool::new(false));

    if let Err(e) = fs::write(&args.out, batch::to_csv(&rated)) {
        eprintln!("could not write {}: {e}", args.out.display());
        std::process::exit(1);
    }
    let ok = rated.iter().filter(|r| r.result.is_ok()).count();
    eprintln!("\nmaps per Reform dan:");
    for (label, n) in batch::summary(&rated) {
        eprintln!("  {label:<10} {n}");
    }
    eprintln!(
        "\n{} rated, {} skipped (out of range or failed) -> {}",
        ok,
        rated.len() - ok,
        args.out.display()
    );
}
