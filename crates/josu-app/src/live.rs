//! A tosu-compatible live data API, so stream overlays and other apps made
//! for tosu / gosumemory can show what josu is playing.
//!
//! tosu reads osu!'s memory, so it can't see josu. Instead josu serves the
//! same endpoints on 127.0.0.1:24050 (or the next free port if tosu is
//! running):
//!
//! - `ws://…/ws` and `GET /json`: gosumemory / tosu v1 format
//! - `ws://…/websocket/v2` and `GET /json/v2`: tosu v2 format
//! - `GET /files/beatmap/{background,audio,file}` and `/Songs/…`: the
//!   current map's files
//!
//! Only the fields that make sense for josu are filled; the rest have their
//! usual defaults so overlays don't break.

use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const PORT: u16 = 24050;

/// What josu is showing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Library,
    Playing,
    Results,
}

#[derive(Clone, Default)]
pub struct MapState {
    pub path: PathBuf,
    pub background: Option<PathBuf>,
    pub audio: Option<PathBuf>,
    pub artist: String,
    pub title: String,
    pub version: String,
    pub creator: String,
    pub beatmap_id: i64,
    pub set_id: i64,
    pub keys: u32,
    pub od: f64,
    pub hp: f64,
    pub stars: f64,
    /// (min, max, main)
    pub bpm: (f64, f64, f64),
    pub first_ms: f64,
    pub last_ms: f64,
    pub notes: u32,
    pub holds: u32,
}

#[derive(Clone, Default)]
pub struct PlayState {
    pub time_ms: f64,
    /// MAX, 300, 200, 100, 50, miss
    pub counts: [u32; 6],
    pub combo: u32,
    pub max_combo: u32,
    pub accuracy: f64,
    pub unstable_rate: f64,
    pub hit_errors: Vec<f64>,
    pub keys_down: [bool; 4],
    pub key_counts: [u32; 4],
    pub pp: f64,
    pub pp_fc: f64,
    /// Rank from the start of the play ("SS", "S", "A"…).
    pub rank: &'static str,
    pub failed: bool,
}

pub struct Snapshot {
    pub screen: Screen,
    pub player: String,
    pub map: Option<Arc<MapState>>,
    pub play: Option<PlayState>,
    /// For live pp.
    pub pp: Option<Arc<PpMap>>,
}

/// The map as rosu-pp needs it.
pub struct PpMap {
    pub beatmap: rosu_pp::Beatmap,
    pub attrs: rosu_pp::any::DifficultyAttributes,
}

impl PpMap {
    fn set(p: rosu_pp::Performance<'_>, c: [u32; 6]) -> f64 {
        p.lazer(false)
            .n_geki(c[0])
            .n300(c[1])
            .n_katu(c[2])
            .n100(c[3])
            .n50(c[4])
            .misses(c[5])
            .calculate()
            .pp()
    }

