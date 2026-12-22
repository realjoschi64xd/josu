//! josu desktop app: rate your osu!mania library and browse the dans.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "256"]

mod chart;
mod keys;
mod live;
mod play;
mod realm;
mod skills;
mod skin;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

use eframe::egui;
use egui_extras::{Column, TableBuilder};
use josu_core::batch::{self, Event, Options, Rated, Source, SourceKind};
use josu_core::library;
use serde::{Deserialize, Serialize};

fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| ".".into());
    base.join("josu")
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    stable: Vec<PathBuf>,
    lazer: Vec<PathBuf>,
    /// Etterna / StepMania Songs folders.
    etterna: Vec<PathBuf>,
    /// Etterna folders were looked for once (older settings files predate them).
    etterna_detected: bool,
    /// Quaver Songs folders.
    quaver: Vec<PathBuf>,
    /// Quaver folders were looked for once.
    quaver_detected: bool,
    /// 0 = all key counts.
    keys: u8,
    all_sets: bool,
    jobs: usize,
    rate_on_start: bool,
    /// Rate plays: the pitch goes up and down with the rate
    /// instead of staying the same.
    rate_pitch: bool,
    /// Hide filler difficulties packs ship so they show in the song list
    /// ("delete this", a handful of notes over the whole audio).
    hide_fillers: bool,
    /// Skills: leave vibro maps out of the suggestions.
    hide_vibro: bool,
    /// Library: only maps whose share of long notes (%) is in this range.
    ln_min: f64,
    ln_max: f64,
    /// Skills: a map counts as an LN map from this share of long notes (%).
    ln_skill_min: f64,
    /// Library: only maps whose share of notes off the main scroll speed (%)
    /// is in this range; Skills: an SV map from this share.
    sv_min: f64,
    sv_max: f64,
    sv_skill_min: f64,
    /// Player key per column (egui key names).
    play_keys: [String; 4],
    /// Ms a note takes to fall from the top to the hit line.
    scroll_ms: f64,
    /// Positive = notes later.
    offset_ms: f64,
    /// Nudge offset_ms toward the mean hit error after each play.
    auto_offset: bool,
    /// Play Etterna-only objects (mines, fakes, lifts) in charts that have them.
    allow_special: bool,
    volume: f32,
    /// Borderless fullscreen (F11).
    fullscreen: bool,
    skin: String,
    /// Follow the map's BPM changes and SV.
    sv: bool,
    /// Judging rules: "osu" or "etterna".
    rules: String,
    /// osu! rules: use each map's own OD instead of `od`.
    map_od: bool,
    od: f64,
    /// Etterna rules: judge 4-9 (9 = Justice).
    judge: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            stable: vec![],
            lazer: vec![],
            etterna: vec![],
            etterna_detected: false,
            quaver: vec![],
            quaver_detected: false,
            keys: 4,
            all_sets: true,
            jobs: std::thread::available_parallelism().map_or(4, |n| n.get()),
            rate_on_start: true,
            rate_pitch: false,
            hide_fillers: true,
            hide_vibro: true,
            ln_min: 0.0,
            ln_max: 100.0,
            ln_skill_min: 40.0,
            sv_min: 0.0,
            sv_max: 100.0,
            sv_skill_min: 20.0,
            play_keys: ["D", "F", "J", "K"].map(String::from),
            scroll_ms: 450.0,
            offset_ms: 0.0,
            auto_offset: true,
            allow_special: false,
            volume: 0.6,
            fullscreen: false,
            skin: "josu".into(),
            sv: true,
            rules: "osu".into(),
            map_od: true,
            od: 8.0,
            judge: 4,
        }
    }
}

const DEFAULT_KEYS: [egui::Key; 4] = [egui::Key::D, egui::Key::F, egui::Key::J, egui::Key::K];

fn load_skin(name: &str) -> skin::Skin {
    skin::Skin::load(name).unwrap_or_default()
}

impl Settings {
    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    fn load() -> Option<Self> {
        let s = std::fs::read_to_string(Self::path()).ok()?;
        serde_json::from_str(&s).ok()
    }

    fn save(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(data_dir())?;
        std::fs::write(
            Self::path(),
            serde_json::to_string_pretty(self).unwrap_or_default(),
        )
    }

    fn detect() -> Self {
        let mut s = Settings::default();
        for (_, p, lazer) in library::detect_locations() {
            if lazer {
                s.lazer.push(p)
            } else {
                s.stable.push(p)
            }
        }
        s.etterna = library::detect_etterna();
        s.etterna_detected = true;
        s.quaver = library::detect_quaver();
        s.quaver_detected = true;
        s
    }

    fn options(&self) -> Options {
        let sources = self
            .stable
            .iter()
            .map(|p| Source {
                label: "stable".into(),
                path: p.clone(),
                kind: SourceKind::Stable,
            })
            .chain(self.lazer.iter().map(|p| Source {
                label: "lazer".into(),
                path: p.clone(),
                kind: SourceKind::Lazer,
            }))
            .chain(self.etterna.iter().map(|p| Source {
                label: "etterna".into(),
                path: p.clone(),
                kind: SourceKind::Etterna,
            }))
            .chain(self.quaver.iter().map(|p| Source {
                label: "quaver".into(),
                path: p.clone(),
                kind: SourceKind::Quaver,
            }))
            .collect();
        let dir = data_dir();
        Options {
            sources,
            keys: self.keys,
            all_sets: self.all_sets,
            jobs: self.jobs.max(1),
            limit: None,
            cache: dir.join(if self.all_sets {
                "dans_cache_all.jsonl"
            } else {
                "dans_cache.jsonl"
            }),
            scan_cache: dir.join("scan_cache.jsonl"),
            sidecar: None,
        }
    }
}

/// Accept the osu! folder or the Songs folder for stable.
fn normalize_stable(p: PathBuf) -> PathBuf {
    let songs = p.join("Songs");
    if songs.is_dir() {
        songs
    } else {
        p
    }
}

/// Accept the lazer data folder or its `files` folder.
fn normalize_lazer(p: PathBuf) -> PathBuf {
    let files = p.join("files");
    if files.is_dir() {
        files
    } else {
        p
    }
}

enum Msg {
    Status(String),
    Progress(usize, usize),
    Done(Vec<Rated>, f32),
}

struct Job {
    rx: mpsc::Receiver<Msg>,
    cancel: Arc<AtomicBool>,
    progress: (usize, usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Library,
    Skills,
    Skin,
    Settings,
}

#[derive(Clone, Copy, PartialEq)]
enum SortKey {
    Dan,
    Dp,
    Stars,
    Msd,
    /// A dan set column, by its key in the result payload ("celestial", ...).
    Set(&'static str),
    Role,
    Skill,
    Keys,
    Ln,
    Sv,
    Game,
    Artist,
    Title,
    Difficulty,
    Pack,
    Mapper,
}

/// Sort value of one cell. `None` (empty cell) always sorts last.
#[derive(PartialEq, PartialOrd)]
enum SortVal {
    Num(f64),
    Text(String),
}

/// Stand-in title for a map whose file has none: the stable song folder's name
/// (what osu! stable shows), or a note that it's a lazer file.
fn untitled_label(path: &std::path::Path) -> String {
    let folder = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    let lazer_store = folder.len() == 2 && folder.chars().all(|c| c.is_ascii_hexdigit());
    if lazer_store || folder.is_empty() {
        "no title (lazer file)".into()
    } else {
        format!("no title · folder: {folder}")
    }
}

/// Position of a map within a dan set, from that set's `dp_*` value.
/// A filler difficulty: fewer than 20 notes, shorter than 5 seconds, or under
/// 0.3 notes per second over its length (a few notes stretched over a whole
/// pack's audio). Not a 30 s ranked minimum: unranked packs, rate edits and
/// dan test maps are often shorter and are real maps.
/// Which game a map comes from.
fn game_of(m: &josu_core::osu::MapInfo) -> &'static str {
    match &m.source {
        Some(p) if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("qua")) => "Quaver",
        Some(_) => "Etterna",
        None => "osu!",
    }
}

/// Etterna pack a chart belongs to: the folder above its song folder
/// (Songs/<pack>/<song>/chart.sm). Empty for osu! and Quaver maps.
fn pack_of(m: &josu_core::osu::MapInfo) -> &str {
    match &m.source {
        Some(p) if game_of(m) == "Etterna" => p
            .parent()
            .and_then(|song| song.parent())
            .and_then(|pack| pack.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or(""),
        _ => "",
    }
}

fn is_filler(r: &Rated) -> bool {
    let d = r.result.as_ref().ok();
    let notes = d
        .and_then(|d| d.raw.get("note_count"))
        .and_then(|v| v.as_f64())
        .unwrap_or(r.map.notes as f64);
    let secs = d
        .and_then(|d| d.raw.get("duration_s"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    notes < 20.0 || (secs > 0.0 && (secs < 5.0 || notes / secs < 0.3))
}

/// MSD skillsets, highest first (empty when MinaCalc gave nothing).
fn skillsets(d: &josu_core::dan::DanResult) -> Vec<(String, f64)> {
    let mut v: Vec<(String, f64)> = d
        .raw
        .get("skillsets")
        .and_then(|v| v.as_object())
        .map(|o| {
            o.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_f64()?)))
                .filter(|(_, x)| *x > 0.0)
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v
}

/// The skillset the map's MSD comes from.
fn top_skill(d: &josu_core::dan::DanResult) -> Option<String> {
    skillsets(d).into_iter().next().map(|(k, _)| k)
}

fn skills_tooltip(d: &josu_core::dan::DanResult) -> Option<String> {
    let v = skillsets(d);
    (!v.is_empty()).then(|| {
        v.iter()
            .map(|(k, x)| format!("{k}: {x:.2}"))
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn set_dp(d: &josu_core::dan::DanResult, set: &str) -> Option<f64> {
    let obj = d.raw.get(set)?.as_object()?;
    obj.iter()
        .find(|(k, _)| k.starts_with("dp"))
        .and_then(|(_, v)| v.as_f64())
}

/// A dropdown that narrows the library to one value ("All …" = no filter).
fn filter_combo(
    ui: &mut egui::Ui,
    id: &str,
    all: &str,
    current: &mut Option<String>,
    options: &[(String, usize)],
) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(current.clone().unwrap_or_else(|| all.into()))
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), all).clicked() {
                *current = None;
                changed = true;
            }
            for (label, n) in options {
                let sel = current.as_deref() == Some(label.as_str());
                if ui
                    .selectable_label(sel, format!("{label}  ({n})"))
                    .clicked()
                {
                    *current = Some(label.clone());
                    changed = true;
                }
            }
        });
    changed
}

