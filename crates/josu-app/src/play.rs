//! The 4K player: scrolling notes, input, judgements and results.
//!
//! Two rulesets:
//!
//! - **osu!mania** (score v1), windows from OD: MAX 16 ms, 300 64-3·OD,
//!   200 97-3·OD, 100 127-3·OD, 50 151-3·OD, miss 188-3·OD. A long note gives
//!   one judgement: the worse of its press and its release (release windows
//!   1.5x wider). Accuracy counts MAX and 300 alike; only a miss breaks combo.
//! - **Etterna** at judge J4-J9 (Justice): Marvelous 22.5, Perfect 45,
//!   Great 90, Good 135 ms, all scaled by the judge (J5 0.84, J6 0.66,
//!   J7 0.5, J8 0.33, J9 0.2); Bad stays at 180 ms. Accuracy is Wife3. A hold
//!   is judged on its head; letting go more than 250 ms before its end drops
//!   it (NG). Good, Bad and Miss break combo.

use std::fs::File;
use std::io::BufReader;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, Rounding, Stroke, Vec2};

use crate::chart::Chart;
use crate::skin::{self, Skin, Textures, KEYS};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Judgement {
    Max = 0,
    Perfect = 1,
    Great = 2,
    Good = 3,
    Meh = 4,
    Miss = 5,
}

impl Judgement {
    pub const ALL: [Judgement; 6] = [
        Judgement::Max,
        Judgement::Perfect,
        Judgement::Great,
        Judgement::Good,
        Judgement::Meh,
        Judgement::Miss,
    ];

    pub fn color(self) -> Color32 {
        match self {
            Judgement::Max => Color32::from_rgb(160, 235, 255),
            Judgement::Perfect => Color32::from_rgb(255, 215, 90),
            Judgement::Great => Color32::from_rgb(110, 225, 110),
            Judgement::Good => Color32::from_rgb(90, 150, 255),
            Judgement::Meh => Color32::from_rgb(170, 170, 170),
            Judgement::Miss => Color32::from_rgb(240, 70, 70),
        }
    }

    fn osu_points(self) -> f64 {
        match self {
            Judgement::Max | Judgement::Perfect => 300.0,
            Judgement::Great => 200.0,
            Judgement::Good => 100.0,
            Judgement::Meh => 50.0,
            Judgement::Miss => 0.0,
        }
    }
}

/// How notes are judged and scored.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Rules {
    /// osu!mania at this OD (0-10).
    Osu { od: f64 },
    /// Etterna at this judge (4-9; 9 = Justice).
    Etterna { judge: u8 },
}

impl Rules {
    /// Etterna's window scale for a judge.
    pub fn judge_scale(judge: u8) -> f64 {
        match judge {
            1 => 1.50,
            2 => 1.33,
            3 => 1.16,
            4 => 1.00,
            5 => 0.84,
            6 => 0.66,
            7 => 0.50,
            8 => 0.33,
            _ => 0.20,
        }
    }

    pub fn name(self) -> String {
        match self {
            Rules::Osu { od } => format!("osu!mania OD {od:.1}"),
            Rules::Etterna { judge: 9 } => "Etterna Justice (J9)".into(),
            Rules::Etterna { judge } => format!("Etterna J{judge}"),
        }
    }

    pub fn label(self, j: Judgement) -> &'static str {
        match self {
            Rules::Osu { .. } => ["MAX", "300", "200", "100", "50", "MISS"][j as usize],
            Rules::Etterna { .. } => {
                ["Marvelous", "Perfect", "Great", "Good", "Bad", "Miss"][j as usize]
            }
        }
    }

    /// Hit windows (± ms) for the five hit judgements, then how early a press
    /// still hits the note (and counts as a miss if outside the fifth window).
    fn windows(self) -> [f64; 6] {
        match self {
            Rules::Osu { od } => {
                let od = od.clamp(0.0, 10.0);
                [
                    16.0,
                    64.0 - 3.0 * od,
                    97.0 - 3.0 * od,
                    127.0 - 3.0 * od,
                    151.0 - 3.0 * od,
                    188.0 - 3.0 * od,
                ]
            }
            Rules::Etterna { judge } => {
                let s = Self::judge_scale(judge);
                [22.5 * s, 45.0 * s, 90.0 * s, 135.0 * s, 180.0, 180.0]
            }
        }
    }

    fn breaks_combo(self, j: Judgement) -> bool {
        match self {
            Rules::Osu { .. } => j == Judgement::Miss,
            Rules::Etterna { .. } => j >= Judgement::Good,
        }
    }

    fn is_etterna(self) -> bool {
        matches!(self, Rules::Etterna { .. })
    }
}

const WIFE_MISS: f64 = -5.5;
const WIFE_HOLD_DROP: f64 = -4.5;
/// Etterna lets a hold go this long before dropping it.
const HOLD_LEEWAY_MS: f64 = 250.0;

/// Etterna's Wife3 points for one tap (out of 2) at `err` ms and window scale `ts`.
fn wife3(err: f64, ts: f64) -> f64 {
    const MAX: f64 = 2.0;
    let e = err.abs();
    let ridic = 5.0 * ts;
    let boo = 180.0 * ts;
    let zero = 65.0 * ts.powf(0.75);
    let dev = 22.7 * ts.powf(0.75);
    if e <= ridic {
        MAX
    } else if e <= zero {
        MAX * erf((zero - e) / dev)
    } else if e <= boo {
        (e - zero) * WIFE_MISS / (boo - zero)
    } else {
        WIFE_MISS
    }
}

/// Error function (Abramowitz-Stegun 7.1.26, error < 1.5e-7).
fn erf(x: f64) -> f64 {
    let s = x.signum();
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.3275911 * x);
    let y = 1.0
        - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t
            + 0.254829592)
            * t
            * (-x * x).exp();
    s * y
}