    /// pp so far (the part played so far, as if the map ended there), and pp
    /// if the rest is all MAX and the misses had been 300s.
    fn pp(&self, c: [u32; 6], total: u32) -> (f64, f64) {
        let judged: u32 = c.iter().sum();
        let now = if judged > 0 {
            Self::set(
                rosu_pp::Performance::new(&self.beatmap).passed_objects(judged),
                c,
            )
        } else {
            0.0
        };
        let mut fc = c;
        fc[1] += fc[5];
        fc[5] = 0;
        fc[0] += total.saturating_sub(judged);
        (
            now,
            Self::set(rosu_pp::Performance::new(self.attrs.clone()), fc),
        )
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// osu!mania rank letter for an accuracy.
pub fn rank(acc: f64) -> &'static str {
    match acc {
        a if a >= 100.0 => "SS",
        a if a > 95.0 => "S",
        a if a > 90.0 => "A",
        a if a > 80.0 => "B",
        a if a > 70.0 => "C",
        _ => "D",
    }
}

/// osu!'s score out of 1,000,000 from the judgements so far (no mods).
pub fn score(counts: &[u32; 6], total: u32) -> u64 {
    let pts = [320.0, 300.0, 200.0, 100.0, 50.0, 0.0];
    let got: f64 = counts.iter().zip(pts).map(|(n, p)| *n as f64 * p).sum();
    if total == 0 {
        return 0;
    }
    (1_000_000.0 * got / (total as f64 * 320.0)).round() as u64
}

/// The latest snapshot, and the JSON made from it. josu's window only leaves
/// snapshots here; the JSON and pp are worked out on a client's own thread
/// when it asks, so they cost the player nothing.
struct Shared {
    /// The snapshot, its number and when it was taken.
    snap: Mutex<(Arc<Snapshot>, u64, u64)>,
    json: Mutex<Rendered>,
}

#[derive(Default)]
struct Rendered {
    of: Option<u64>,
    v1: String,
    v2: Value,
    /// pp by the map and judgements it was worked out for.
    pp: Option<(Arc<PpMap>, [u32; 6], (f64, f64))>,
}

impl Shared {
    /// (v1, v2, the map's files) for the latest snapshot.
    fn get(&self) -> Option<(String, String, Files)> {
        // The JSON first, so two clients can't put an older one back.
        let mut r = self.json.lock().ok()?;
        let (snap, num, at) = self.snap.lock().ok()?.clone();
        if r.of != Some(num) {
            let mut s = Snapshot {
                screen: snap.screen,
                player: snap.player.clone(),
                map: snap.map.clone(),
                play: snap.play.clone(),
                pp: None,
            };
            if let (Some(p), Some(m)) = (s.play.as_mut(), &snap.pp) {
                let known =
                    r.pp.as_ref()
                        .filter(|(k, c, _)| Arc::ptr_eq(k, m) && *c == p.counts);
                let pp = match known {
                    Some((_, _, pp)) => *pp,
                    None => {
                        let total = s.map.as_ref().map_or(0, |m| m.notes);
                        let pp = m.pp(p.counts, total);
                        r.pp = Some((m.clone(), p.counts, pp));
                        pp
                    }
                };
                (p.pp, p.pp_fc) = pp;
            }
            r.v1 = v1(&s).to_string();
            r.v2 = v2(&s);
            r.v2["sampleUtcMs"] = json!(at);
            r.of = Some(num);
        }
        if snap.screen != Screen::Playing {
            // Nothing moves off the play screen, so it holds for now.
            r.v2["sampleUtcMs"] = json!(now_ms());
        }
        let files = snap
            .map
            .as_ref()
            .map(|m| Files {
                osu: Some(m.path.clone()),
                background: m.background.clone(),
                audio: m.audio.clone(),
            })
            .unwrap_or_default();
        Some((r.v1.clone(), r.v2.to_string(), files))
    }
}

#[derive(Default, Clone)]
struct Files {
    osu: Option<PathBuf>,
    background: Option<PathBuf>,
    audio: Option<PathBuf>,
}

pub struct Live {
    shared: Arc<Shared>,
    /// The ports being served, or why none could be opened.
    status: Arc<Mutex<Result<Vec<u16>, String>>>,
}

fn serve_on(l: TcpListener, shared: Arc<Shared>) {
    std::thread::spawn(move || {
        for stream in l.incoming().flatten() {
            let s = shared.clone();
            std::thread::spawn(move || {
                let _ = handle(stream, s);
            });
        }
    });
}

impl Live {
    pub fn start() -> Live {
        let first = Snapshot {
            screen: Screen::Library,
            player: String::new(),
            map: None,
            play: None,
            pp: None,
        };
        let shared = Arc::new(Shared {
            snap: Mutex::new((Arc::new(first), 0, now_ms())),
            json: Mutex::default(),
        });
        let mut status = Err("no free port".to_string());
        for port in PORT..PORT + 10 {
            match TcpListener::bind(("127.0.0.1", port)) {
                Ok(l) => {
                    serve_on(l, shared.clone());
                    status = Ok(vec![port]);
                    break;
                }
                Err(e) => status = Err(e.to_string()),
            }
        }
        let status = Arc::new(Mutex::new(status));
        // When tosu has 24050, take it over as soon as tosu closes, so apps
        // using the default address see josu.
        if !matches!(&*status.lock().unwrap(), Ok(p) if p.contains(&PORT)) {
            let (shared, status) = (shared.clone(), status.clone());
            std::thread::spawn(move || loop {
                std::thread::sleep(Duration::from_secs(3));
                if let Ok(l) = TcpListener::bind(("127.0.0.1", PORT)) {
                    serve_on(l, shared);
                    if let Ok(mut st) = status.lock() {
                        match &mut *st {
                            Ok(ports) => ports.insert(0, PORT),
                            st => *st = Ok(vec![PORT]),
                        }
                    }
                    return;
                }
            });
        }
        Live { shared, status }
    }