struct App {
    tab: Tab,
    settings: Settings,
    /// What the window was last told to be.
    fullscreen: bool,
    settings_msg: String,
    rated: Vec<Rated>,
    summary: Vec<(String, usize)>,
    failed: usize,
    status: String,
    job: Option<Job>,
    search: String,
    dan_filter: Option<String>,
    role_filter: Option<String>,
    skill_filter: Option<String>,
    game_filter: Option<String>,
    game_counts: Vec<(String, usize)>,
    /// Roles / skills with how many maps have them (given the other filters).
    role_counts: Vec<(String, usize)>,
    skill_counts: Vec<(String, usize)>,
    sort: SortKey,
    sort_desc: bool,
    view: Vec<usize>,
    view_dirty: bool,
    play: Option<play::Play>,
    /// lazer's file table per `files` folder, read on the first lazer play.
    lazer_files: Vec<(PathBuf, Result<realm::LazerFiles, String>)>,
    /// tosu-compatible live data for overlays.
    live: live::Live,
    live_map: Option<Arc<live::MapState>>,
    live_pp: Option<Arc<live::PpMap>>,
    live_sent: std::time::Instant,
    skin: skin::Skin,
    textures: skin::Textures,
    /// Column waiting for a key press in the Skin tab.
    binding: Option<usize>,
    skin_msg: String,
    /// Rates window: open, the map it shows (index into `rated`), the rate.
    rates_open: bool,
    rate_pick: Option<usize>,
    rate: f64,
    /// Ratings at rates already worked out, by (map, rate in hundredths).
    rate_cache: HashMap<(PathBuf, i64), josu_core::rate::RateInfo>,
    rate_job: Option<((PathBuf, i64), mpsc::Receiver<josu_core::rate::RateInfo>)>,
    /// Your plays, your skills from them, and the Skills tab's choices.
    scores: Vec<skills::Score>,
    profile: skills::Profile,
    score_tx: mpsc::Sender<skills::Score>,
    score_rx: mpsc::Receiver<skills::Score>,
    /// What to play: a skill (None = any; unset = your weakest)...
    skill_pick: Option<Option<usize>>,
    /// ...and a map type (`skills::TYPES`, None = any).
    type_pick: Option<usize>,
    goal: skills::Goal,
    suggest_rates: bool,
    hide_played: bool,
    suggest_seed: u64,
    /// Your level when there are no plays yet (MSD; LN in stars).
    start_level: f64,
    start_ln: f64,
}