fn judge(err: f64, w: &[f64; 6], scale: f64) -> Judgement {
    let e = err.abs();
    for (i, j) in Judgement::ALL[..5].iter().enumerate() {
        if e <= w[i] * scale {
            return *j;
        }
    }
    Judgement::Miss
}

/// Space skips ahead when the next note is at least this far away…
const SKIP_GAP_MS: f64 = 5000.0;
/// …to this long before it.
const SKIP_LEAD_MS: f64 = 1500.0;

/// Gameplay options that aren't part of the skin.
#[derive(Clone)]
pub struct PlayOptions {
    pub keys: [Key; KEYS],
    /// Time a note takes from the top of the playfield to the hit line.
    pub scroll_ms: f64,
    /// Positive = you hit late: presses are judged this much earlier. Notes
    /// stay on the music either way, so it works whether you play by ear or
    /// by sight.
    pub offset_ms: f64,
    /// After a play, move `offset_ms` toward the mean hit error.
    pub auto_offset: bool,
    pub volume: f32,
    /// Follow the map's BPM changes and SV (off = constant speed).
    pub sv: bool,
    /// None = osu! rules at the map's own OD.
    pub rules: Option<Rules>,
}

struct NoteState {
    done: bool,
    /// Long note currently held: the press judgement and its error.
    head: Option<(Judgement, f64)>,
}

pub struct Results {
    pub rules: Rules,
    pub counts: [usize; 6],
    pub accuracy: f64,
    pub max_combo: usize,
    pub mean_error: f64,
    pub unstable_rate: f64,
    pub quit: bool,
    pub total: usize,
    /// Etterna holds: (held to the end, dropped).
    pub holds: (usize, usize),
    /// Audio offset before and after the automatic adjustment.
    pub new_offset: Option<(f64, f64)>,
}

impl Results {
    pub fn grade(&self) -> &'static str {
        let a = self.accuracy;
        if self.quit {
            return "F";
        }
        let table: &[(f64, &'static str)] = match self.rules {
            Rules::Osu { .. } => &[
                (100.0, "SS"),
                (95.0001, "S"),
                (90.0001, "A"),
                (80.0001, "B"),
                (70.0001, "C"),
            ],
            Rules::Etterna { .. } => &[
                (99.9935, "AAAAA"),
                (99.955, "AAAA"),
                (99.7, "AAA"),
                (93.0, "AA"),
                (80.0, "A"),
                (70.0, "B"),
                (60.0, "C"),
            ],
        };
        table.iter().find(|(min, _)| a >= *min).map_or("D", |g| g.1)
    }
}

pub enum Outcome {
    Playing,
    /// Back to the library.
    Exit,
    Retry,
}

pub struct Play {
    pub chart: Chart,
    opts: PlayOptions,
    rules: Rules,
    win: [f64; 6],
    state: Vec<NoteState>,
    by_col: [Vec<usize>; KEYS],
    next: [usize; KEYS],
    holding: [Option<usize>; KEYS],
    pressed: [bool; KEYS],
    key_counts: [u32; KEYS],
    light: [Option<Instant>; KEYS],
    counts: [usize; 6],
    combo: usize,
    max_combo: usize,
    errors: Vec<(f64, Judgement, Instant)>,
    all_errors: Vec<f64>,
    last: Option<(Judgement, Instant)>,
    /// Wife3 points so far and the most that could have been scored.
    wife: f64,
    wife_max: f64,
    holds: (usize, usize),
    /// Music time = clock_origin.elapsed() - lead_in; once the music plays,
    /// clock_origin is steered to follow the sink's real position.
    clock_origin: Instant,
    /// Last position the sink reported (it only advances in steps).
    last_pos: Option<f64>,
    last_frame: Instant,
    lead_in: f64,
    audio: Option<(rodio::OutputStream, rodio::Sink)>,
    audio_started: bool,
    pub audio_note: Option<String>,
    remaining: usize,
    end_time: f64,
    pub results: Option<Results>,
    speed_note: Option<Instant>,
}

impl Play {
    pub fn new(chart: Chart, audio_path: Option<std::path::PathBuf>, opts: PlayOptions) -> Play {
        let rules = opts.rules.unwrap_or(Rules::Osu { od: chart.od });
        let win = rules.windows();
        let mut by_col: [Vec<usize>; KEYS] = Default::default();
        for (i, n) in chart.notes.iter().enumerate() {
            by_col[n.col.min(KEYS - 1)].push(i);
        }
        let first = chart.notes.first().map_or(0.0, |n| n.start);
        let lead_in = (2000.0 - first).max(1000.0);
        let mut audio_note = None;
        let audio = match audio_path {
            Some(p) => match start_audio(&p, opts.volume) {
                Ok(a) => Some(a),
                Err(e) => {
                    audio_note = Some(format!("No sound: {e}"));
                    None
                }
            },
            None => {
                audio_note = Some("No sound: the song's audio file wasn't found.".into());
                None
            }
        };
        let n = chart.notes.len();
        Play {
            end_time: chart.last_time(),
            chart,
            opts,
            rules,
            win,
            state: (0..n)
                .map(|_| NoteState {
                    done: false,
                    head: None,
                })
                .collect(),
            by_col,
            next: [0; KEYS],
            holding: [None; KEYS],
            pressed: [false; KEYS],
            key_counts: [0; KEYS],
            light: [None; KEYS],
            counts: [0; 6],
            combo: 0,
            max_combo: 0,
            errors: Vec::new(),
            all_errors: Vec::new(),
            last: None,
            wife: 0.0,
            wife_max: 0.0,
            holds: (0, 0),
            clock_origin: Instant::now(),
            lead_in,
            audio,
            audio_started: false,
            last_pos: None,
            last_frame: Instant::now(),
            audio_note,
            remaining: n,
            results: None,
            speed_note: None,
        }
    }