    /// The ports being served (24050 first when josu has it).
    pub fn status(&self) -> Result<Vec<u16>, String> {
        self.status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| Err("stopped".into()))
    }

    pub fn update(&self, snap: Snapshot) {
        let snap = Arc::new(snap);
        if let Ok(mut s) = self.shared.snap.lock() {
            *s = (snap, s.1 + 1, now_ms());
        }
    }
}

fn name(p: &Option<PathBuf>) -> String {
    p.as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn folder(m: &MapState) -> (String, String) {
    let dir = m.path.parent().unwrap_or(Path::new(""));
    (
        dir.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        dir.to_string_lossy().into_owned(),
    )
}

fn hits_v1(p: &PlayState) -> Value {
    let c = &p.counts;
    json!({
        "300": c[1], "geki": c[0], "100": c[3], "katu": c[2], "50": c[4], "0": c[5],
        "sliderBreaks": 0,
        "grade": { "current": p.rank, "maxThisPlay": p.rank },
        "unstableRate": p.unstable_rate,
        "hitErrorArray": p.hit_errors,
    })
}

/// gosumemory / tosu v1.
fn v1(s: &Snapshot) -> Value {
    let state = match s.screen {
        Screen::Library => 5,
        Screen::Playing => 2,
        Screen::Results => 7,
    };
    let m = s.map.clone().unwrap_or_default();
    let p = s.play.clone().unwrap_or_default();
    let (dir, _) = folder(&m);
    let bg = name(&m.background);
    let total = m.notes;
    let score = score(&p.counts, total);
    json!({
        "settings": {
            "showInterface": false,
            "folders": { "game": "", "skin": "", "songs": "" }
        },
        "menu": {
            "mainMenu": { "bassDensity": 0 },
            "state": state,
            "gameMode": 3,
            "isChatEnabled": 0,
            "bm": {
                "time": { "firstObj": m.first_ms, "current": p.time_ms, "full": m.last_ms, "mp3": m.last_ms },
                "id": m.beatmap_id,
                "set": m.set_id,
                "md5": "",
                "rankedStatus": 0,
                "metadata": {
                    "artist": m.artist, "artistOriginal": m.artist,
                    "title": m.title, "titleOriginal": m.title,
                    "mapper": m.creator, "difficulty": m.version
                },
                "stats": {
                    "AR": 0, "CS": m.keys, "OD": m.od, "HP": m.hp,
                    "SR": m.stars, "fullSR": m.stars,
                    "BPM": { "common": m.bpm.2, "min": m.bpm.0, "max": m.bpm.1 },
                    "maxCombo": m.notes,
                    "memoryAR": 0, "memoryCS": m.keys, "memoryOD": m.od, "memoryHP": m.hp
                },
                "path": {
                    "full": format!("{dir}/{bg}"),
                    "folder": dir,
                    "file": name(&Some(m.path.clone())),
                    "bg": bg,
                    "audio": name(&m.audio)
                }
            },
            "mods": { "num": 0, "str": "NM" },
            "pp": { "100": 0, "99": 0, "98": 0, "97": 0, "96": 0, "95": 0, "strains": [] }
        },
        "gameplay": {
            "gameMode": 3,
            "name": s.player,
            "score": score,
            "accuracy": p.accuracy,
            "combo": { "current": p.combo, "max": p.max_combo },
            "hp": { "normal": 200, "smooth": 200 },
            "hits": hits_v1(&p),
            "pp": { "current": p.pp, "fc": p.pp_fc, "maxThisPlay": p.pp },
            "keyOverlay": {
                "k1": { "isPressed": p.keys_down[0], "count": p.key_counts[0] },
                "k2": { "isPressed": p.keys_down[1], "count": p.key_counts[1] },
                "m1": { "isPressed": p.keys_down[2], "count": p.key_counts[2] },
                "m2": { "isPressed": p.keys_down[3], "count": p.key_counts[3] }
            },
            "leaderboard": { "hasLeaderboard": false, "isVisible": false, "ourplayer": {}, "slots": [] }
        },
        "resultsScreen": {
            "name": s.player,
            "score": score,
            "maxCombo": p.max_combo,
            "mods": { "num": 0, "str": "NM" },
            "300": p.counts[1], "geki": p.counts[0], "100": p.counts[3],
            "katu": p.counts[2], "50": p.counts[4], "0": p.counts[5]
        },
        "tourney": {}
    })
}

/// tosu v2.
fn v2(s: &Snapshot) -> Value {
    let (num, name_) = match s.screen {
        Screen::Library => (5, "selectPlay"),
        Screen::Playing => (2, "play"),
        Screen::Results => (7, "resultScreen"),
    };
    let m = s.map.clone().unwrap_or_default();
    let p = s.play.clone().unwrap_or_default();
    let (_, dir) = folder(&m);
    let total = m.notes;
    let score = score(&p.counts, total);
    let c = &p.counts;
    let hits = json!({
        "0": c[5], "50": c[4], "100": c[3], "300": c[1], "geki": c[0], "katu": c[2],
        "sliderBreaks": 0, "sliderEndHits": 0, "sliderTickHits": 0
    });
    let mods = json!({ "checksum": "", "number": 0, "name": "", "array": [], "rate": 1 });
    let key = |i: usize| json!({ "isPressed": p.keys_down[i], "count": p.key_counts[i] });
    json!({
        "client": "josu",
        // Generic game-telemetry fields (OnChart and similar tools read
        // these next to tosu's own): song position, rate, pause state and
        // when the sample was taken.
        "game": "osu",
        "time": { "current": p.time_ms, "full": m.last_ms },
        "rate": 1.0,
        "paused": false,
        "audioPlaying": s.screen == Screen::Playing,
        "sampleUtcMs": now_ms(),
        "server": "",
        "state": { "number": num, "name": name_ },
        "session": { "playTime": 0, "playCount": 0 },
        "settings": {
            "interfaceVisible": false, "replayUIVisible": false, "chatVisibilityStatus": { "number": 0, "name": "hidden" },
            "leaderboard": { "visible": false, "type": { "number": 0, "name": "" } },
            "progressBar": { "number": 0, "name": "" },
            "bassDensity": 0,
            "resolution": { "fullscreen": false, "width": 0, "height": 0, "widthFullscreen": 0, "heightFullscreen": 0 },
            "client": { "updateAvailable": false, "branch": 0, "version": "" },
            "scoreMeter": { "type": { "number": 0, "name": "" }, "size": 1 },
            "cursor": { "useSkinCursor": false, "autoSize": false, "size": 1 },
            "mouse": { "rawInput": false, "disableButtons": false, "disableWheel": false, "sensitivity": 1 },
            "mania": { "speedBPMScale": false, "usePerBeatmapSpeedScale": false },
            "sort": { "number": 0, "name": "" },
            "group": { "number": 0, "name": "" },
            "skin": { "useDefaultSkinInEditor": false, "ignoreBeatmapSkins": false, "tintSliderBall": false, "useTaikoSkin": false, "name": "" },
            "mode": { "number": 3, "name": "mania" },
            "audio": { "ignoreBeatmapSounds": false, "useSkinSamples": false, "volume": { "master": 100, "music": 100, "effect": 100 }, "offset": { "universal": 0 } },
            "background": { "dim": 100, "video": false, "storyboard": false },
            "keybinds": { "osu": {}, "fruits": {}, "taiko": {}, "quickRetry": "" }
        },
        "profile": {
            "userStatus": { "number": 0, "name": "" }, "banchoStatus": { "number": 0, "name": "" },
            "id": 0, "name": s.player, "mode": { "number": 3, "name": "mania" },
            "rankedScore": 0, "level": 0, "accuracy": 0, "pp": 0, "playCount": 0, "globalRank": 0,
            "countryCode": { "number": 0, "name": "" }, "backgroundColour": ""
        },
        "beatmap": {
            "isConvert": false,
            "isKiai": false,
            "isBreak": false,
            "isEmpty": s.map.is_none(),
            "time": { "live": p.time_ms, "firstObject": m.first_ms, "lastObject": m.last_ms, "mp3Length": m.last_ms },
            "status": { "number": 0, "name": "unknown" },
            "checksum": "",
            "id": m.beatmap_id,
            "set": m.set_id,
            "mode": { "number": 3, "name": "mania" },
            "artist": m.artist, "artistUnicode": m.artist,
            "title": m.title, "titleUnicode": m.title,
            "mapper": m.creator, "version": m.version,
            "stats": {
                "stars": { "live": m.stars, "total": m.stars },
                "ar": { "original": 0, "converted": 0 },
                "cs": { "original": m.keys, "converted": m.keys },
                "od": { "original": m.od, "converted": m.od },
                "hp": { "original": m.hp, "converted": m.hp },
                "bpm": { "realtime": m.bpm.2, "common": m.bpm.2, "min": m.bpm.0, "max": m.bpm.1 },
                "objects": { "circles": m.notes - m.holds, "sliders": 0, "spinners": 0, "holds": m.holds, "total": m.notes },
                "maxCombo": m.notes
            }
        },
        "play": {
            "playerName": s.player,
            "mode": { "number": 3, "name": "mania" },
            "score": score,
            "accuracy": p.accuracy,
            "healthBar": { "normal": 100, "smooth": 100 },
            "hits": hits,
            "hitErrorArray": p.hit_errors,
            "combo": { "current": p.combo, "max": p.max_combo },
            "mods": mods,
            "rank": { "current": p.rank, "maxThisPlay": p.rank },
            "pp": { "current": p.pp, "fc": p.pp_fc, "maxAchieved": p.pp, "maxAchievable": p.pp_fc, "detailed": null },
            "unstableRate": p.unstable_rate,
            "failed": p.failed,
            "paused": false
        },
        "leaderboard": [],
        "performance": { "accuracy": {}, "graph": { "series": [], "xaxis": [] } },
        "resultsScreen": {
            "scoreId": 0,
            "playerName": s.player,
            "mode": { "number": 3, "name": "mania" },
            "score": score,
            "accuracy": p.accuracy,
            "name": s.player,
            "hits": hits,
            "mods": mods,
            "maxCombo": p.max_combo,
            "rank": p.rank,
            "pp": { "current": p.pp, "fc": p.pp_fc },
            "createdAt": ""
        },
        "folders": { "game": "", "skin": "", "songs": "", "beatmap": dir },
        "files": {
            "beatmap": name(&Some(m.path.clone())),
            "background": name(&m.background),
            "audio": name(&m.audio)
        },
        "directPath": {
            "beatmapFile": m.path.to_string_lossy(),
            "beatmapBackground": m.background.as_ref().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default(),
            "beatmapAudio": m.audio.as_ref().map(|b| b.to_string_lossy().into_owned()).unwrap_or_default(),
            "beatmapFolder": dir,
            "skinFolder": ""
        },
        "keys": { "k1": key(0), "k2": key(1), "m1": key(2), "m2": key(3) },
        "tourney": null
    })
}

// ------------------------------------------------------------------ server

fn handle(mut stream: TcpStream, shared: Arc<Shared>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    // Look at the request without consuming it, so a websocket handshake
    // can still be read by tungstenite.
    let mut buf = [0u8; 8192];
    let mut n = 0;
    for _ in 0..50 {
        n = stream.peek(&mut buf)?;
        if n == 0 || buf[..n].windows(4).any(|w| w == b"\r\n\r\n") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
    let path = req
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .split('?')
        .next()
        .unwrap_or("/")
        .to_string();
    let path = percent_decode(&path);
    let websocket = req.lines().any(|l| {
        l.to_ascii_lowercase().starts_with("upgrade:")
            && l.to_ascii_lowercase().contains("websocket")
    });
    if websocket {
        let v2 = path.starts_with("/websocket/v2");
        let mut ws = match tungstenite::accept(stream) {
            Ok(ws) => ws,
            Err(_) => return Ok(()),
        };
        ws.get_mut()
            .set_read_timeout(Some(Duration::from_millis(1)))?;
        loop {
            let msg = match shared.get() {
                Some((j1, j2, _)) => {
                    if v2 {
                        j2
                    } else {
                        j1
                    }
                }
                None => return Ok(()),
            };
            if ws.send(tungstenite::Message::text(msg)).is_err() {
                return Ok(());
            }
            // Drain anything the client sends (commands are ignored).
            loop {
                match ws.read() {
                    Ok(tungstenite::Message::Close(_)) => return Ok(()),
                    Ok(_) => continue,
                    Err(tungstenite::Error::Io(e))
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        break
                    }
                    Err(_) => return Ok(()),
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    // Plain HTTP: consume the request first.
    let _ = stream.read(&mut buf);
    let Some((v1, v2, files)) = shared.get() else {
        return Ok(());
    };
    let file = |p: &Option<PathBuf>| p.as_ref().and_then(|p| std::fs::read(p).ok());
    let (status, ctype, body): (&str, &str, Vec<u8>) = match path.as_str() {
        "/json" | "/json/v1" => ("200 OK", "application/json", v1.into_bytes()),
        "/json/v2" => ("200 OK", "application/json", v2.into_bytes()),
        "/files/beatmap/background" => serve(file(&files.background), &files.background),
        "/files/beatmap/audio" => serve(file(&files.audio), &files.audio),
        "/files/beatmap/file" => serve(file(&files.osu), &files.osu),
        p if p.starts_with("/Songs/") || p.starts_with("/files/beatmap/") => {
            // Overlays ask for "<folder>/<file>"; only the current map's
            // files are served.
            let last = p.rsplit('/').next().unwrap_or("");
            let pick = [&files.background, &files.audio, &files.osu]
                .into_iter()
                .find(|f| name(f) == last && !last.is_empty())
                .cloned()
                .flatten();
            serve(pick.as_ref().and_then(|p| std::fs::read(p).ok()), &pick)
        }
        "/" => (
            "200 OK",
            "text/plain; charset=utf-8",
            b"josu live data (tosu-compatible): /json, /json/v2, ws /ws, ws /websocket/v2, /files/beatmap/background".to_vec(),
        ),
        _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&body)?;
    Ok(())
}

fn serve(body: Option<Vec<u8>>, path: &Option<PathBuf>) -> (&'static str, &'static str, Vec<u8>) {
    let Some(body) = body else {
        return ("404 Not Found", "text/plain", b"not found".to_vec());
    };
    // lazer files have no extension, so sniff the type.
    let ext = path
        .as_ref()
        .and_then(|p| p.extension())
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let ctype = match (ext.as_str(), body.get(..4)) {
        ("png", _) | (_, Some([0x89, b'P', b'N', b'G'])) => "image/png",
        ("jpg" | "jpeg", _) | (_, Some([0xFF, 0xD8, 0xFF, _])) => "image/jpeg",
        ("ogg", _) | (_, Some(b"OggS")) => "audio/ogg",
        ("mp3", _) | (_, Some([b'I', b'D', b'3', _])) => "audio/mpeg",
        ("wav", _) | (_, Some(b"RIFF")) => "audio/wav",
        ("osu", _) => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    ("200 OK", ctype, body)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_made_when_asked() {
        let map = |title: &str| {
            Some(Arc::new(MapState {
                title: title.into(),
                ..Default::default()
            }))
        };
        let snap = |screen, title: &str, time_ms| Snapshot {
            screen,
            player: "josu".into(),
            map: map(title),
            play: Some(PlayState {
                time_ms,
                ..Default::default()
            }),
            pp: None,
        };
        let shared = Arc::new(Shared {
            snap: Mutex::new((Arc::new(snap(Screen::Playing, "one", 5.0)), 0, 77)),
            json: Mutex::default(),
        });
        let live = Live {
            shared: shared.clone(),
            status: Arc::new(Mutex::new(Ok(vec![]))),
        };
        let v2 = || serde_json::from_str::<Value>(&shared.get().unwrap().1).unwrap();
        // While playing it carries the moment the snapshot was taken.
        assert_eq!(v2()["sampleUtcMs"], 77);
        assert_eq!(v2()["beatmap"]["title"], "one");
        live.update(snap(Screen::Results, "two", 9.0));
        assert_eq!(v2()["beatmap"]["title"], "two");
        assert_eq!(v2()["state"]["name"], "resultScreen");
        assert_ne!(v2()["sampleUtcMs"], 77);
    }
}