fn install_fonts(ctx: &egui::Context) {
    // Map titles and LN Course labels are often Japanese / Chinese / Korean.
    let mut fonts = egui::FontDefinitions::default();
    let windir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into());
    let candidates = [
        "YuGothM.ttc",
        "msgothic.ttc",
        "meiryo.ttc",
        "msyh.ttc",
        "malgun.ttf",
        "seguisym.ttf",
    ];
    for (i, name) in candidates.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(windir.join("Fonts").join(name)) {
            let key = format!("fallback{i}");
            fonts
                .font_data
                .insert(key.clone(), egui::FontData::from_owned(bytes));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts.families.entry(fam).or_default().push(key.clone());
            }
        }
    }
    ctx.set_fonts(fonts);
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fonts(&cc.egui_ctx);
        let (settings, first_run) = match Settings::load() {
            Some(mut s) => {
                if !s.etterna_detected {
                    s.etterna = library::detect_etterna();
                    s.etterna_detected = true;
                    let _ = s.save();
                }
                if !s.quaver_detected {
                    s.quaver = library::detect_quaver();
                    s.quaver_detected = true;
                    let _ = s.save();
                }
                (s, false)
            }
            None => (Settings::detect(), true),
        };
        let score_chan = mpsc::channel();
        let mut app = App {
            tab: if first_run {
                Tab::Settings
            } else {
                Tab::Library
            },
            settings,
            fullscreen: false,
            settings_msg: if first_run {
                "Welcome! Check the folders josu found, add any that are missing, then press Save & rate.".into()
            } else {
                String::new()
            },
            rated: vec![],
            summary: vec![],
            failed: 0,
            status: "Not rated yet.".into(),
            job: None,
            search: String::new(),
            dan_filter: None,
            role_filter: None,
            skill_filter: None,
            game_filter: None,
            game_counts: vec![],
            role_counts: vec![],
            skill_counts: vec![],
            sort: SortKey::Dan,
            sort_desc: false,
            view: vec![],
            view_dirty: true,
            play: None,
            lazer_files: Vec::new(),
            live: live::Live::start(),
            live_map: None,
            live_pp: None,
            live_sent: std::time::Instant::now(),
            skin: skin::Skin::default(),
            textures: skin::Textures::default(),
            binding: None,
            skin_msg: String::new(),
            scores: Vec::new(),
            profile: skills::Profile::default(),
            score_tx: score_chan.0,
            score_rx: score_chan.1,
            skill_pick: None,
            type_pick: None,
            goal: skills::Goal::Train,
            suggest_rates: true,
            hide_played: false,
            suggest_seed: 1,
            start_level: 15.0,
            start_ln: 3.0,
            rates_open: false,
            rate_pick: None,
            rate: 1.0,
            rate_cache: HashMap::new(),
            rate_job: None,
        };
        let scores_file = skills::scores_file(&data_dir());
        app.scores = skills::load(&scores_file);
        if skills::backfill(&mut app.scores) {
            let _ = skills::save_all(&scores_file, &app.scores);
        }
        app.profile = skills::Profile::from_scores(
            &app.scores,
            app.settings.ln_skill_min,
            app.settings.sv_skill_min,
        );
        app.skin = load_skin(&app.settings.skin);
        // `josu-app --demo` opens straight into the skin test chart.
        // `josu-app --skills` opens on the Skills tab.
        // `josu-app --play <map.osu>` opens straight into that map.
        let args: Vec<String> = std::env::args().collect();
        if args.iter().any(|a| a == "--demo") {
            app.start_demo();
        } else if args.iter().any(|a| a == "--skills") {
            app.tab = Tab::Skills;
        } else if let Some(p) = args
            .iter()
            .position(|a| a == "--play")
            .and_then(|i| args.get(i + 1))
        {
            app.start_play(std::path::Path::new(p));
        }
        if !first_run && app.settings.rate_on_start && app.has_sources() {
            app.start(&cc.egui_ctx);
        }
        app
    }

    fn has_sources(&self) -> bool {
        !self.settings.stable.is_empty()
            || !self.settings.lazer.is_empty()
            || !self.settings.etterna.is_empty()
            || !self.settings.quaver.is_empty()
    }

    fn start(&mut self, ctx: &egui::Context) {
        if self.job.is_some() {
            return;
        }
        let opts = self.settings.options();
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (c2, ctx2) = (cancel.clone(), ctx.clone());
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let send = |m: Msg| {
                let _ = tx.send(m);
                ctx2.request_repaint();
            };
            let on_event = |e: Event| match e {
                Event::Scanned { maps, path, .. } => send(Msg::Status(format!(
                    "Found {maps} maps in {}",
                    path.display()
                ))),
                Event::Planned {
                    total,
                    cached,
                    todo,
                } => {
                    send(Msg::Status(format!(
                        "{total} maps: {cached} already rated, analyzing {todo}…"
                    )));
                    send(Msg::Progress(0, todo));
                }
                Event::Progress { done, total } => {
                    if done % 10 == 0 || done == total {
                        send(Msg::Progress(done, total));
                    }
                }
                Event::Warning(w) => send(Msg::Status(w)),
            };
            let rated = batch::run(&opts, &on_event, &c2);
            send(Msg::Done(rated, t0.elapsed().as_secs_f32()));
        });
        self.status = "Scanning library…".into();
        self.job = Some(Job {
            rx,
            cancel,
            progress: (0, 0),
        });
    }

    fn poll(&mut self) {
        let Some(job) = &mut self.job else { return };
        let mut done = None;
        while let Ok(m) = job.rx.try_recv() {
            match m {
                Msg::Status(s) => self.status = s,
                Msg::Progress(d, t) => job.progress = (d, t),
                Msg::Done(r, secs) => done = Some((r, secs)),
            }
        }
        if let Some((rated, secs)) = done {
            let stopped = job.cancel.load(Ordering::Relaxed);
            self.failed = rated.iter().filter(|r| r.result.is_err()).count();
            self.summary = batch::summary(&rated);
            let ok = rated.len() - self.failed;
            self.status = format!(
                "{ok} maps rated{} in {secs:.1}s{}",
                if self.failed > 0 {
                    format!(", {} skipped (out of range or unreadable)", self.failed)
                } else {
                    String::new()
                },
                if stopped { " (stopped early)" } else { "" }
            );
            self.rated = rated;
            self.fill_roles();
            self.job = None;
            self.view_dirty = true;
        }
    }

    /// Give saved plays from before roles were stored their map's role.
    fn fill_roles(&mut self) {
        if self.scores.iter().all(|s| s.role.is_some()) {
            return;
        }
        let roles: HashMap<&std::path::Path, &String> = self
            .rated
            .iter()
            .filter_map(|r| {
                let role = r.result.as_ref().ok()?.primary_role.as_ref()?;
                Some((r.map.path.as_path(), role))
            })
            .collect();
        for s in self.scores.iter_mut().filter(|s| s.role.is_none()) {
            s.role = roles.get(s.path.as_path()).map(|r| r.to_string());
        }
        self.profile = skills::Profile::from_scores(
            &self.scores,
            self.settings.ln_skill_min,
            self.settings.sv_skill_min,
        );
    }

    fn rebuild_view(&mut self) {
        let q = self.search.to_lowercase();
        let matches = |want: &Option<String>, have: Option<&str>| {
            want.as_deref().is_none_or(|w| have == Some(w))
        };
        let mut roles: HashMap<String, usize> = HashMap::new();
        let mut skills: HashMap<String, usize> = HashMap::new();
        let mut games: HashMap<String, usize> = HashMap::new();
        let mut v: Vec<usize> = Vec::new();
        for (i, r) in self.rated.iter().enumerate() {
            let Ok(d) = &r.result else { continue };
            if self.settings.hide_fillers && is_filler(r) {
                continue;
            }
            let ln = r.map.ln_ratio() as f64 * 100.0;
            if ln < self.settings.ln_min - 1e-9 || ln > self.settings.ln_max + 1e-9 {
                continue;
            }
            let sv = r.map.sv.unwrap_or(0.0) as f64 * 100.0;
            if sv < self.settings.sv_min - 1e-9 || sv > self.settings.sv_max + 1e-9 {
                continue;
            }
            if !matches(&self.dan_filter, d.reform.as_deref()) {
                continue;
            }
            if !q.is_empty()
                && ![
                    r.map.artist.as_str(),
                    &r.map.title,
                    &r.map.version,
                    &r.map.creator,
                    pack_of(&r.map),
                ]
                .iter()
                .any(|s| s.to_lowercase().contains(&q))
            {
                continue;
            }
            let role = d.primary_role.as_deref().filter(|s| !s.is_empty());
            let skill = top_skill(d);
            let game = game_of(&r.map);
            let (role_ok, skill_ok, game_ok) = (
                matches(&self.role_filter, role),
                matches(&self.skill_filter, skill.as_deref()),
                matches(&self.game_filter, Some(game)),
            );
            // Each list counts the maps the other filters let through.
            if skill_ok && game_ok {
                if let Some(x) = role {
                    *roles.entry(x.to_string()).or_default() += 1;
                }
            }
            if role_ok && game_ok {
                if let Some(x) = &skill {
                    *skills.entry(x.clone()).or_default() += 1;
                }
            }
            if role_ok && skill_ok {
                *games.entry(game.to_string()).or_default() += 1;
            }
            if role_ok && skill_ok && game_ok {
                v.push(i);
            }
        }
        let sorted = |m: HashMap<String, usize>| {
            let mut l: Vec<(String, usize)> = m.into_iter().collect();
            l.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            l
        };
        self.role_counts = sorted(roles);
        self.skill_counts = sorted(skills);
        self.game_counts = sorted(games);
        let r = &self.rated;
        let sort = self.sort;
        let text = |s: &str| (!s.is_empty()).then(|| SortVal::Text(s.to_lowercase()));
        let key = |i: usize| -> (Option<SortVal>, f64) {
            let (m, d) = (&r[i].map, r[i].result.as_ref().ok());
            let dp = d.and_then(|d| d.dp);
            let primary = match sort {
                SortKey::Dan | SortKey::Dp => dp.map(SortVal::Num),
                SortKey::Stars => d.and_then(batch::osu_stars).map(SortVal::Num),
                SortKey::Msd => d.and_then(|d| d.overall_msd).map(SortVal::Num),
                SortKey::Set(s) => d.and_then(|d| set_dp(d, s)).map(SortVal::Num),
                SortKey::Role => d.and_then(|d| d.primary_role.as_deref()).and_then(text),
                SortKey::Skill => d.and_then(top_skill).as_deref().and_then(text),
                SortKey::Keys => Some(SortVal::Num(m.keys as f64)),
                SortKey::Ln => Some(SortVal::Num(m.ln_ratio() as f64)),
                SortKey::Sv => m.sv.map(|v| SortVal::Num(v as f64)),
                SortKey::Game => text(game_of(m)),
                SortKey::Artist => text(&m.artist),
                SortKey::Title => text(&m.title),
                SortKey::Difficulty => text(&m.version),
                SortKey::Pack => text(pack_of(m)),
                SortKey::Mapper => text(&m.creator),
            };
            (primary, dp.unwrap_or(-1.0)) // ties broken by DP
        };
        let mut keyed: Vec<(usize, (Option<SortVal>, f64))> =
            v.into_iter().map(|i| (i, key(i))).collect();
        let desc = self.sort_desc;
        keyed.sort_by(|(_, a), (_, b)| {
            use std::cmp::Ordering::*;
            let primary = match (&a.0, &b.0) {
                (None, None) => Equal,
                (None, Some(_)) => return Greater, // empty cells last either way
                (Some(_), None) => return Less,
                (Some(x), Some(y)) => x.partial_cmp(y).unwrap_or(Equal),
            };
            let o = primary.then(a.1.total_cmp(&b.1));
            if desc {
                o.reverse()
            } else {
                o
            }
        });
        self.view = keyed.into_iter().map(|(i, _)| i).collect();
        self.view_dirty = false;
    }

    fn library_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if let Some(job) = &self.job {
                if ui.button("⏹ Stop").clicked() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
                let (d, t) = job.progress;
                let frac = if t > 0 { d as f32 / t as f32 } else { 0.0 };
                ui.add(
                    egui::ProgressBar::new(frac)
                        .desired_width(220.0)
                        .text(if t > 0 {
                            format!("{d} / {t}")
                        } else {
                            "scanning…".into()
                        }),
                );
            } else if ui
                .add_enabled(self.has_sources(), egui::Button::new("▶ Rate library"))
                .clicked()
            {
                self.start(ui.ctx());
            }
            ui.label(&self.status);
        });
        if !self.has_sources() {
            ui.add_space(20.0);
            ui.label("No library folders set yet.");
            if ui.button("Open Settings").clicked() {
                self.tab = Tab::Settings;
            }
            return;
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("Search");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("artist, title, difficulty, pack, mapper")
                        .desired_width(260.0),
                )
                .changed()
            {
                self.view_dirty = true;
            }
            let mut changed = filter_combo(
                ui,
                "dan_filter",
                "All dans",
                &mut self.dan_filter,
                &self.summary,
            );
            changed |= filter_combo(
                ui,
                "role_filter",
                "All roles",
                &mut self.role_filter,
                &self.role_counts,
            );
            changed |= filter_combo(
                ui,
                "skill_filter",
                "All skills",
                &mut self.skill_filter,
                &self.skill_counts,
            );
            changed |= filter_combo(
                ui,
                "game_filter",
                "All games",
                &mut self.game_filter,
                &self.game_counts,
            );
            ui.label("LN %").on_hover_text(
                "Only maps whose share of long notes is in this range (0-100 = all maps)",
            );
            let (mut lo, mut hi) = (self.settings.ln_min, self.settings.ln_max);
            let a = ui.add(egui::DragValue::new(&mut lo).range(0.0..=100.0).speed(1.0).suffix("%"));
            ui.label("–");
            let b = ui.add(egui::DragValue::new(&mut hi).range(0.0..=100.0).speed(1.0).suffix("%"));
            if a.changed() || b.changed() {
                self.settings.ln_min = lo.min(hi);
                self.settings.ln_max = hi.max(lo);
                let _ = self.settings.save();
                changed = true;
            }
            ui.label("SV %").on_hover_text(
                "Only maps whose share of notes read during real SV (the scroll speed, BPM changes x SV, changing 3+ times within a second) is in this range",
            );
            let (mut lo, mut hi) = (self.settings.sv_min, self.settings.sv_max);
            let a = ui.add(egui::DragValue::new(&mut lo).range(0.0..=100.0).speed(1.0).suffix("%"));
            ui.label("–");
            let b = ui.add(egui::DragValue::new(&mut hi).range(0.0..=100.0).speed(1.0).suffix("%"));
            if a.changed() || b.changed() {
                self.settings.sv_min = lo.min(hi);
                self.settings.sv_max = hi.max(lo);
                let _ = self.settings.save();
                changed = true;
            }
            if changed {
                self.view_dirty = true;
            }
            ui.label(format!("{} shown", self.view.len()));
            let fillers = self
                .rated
                .iter()
                .filter(|r| r.result.is_ok() && is_filler(r))
                .count();
            if ui
                .checkbox(
                    &mut self.settings.hide_fillers,
                    format!("Hide fillers ({fillers})"),
                )
                .on_hover_text(
                    "Difficulties with fewer than 20 notes, shorter than 5 seconds,
or under 0.3 notes per second,
e.g. the \"delete this\" entries map packs include",
                )
                .changed()
            {
                self.view_dirty = true;
                let _ = self.settings.save();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!self.rated.is_empty(), egui::Button::new("Export CSV…"))
                    .clicked()
                {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("CSV", &["csv"])
                        .set_file_name("dans.csv")
                        .save_file()
                    {
                        self.status = match std::fs::write(&p, batch::to_csv(&self.rated)) {
                            Ok(()) => format!("Saved {}", p.display()),
                            Err(e) => format!("Could not save {}: {e}", p.display()),
                        };
                    }
                }
                if ui
                    .add_enabled(!self.rated.is_empty(), egui::Button::new("Rates…"))
                    .on_hover_text(
                        "Star rating, MSD and Reform dan of a map at another rate.\nClick a difficulty in the list to pick the map.",
                    )
                    .clicked()
                {
                    self.rates_open = true;
                }
            });
        });
        ui.add_space(4.0);
        if self.view_dirty {
            self.rebuild_view();
        }
        self.table(ui);
        self.rates_window(ui.ctx());
    }

    /// The Rates window: the picked map's star rating, MSD and Reform dan at
    /// a chosen rate, next to its 1.0x values.
    fn rates_window(&mut self, ctx: &egui::Context) {
        if !self.rates_open {
            return;
        }
        // Collect a finished calculation.
        if let Some((key, rx)) = &self.rate_job {
            match rx.try_recv() {
                Ok(info) => {
                    self.rate_cache.insert(key.clone(), info);
                    self.rate_job = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.rate_job = None,
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint(),
            }
        }
        let picked = self
            .rate_pick
            .and_then(|i| self.rated.get(i))
            .and_then(|r| r.result.as_ref().ok().map(|d| (r, d)));
        let key = picked.map(|(r, _)| (r.map.path.clone(), (self.rate * 100.0).round() as i64));
        // Start the next calculation (one at a time, so dragging the slider
        // doesn't pile them up).
        if let Some(k) = &key {
            if k.1 != 100 && !self.rate_cache.contains_key(k) && self.rate_job.is_none() {
                let (tx, rx) = mpsc::channel();
                let (path, rate) = (k.0.clone(), k.1 as f64 / 100.0);
                std::thread::spawn(move || {
                    let _ = tx.send(josu_core::rate::rate_info(&path, rate));
                });
                self.rate_job = Some((k.clone(), rx));
                ctx.request_repaint();
            }
        }
        let mut open = self.rates_open;
        let mut rate = self.rate;
        let mut pitch = self.settings.rate_pitch;
        let (mut pitch_changed, mut play_at) = (false, None);
        egui::Window::new("Rates")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(360.0)
            .show(ctx, |ui| {
                let Some((r, base)) = picked else {
                    ui.label("Click a difficulty in the list to pick a map.");
                    return;
                };
                ui.label(
                    egui::RichText::new(format!(
                        "{} - {} [{}]",
                        r.map.artist, r.map.title, r.map.version
                    ))
                    .strong(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.label("Rate");
                    ui.add(
                        egui::Slider::new(&mut rate, 0.5..=2.0)
                            .step_by(0.05)
                            .fixed_decimals(2)
                            .suffix("x"),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    for q in [0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6] {
                        if ui
                            .selectable_label((rate - q).abs() < 1e-6, format!("{q:.1}x"))
                            .clicked()
                        {
                            rate = q;
                        }
                    }
                });
                ui.add_space(8.0);
                let at = key.as_ref().and_then(|k| self.rate_cache.get(k));
                let dan_text = |d: &josu_core::dan::DanResult| match (&d.reform, &d.sublevel) {
                    (Some(a), Some(b)) => format!("{a} {b}"),
                    (Some(a), None) => a.clone(),
                    _ => "–".into(),
                };
                let base_dan = dan_text(base);
                let base_stars = batch::osu_stars(base);
                egui::Grid::new("rates_grid")
                    .num_columns(3)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("");
                        ui.label(egui::RichText::new("1.00x").weak());
                        ui.label(egui::RichText::new(format!("{rate:.2}x")).strong());
                        ui.end_row();
                        let pending = || egui::RichText::new("…").weak();
                        let same = (rate - 1.0).abs() < 1e-6;
                        // Star rating
                        ui.label("Star rating");
                        let s = |v: Option<f64>| v.map_or("–".into(), |v| format!("{v:.2}★"));
                        ui.label(s(base_stars));
                        if same {
                            ui.label(egui::RichText::new(s(base_stars)).strong());
                        } else if let Some(i) = at {
                            ui.label(egui::RichText::new(s(i.stars)).strong());
                        } else {
                            ui.label(pending());
                        }
                        ui.end_row();
                        // MSD
                        ui.label("MSD");
                        let m = |v: Option<f64>| v.map_or("–".into(), |v| format!("{v:.2}"));
                        let b = ui.label(m(base.overall_msd));
                        if let Some(t) = skills_tooltip(base) {
                            b.on_hover_text(t);
                        }
                        if same {
                            ui.label(egui::RichText::new(m(base.overall_msd)).strong());
                        } else if let Some(i) = at {
                            let l = ui.label(
                                egui::RichText::new(m(i.msd.map(|x| x.0))).strong(),
                            );
                            if let Some(t) = i.dan.as_ref().ok().and_then(skills_tooltip) {
                                l.on_hover_text(t);
                            }
                        } else {
                            ui.label(pending());
                        }
                        ui.end_row();
                        // Reform dan
                        ui.label("Reform dan");
                        ui.label(&base_dan);
                        if same {
                            ui.label(egui::RichText::new(&base_dan).strong());
                        } else if let Some(i) = at {
                            match &i.dan {
                                Ok(d) => {
                                    // Never easier at a faster rate (or harder at a slower one).
                                    let (bdp, dp) = (base.dp.unwrap_or(0.0), d.dp.unwrap_or(0.0));
                                    let keep = (rate > 1.0 && dp < bdp) || (rate < 1.0 && dp > bdp);
                                    let shown = if keep { base } else { d };
                                    ui.label(egui::RichText::new(dan_text(shown)).strong())
                                        .on_hover_text(format!(
                                            "Dan position {:.2}",
                                            shown.dp.unwrap_or(0.0)
                                        ));
                                }
                                Err(e) => {
                                    ui.label("–").on_hover_text(e);
                                }
                            }
                        } else {
                            ui.label(pending());
                        }
                        ui.end_row();
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(egui::RichText::new(format!("▶ Play at {rate:.2}x")).strong())
                        .clicked()
                    {
                        play_at = Some((r.map.path.clone(), rate));
                    }
                    if ui
                        .checkbox(&mut pitch, "Change pitch with rate")
                        .on_hover_text(
                            "On: the song gets higher when faster and lower when slower, like a record played faster.\nOff: the pitch stays the same (time stretch, like DT).",
                        )
                        .changed()
                    {
                        pitch_changed = true;
                    }
                });
                ui.add_space(6.0);
                ui.weak(
                    "Stars use osu!'s calculation at that rate and MSD Etterna's (MinaCalc). The dan is DanOverlay's estimate on the chart sped up to that rate: close to DanOverlay's own rate handling, not identical.",
                );
            });
        self.rates_open = open;
        self.rate = rate;
        if pitch_changed {
            self.settings.rate_pitch = pitch;
            let _ = self.settings.save();
        }
        if let Some((path, rate)) = play_at {
            self.start_play_at(&path, rate);
        }
    }

    fn table(&mut self, ui: &mut egui::Ui) {
        let has = |f: fn(&josu_core::dan::DanResult) -> &Option<String>| {
            self.rated
                .iter()
                .any(|r| r.result.as_ref().is_ok_and(|d| f(d).is_some()))
        };
        let show_sig = has(|d| &d.signicial);
        let show_shoe = has(|d| &d.shoegazer);
        let show_ln = has(|d| &d.ln_course);
        let mut clicked: Option<SortKey> = None;
        let mut play_req: Option<PathBuf> = None;
        let mut rate_pick: Option<usize> = None;
        let mut open_rates = false;
        let mut tb = TableBuilder::new(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(120.0).at_least(80.0)) // dan
            .column(Column::initial(50.0)) // dp
            .column(Column::initial(55.0)) // osu! stars
            .column(Column::initial(55.0)) // msd
            .column(Column::initial(130.0)); // celestial
        for on in [show_sig, show_shoe, show_ln] {
            if on {
                tb = tb.column(Column::initial(110.0));
            }
        }
        tb = tb
            .column(Column::initial(70.0)) // role
            .column(Column::initial(90.0)) // top MSD skillset
            .column(Column::initial(40.0)) // keys
            .column(Column::initial(50.0)) // LN %
            .column(Column::initial(50.0)) // SV %
            .column(Column::initial(60.0)) // game
            .column(Column::initial(170.0).clip(true)) // artist
            .column(Column::initial(240.0).clip(true)) // title
            .column(Column::initial(240.0).clip(true)) // difficulty
            .column(Column::initial(200.0).clip(true)) // pack
            .column(Column::remainder().clip(true)); // mapper
        let arrow = |k: SortKey, name: &str, sort: SortKey, desc: bool| {
            if k == sort {
                format!("{name} {}", if desc { "▼" } else { "▲" })
            } else {
                name.to_string()
            }
        };
        let (sort, desc) = (self.sort, self.sort_desc);
        tb.header(22.0, |mut h| {
            let mut sortable = |h: &mut egui_extras::TableRow, k: SortKey, name: &str| {
                h.col(|ui| {
                    ui.add(
                        egui::Label::new(egui::RichText::new(arrow(k, name, sort, desc)).strong())
                            .selectable(false),
                    );
                    // The whole header cell is the click target, not just the text.
                    let cell = ui.interact(
                        ui.max_rect(),
                        ui.id().with(("sort_header", name)),
                        egui::Sense::click(),
                    );
                    if cell
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text("Click to sort, click again to reverse")
                        .clicked()
                    {
                        clicked = Some(k);
                    }
                });
            };
            sortable(&mut h, SortKey::Dan, "Reform");
            sortable(&mut h, SortKey::Dp, "DP");
            sortable(&mut h, SortKey::Stars, "Stars");
            sortable(&mut h, SortKey::Msd, "MSD");
            sortable(&mut h, SortKey::Set("celestial"), "Celestial");
            for (on, set, name) in [
                (show_sig, "signicial", "Signicial"),
                (show_shoe, "shoegazer", "Shoegazer"),
                (show_ln, "ln_course", "LN Course"),
            ] {
                if on {
                    sortable(&mut h, SortKey::Set(set), name);
                }
            }
            sortable(&mut h, SortKey::Role, "Role");
            sortable(&mut h, SortKey::Skill, "Skill");
            sortable(&mut h, SortKey::Keys, "Keys");
            sortable(&mut h, SortKey::Ln, "LN");
            sortable(&mut h, SortKey::Sv, "SV");
            sortable(&mut h, SortKey::Game, "Game");
            sortable(&mut h, SortKey::Artist, "Artist");
            sortable(&mut h, SortKey::Title, "Title");
            sortable(&mut h, SortKey::Difficulty, "Difficulty");
            sortable(&mut h, SortKey::Pack, "Pack");
            sortable(&mut h, SortKey::Mapper, "Mapper");
        })
        .body(|body| {
            body.rows(20.0, self.view.len(), |mut row| {
                let idx = self.view[row.index()];
                let r = &self.rated[idx];
                let Ok(d) = &r.result else { return };
                let s = |o: &Option<String>| o.clone().unwrap_or_default();
                let dan = match (&d.reform, &d.sublevel) {
                    (Some(a), Some(b)) => format!("{a} {b}"),
                    (Some(a), None) => a.clone(),
                    _ => String::new(),
                };
                row.col(|ui| {
                    ui.label(egui::RichText::new(dan).strong());
                });
                row.col(|ui| {
                    ui.label(d.dp.map(|v| format!("{v:.2}")).unwrap_or_default());
                });
                row.col(|ui| {
                    ui.label(
                        batch::osu_stars(d)
                            .map(|v| format!("{v:.2}★"))
                            .unwrap_or_default(),
                    );
                });
                row.col(|ui| {
                    let msd =
                        ui.label(d.overall_msd.map(|v| format!("{v:.2}")).unwrap_or_default());
                    if let Some(t) = skills_tooltip(d) {
                        msd.on_hover_text(t);
                    }
                });
                row.col(|ui| {
                    ui.label(s(&d.celestial));
                });
                for (on, v) in [
                    (show_sig, &d.signicial),
                    (show_shoe, &d.shoegazer),
                    (show_ln, &d.ln_course),
                ] {
                    if on {
                        row.col(|ui| {
                            ui.label(s(v));
                        });
                    }
                }
                row.col(|ui| {
                    ui.label(s(&d.primary_role));
                });
                row.col(|ui| {
                    let skill = ui.label(top_skill(d).unwrap_or_default());
                    if let Some(t) = skills_tooltip(d) {
                        skill.on_hover_text(t);
                    }
                });
                row.col(|ui| {
                    ui.label(format!("{}K", r.map.keys));
                });
                row.col(|ui| {
                    ui.label(format!("{:.0}%", r.map.ln_ratio() * 100.0))
                        .on_hover_text("Share of the notes that are long notes");
                });
                row.col(|ui| {
                    match r.map.sv {
                        Some(v) => ui.label(format!("{:.0}%", v * 100.0)),
                        None => ui.label("–"),
                    }
                    .on_hover_text("Share of the notes read during real SV: the scroll speed (BPM changes x SV) changes 3+ times, by over 10%, in the second before the note. A few speed sections or one stop don't count.");
                });
                row.col(|ui| {
                    ui.label(game_of(&r.map));
                });
                // Some maps leave Artist/Title/Version blank in the file itself;
                // show where they came from instead of an empty row.
                let missing = |s: &str| egui::RichText::new(s).italics().weak();
                row.col(|ui| {
                    if r.map.artist.is_empty() {
                        ui.label(missing("no artist"));
                    } else {
                        ui.label(&r.map.artist);
                    }
                });
                row.col(|ui| {
                    if r.map.title.is_empty() {
                        ui.label(missing(&untitled_label(&r.map.path)))
                            .on_hover_text("The .osu file has an empty Title");
                    } else {
                        ui.label(&r.map.title);
                    }
                });
                row.col(|ui| {
                    let text = if r.map.version.is_empty() {
                        missing("no difficulty name")
                    } else {
                        egui::RichText::new(&r.map.version)
                    };
                    let resp = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
                    if resp.clicked() {
                        rate_pick = Some(idx);
                    }
                    let path = r.map.path.clone();
                    // For Etterna / Quaver charts, show the .sm / .qua itself rather than the converted .osu.
                    let file = r.map.source.clone().unwrap_or_else(|| path.clone());
                    if resp.double_clicked() {
                        play_req = Some(path.clone());
                    }
                    resp.on_hover_text(format!("{}\nDouble-click to play", file.display()))
                        .context_menu(|ui| {
                            if ui.button("▶ Play").clicked() {
                                play_req = Some(path.clone());
                                ui.close_menu();
                            }
                            if ui.button("Rates…").clicked() {
                                rate_pick = Some(idx);
                                open_rates = true;
                                ui.close_menu();
                            }
                            if ui.button("Show file in Explorer").clicked() {
                                let _ = std::process::Command::new("explorer")
                                    .arg(format!("/select,{}", file.display()))
                                    .spawn();
                                ui.close_menu();
                            }
                            if ui.button("Copy path").clicked() {
                                ui.ctx().copy_text(file.display().to_string());
                                ui.close_menu();
                            }
                        });
                });
                row.col(|ui| {
                    ui.label(pack_of(&r.map));
                });
                row.col(|ui| {
                    if r.map.creator.is_empty() {
                        ui.label(missing("unknown"));
                    } else {
                        ui.label(&r.map.creator);
                    }
                });
            });
        });
        if let Some(k) = clicked {
            if self.sort == k {
                self.sort_desc = !self.sort_desc;
            } else {
                self.sort = k;
                self.sort_desc = false;
            }
            self.view_dirty = true;
        }
        if let Some(i) = rate_pick {
            self.rate_pick = Some(i);
        }
        if open_rates {
            self.rates_open = true;
        }
        if let Some(p) = play_req {
            self.start_play(&p);
        }
    }

    fn play_options(&self) -> play::PlayOptions {
        let mut keys = DEFAULT_KEYS;
        for (c, name) in self.settings.play_keys.iter().enumerate() {
            if let Some(k) = egui::Key::from_name(name) {
                keys[c] = k;
            }
        }
        play::PlayOptions {
            keys,
            scroll_ms: self.settings.scroll_ms,
            offset_ms: self.settings.offset_ms,
            auto_offset: self.settings.auto_offset,
            volume: self.settings.volume,
            sv: self.settings.sv,
            rules: self.rules(),
            allow_special: self.settings.allow_special,
            rate: 1.0,
            rate_pitch: self.settings.rate_pitch,
        }
    }

    /// The selected ruleset; None = osu! at each map's own OD.
    fn rules(&self) -> Option<play::Rules> {
        if self.settings.rules == "etterna" {
            Some(play::Rules::Etterna {
                judge: self.settings.judge.clamp(4, 9),
            })
        } else if self.settings.map_od {
            None
        } else {
            Some(play::Rules::Osu {
                od: self.settings.od.clamp(0.0, 10.0),
            })
        }
    }

    /// The audio of a map inside a lazer `files` folder, from `client.realm`.
    fn lazer_audio(&mut self, chart: &chart::Chart) -> Option<PathBuf> {
        let dir = self
            .settings
            .lazer
            .iter()
            .find(|d| chart.path.starts_with(d))?
            .clone();
        if !self.lazer_files.iter().any(|(d, _)| *d == dir) {
            // The folder may be the `osu` data folder or its `files` folder.
            let files_dir = if dir.join("files").is_dir() {
                dir.join("files")
            } else {
                dir.clone()
            };
            let files = realm::LazerFiles::load(&files_dir);
            if let Err(e) = &files {
                eprintln!("josu: can't read lazer's database: {e}");
            }
            self.lazer_files.push((dir.clone(), files));
        }
        let (_, files) = self.lazer_files.iter().find(|(d, _)| *d == dir)?;
        files
            .as_ref()
            .ok()?
            .sibling(&chart.path, &chart.audio_filename)
    }

    fn start_play(&mut self, path: &Path) {
        self.start_play_at(path, 1.0);
    }

    /// Play a map at a music rate (1.0 = as is).
    fn start_play_at(&mut self, path: &Path, rate: f64) {
        let chart = match chart::Chart::load_rate(path, rate) {
            Ok(c) => c,
            Err(e) => {
                self.status = format!("Can't play this map: {e}");
                return;
            }
        };
        // lazer keeps audio under a hash: look it up in lazer's database, or
        // borrow it from a stable copy of the song.
        let audio = chart
            .audio_path()
            .or_else(|| self.lazer_audio(&chart))
            .or_else(|| {
                self.rated
                    .iter()
                    .filter(|r| {
                        r.map.path != chart.path
                            && r.map.artist == chart.artist
                            && r.map.title == chart.title
                    })
                    .find_map(|r| chart::audio_of(&r.map.path))
            });
        let background = (!chart.background.is_empty())
            .then(|| {
                let p = chart.path.parent()?.join(&chart.background);
                if p.is_file() {
                    return Some(p);
                }
                let dir = self
                    .settings
                    .lazer
                    .iter()
                    .find(|d| chart.path.starts_with(d))?;
                let (_, files) = self.lazer_files.iter().find(|(d, _)| d == dir)?;
                files.as_ref().ok()?.sibling(&chart.path, &chart.background)
            })
            .flatten();
        let stars = self
            .rated
            .iter()
            .find(|r| r.map.path == chart.path)
            .and_then(|r| r.result.as_ref().ok())
            .and_then(batch::osu_stars)
            .unwrap_or(0.0);
        let mut map = live::MapState {
            path: chart.path.clone(),
            background,
            audio: audio.clone(),
            artist: chart.artist.clone(),
            title: chart.title.clone(),
            version: chart.version.clone(),
            creator: chart.creator.clone(),
            beatmap_id: chart.beatmap_id,
            set_id: chart.set_id,
            keys: chart.keys as u32,
            od: chart.od,
            hp: chart.hp,
            stars,
            bpm: chart.bpm,
            first_ms: chart.notes.first().map_or(0.0, |n| n.start),
            last_ms: chart.last_time(),
            notes: chart.notes.len() as u32,
            holds: chart.notes.iter().filter(|n| n.end.is_some()).count() as u32,
        };
        self.live_pp = rosu_pp::Beatmap::from_path(&chart.path)
            .ok()
            .map(|beatmap| {
                let attrs = rosu_pp::Difficulty::new().calculate(&beatmap);
                Arc::new(live::PpMap { beatmap, attrs })
            });
        if let (0.0, Some(p)) = (map.stars, &self.live_pp) {
            map.stars = p.attrs.stars();
        }
        self.live_map = Some(Arc::new(map));
        let mut opts = self.play_options();
        opts.rate = rate;
        self.play = Some(play::Play::new(chart, audio, opts));
    }

    /// Send the current screen to the live data API (about 20 times a second).
    fn push_live(&mut self) {
        if self.live_sent.elapsed() < std::time::Duration::from_millis(50) {
            return;
        }
        self.live_sent = std::time::Instant::now();
        let (screen, play) = match &self.play {
            Some(p) => {
                let st = p.live();
                let screen = if p.results.is_some() {
                    live::Screen::Results
                } else {
                    live::Screen::Playing
                };
                (screen, Some(st))
            }
            None => (live::Screen::Library, None),
        };
        self.live.update(live::Snapshot {
            screen,
            player: "josu".into(),
            map: self.live_map.clone(),
            play,
            pp: self.live_pp.clone(),
        });
    }

    fn start_demo(&mut self) {
        self.live_map = None;
        self.live_pp = None;
        let mut p = play::Play::new(play::demo_chart(), None, self.play_options());
        p.audio_note = Some("Skin test: no music".into());
        self.play = Some(p);
    }

    fn select_skin(&mut self, name: &str) {
        self.skin = load_skin(name);
        self.skin.name = name.to_string();
        self.settings.skin = name.to_string();
        let _ = self.settings.save();
    }

    fn skin_ui(&mut self, ui: &mut egui::Ui) {
        // Key binding capture: the next key pressed goes to the chosen column.
        if let Some(c) = self.binding {
            let key = ui.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        ..
                    } => Some(*key),
                    _ => None,
                })
            });
            if let Some(k) = key {
                if k != egui::Key::Escape {
                    self.settings.play_keys[c] = k.name().to_string();
                    let _ = self.settings.save();
                }
                self.binding = None;
            }
        }
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                ui.strong("Preview");
                play::preview(ui, &self.skin, &self.textures, egui::vec2(250.0, 420.0));
                ui.add_space(6.0);
                if ui.button("▶ Try it (30 s test chart)").clicked() {
                    self.start_demo();
                }
            });
            ui.add_space(16.0);
            ui.vertical(|ui| egui::ScrollArea::vertical().show(ui, |ui| {
                if !self.skin_msg.is_empty() {
                    ui.label(egui::RichText::new(&self.skin_msg).color(ui.visuals().warn_fg_color));
                    ui.add_space(6.0);
                }
                ui.heading("Skin");
                ui.horizontal(|ui| {
                    let mut pick = None;
                    egui::ComboBox::from_id_salt("skin_pick").selected_text(&self.skin.name).width(200.0).show_ui(ui, |ui| {
                        for n in skin::Skin::list() {
                            if ui.selectable_label(n == self.skin.name, &n).clicked() {
                                pick = Some(n);
                            }
                        }
                    });
                    if let Some(n) = pick {
                        self.select_skin(&n);
                        self.skin_msg.clear();
                    }
                    if ui.button("📂 Import osu! skin…").on_hover_text("Pick an osu! skin folder (one with skin.ini). Its 4K settings and images are copied into a new josu skin.").clicked() {
                        if let Some(dir) = rfd::FileDialog::new().set_title("osu! skin folder").pick_folder() {
                            match skin::import_osu(&dir) {
                                Ok((s, notes)) => {
                                    let name = s.name.clone();
                                    self.select_skin(&name);
                                    self.skin_msg = if notes.is_empty() { format!("Imported \"{name}\".") } else { format!("Imported \"{name}\" ({}).", notes.join("; ")) };
                                }
                                Err(e) => self.skin_msg = format!("Import failed: {e}"),
                            }
                        }
                    }
                });
                ui.add_space(8.0);
                let before = self.skin.clone();
                let s = &mut self.skin;
                egui::Grid::new("skin_sizes").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Column width");
                    ui.horizontal(|ui| {
                        for w in s.column_width.iter_mut() {
                            ui.add(egui::DragValue::new(w).range(10.0..=200.0).speed(0.5));
                        }
                    });
                    ui.end_row();
                    ui.label("Column spacing");
                    ui.add(egui::DragValue::new(&mut s.column_spacing).range(0.0..=60.0).speed(0.5));
                    ui.end_row();
                    ui.label("Hit position");
                    ui.add(egui::Slider::new(&mut s.hit_position, 240.0..=480.0).text("of 480"));
                    ui.end_row();
                    ui.label("Note height");
                    ui.add(egui::Slider::new(&mut s.note_height, 2.0..=60.0)).on_hover_text("For notes drawn without an image");
                    ui.end_row();
                    ui.label("Background dim");
                    ui.add(egui::Slider::new(&mut s.background_dim, 0..=255));
                    ui.end_row();
                    ui.label("Note image height");
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.note_height_width).range(0.0..=200.0).speed(0.5));
                        ui.weak(if s.note_height_width > 0.0 { "scaled as if the column were this wide" } else { "0 = scale to the narrowest column" });
                    })
                    .response
                    .on_hover_text("osu!'s WidthForNoteHeightScale: note images are stretched to the column width, and their height is scaled as if the column were this wide");
                    ui.end_row();
                    ui.label("Keys under notes");
                    ui.checkbox(&mut s.keys_under_notes, "Draw notes over the key images");
                    ui.end_row();
                    ui.label("Judgement line");
                    ui.color_edit_button_srgba_unmultiplied(&mut s.judgement_line_color);
                    ui.end_row();
                    for (label, colors) in [
                        ("Notes", &mut s.note_color),
                        ("Long note bodies", &mut s.ln_body_color),
                        ("Columns", &mut s.column_color),
                        ("Keys", &mut s.key_color),
                        ("Keys pressed", &mut s.key_down_color),
                        ("Key lighting", &mut s.light_color),
                    ] {
                        ui.label(label);
                        ui.horizontal(|ui| {
                            for col in colors.iter_mut() {
                                ui.color_edit_button_srgba_unmultiplied(col);
                            }
                        });
                        ui.end_row();
                    }
                });
                let n_images = {
                    let im = &s.images;
                    im.note.iter().chain(&im.head).chain(&im.body).chain(&im.tail).chain(&im.key).chain(&im.key_down).flatten().count()
                };
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if n_images > 0 {
                        ui.label(format!("{n_images} images in use (they replace the note/key colours)"));
                        if ui.small_button("Use colours instead").clicked() {
                            s.images = skin::Images::default();
                        }
                    } else {
                        ui.weak("No images: notes and keys are drawn with the colours above.");
                    }
                });
                if ui.small_button("Reset sizes and colours to josu's").clicked() {
                    *s = skin::Skin { name: s.name.clone(), images: s.images.clone(), ..skin::Skin::default() };
                }
                if *s != before {
                    if let Err(e) = s.save() {
                        self.skin_msg = format!("Could not save skin: {e}");
                    }
                }

                ui.add_space(16.0);
                ui.heading("Gameplay");
                ui.weak("These stay the same whichever skin you use.");
                ui.add_space(4.0);
                let before = self.settings.clone();
                let mut bind = None;
                egui::Grid::new("gameplay").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
                    ui.label("Keys");
                    ui.horizontal(|ui| {
                        for c in 0..4 {
                            let label = if self.binding == Some(c) { "press a key…".to_string() } else { self.settings.play_keys[c].clone() };
                            if ui.add(egui::Button::new(label).min_size(egui::vec2(56.0, 0.0))).on_hover_text("Click, then press the key for this column (Esc cancels)").clicked() {
                                bind = Some(c);
                            }
                        }
                    });
                    ui.end_row();
                    ui.label("Scroll speed");
                    ui.add(egui::Slider::new(&mut self.settings.scroll_ms, 150.0..=2000.0).suffix(" ms").logarithmic(true))
                        .on_hover_text("How long a note is on screen before the hit line. Lower = faster. F3 / F4 change it while playing.");
                    ui.end_row();
                    ui.label("Audio offset");
                    ui.horizontal(|ui| {
                        ui.add(egui::Slider::new(&mut self.settings.offset_ms, -300.0..=300.0).suffix(" ms"))
                            .on_hover_text("Positive if you hit late on every map: presses are judged this much earlier (notes stay on the music)");
                        ui.checkbox(&mut self.settings.auto_offset, "Adjust after each play")
                            .on_hover_text("After a play with 100+ hits, move the offset halfway toward your median hit error");
                    });
                    ui.end_row();
                    ui.label("Volume");
                    ui.add(egui::Slider::new(&mut self.settings.volume, 0.0..=1.0));
                    ui.end_row();
                    ui.label("Allow special");
                    ui.checkbox(&mut self.settings.allow_special, "Etterna mines, fakes and lifts")
                        .on_hover_text("Adds the Etterna-only objects a chart has. Mines: don't press (hitting one costs 7 Wife3 points). Fakes: shown, never judged. Lifts: judged when you let go. Ratings (dans, MSD, stars) don't change.");
                    ui.end_row();
                    ui.label("Judging");
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.settings.rules, "osu".to_string(), "osu!mania (OD)");
                            ui.selectable_value(&mut self.settings.rules, "etterna".to_string(), "Etterna (judge)");
                        });
                        if self.settings.rules == "etterna" {
                            ui.horizontal(|ui| {
                                for j in 4u8..=9 {
                                    let label = if j == 9 { "Justice".to_string() } else { format!("J{j}") };
                                    ui.selectable_value(&mut self.settings.judge, j, label).on_hover_text(format!(
                                        "Marvelous ±{:.1} ms, Perfect ±{:.1}, Great ±{:.1}, Good ±{:.1}, Bad ±180",
                                        22.5 * play::Rules::judge_scale(j),
                                        45.0 * play::Rules::judge_scale(j),
                                        90.0 * play::Rules::judge_scale(j),
                                        135.0 * play::Rules::judge_scale(j),
                                    ));
                                }
                            });
                            ui.weak("Wife3 accuracy, Etterna grades (AA, AAA…). Good, Bad and Miss break combo.");
                        } else {
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut self.settings.map_od, "Each map's own OD");
                                ui.add_enabled(
                                    !self.settings.map_od,
                                    egui::Slider::new(&mut self.settings.od, 0.0..=10.0).step_by(0.1).text("OD"),
                                );
                            });
                            let od = if self.settings.map_od { 8.0 } else { self.settings.od };
                            ui.weak(format!(
                                "{}MAX ±16 ms, 300 ±{:.0}, 200 ±{:.0}, 100 ±{:.0}, 50 ±{:.0}",
                                if self.settings.map_od { "At OD 8: " } else { "" },
                                64.0 - 3.0 * od,
                                97.0 - 3.0 * od,
                                127.0 - 3.0 * od,
                                151.0 - 3.0 * od
                            ));
                        }
                    });
                    ui.end_row();
                    ui.label("Scroll changes");
                    ui.checkbox(&mut self.settings.sv, "Follow the map's SV and BPM changes")
                        .on_hover_text("Off = every note moves at the same speed (like osu!'s constant speed mod)");
                    ui.end_row();
                });
                if let Some(c) = bind {
                    self.binding = Some(c);
                }
                if self.settings.play_keys != before.play_keys
                    || self.settings.scroll_ms != before.scroll_ms
                    || self.settings.offset_ms != before.offset_ms
                    || self.settings.auto_offset != before.auto_offset
                    || self.settings.allow_special != before.allow_special
                    || self.settings.volume != before.volume
                    || self.settings.sv != before.sv
                    || self.settings.rules != before.rules
                    || self.settings.map_od != before.map_od
                    || self.settings.od != before.od
                    || self.settings.judge != before.judge
                {
                    let _ = self.settings.save();
                }
                ui.add_space(8.0);
                ui.weak("Play a map: double-click its difficulty in the Library (or right-click → Play). 4K only for now.");
                ui.weak(format!("Skins live in {}", skin::skins_dir().display()));
            }));
        });
    }

    fn folder_list(ui: &mut egui::Ui, id: &str, list: &mut Vec<PathBuf>, kind: SourceKind) {
        let mut remove = None;
        egui::Grid::new(id)
            .num_columns(3)
            .spacing([8.0, 6.0])
            .show(ui, |ui| {
                for (i, p) in list.iter().enumerate() {
                    let ok = p.is_dir();
                    ui.label(if ok { "✔" } else { "⚠" }).on_hover_text(if ok {
                        "Folder found"
                    } else {
                        "Folder not found"
                    });
                    ui.label(p.display().to_string());
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
        if let Some(i) = remove {
            list.remove(i);
        }
        if list.is_empty() {
            ui.weak("None");
        }
        let what = match kind {
            SourceKind::Lazer => "Add lazer folder…",
            SourceKind::Stable => "Add Songs folder…",
            SourceKind::Etterna => "Add Etterna Songs folder…",
            SourceKind::Quaver => "Add Quaver Songs folder…",
        };
        if ui.button(what).clicked() {
            if let Some(p) = rfd::FileDialog::new().set_title(what).pick_folder() {
                let p = match kind {
                    SourceKind::Lazer => normalize_lazer(p),
                    // Etterna's own folder holds `Songs` just like osu!'s.
                    SourceKind::Stable | SourceKind::Etterna | SourceKind::Quaver => {
                        normalize_stable(p)
                    }
                };
                if !list.contains(&p) {
                    list.push(p);
                }
            }
        }
    }

    /// Your skill per skillset from your plays, and maps to play next.
    fn skills_ui(&mut self, ui: &mut egui::Ui) {
        let p = self.profile.clone();
        let names = [
            "Stream",
            "Jumpstream",
            "Handstream",
            "Stamina",
            "Jackspeed",
            "Chordjack",
            "Technical",
            "Manip",
            "LN",
            "SV",
        ];
        ui.heading("Your skills");
        if p.counted == 0 {
            ui.label("No plays yet. Finish some maps (any rules, any rate) and your skills show up here.");
            ui.weak("Each finished play is rated the way Etterna rates scores: MinaCalc on the map at the rate you played, at your Wife3 J4 accuracy. Your best play on each map counts.");
        } else {
            ui.label(format!(
                "Overall {:.2}  ·  from {} plays{}",
                p.overall,
                p.counted,
                if p.manip_skipped > 0 {
                    format!(
                        " ({} left out for a manip score of {:.0}+)",
                        p.manip_skipped,
                        skills::MANIP_LIMIT
                    )
                } else {
                    String::new()
                }
            ));
        }
        ui.add_space(6.0);
        let top = p.skills.iter().cloned().fold(1.0, f64::max);
        let weakest = p.weakest();
        ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
        egui::Grid::new("skills_grid")
            .num_columns(4)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                for k in 0..7 {
                    let v = p.skills[k];
                    let name = egui::RichText::new(names[k]);
                    ui.label(if p.counted > 0 && k == weakest {
                        name.strong().color(egui::Color32::from_rgb(255, 215, 90))
                    } else {
                        name
                    });
                    ui.add(
                        egui::ProgressBar::new((v / top) as f32)
                            .desired_width(260.0)
                            .text(if v > 0.0 { format!("{v:.2}") } else { "–".into() }),
                    );
                    ui.label(if p.counted > 0 && k == weakest {
                        egui::RichText::new("weakest").weak()
                    } else if p.counted > 0 && p.skill_maps[k] < skills::SKILL_MIN_MAPS {
                        // Low because it's hardly been tested.
                        egui::RichText::new(match p.skill_maps[k] {
                            0 => "no maps yet".to_string(),
                            1 => "only 1 map".to_string(),
                            n => format!("only {n} maps"),
                        })
                        .weak()
                    } else {
                        egui::RichText::new("")
                    });
                    ui.label("");
                    ui.end_row();
                }
                // Manip, a skill of its own.
                ui.label(egui::RichText::new("Manip").italics());
                let m = p.manip;
                ui.add(
                    egui::ProgressBar::new((m / top).min(1.0) as f32)
                        .desired_width(260.0)
                        .text(if m > 0.0 { format!("{m:.2}") } else { "–".into() }),
                )
                .on_hover_text(format!(
                    "From {} plays with a manip score of {:.0}+, rated like the others: mash a harder map more cleanly (pairs hit in the middle) and this goes up. These plays don't count toward the skillsets above.",
                    p.manip_plays,
                    skills::MANIP_LIMIT
                ));
                ui.label(match p.manip_acc {
                    Some(a) => format!("manip accuracy {a:.1}%"),
                    None => String::new(),
                });
                ui.label("");
                ui.end_row();
                // LN, also a skill of its own.
                ui.label(egui::RichText::new("LN").italics());
                let l = p.ln;
                ui.add(
                    egui::ProgressBar::new((l / 10.0).min(1.0) as f32)
                        .desired_width(260.0)
                        .text(if l > 0.0 { format!("{l:.2}★") } else { "–".into() }),
                )
                .on_hover_text(format!(
                    "In osu! stars (lazer's star rating is spot on for LN maps; Etterna's calculator badly underrates them): the average star rating, at the rate you played, of your best {} maps with at least {:.0}% long notes played with {:.0}%+ Wife3 J4, once you have {} such plays ({} so far). They count toward the skillsets above too.",
                    skills::LN_TOP, self.settings.ln_skill_min, skills::LN_WIFE, skills::LN_MIN_PLAYS, p.ln_plays
                ));
                let mut t = self.settings.ln_skill_min;
                ui.horizontal(|ui| {
                    ui.label("LN map from");
                    if ui
                        .add(egui::DragValue::new(&mut t).range(1.0..=100.0).speed(1.0).suffix("% LN"))
                        .changed()
                    {
                        self.settings.ln_skill_min = t;
                        let _ = self.settings.save();
                    }
                });
                ui.label("");
                ui.end_row();
        // SV, a skill of its own as well.
                ui.label(egui::RichText::new("SV").italics());
                let v = p.sv;
                ui.add(
                    egui::ProgressBar::new((v / top).min(1.0) as f32)
                        .desired_width(260.0)
                        .text(if v > 0.0 { format!("{v:.2}") } else { "–".into() }),
                )
                .on_hover_text(format!(
                    "Rated like the skillsets, from your {} plays on maps where at least {:.0}% of the notes are read during real SV (3+ speed changes within a second), played with the map's SV on. Readability is a skill of its own: compare this with your skillsets to see how much SV costs you.",
                    p.sv_plays, self.settings.sv_skill_min
                ));
                let mut t = self.settings.sv_skill_min;
                ui.horizontal(|ui| {
                    ui.label("SV map from");
                    if ui
                        .add(egui::DragValue::new(&mut t).range(1.0..=100.0).speed(1.0).suffix("% SV"))
                        .changed()
                    {
                        self.settings.sv_skill_min = t;
                        let _ = self.settings.save();
                    }
                });
                ui.label("");
                ui.end_row();
            });
        });
        // The four map types on the right.
        ui.add_space(30.0);
        let weakest_type = (0..4)
            .filter(|&t| p.types[t] > 0.0)
            .min_by(|&a, &b| p.types[a].total_cmp(&p.types[b]));
        egui::Grid::new("types_grid")
            .num_columns(3)
            .spacing([14.0, 6.0])
            .show(ui, |ui| {
                for (t, (_, n)) in skills::TYPES.iter().enumerate() {
                    let v = p.types[t];
                    let weak = weakest_type == Some(t);
                    let name = egui::RichText::new(*n);
                    ui.label(if weak {
                        name.strong().color(egui::Color32::from_rgb(255, 215, 90))
                    } else {
                        name
                    });
                    ui.add(
                        egui::ProgressBar::new((v / top).min(1.0) as f32)
                            .desired_width(260.0)
                            .text(if v > 0.0 {
                                format!("{v:.2}")
                            } else {
                                format!("{} of {} maps", p.type_maps[t], skills::TYPE_MIN_MAPS)
                            }),
                    )
                    .on_hover_text(format!(
                        "From your plays on {} maps whose role (Library) is {}: your best play on each, by overall score rating. Needs {} maps.",
                        p.type_maps[t], skills::TYPES[t].0, skills::TYPE_MIN_MAPS
                    ));
                    ui.label(egui::RichText::new(if weak { "weakest" } else { "" }).weak());
                    ui.end_row();
                }
            });
        });
        if (self.settings.ln_skill_min - p.ln_min).abs() > 1e-9
            || (self.settings.sv_skill_min - p.sv_min).abs() > 1e-9
        {
            self.profile = skills::Profile::from_scores(
                &self.scores,
                self.settings.ln_skill_min,
                self.settings.sv_skill_min,
            );
        }

        ui.add_space(14.0);
        ui.heading("What to play");
        ui.horizontal(|ui| {
            for g in skills::Goal::ALL {
                if ui
                    .selectable_label(self.goal == g, g.name())
                    .on_hover_text(g.help())
                    .clicked()
                {
                    self.goal = g;
                }
            }
        });
        let mut k = self.skill_pick.unwrap_or(Some(weakest));
        let mut kind = self.type_pick;
        ui.horizontal(|ui| {
            ui.label("Skill");
            egui::ComboBox::from_id_salt("skill_pick")
                .selected_text(k.map_or("Any", |k| names[k]))
                .height(300.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut k, None, "Any");
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut k, Some(i), *n);
                    }
                });
            ui.label("Type");
            egui::ComboBox::from_id_salt("type_pick")
                .selected_text(kind.map_or("Any", |t| skills::TYPES[t].1))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut kind, None, "Any");
                    for (i, t) in skills::TYPES.iter().enumerate() {
                        ui.selectable_value(&mut kind, Some(i), t.1);
                    }
                })
                .response
                .on_hover_text("What kind of map it is, by DanOverlay. With a skill picked too, maps must be both, e.g. LN + Tech.");
        });
        if k != self.skill_pick.unwrap_or(Some(weakest)) {
            self.skill_pick = Some(k);
        }
        self.type_pick = kind;
        let is_ln = k == Some(skills::LN);
        let is_sv = k == Some(skills::SV);
        let sv_lift = if is_sv { p.sv_lift() } else { None };
        let level = p.level(k, kind);
        ui.horizontal(|ui| {
            let rating = if level > 0.0 {
                let of = match (k, kind) {
                    (Some(k), _) => names[k],
                    (None, Some(t)) => skills::TYPES[t].1,
                    (None, None) => "overall",
                };
                ui.label(format!("Your {of} level"));
                level
            } else if is_ln {
                ui.label("Your LN level (★)").on_hover_text(format!(
                    "Set by hand until you have {} plays on LN maps with {:.0}%+ Wife3 J4 ({} so far)",
                    skills::LN_MIN_PLAYS,
                    skills::LN_WIFE,
                    p.ln_plays
                ));
                ui.add(
                    egui::DragValue::new(&mut self.start_ln)
                        .range(0.5..=12.0)
                        .speed(0.05),
                );
                self.start_ln
            } else {
                ui.label("Your level (MSD)");
                ui.add(
                    egui::DragValue::new(&mut self.start_level)
                        .range(1.0..=45.0)
                        .speed(0.1),
                );
                self.start_level
            };
            if is_ln {
                let (lo, hi) = self.goal.range_stars(rating);
                ui.weak(format!("{rating:.2}★  ·  maps {lo:.2}–{hi:.2}★"));
            } else {
                let (lo, hi) = self.goal.range(rating);
                ui.weak(match sv_lift {
                    Some((most, up)) => format!(
                        "{rating:.2}  ·  maps MSD {:.1}–{:.1} up to {:.0}% SV, {lo:.1}–{hi:.1} above that",
                        lo + up,
                        hi + up,
                        most * 100.0
                    ),
                    None => format!("{rating:.2}  ·  maps MSD {lo:.1}–{hi:.1}"),
                })
                .on_hover_text(if is_sv {
                    "MSD ignores SV, so your SV rating is lower than what your hands can do. Maps with no more SV than you've already played at 90%+ (Wife3 J4) are suggested a bit harder: halfway to your overall rating, at most 2 MSD."
                } else {
                    self.goal.help()
                });
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.suggest_rates, "Use rates")
                .on_hover_text("Also offer maps at 0.8x-1.5x (SV maps and jackspeed from 0.5x: slowed down, SV stays SV and jacks stay jacks) when that brings them into range (MSD at a rate is estimated here; Rates… shows the exact value)");
            ui.checkbox(&mut self.hide_played, "Hide maps I've played");
            if ui
                .checkbox(&mut self.settings.hide_vibro, "Hide vibro")
                .on_hover_text(format!(
                    "Leave out maps where 10% or more of the notes are in runs of 6+ on one key with less than {:.0} ms between them (143 BPM 1/4 jacks), at the rate they're suggested at",
                    josu_core::osu::VIBRO_MS
                ))
                .changed()
            {
                let _ = self.settings.save();
            }
            if ui.button("🔀 Other maps").clicked() {
                self.suggest_seed = self.suggest_seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            }
        });
        if is_ln {
            ui.weak(format!(
                "Maps with at least {:.0}% long notes, by osu! star rating. Dan shows DanOverlay's LN Course dan where the map has one.",
                self.settings.ln_skill_min
            ));
        }
        if k == Some(skills::SV) {
            ui.weak(format!(
                "Maps where at least {:.0}% of the notes are read during real SV (3+ speed changes within a second), by overall MSD (which ignores SV, so they play harder than their MSD). Keep \"Follow SV\" on in Skin & play or the SV won't show.",
                self.settings.sv_skill_min
            ));
        }
        if k == Some(skills::MANIP) {
            ui.weak("Mashable maps (mainly stream, jumpstream, handstream or technical) by overall MSD. Mash on purpose and aim for the middle of each pair: the results' Manip accuracy shows how well.");
        }
        ui.add_space(6.0);
        if self.rated.is_empty() {
            ui.label("Rate your library first (Library tab).");
            return;
        }
        let (lo, hi) = if is_ln {
            let r = if p.ln > 0.0 { p.ln } else { self.start_ln };
            self.goal.range_stars(r)
        } else {
            let r = if level > 0.0 { level } else { self.start_level };
            self.goal.range(r)
        };
        let hide_fillers = self.settings.hide_fillers;
        let keep = move |r: &Rated| !(hide_fillers && is_filler(r));
        let skip: std::collections::HashSet<PathBuf> = if self.hide_played {
            self.scores.iter().map(|s| s.path.clone()).collect()
        } else {
            Default::default()
        };
        let list = skills::suggest(
            &self.rated,
            k,
            kind,
            lo,
            hi,
            self.suggest_rates,
            &skip,
            self.suggest_seed,
            20,
            self.settings.ln_skill_min / 100.0,
            self.settings.sv_skill_min / 100.0,
            sv_lift,
            !self.settings.hide_vibro,
            &keep,
        );
        if list.is_empty() {
            ui.label("No maps in your library fit. Try Use rates, another skill or type (or Any), or rate more folders.");
            return;
        }
        let mut play_at: Option<(PathBuf, f64)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("suggest_grid")
                .num_columns(5)
                .striped(true)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("");
                    ui.strong(match k {
                        Some(k) if k == skills::LN => "LN ★".to_string(),
                        Some(k) => names[k].to_string(),
                        None => "MSD".to_string(),
                    });
                    ui.strong("Rate");
                    ui.strong("Dan");
                    ui.strong("Map");
                    ui.end_row();
                    for s in &list {
                        let r = &self.rated[s.idx];
                        if ui.button("▶ Play").clicked() {
                            play_at = Some((r.map.path.clone(), s.rate));
                        }
                        let at_rate = (s.rate - 1.0).abs() > 1e-9;
                        let star = if is_ln { "★" } else { "" };
                        ui.label(if at_rate {
                            format!("≈{:.2}{star}", s.msd)
                        } else {
                            format!("{:.2}{star}", s.msd)
                        });
                        ui.label(format!("{:.2}x", s.rate));
                        let dan = r
                            .result
                            .as_ref()
                            .ok()
                            .and_then(|d| {
                                // LN: DanOverlay's LN Course dan where there is one.
                                let ln = d.ln_course.clone().filter(|_| is_ln);
                                ln.or_else(|| d.reform.clone())
                            })
                            .unwrap_or_default();
                        ui.label(if at_rate {
                            format!("{dan} (1.0x)")
                        } else {
                            dan
                        });
                        let sv = match r.map.sv {
                            Some(v) if is_sv => format!("{:.0}% SV  ·  ", v * 100.0),
                            _ => String::new(),
                        };
                        ui.label(format!(
                            "{sv}{} - {} [{}]",
                            r.map.artist, r.map.title, r.map.version
                        ));
                        ui.end_row();
                    }
                });
        });
        if let Some((path, rate)) = play_at {
            self.start_play_at(&path, rate);
        }
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            if !self.settings_msg.is_empty() {
                ui.label(egui::RichText::new(&self.settings_msg).color(ui.visuals().warn_fg_color));
                ui.add_space(8.0);
            }
            ui.heading("Library folders");
            ui.add_space(4.0);
            ui.strong("osu! stable — Songs folder");
            ui.weak("e.g. …\\AppData\\Local\\osu!\\Songs (picking the osu! folder also works)");
            Self::folder_list(ui, "stable", &mut self.settings.stable, SourceKind::Stable);
            ui.add_space(10.0);
            ui.strong("osu! lazer — files folder");
            ui.weak("e.g. …\\AppData\\Roaming\\osu\\files (picking the osu folder also works)");
            Self::folder_list(ui, "lazer", &mut self.settings.lazer, SourceKind::Lazer);
            ui.add_space(10.0);
            ui.strong("Etterna / StepMania — Songs folder");
            ui.weak(r"e.g. C:\Games\Etterna\Songs. 4K (dance-single) charts are rated and playable like osu! maps.");
            Self::folder_list(ui, "etterna", &mut self.settings.etterna, SourceKind::Etterna);
            ui.add_space(10.0);
            ui.strong("Quaver — Songs folder");
            ui.weak(r"e.g. …\steamapps\common\Quaver\Songs. Charts keep their scroll speed changes.");
            Self::folder_list(ui, "quaver", &mut self.settings.quaver, SourceKind::Quaver);
            ui.add_space(10.0);
            if ui
                .button("🔍 Detect automatically")
                .on_hover_text("Look for osu! stable, lazer, Etterna and Quaver on every drive")
                .clicked()
            {
                let found = Settings::detect();
                let mut added = 0;
                for p in found.stable {
                    if !self.settings.stable.contains(&p) {
                        self.settings.stable.push(p);
                        added += 1;
                    }
                }
                for p in found.lazer {
                    if !self.settings.lazer.contains(&p) {
                        self.settings.lazer.push(p);
                        added += 1;
                    }
                }
                for p in found.etterna {
                    if !self.settings.etterna.contains(&p) {
                        self.settings.etterna.push(p);
                        added += 1;
                    }
                }
                for p in found.quaver {
                    if !self.settings.quaver.contains(&p) {
                        self.settings.quaver.push(p);
                        added += 1;
                    }
                }
                self.settings_msg = if added == 0 {
                    "Nothing new found.".into()
                } else {
                    format!("Added {added} folder(s).")
                };
            }

            ui.add_space(16.0);
            ui.heading("Rating");
            ui.add_space(4.0);
            egui::Grid::new("opts")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Key count");
                    egui::ComboBox::from_id_salt("keys")
                        .selected_text(match self.settings.keys {
                            0 => "All".to_string(),
                            k => format!("{k}K"),
                        })
                        .show_ui(ui, |ui| {
                            for (k, l) in [(4u8, "4K"), (7, "7K"), (0, "All")] {
                                ui.selectable_value(&mut self.settings.keys, k, l);
                            }
                        });
                    ui.end_row();
                    ui.label("Dan sets");
                    ui.checkbox(
                        &mut self.settings.all_sets,
                        "Signicial, Shoegazer and LN Course on every 4K map",
                    );
                    ui.end_row();
                    ui.label("Parallel jobs");
                    ui.add(egui::Slider::new(&mut self.settings.jobs, 1..=64));
                    ui.end_row();
                    ui.label("On launch");
                    ui.checkbox(
                        &mut self.settings.rate_on_start,
                        "Refresh ratings when josu opens (only new maps are analyzed)",
                    );
                    ui.end_row();
                    ui.label("Window");
                    ui.checkbox(&mut self.settings.fullscreen, "Fullscreen, borderless (F11)");
                    ui.end_row();
                    ui.label("Overlays");
                    match self.live.status() {
                        Ok(ports) if ports.contains(&live::PORT) => ui.label(
                            "tosu-compatible live data at http://127.0.0.1:24050 (ws /ws, /websocket/v2; /json, /json/v2)",
                        ),
                        Ok(ports) => ui.label(format!(
                            "tosu-compatible live data at http://127.0.0.1:{}. Port 24050 is taken (tosu is probably running); josu takes it over when tosu closes.",
                            ports[0]
                        )),
                        Err(e) => ui.label(format!("Live data for overlays is off: {e}")),
                    };
                    ui.end_row();
                });

            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if ui.button("💾 Save").clicked() {
                    self.settings_msg = match self.settings.save() {
                        Ok(()) => "Saved.".into(),
                        Err(e) => format!("Could not save settings: {e}"),
                    };
                }
                if ui
                    .add_enabled(self.job.is_none(), egui::Button::new("💾 Save & rate"))
                    .clicked()
                {
                    match self.settings.save() {
                        Ok(()) => {
                            self.settings_msg.clear();
                            self.tab = Tab::Library;
                            self.start(ui.ctx());
                        }
                        Err(e) => self.settings_msg = format!("Could not save settings: {e}"),
                    }
                }
            });
            ui.add_space(8.0);
            ui.weak(format!(
                "Settings and caches live in {}",
                data_dir().display()
            ));
        });
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Rating holds while you play, so it can't take the CPU from the
        // player; it goes on from the results screen.
        let playing = self.play.as_ref().is_some_and(|p| p.results.is_none());
        josu_core::pause::set(playing);
        if !playing {
            self.poll();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            self.settings.fullscreen = !self.settings.fullscreen;
            let _ = self.settings.save();
        }
        if self.fullscreen != self.settings.fullscreen {
            self.fullscreen = self.settings.fullscreen;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
        }
        let mut new_scores = false;
        while let Ok(s) = self.score_rx.try_recv() {
            self.scores.push(s);
            new_scores = true;
        }
        if new_scores {
            self.profile = skills::Profile::from_scores(
                &self.scores,
                self.settings.ln_skill_min,
                self.settings.sv_skill_min,
            );
        }
        self.push_live();
        if self.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.textures.sync(ctx, &self.skin);
        if self.play.is_some() {
            let mut outcome = play::Outcome::Playing;
            egui::CentralPanel::default()
                .frame(egui::Frame::none().fill(egui::Color32::from_rgb(8, 8, 12)))
                .show(ctx, |ui| {
                    if let Some(p) = self.play.as_mut() {
                        outcome = p.ui(ui, &self.skin, &self.textures);
                        // Save the play to your scores once its results show.
                        if let Some(r) = p.results.as_ref().filter(|r| !r.quit) {
                            if !p.saved && !p.chart.path.as_os_str().is_empty() {
                                p.saved = true;
                                let secs = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .map_or(0, |d| d.as_secs());
                                let mut score = skills::Score {
                                    time: secs,
                                    path: p.chart.path.clone(),
                                    artist: p.chart.artist.clone(),
                                    title: p.chart.title.clone(),
                                    version: p.chart.version.clone(),
                                    rate: p.rate(),
                                    rules: r.rules.name(),
                                    accuracy: r.accuracy,
                                    wife: r.wife_j4,
                                    manip: r.manip.map(|m| m.score),
                                    manip_acc: r.manip_acc_j4,
                                    ln: Some(p.chart.ln_share()),
                                    stars: None,
                                    sv: None,
                                    sv_on: Some(p.follows_sv()),
                                    sv_ver: 0,
                                    role: self
                                        .rated
                                        .iter()
                                        .find(|m| m.map.path == p.chart.path)
                                        .and_then(|m| m.result.as_ref().ok()?.primary_role.clone()),
                                    ssr: None,
                                };
                                let tx = self.score_tx.clone();
                                let file = skills::scores_file(&data_dir());
                                std::thread::spawn(move || {
                                    score.ssr = skills::ssr(&score.path, score.rate, score.wife);
                                    score.stars = skills::stars(&score.path, score.rate);
                                    if let Some(m) = josu_core::osu::read(&score.path) {
                                        score.sv = m.sv.map(f64::from);
                                        score.sv_ver = m.sv_ver;
                                    }
                                    let _ = skills::append(&file, &score);
                                    let _ = tx.send(score);
                                });
                            }
                        }
                        // Save an automatic offset change as soon as the results show.
                        if let Some((_, new)) = p.results.as_ref().and_then(|r| r.new_offset) {
                            if self.settings.offset_ms != new {
                                self.settings.offset_ms = new;
                                let _ = self.settings.save();
                            }
                        }
                    }
                });
            match outcome {
                play::Outcome::Playing => {}
                play::Outcome::Exit | play::Outcome::Retry => {
                    let p = self.play.take().unwrap();
                    if p.scroll_ms() != self.settings.scroll_ms {
                        self.settings.scroll_ms = p.scroll_ms();
                        let _ = self.settings.save();
                    }
                    if matches!(outcome, play::Outcome::Retry) {
                        if p.chart.path.as_os_str().is_empty() {
                            self.start_demo();
                        } else {
                            self.start_play_at(&p.chart.path, p.rate());
                        }
                    }
                }
            }
            return;
        }
        egui::TopBottomPanel::top("tabs").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("josu");
                ui.add_space(12.0);
                ui.selectable_value(&mut self.tab, Tab::Library, "Library");
                ui.selectable_value(&mut self.tab, Tab::Skills, "Skills");
                ui.selectable_value(&mut self.tab, Tab::Skin, "Skin & play");
                ui.selectable_value(&mut self.tab, Tab::Settings, "Settings");
            });
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(ctx, |ui| match self.tab {
            Tab::Library => self.library_ui(ui),
            Tab::Skills => self.skills_ui(ui),
            Tab::Skin => self.skin_ui(ui),
            Tab::Settings => self.settings_ui(ui),
        });
    }
}

fn main() -> eframe::Result<()> {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("josu")
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([700.0, 400.0]),
        // vsync adds a refresh or more between a frame and the screen, which
        // shows up as late hits in the player.
        vsync: false,
        ..Default::default()
    };
    eframe::run_native("josu", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}