    /// Position in the music (ms), negative during the lead-in.
    fn audio_clock(&self) -> f64 {
        self.clock_origin.elapsed().as_secs_f64() * 1000.0 - self.lead_in
    }

    /// Time presses are judged at: music position minus the offset.
    fn now(&self) -> f64 {
        self.audio_clock() - self.opts.offset_ms
    }

    /// Where Space jumps to: a moment before the next note, when that note is
    /// still far away (a long intro or break) and nothing is being held.
    fn skip_target(&self) -> Option<f64> {
        if self.opts.keys.contains(&Key::Space) || self.holding.iter().any(|h| h.is_some()) {
            return None;
        }
        let t = self.now();
        let i = self.chart.notes.partition_point(|n| n.start <= t);
        let next = self.chart.notes.get(i)?.start;
        (next - t > SKIP_GAP_MS).then_some(next - SKIP_LEAD_MS)
    }

    fn skip(&mut self) {
        let Some(target) = self.skip_target() else {
            return;
        };
        let clock = target + self.opts.offset_ms; // music position to jump to
        if clock > 0.0 {
            if let Some((_, sink)) = &self.audio {
                sink.play(); // a paused sink never carries out the seek
                if let Err(e) = sink.try_seek(Duration::from_secs_f64(clock / 1000.0)) {
                    if !self.audio_started {
                        sink.pause();
                    }
                    self.audio_note = Some(format!("Can't skip in this audio file ({e})"));
                    return;
                }
            }
            self.audio_started = true;
        }
        self.clock_origin =
            Instant::now() - Duration::from_secs_f64((self.lead_in + clock) / 1000.0);
        self.last_pos = None;
    }

    /// Start the music when its clock reaches 0, then keep the clock on the
    /// sink's real playback position, so a slow start or a stutter in the
    /// audio can't put the notes out of sync.
    fn sync_audio(&mut self) {
        if !self.audio_started {
            if self.audio_clock() < 0.0 {
                return;
            }
            if let Some((_, sink)) = &self.audio {
                sink.play();
            }
            self.audio_started = true;
            self.clock_origin = Instant::now() - Duration::from_secs_f64(self.lead_in / 1000.0);
            return;
        }
        let Some((_, sink)) = &self.audio else {
            return;
        };
        if sink.empty() {
            return; // song over: keep counting for the last notes
        }
        let pos = sink.get_pos().as_secs_f64() * 1000.0;
        // The position moves in steps of a few ms; steer only when it moves.
        if pos == 0.0 || self.last_pos == Some(pos) {
            return;
        }
        self.last_pos = Some(pos);
        let drift = pos - self.audio_clock();
        let step = if drift.abs() > 40.0 {
            drift
        } else {
            drift * 0.1
        };
        let shift = Duration::from_secs_f64(step.abs() / 1000.0);
        // Music ahead of the clock = the clock started too late = move the origin back.
        self.clock_origin = if step > 0.0 {
            self.clock_origin
                .checked_sub(shift)
                .unwrap_or(self.clock_origin)
        } else {
            self.clock_origin + shift
        };
    }

    /// Count a finished note. `err` is the press timing it is scored on (for
    /// Wife3); `show` puts it on the hit error bar.
    fn record(&mut self, j: Judgement, err: Option<f64>, show: bool) {
        self.counts[j as usize] += 1;
        self.remaining -= 1;
        if self.rules.breaks_combo(j) {
            self.combo = 0;
        } else {
            self.combo += 1;
            self.max_combo = self.max_combo.max(self.combo);
        }
        if let Rules::Etterna { judge } = self.rules {
            self.wife_max += 2.0;
            self.wife += match (j, err) {
                (Judgement::Miss, _) | (_, None) => WIFE_MISS,
                (_, Some(e)) => wife3(e, Rules::judge_scale(judge)),
            };
        }
        if let (Some(e), true) = (err, show) {
            self.show_error(e, j);
        }
        self.last = Some((j, Instant::now()));
    }

    fn show_error(&mut self, e: f64, j: Judgement) {
        self.errors.push((e, j, Instant::now()));
        self.all_errors.push(e);
    }

    /// First unfinished note in a column.
    fn front(&mut self, col: usize) -> Option<usize> {
        while let Some(&i) = self.by_col[col].get(self.next[col]) {
            if self.state[i].done {
                self.next[col] += 1;
            } else {
                return Some(i);
            }
        }
        None
    }

    fn press(&mut self, col: usize, t: f64) {
        self.pressed[col] = true;
        self.key_counts[col] += 1;
        self.light[col] = Some(Instant::now());
        if self.holding[col].is_some() {
            return;
        }
        let Some(i) = self.front(col) else { return };
        let note = &self.chart.notes[i];
        let err = t - note.start;
        if err < -self.win[5] {
            return; // too early to count
        }
        let j = judge(err, &self.win, 1.0);
        if note.end.is_some() && j != Judgement::Miss {
            self.state[i].head = Some((j, err));
            self.holding[col] = Some(i);
            self.show_error(err, j);
        } else {
            self.state[i].done = true;
            self.record(j, (j != Judgement::Miss).then_some(err), true);
        }
    }

    fn release(&mut self, col: usize, t: f64) {
        self.pressed[col] = false;
        let Some(i) = self.holding[col].take() else {
            return;
        };
        let end = self.chart.notes[i].end.unwrap_or(self.chart.notes[i].start);
        let (head, head_err) = self.state[i].head.unwrap_or((Judgement::Miss, 0.0));
        self.state[i].done = true;
        if self.rules.is_etterna() {
            // Etterna judges the head only; the hold is OK unless let go early.
            self.record(head, Some(head_err), false);
            if end - t > HOLD_LEEWAY_MS {
                self.holds.1 += 1;
                self.wife += WIFE_HOLD_DROP;
                self.combo = 0;
            } else {
                self.holds.0 += 1;
            }
        } else {
            let tail = judge(t - end, &self.win, 1.5);
            self.record(head.max(tail), Some(head_err), false);
        }
    }

    /// Misses for notes that went past, and long notes held to the end.
    fn tick(&mut self, t: f64) {
        for col in 0..KEYS {
            if let Some(i) = self.holding[col] {
                if t >= self.chart.notes[i].end.unwrap_or(0.0) {
                    self.holding[col] = None;
                    self.state[i].done = true;
                    let (head, err) = self.state[i].head.unwrap_or((Judgement::Meh, 0.0));
                    if self.rules.is_etterna() {
                        self.holds.0 += 1;
                    }
                    self.record(head, Some(err), false);
                }
            }
            while let Some(i) = self.front(col) {
                if self.holding[col] == Some(i) || t - self.chart.notes[i].start <= self.win[4] {
                    break;
                }
                self.state[i].done = true;
                if self.rules.is_etterna() && self.chart.notes[i].end.is_some() {
                    self.holds.1 += 1; // a missed hold is also a dropped one
                }
                self.record(Judgement::Miss, None, false);
            }
        }
    }

    fn finish(&mut self, quit: bool) {
        let n = self.all_errors.len().max(1) as f64;
        let mean = self.all_errors.iter().sum::<f64>() / n;
        let var = self
            .all_errors
            .iter()
            .map(|e| (e - mean).powi(2))
            .sum::<f64>()
            / n;
        if let Some((_, sink)) = &self.audio {
            sink.stop();
        }
        // Halfway toward the median error each play, so it settles over a few
        // plays without jumping around on one bad run. The median, not the
        // mean: a tired, late stretch at the end shouldn't count as latency.
        let median = {
            let mut e = self.all_errors.clone();
            e.sort_by(f64::total_cmp);
            e.get(e.len() / 2).copied().unwrap_or(0.0)
        };
        let new_offset = (self.opts.auto_offset
            && self.audio.is_some()
            && self.all_errors.len() >= 100
            && median.abs() > 2.0)
            .then(|| {
                let old = self.opts.offset_ms;
                let new = (old + (median * 0.5).clamp(-30.0, 30.0)).clamp(-300.0, 300.0);
                (old, new.round())
            })
            .filter(|(old, new)| old != new);
        let judged: usize = self.counts.iter().sum();
        self.results = Some(Results {
            rules: self.rules,
            counts: self.counts,
            accuracy: if judged > 0 { self.accuracy() } else { 0.0 },
            max_combo: self.max_combo,
            mean_error: mean,
            unstable_rate: var.sqrt() * 10.0,
            quit,
            total: self.chart.notes.len(),
            holds: self.holds,
            new_offset,
        });
    }

    /// osu! accuracy, or Wife3 % for Etterna (100 before anything is judged).
    pub fn accuracy(&self) -> f64 {
        let judged: usize = self.counts.iter().sum();
        if judged == 0 {
            return 100.0;
        }
        match self.rules {
            Rules::Osu { .. } => {
                let points: f64 = Judgement::ALL
                    .iter()
                    .map(|j| j.osu_points() * self.counts[*j as usize] as f64)
                    .sum();
                points / (300.0 * judged as f64) * 100.0
            }
            Rules::Etterna { .. } => self.wife / self.wife_max.max(1.0) * 100.0,
        }
    }

    /// Run one frame: input, timing, drawing.
    pub fn ui(&mut self, ui: &mut egui::Ui, skin: &Skin, tex: &Textures) -> Outcome {
        let ctx = ui.ctx().clone();
        if self.results.is_some() {
            return self.results_ui(ui);
        }
        ctx.request_repaint();
        // vsync is off (it delays the picture by a refresh or more), so cap the
        // frame rate at about 1000 fps instead of spinning.
        let since = self.last_frame.elapsed();
        if since < Duration::from_micros(1000) {
            std::thread::sleep(Duration::from_micros(1000) - since);
        }
        self.last_frame = Instant::now();

        self.sync_audio();
        let t = self.now();
        let shown = self.audio_clock();

        // Input. egui hands events over once per frame, so a press is timed at
        // the frame it arrives in (about 1 ms late with vsync off).
        let events = ctx.input(|i| i.events.clone());
        let mut exit = false;
        let mut skip = false;
        for ev in events {
            if let egui::Event::Key {
                key,
                pressed,
                repeat,
                ..
            } = ev
            {
                if repeat {
                    continue;
                }
                if let Some(col) = self.opts.keys.iter().position(|k| *k == key) {
                    if pressed {
                        self.press(col, t);
                    } else {
                        self.release(col, t);
                    }
                } else if pressed {
                    match key {
                        Key::Escape => exit = true,
                        Key::Space => skip = true,
                        Key::F3 => self.change_speed(-25.0),
                        Key::F4 => self.change_speed(25.0),
                        _ => {}
                    }
                }
            }
        }
        if exit {
            self.finish(true);
            return Outcome::Playing;
        }
        if skip {
            self.skip();
            return Outcome::Playing; // the clock moved; judge from the next frame
        }
        self.tick(t);
        self.draw(ui, skin, tex, shown);
        if self.remaining == 0 && t > self.end_time + 1200.0 {
            self.finish(false);
        }
        Outcome::Playing
    }

    fn change_speed(&mut self, d: f64) {
        self.opts.scroll_ms = (self.opts.scroll_ms + d).clamp(150.0, 2000.0);
        self.speed_note = Some(Instant::now());
    }

    /// The play as the live data API reports it (pp is filled in by the caller).
    pub fn live(&self) -> crate::live::PlayState {
        let ur = |e: &[f64]| {
            let n = e.len().max(1) as f64;
            let mean = e.iter().sum::<f64>() / n;
            (e.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / n).sqrt() * 10.0
        };
        let (counts, max_combo, accuracy, unstable_rate, failed) = match &self.results {
            Some(r) => (r.counts, r.max_combo, r.accuracy, r.unstable_rate, r.quit),
            None => (
                self.counts,
                self.max_combo,
                self.accuracy(),
                ur(&self.all_errors),
                false,
            ),
        };
        let start = self.all_errors.len().saturating_sub(500);
        crate::live::PlayState {
            time_ms: if self.results.is_some() {
                self.end_time
            } else {
                self.now()
            },
            counts: counts.map(|c| c as u32),
            combo: self.combo as u32,
            max_combo: max_combo as u32,
            accuracy,
            unstable_rate,
            hit_errors: self.all_errors[start..].to_vec(),
            keys_down: self.pressed,
            key_counts: self.key_counts,
            pp: 0.0,
            pp_fc: 0.0,
            rank: crate::live::rank(accuracy),
            failed,
        }
    }

    pub fn scroll_ms(&self) -> f64 {
        self.opts.scroll_ms
    }

    fn draw(&mut self, ui: &mut egui::Ui, skin: &Skin, tex: &Textures, t: f64) {
        let full = ui.max_rect();
        let painter = ui.painter_at(full);
        let st = Stage::new(skin, full);
        let (scale, left, pf_w, hit_y, cols) = (st.scale, st.left, st.pf_w, st.hit_y, st.cols);
        let span = hit_y - full.top();
        let sv = self.opts.sv;
        let pos = |time: f64| if sv { self.chart.pos(time) } else { time };
        let now = pos(t);
        let y_of = |time: f64| hit_y - ((pos(time) - now) / self.opts.scroll_ms) as f32 * span;
        let mut light = [0.0f32; KEYS];
        for c in 0..KEYS {
            if let Some(at) = self.light[c] {
                light[c] = if self.pressed[c] {
                    1.0
                } else {
                    (1.0 - at.elapsed().as_secs_f32() / 0.15).max(0.0)
                };
            }
        }
        st.background(&painter, skin, &light);
        if skin.keys_under_notes {
            st.keys(&painter, skin, tex, &self.pressed);
        }

        // Notes.
        // Scroll position usually only grows with time, so the first note past
        // the top of the screen ends the column (not with negative SV).
        let horizon = now + self.opts.scroll_ms * 1.05;
        let monotonic = !sv || self.chart.monotonic();
        for c in 0..KEYS {
            let r = cols[c];
            let start_idx = self.next[c];
            for &i in &self.by_col[c][start_idx..] {
                let n = &self.chart.notes[i];
                if pos(n.start) > horizon {
                    if monotonic {
                        break;
                    }
                    continue;
                }
                if self.state[i].done {
                    continue;
                }
                let held = self.holding[c] == Some(i);
                let head_y = if held { hit_y } else { y_of(n.start) };
                match n.end {
                    Some(end) => draw_ln(
                        &painter,
                        skin,
                        tex,
                        c,
                        r,
                        head_y,
                        y_of(end).max(full.top() - 50.0),
                        scale,
                    ),
                    None => draw_note(
                        &painter,
                        skin,
                        tex,
                        &skin.images.note[c],
                        c,
                        r,
                        head_y,
                        scale,
                    ),
                }
            }
        }

        if !skin.keys_under_notes {
            st.keys(&painter, skin, tex, &self.pressed);
        }
        self.draw_hud(&painter, full, left, pf_w, hit_y, scale, t);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hud(
        &mut self,
        painter: &egui::Painter,
        full: Rect,
        left: f32,
        pf_w: f32,
        hit_y: f32,
        scale: f32,
        t: f64,
    ) {
        let cx = left + pf_w / 2.0;
        let white = Color32::WHITE;
        if self.combo > 0 {
            painter.text(
                Pos2::new(cx, full.top() + full.height() * 0.30),
                Align2::CENTER_CENTER,
                self.combo.to_string(),
                FontId::proportional(34.0 * scale.max(0.6)),
                white,
            );
        }
        if let Some((j, at)) = self.last {
            let age = at.elapsed().as_secs_f32();
            if age < 0.45 {
                let a = (1.0 - age / 0.45).clamp(0.0, 1.0);
                let col = j.color().gamma_multiply(a);
                let pop = 1.0 + (0.12 - age).max(0.0) * 1.5;
                painter.text(
                    Pos2::new(cx, full.top() + full.height() * 0.42),
                    Align2::CENTER_CENTER,
                    self.rules.label(j),
                    FontId::proportional(26.0 * scale.max(0.6) * pop),
                    col,
                );
            }
        }
        // Hit error bar under the hit line.
        let bar_w = pf_w.min(180.0 * scale);
        let by = hit_y + 18.0 * scale;
        // Etterna's Bad window is fixed at 180 ms, so scale the bar to Good there.
        let max_ms = if self.rules.is_etterna() {
            self.win[3]
        } else {
            self.win[4]
        };
        painter.line_segment(
            [
                Pos2::new(cx - bar_w / 2.0, by),
                Pos2::new(cx + bar_w / 2.0, by),
            ],
            Stroke::new(1.0_f32, Color32::from_white_alpha(60)),
        );
        painter.line_segment(
            [Pos2::new(cx, by - 6.0), Pos2::new(cx, by + 6.0)],
            Stroke::new(1.5_f32, Color32::from_white_alpha(150)),
        );
        self.errors
            .retain(|(_, _, at)| at.elapsed().as_secs_f32() < 3.0);
        for (e, j, at) in &self.errors {
            let x = cx + (*e / max_ms).clamp(-1.0, 1.0) as f32 * bar_w / 2.0;
            let a = (1.0 - at.elapsed().as_secs_f32() / 3.0).clamp(0.0, 1.0);
            painter.line_segment(
                [Pos2::new(x, by - 5.0), Pos2::new(x, by + 5.0)],
                Stroke::new(2.0_f32, j.color().gamma_multiply(a)),
            );
        }
        // Right side: accuracy, counts. Top: progress.
        let rx = full.right() - 16.0;
        painter.text(
            Pos2::new(rx, full.top() + 14.0),
            Align2::RIGHT_TOP,
            format!("{:.2}%", self.accuracy()),
            FontId::proportional(26.0),
            white,
        );
        let mut y = full.top() + 50.0;
        for j in Judgement::ALL {
            painter.text(
                Pos2::new(rx, y),
                Align2::RIGHT_TOP,
                format!("{}  {}", self.rules.label(j), self.counts[j as usize]),
                FontId::proportional(15.0),
                j.color(),
            );
            y += 20.0;
        }
        let first = self.chart.notes.first().map_or(0.0, |n| n.start);
        let prog = ((t - first) / (self.end_time - first).max(1.0)).clamp(0.0, 1.0) as f32;
        painter.rect_filled(
            Rect::from_min_size(full.left_top(), Vec2::new(full.width() * prog, 3.0)),
            Rounding::ZERO,
            Color32::from_white_alpha(140),
        );
        // Left side: song, speed, notes about audio.
        let lx = full.left() + 16.0;
        painter.text(
            Pos2::new(lx, full.top() + 14.0),
            Align2::LEFT_TOP,
            format!("{} - {}", self.chart.artist, self.chart.title),
            FontId::proportional(16.0),
            white,
        );
        painter.text(
            Pos2::new(lx, full.top() + 36.0),
            Align2::LEFT_TOP,
            format!("[{}]", self.chart.version),
            FontId::proportional(14.0),
            Color32::GRAY,
        );
        painter.text(
            Pos2::new(lx, full.top() + 56.0),
            Align2::LEFT_TOP,
            self.rules.name(),
            FontId::proportional(13.0),
            Color32::DARK_GRAY,
        );
        let speed_col = match self.speed_note {
            Some(at) if at.elapsed().as_secs_f32() < 1.5 => white,
            _ => Color32::DARK_GRAY,
        };
        painter.text(
            Pos2::new(lx, full.bottom() - 40.0),
            Align2::LEFT_BOTTOM,
            format!("Scroll {:.0} ms  (F3 / F4)", self.opts.scroll_ms),
            FontId::proportional(13.0),
            speed_col,
        );
        painter.text(
            Pos2::new(lx, full.bottom() - 18.0),
            Align2::LEFT_BOTTOM,
            "Esc to quit",
            FontId::proportional(13.0),
            Color32::DARK_GRAY,
        );
        if self.skip_target().is_some() {
            painter.text(
                Pos2::new(cx, full.top() + full.height() * 0.42),
                Align2::CENTER_CENTER,
                "Space to skip",
                FontId::proportional(22.0),
                Color32::from_gray(200),
            );
        }
        if let Some(note) = &self.audio_note {
            painter.text(
                Pos2::new(cx, full.bottom() - 18.0),
                Align2::CENTER_BOTTOM,
                note,
                FontId::proportional(13.0),
                Color32::from_rgb(240, 170, 80),
            );
        }
        if t < 0.0 {
            painter.text(
                Pos2::new(cx, full.top() + full.height() * 0.30),
                Align2::CENTER_CENTER,
                format!("{:.1}", -t / 1000.0),
                FontId::proportional(30.0),
                Color32::from_white_alpha(180),
            );
        }
    }

    fn results_ui(&mut self, ui: &mut egui::Ui) -> Outcome {
        let r = self.results.as_ref().unwrap();
        let mut out = Outcome::Playing;
        let enter = ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
        let retry = ui.input(|i| i.key_pressed(Key::R));
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.label(
                egui::RichText::new(format!("{} - {}", self.chart.artist, self.chart.title))
                    .size(20.0),
            );
            ui.label(
                egui::RichText::new(format!("[{}]", self.chart.version))
                    .size(15.0)
                    .weak(),
            );
            ui.add_space(16.0);
            ui.label(egui::RichText::new(r.grade()).size(64.0).strong());
            ui.label(egui::RichText::new(format!("{:.2}%", r.accuracy)).size(30.0));
            ui.label(
                egui::RichText::new(match r.rules {
                    Rules::Osu { .. } => r.rules.name(),
                    Rules::Etterna { .. } => format!("{} · Wife3", r.rules.name()),
                })
                .weak(),
            );
            if r.quit {
                ui.label(
                    egui::RichText::new(format!(
                        "Quit after {} of {} notes",
                        r.counts.iter().sum::<usize>(),
                        r.total
                    ))
                    .weak(),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 240.0).max(0.0) / 2.0);
                egui::Grid::new("results")
                    .num_columns(2)
                    .min_col_width(110.0)
                    .spacing([24.0, 6.0])
                    .show(ui, |ui| {
                        for j in Judgement::ALL {
                            ui.label(
                                egui::RichText::new(r.rules.label(j))
                                    .color(j.color())
                                    .size(17.0),
                            );
                            ui.label(
                                egui::RichText::new(r.counts[j as usize].to_string()).size(17.0),
                            );
                            ui.end_row();
                        }
                        ui.label("Max combo");
                        ui.label(r.max_combo.to_string());
                        ui.end_row();
                        ui.label("Mean error");
                        let hits = r.counts[..5].iter().sum::<usize>() > 0;
                        ui.label(if !hits {
                            "–".to_string()
                        } else {
                            format!(
                                "{:+.1} ms {}",
                                r.mean_error,
                                if r.mean_error < 0.0 {
                                    "(early)"
                                } else {
                                    "(late)"
                                }
                            )
                        });
                        ui.end_row();
                        ui.label("Unstable rate");
                        ui.label(if hits {
                            format!("{:.1}", r.unstable_rate)
                        } else {
                            "–".to_string()
                        });
                        ui.end_row();
                        if r.rules.is_etterna() && r.holds.0 + r.holds.1 > 0 {
                            ui.label("Holds");
                            ui.label(format!("{} OK · {} NG", r.holds.0, r.holds.1));
                            ui.end_row();
                        }
                        if let Some((old, new)) = r.new_offset {
                            ui.label("Audio offset");
                            ui.label(format!("{old:+.0} → {new:+.0} ms (auto)"))
                                .on_hover_text("Moved halfway toward your median hit error. Turn this off in Skin & play.");
                            ui.end_row();
                        }
                    });
            });
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                ui.add_space((ui.available_width() - 200.0).max(0.0) / 2.0);
                if ui.button("↻ Retry (R)").clicked() || retry {
                    out = Outcome::Retry;
                }
                if ui.button("Back (Enter)").clicked() || enter {
                    out = Outcome::Exit;
                }
            });
        });
        out
    }
}

fn start_audio(
    path: &std::path::Path,
    volume: f32,
) -> Result<(rodio::OutputStream, rodio::Sink), String> {
    let (stream, handle) =
        rodio::OutputStream::try_default().map_err(|e| format!("no audio output ({e})"))?;
    let sink = rodio::Sink::try_new(&handle).map_err(|e| e.to_string())?;
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let source = rodio::Decoder::new(BufReader::new(file))
        .map_err(|e| format!("cannot decode {}: {e}", path.display()))?;
    sink.pause();
    sink.set_volume(volume);
    sink.append(source);
    Ok((stream, sink))
}

// ------------------------------------------------------------ shared drawing

const FULL_UV: Rect = Rect {
    min: Pos2::ZERO,
    max: Pos2 { x: 1.0, y: 1.0 },
};

/// Where the playfield sits inside a rect (shared by the player and the preview).
struct Stage {
    full: Rect,
    scale: f32,
    left: f32,
    pf_w: f32,
    hit_y: f32,
    cols: [Rect; KEYS],
}

impl Stage {
    fn new(skin: &Skin, full: Rect) -> Stage {
        let scale = full.height() / 480.0;
        let pf_w = skin.width() * scale;
        let left = full.center().x - pf_w / 2.0;
        let hit_y = full.top() + skin.hit_position * scale;
        let mut cols = [Rect::NOTHING; KEYS];
        let mut x = left;
        for (c, col) in cols.iter_mut().enumerate() {
            let w = skin.column_width[c] * scale;
            *col = Rect::from_min_max(Pos2::new(x, full.top()), Pos2::new(x + w, full.bottom()));
            x += w + skin.column_spacing * scale;
        }
        Stage {
            full,
            scale,
            left,
            pf_w,
            hit_y,
            cols,
        }
    }

    /// Backdrop, columns, key lighting (0-1 per column) and the hit line.
    fn background(&self, painter: &egui::Painter, skin: &Skin, light: &[f32; KEYS]) {
        let full = self.full;
        painter.rect_filled(full, Rounding::ZERO, Color32::from_rgb(8, 8, 12));
        painter.rect_filled(
            Rect::from_min_max(
                Pos2::new(self.left, full.top()),
                Pos2::new(self.left + self.pf_w, full.bottom()),
            ),
            Rounding::ZERO,
            Color32::from_black_alpha(skin.background_dim),
        );
        let span = self.hit_y - full.top();
        for c in 0..KEYS {
            let r = self.cols[c];
            painter.rect_filled(r, Rounding::ZERO, skin::c(skin.column_color[c]));
            if light[c] > 0.0 {
                let lc = skin.light_color[c];
                let col = Color32::from_rgba_unmultiplied(
                    lc[0],
                    lc[1],
                    lc[2],
                    (lc[3] as f32 * light[c]) as u8,
                );
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(r.left(), self.hit_y - span * 0.35),
                        Pos2::new(r.right(), self.hit_y),
                    ),
                    Rounding::ZERO,
                    col,
                );
            }
        }
        painter.line_segment(
            [
                Pos2::new(self.left, self.hit_y),
                Pos2::new(self.left + self.pf_w, self.hit_y),
            ],
            Stroke::new(
                2.0 * self.scale.max(0.5),
                skin::c(skin.judgement_line_color),
            ),
        );
    }

    fn keys(&self, painter: &egui::Painter, skin: &Skin, tex: &Textures, pressed: &[bool; KEYS]) {
        let bottom = self.full.bottom();
        for c in 0..KEYS {
            let r = self.cols[c];
            let img = if pressed[c] {
                &skin.images.key_down[c]
            } else {
                &skin.images.key[c]
            };
            match tex.get(img) {
                Some((tx, size)) => {
                    // As in osu!: stretched to the column width, anchored to the
                    // bottom of the screen, and as tall as the image itself in
                    // osu!'s 768-high layout (= 480 units x 1.6).
                    let h = size[1] / 1.6 * self.scale;
                    painter.image(
                        tx.id(),
                        Rect::from_min_max(
                            Pos2::new(r.left(), bottom - h),
                            Pos2::new(r.right(), bottom),
                        ),
                        FULL_UV,
                        Color32::WHITE,
                    );
                }
                None => {
                    let col = if pressed[c] {
                        skin.key_down_color[c]
                    } else {
                        skin.key_color[c]
                    };
                    let rect = Rect::from_min_max(
                        Pos2::new(r.left() + 1.0, self.hit_y + 4.0 * self.scale),
                        Pos2::new(r.right() - 1.0, bottom),
                    );
                    painter.rect_filled(rect, Rounding::same(3.0 * self.scale), skin::c(col));
                }
            }
        }
    }
}

/// A note whose bottom edge is at `y`.
#[allow(clippy::too_many_arguments)]
fn draw_note(
    painter: &egui::Painter,
    skin: &Skin,
    tex: &Textures,
    img: &Option<String>,
    c: usize,
    r: Rect,
    y: f32,
    scale: f32,
) {
    match tex.get(img) {
        Some((tx, size)) => {
            let h = size[1] / size[0].max(1.0) * skin.note_scale_width() * scale;
            painter.image(
                tx.id(),
                Rect::from_min_max(Pos2::new(r.left(), y - h), Pos2::new(r.right(), y)),
                FULL_UV,
                Color32::WHITE,
            );
        }
        None => {
            let h = skin.note_height * scale;
            let rect = Rect::from_min_max(
                Pos2::new(r.left() + 1.0, y - h),
                Pos2::new(r.right() - 1.0, y),
            );
            painter.rect_filled(
                rect,
                Rounding::same(2.0 * scale),
                skin::c(skin.note_color[c]),
            );
        }
    }
}

/// A long note from `head_y` (bottom) up to `tail_y`.
#[allow(clippy::too_many_arguments)]
fn draw_ln(
    painter: &egui::Painter,
    skin: &Skin,
    tex: &Textures,
    c: usize,
    r: Rect,
    head_y: f32,
    tail_y: f32,
    scale: f32,
) {
    let body = Rect::from_min_max(Pos2::new(r.left(), tail_y), Pos2::new(r.right(), head_y));
    match tex.get(&skin.images.body[c]) {
        Some((tx, _)) => {
            painter.image(tx.id(), body, FULL_UV, Color32::WHITE);
        }
        None => {
            let inset = r.width() * 0.08;
            painter.rect_filled(
                body.shrink2(Vec2::new(inset, 0.0)),
                Rounding::ZERO,
                skin::c(skin.ln_body_color[c]),
            );
        }
    }
    if let Some((tx, size)) = tex.get(&skin.images.tail[c]) {
        let h = size[1] / size[0].max(1.0) * skin.note_scale_width() * scale;
        painter.image(
            tx.id(),
            Rect::from_min_max(
                Pos2::new(r.left(), tail_y - h),
                Pos2::new(r.right(), tail_y),
            ),
            FULL_UV,
            Color32::WHITE,
        );
    }
    let head_img = if skin.images.head[c].is_some() {
        &skin.images.head[c]
    } else {
        &skin.images.note[c]
    };
    draw_note(painter, skin, tex, head_img, c, r, head_y, scale);
}

/// A still frame of the skin: a few notes, a long note, the second key held.
pub fn preview(ui: &mut egui::Ui, skin: &Skin, tex: &Textures, size: Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let st = Stage::new(skin, rect);
    st.background(&painter, skin, &[0.0, 1.0, 0.0, 0.0]);
    if skin.keys_under_notes {
        st.keys(&painter, skin, tex, &[false, true, false, false]);
    }
    let span = st.hit_y - rect.top();
    let at = |f: f32| st.hit_y - span * f;
    for (c, f) in [
        (0, 0.22),
        (3, 0.22),
        (1, 0.48),
        (0, 0.66),
        (3, 0.82),
        (2, 0.92),
    ] {
        draw_note(
            &painter,
            skin,
            tex,
            &skin.images.note[c],
            c,
            st.cols[c],
            at(f),
            st.scale,
        );
    }
    draw_ln(
        &painter,
        skin,
        tex,
        2,
        st.cols[2],
        at(0.10),
        at(0.70),
        st.scale,
    );
    draw_ln(
        &painter,
        skin,
        tex,
        1,
        st.cols[1],
        st.hit_y,
        at(0.30),
        st.scale,
    );
    if !skin.keys_under_notes {
        st.keys(&painter, skin, tex, &[false, true, false, false]);
    }
}

/// A 30 second chart for trying a skin and key bindings without a map.
pub fn demo_chart() -> Chart {
    use crate::chart::Note;
    let beat = 60_000.0 / 150.0;
    let mut notes = Vec::new();
    let pattern = [0usize, 2, 1, 3, 0, 1, 2, 3, 3, 1, 2, 0];
    for i in 0..112 {
        let t = 1000.0 + i as f64 * beat / 2.0;
        let col = pattern[i % pattern.len()];
        match i % 16 {
            12 => notes.push(Note {
                col,
                start: t,
                end: Some(t + beat * 1.5),
            }),
            13 | 14 => {}
            _ => {
                notes.push(Note {
                    col,
                    start: t,
                    end: None,
                });
                if i % 8 == 0 {
                    notes.push(Note {
                        col: 3 - col,
                        start: t,
                        end: None,
                    });
                }
            }
        }
    }
    notes.sort_by(|a, b| a.start.total_cmp(&b.start));
    Chart {
        path: std::path::PathBuf::new(),
        keys: 4,
        od: 8.0,
        audio_filename: String::new(),
        notes,
        artist: "josu".into(),
        title: "Skin test".into(),
        version: "150 BPM".into(),
        scroll: Vec::new(),
        creator: "josu".into(),
        hp: 5.0,
        beatmap_id: 0,
        set_id: -1,
        background: String::new(),
        bpm: (150.0, 150.0, 150.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wife3_curve() {
        assert_eq!(wife3(0.0, 1.0), 2.0);
        assert_eq!(wife3(5.0, 1.0), 2.0); // "ridiculous" window
        assert!(wife3(65.0, 1.0).abs() < 1e-6); // zero point at J4
        assert!((wife3(180.0, 1.0) - WIFE_MISS).abs() < 1e-9);
        assert!((wife3(22.5, 1.0) - 1.984).abs() < 0.005);
        // Harder judges score the same error lower.
        assert!(wife3(20.0, Rules::judge_scale(9)) < wife3(20.0, 1.0));
    }

    #[test]
    fn windows() {
        assert_eq!(Rules::Osu { od: 8.0 }.windows()[1], 40.0);
        let j9 = Rules::Etterna { judge: 9 }.windows();
        assert!((j9[0] - 4.5).abs() < 1e-9 && (j9[3] - 27.0).abs() < 1e-9 && j9[4] == 180.0);
    }
}
