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
use crate::keys::KeyTimes;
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
                // osu!lazer's mania windows: each at OD 0 / 5 / 10, straight
                // lines between, then rounded down to a whole ms plus 0.5
                // (what lazer shows: ±34.5 for Great at OD 10). Unlike
                // stable, the MAX window shrinks with OD too.
                let od = od.clamp(0.0, 10.0);
                let range = |lo: f64, mid: f64, hi: f64| {
                    let v = if od > 5.0 {
                        mid + (hi - mid) * (od - 5.0) / 5.0
                    } else {
                        mid - (mid - lo) * (5.0 - od) / 5.0
                    };
                    v.floor() + 0.5
                };
                [
                    range(22.4, 19.4, 13.9),
                    range(64.0, 49.0, 34.0),
                    range(97.0, 82.0, 67.0),
                    range(127.0, 112.0, 97.0),
                    range(151.0, 136.0, 121.0),
                    range(188.0, 173.0, 158.0),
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
/// Etterna's Wife3 penalty for hitting a mine.
const WIFE_MINE: f64 = -7.0;
/// A roll dies if its column isn't tapped again within this long
/// (Etterna's roll window).
const ROLL_WINDOW_MS: f64 = 500.0;
/// A mine is hit if its column is down within this long of it.
const MINE_WINDOW_MS: f64 = 75.0;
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

/// How much of its usual step the automatic offset takes after a play with
/// this unstable rate: all of it up to UR 150, nothing from UR 600, in a
/// straight line between. A messy play (mashing, a hard chart) says little
/// about audio latency.
fn offset_weight(ur: f64) -> f64 {
    ((600.0 - ur) / (600.0 - 150.0)).clamp(0.0, 1.0)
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
    /// Play Etterna-only objects: mines, fakes and lifts.
    pub allow_special: bool,
    /// Music rate (1.2 = 20 % faster). The chart must be loaded at the same
    /// rate ([`Chart::load_rate`]).
    pub rate: f64,
    /// At a rate other than 1.0: false = keep the song's pitch (time
    /// stretch), true = pitch goes up and down with the rate.
    pub rate_pitch: bool,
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
    /// Mines (hit, total); total 0 when the chart has none or they're off.
    pub mines: (usize, usize),
    /// Manip score and accuracy (see [`manip`]).
    pub manip: Option<Manip>,
    /// Too fast / too slow (see [`rush`]).
    pub rush: Option<Rush>,
    /// Key presses that hit no note, and all key presses.
    pub vibro: (usize, usize),
    /// Wife3 % at J4, whatever the rules (for your skill ratings).
    pub wife_j4: f64,
    /// Manip accuracy judged at Etterna J4 whatever the rules, so lenient
    /// rules (osu! OD 1) don't flatter it in your skills.
    pub manip_acc_j4: Option<f64>,
}

/// Notes closer together than this are a chord, meant to be hit together.
const MANIP_CHORD_MS: f64 = 10.0;
/// Notes further apart than this aren't a fast pattern; pressing them
/// together would be a plain mistake, not manip.
const MANIP_MAX_GAP_MS: f64 = 200.0;
/// A pair counts as manipped when its presses are this much closer together
/// than the notes (a quarter of the gap), or in the wrong order.
const MANIP_SQUEEZE: f64 = 0.25;
/// Fewer pairs than this and there's no score.
const MANIP_MIN_PAIRS: usize = 20;

/// What [`rush`] found. All parts are percentages of the density-weighted
/// hits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rush {
    /// Hits worse than Great pressed early.
    pub fast: f64,
    /// Hits worse than Great pressed late.
    pub slow: f64,
    /// How many hits each of those is.
    pub fast_n: usize,
    pub slow_n: usize,
}

impl Rush {
    /// Positive = rushing, negative = dragging.
    pub fn score(&self) -> f64 {
        self.fast - self.slow
    }
}

/// Notes within this long either side of a note set its density.
const RUSH_DENSITY_MS: f64 = 500.0;

/// Too fast / too slow: of the notes you hit, the share hit worse than Great
/// early (too fast) and late (too slow). Each hit is weighted by how many
/// notes are within half a second of it, so a rushed note in a dense stream
/// counts for more than one in a slow part.
pub fn rush(notes: &[crate::chart::Note], press: &[Option<f64>], rules: Rules) -> Option<Rush> {
    let mut starts: Vec<f64> = notes.iter().map(|n| n.start).collect();
    starts.sort_by(f64::total_cmp);
    let great = rules.windows()[2];
    let (mut all, mut fast, mut slow) = (0.0, 0.0, 0.0);
    let (mut fast_n, mut slow_n) = (0, 0);
    for (n, p) in notes.iter().zip(press) {
        let Some(p) = p else { continue };
        let lo = starts.partition_point(|&t| t < n.start - RUSH_DENSITY_MS);
        let hi = starts.partition_point(|&t| t <= n.start + RUSH_DENSITY_MS);
        let w = (hi - lo) as f64;
        all += w;
        let err = p - n.start;
        if err < -great {
            fast += w;
            fast_n += 1;
        } else if err > great {
            slow += w;
            slow_n += 1;
        }
    }
    (all > 0.0).then(|| Rush {
        fast: fast / all * 100.0,
        slow: slow / all * 100.0,
        fast_n,
        slow_n,
    })
}

/// What [`manip`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Manip {
    /// 0 = every note pressed with its own timing, 100 = all mashed.
    pub score: f64,
    /// Note pairs the score is based on.
    pub pairs: usize,
    /// Accuracy (0-100, in the rules' own accuracy) of the notes in mashed
    /// pairs; None when nothing was mashed.
    pub accuracy: Option<f64>,
    /// The best that accuracy could have been with every mashed pair pressed
    /// together exactly in the middle of its two notes.
    pub best: Option<f64>,
}

/// One note's worth (0-1) at `err` ms: osu! points / 300, or Wife3 / 2
/// (negative Wife3 counts as 0).
fn note_value(rules: Rules, err: f64) -> f64 {
    match rules {
        Rules::Osu { .. } => judge(err, &rules.windows(), 1.0).osu_points() / 300.0,
        Rules::Etterna { judge } => (wife3(err, Rules::judge_scale(judge)) / 2.0).max(0.0),
    }
}

/// Manip score. Pairs: notes back to back in different columns, 10-200 ms
/// apart, both pressed. A pair is squeezed when its presses are less than a
/// quarter of its gap apart (or in the wrong order). The score is the share
/// of notes in such pairs that are in a squeezed one: 0 = every note pressed
/// with its own timing, 100 = every note mashed together with a neighbour
/// (a trill played as chords).
///
/// Manip accuracy is how well the mashed notes were judged. Pressed together,
/// a pair is best hit exactly halfway between its notes, each then off by
/// half the gap: missing the middle costs accuracy, and so does mashing a
/// pair so wide that even the middle only gives a 100 or 50.
pub fn manip(notes: &[crate::chart::Note], press: &[Option<f64>], rules: Rules) -> Option<Manip> {
    let mut order: Vec<usize> = (0..notes.len()).collect();
    order.sort_by(|&a, &b| notes[a].start.total_cmp(&notes[b].start));
    let mut pairs = 0usize;
    // Per note: in an eligible pair, in a squeezed pair.
    let mut paired = vec![false; notes.len()];
    let mut squeezed = vec![false; notes.len()];
    // Per mashed note: the gap of the (first) mashed pair it is in.
    let mut half_gap = vec![0.0f64; notes.len()];
    for w in order.windows(2) {
        let (a, b) = (w[0], w[1]);
        let gap = notes[b].start - notes[a].start;
        if notes[a].col == notes[b].col || !(MANIP_CHORD_MS..=MANIP_MAX_GAP_MS).contains(&gap) {
            continue;
        }
        let (Some(pa), Some(pb)) = (press[a], press[b]) else {
            continue;
        };
        pairs += 1;
        paired[a] = true;
        paired[b] = true;
        if pb - pa < gap * MANIP_SQUEEZE {
            for i in [a, b] {
                if !squeezed[i] {
                    squeezed[i] = true;
                    half_gap[i] = gap / 2.0;
                }
            }
        }
    }
    if pairs < MANIP_MIN_PAIRS {
        return None;
    }
    let total = paired.iter().filter(|p| **p).count();
    let mashed: Vec<usize> = (0..notes.len()).filter(|&i| squeezed[i]).collect();
    let mean = |f: &dyn Fn(usize) -> f64| {
        (!mashed.is_empty())
            .then(|| mashed.iter().map(|&i| f(i)).sum::<f64>() / mashed.len() as f64 * 100.0)
    };
    Some(Manip {
        score: mashed.len() as f64 / total.max(1) as f64 * 100.0,
        pairs,
        accuracy: mean(&|i| note_value(rules, press[i].unwrap() - notes[i].start)),
        best: mean(&|i| note_value(rules, half_gap[i])),
    })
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
    /// Key presses that hit no note (see [`Results::vibro`]).
    ghost: usize,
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
    /// Wife3 at J4 whatever the rules, for your skill ratings.
    wife4: f64,
    wife4_max: f64,
    /// The play has been saved to your scores.
    pub saved: bool,
    holds: (usize, usize),
    /// With "Allow special": mines per column as (time, hit), the next
    /// unresolved one per column, mines hit; fakes (drawn, never judged); and
    /// which notes are lifts (judged on release).
    mines: [Vec<(f64, bool)>; KEYS],
    next_mine: [usize; KEYS],
    mines_hit: usize,
    fakes: Vec<josu_core::sm::Special>,
    lift: Vec<bool>,
    /// When each note was pressed (for the manip score).
    press_at: Vec<Option<f64>>,
    /// Notes that are rolls, and per column the last tap on a running roll.
    roll: Vec<bool>,
    roll_tap: [f64; KEYS],
    last_mine: Option<Instant>,
    /// Music time = clock_origin.elapsed() - lead_in; once the music plays,
    /// clock_origin is steered to follow the sink's real position.
    clock_origin: Instant,
    /// Last position the sink reported (it only advances in steps).
    last_pos: Option<f64>,
    /// When the current frame was due.
    frame_due: Instant,
    /// When the play keys really moved (None if that can't be read).
    key_times: Option<KeyTimes>,
    /// Scroll position of every note's start and end, and whether the scroll
    /// never runs backwards.
    note_pos: Vec<(f64, f64)>,
    monotonic: bool,
    lead_in: f64,
    audio: Option<(rodio::OutputStream, rodio::Sink)>,
    audio_started: bool,
    pub audio_note: Option<String>,
    remaining: usize,
    end_time: f64,
    pub results: Option<Results>,
    speed_note: Option<Instant>,
}

/// The player draws at most this often: vsync is off (it delays the picture
/// by a refresh or more), so something has to cap the frame rate.
const FRAME: Duration = Duration::from_micros(1000);

/// Wait until `due` and return it (or now, when it has already passed).
/// Windows wakes a sleeping thread around half a millisecond late, so the
/// last stretch is spent spinning.
fn pace(due: Instant) -> Instant {
    const SLACK: Duration = Duration::from_micros(700);
    let now = Instant::now();
    if now >= due {
        return now;
    }
    if due - now > SLACK {
        std::thread::sleep(due - now - SLACK);
    }
    while Instant::now() < due {
        std::hint::spin_loop();
    }
    due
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
            Some(p) => match start_audio(&p, opts.volume, opts.rate, opts.rate_pitch) {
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
        let mut mines: [Vec<(f64, bool)>; KEYS] = Default::default();
        let mut fakes = Vec::new();
        let mut lift = vec![false; n];
        let mut roll = vec![false; n];
        if opts.allow_special {
            use josu_core::sm::SpecialKind;
            for sp in &chart.specials {
                if sp.col >= KEYS {
                    continue;
                }
                match sp.kind {
                    SpecialKind::Mine => mines[sp.col].push((sp.time, false)),
                    SpecialKind::Fake => fakes.push(*sp),
                    SpecialKind::Roll => {
                        if let Some(i) = chart.notes.iter().position(|n| {
                            n.col == sp.col && n.end.is_some() && (n.start - sp.time).abs() < 1.0
                        }) {
                            roll[i] = true;
                        }
                    }
                    SpecialKind::Lift => {
                        if let Some(i) = chart.notes.iter().position(|n| {
                            n.col == sp.col && n.end.is_none() && (n.start - sp.time).abs() < 1.0
                        }) {
                            lift[i] = true;
                        }
                    }
                }
            }
            for m in &mut mines {
                m.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
        }
        // Worked out once: a map can have tens of thousands of speed changes.
        let pos = |t: f64| if opts.sv { chart.pos(t) } else { t };
        let note_pos = chart
            .notes
            .iter()
            .map(|n| (pos(n.start), pos(n.end.unwrap_or(n.start))))
            .collect();
        let monotonic = !opts.sv || chart.monotonic();
        let key_times = KeyTimes::start(&opts.keys);
        Play {
            mines,
            next_mine: [0; KEYS],
            mines_hit: 0,
            fakes,
            lift,
            press_at: vec![None; n],
            roll,
            roll_tap: [0.0; KEYS],
            last_mine: None,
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
            ghost: 0,
            light: [None; KEYS],
            counts: [0; 6],
            combo: 0,
            max_combo: 0,
            errors: Vec::new(),
            all_errors: Vec::new(),
            last: None,
            wife: 0.0,
            wife_max: 0.0,
            wife4: 0.0,
            wife4_max: 0.0,
            saved: false,
            holds: (0, 0),
            clock_origin: Instant::now(),
            lead_in,
            audio,
            audio_started: false,
            last_pos: None,
            frame_due: Instant::now(),
            key_times,
            note_pos,
            monotonic,
            audio_note,
            remaining: n,
            results: None,
            speed_note: None,
        }
    }

    /// Position in the music (ms) at a moment, negative during the lead-in.
    fn clock_at(&self, at: Instant) -> f64 {
        let ms = if at >= self.clock_origin {
            (at - self.clock_origin).as_secs_f64() * 1000.0
        } else {
            (self.clock_origin - at).as_secs_f64() * -1000.0
        };
        ms - self.lead_in
    }

    fn audio_clock(&self) -> f64 {
        self.clock_at(Instant::now())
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
        let next_note = self.chart.notes.get(i)?.start;
        // Mines count too: skipping must not jump past them.
        let next_mine = self
            .mines
            .iter()
            .filter_map(|m| m.iter().find(|(time, _)| *time > t).map(|m| m.0))
            .fold(f64::INFINITY, f64::min);
        let next = next_note.min(next_mine);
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
        self.wife4_max += 2.0;
        self.wife4 += match (j, err) {
            (Judgement::Miss, _) | (_, None) => WIFE_MISS,
            (_, Some(e)) => wife3(e, 1.0),
        };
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
        self.hit_mines(col, t, false);
        if self.holding[col].is_some() {
            self.roll_tap[col] = t; // keeps a roll going
            return;
        }
        let Some(i) = self.front(col) else {
            self.ghost += 1;
            return;
        };
        if self.lift[i] {
            return; // judged when the key comes up
        }
        let note = &self.chart.notes[i];
        let err = t - note.start;
        if err < -self.win[5] {
            self.ghost += 1;
            return; // too early to count
        }
        let j = judge(err, &self.win, 1.0);
        if j != Judgement::Miss {
            self.press_at[i] = Some(t);
        }
        if note.end.is_some() && j != Judgement::Miss {
            self.state[i].head = Some((j, err));
            self.holding[col] = Some(i);
            self.roll_tap[col] = t;
            self.show_error(err, j);
        } else {
            self.state[i].done = true;
            self.record(j, (j != Judgement::Miss).then_some(err), true);
        }
    }

    /// A roll that went too long without a tap: NG in Etterna (like a dropped
    /// hold), a 50 at best under osu! rules.
    fn drop_roll(&mut self, col: usize, i: usize) {
        self.holding[col] = None;
        self.state[i].done = true;
        let (head, err) = self.state[i].head.unwrap_or((Judgement::Meh, 0.0));
        if self.rules.is_etterna() {
            self.record(head, Some(err), false);
            self.holds.1 += 1;
            self.wife += WIFE_HOLD_DROP;
            self.combo = 0;
        } else {
            self.record(head.max(Judgement::Meh), Some(err), false);
        }
    }

    /// Mines in `col` within the mine window of a press at `t` explode; a key
    /// that is already down (`held`) sets off only mines that reached the line.
    fn hit_mines(&mut self, col: usize, t: f64, held: bool) {
        let mut k = self.next_mine[col];
        while let Some(&(time, hit)) = self.mines[col].get(k) {
            if time - t > MINE_WINDOW_MS {
                break;
            }
            if !hit && (time - t).abs() <= MINE_WINDOW_MS && !(held && time > t) {
                self.mines[col][k].1 = true;
                self.mines_hit += 1;
                self.last_mine = Some(Instant::now());
                if self.rules.is_etterna() {
                    self.wife += WIFE_MINE;
                }
                if self.opts.allow_special {
                    self.wife4 += WIFE_MINE;
                }
            }
            k += 1;
        }
    }

    fn release(&mut self, col: usize, t: f64) {
        self.pressed[col] = false;
        if self.holding[col].is_some_and(|i| self.roll[i]) {
            return; // a roll is tapped, not held: only the gap between taps counts
        }
        let Some(i) = self.holding[col].take() else {
            // A lift is judged on release, like a tap on press.
            if let Some(i) = self.front(col) {
                let err = t - self.chart.notes[i].start;
                if self.lift[i] && err >= -self.win[5] {
                    let j = judge(err, &self.win, 1.0);
                    self.state[i].done = true;
                    if j != Judgement::Miss {
                        self.press_at[i] = Some(t);
                    }
                    self.record(j, (j != Judgement::Miss).then_some(err), true);
                }
            }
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
            // A mine passing a held key hits; one past its window is avoided.
            if self.pressed[col] {
                self.hit_mines(col, t, true);
            }
            while let Some(&(time, _)) = self.mines[col].get(self.next_mine[col]) {
                if t - time <= MINE_WINDOW_MS {
                    break;
                }
                self.next_mine[col] += 1;
            }
            if let Some(i) = self.holding[col] {
                let end = self.chart.notes[i].end.unwrap_or(0.0);
                if self.roll[i] && t < end && t - self.roll_tap[col] > ROLL_WINDOW_MS {
                    self.drop_roll(col, i);
                    continue;
                }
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
                let step = median * 0.5 * offset_weight(var.sqrt() * 10.0);
                let new = (old + step.clamp(-30.0, 30.0)).clamp(-300.0, 300.0);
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
            mines: (self.mines_hit, self.mines.iter().map(Vec::len).sum()),
            manip: manip(&self.chart.notes, &self.press_at, self.rules),
            rush: rush(&self.chart.notes, &self.press_at, self.rules),
            wife_j4: self.wife4 / self.wife4_max.max(1.0) * 100.0,
            manip_acc_j4: manip(
                &self.chart.notes,
                &self.press_at,
                Rules::Etterna { judge: 4 },
            )
            .and_then(|m| m.accuracy),
            vibro: (
                self.ghost,
                self.key_counts.iter().map(|c| *c as usize).sum(),
            ),
        });
    }

    /// Whether the play scrolls with the map's SV and BPM changes.
    pub fn follows_sv(&self) -> bool {
        self.opts.sv
    }

    /// The music rate this play runs at.
    pub fn rate(&self) -> f64 {
        self.opts.rate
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
        self.frame_due = pace(self.frame_due + FRAME);

        self.sync_audio();
        let frame = Instant::now();
        let shown = self.clock_at(frame);
        let t = shown - self.opts.offset_ms;

        // Input. egui hands events over once per frame; the key listener says
        // when in between the key really moved. Without it, it's this frame.
        let (events, focused) = ctx.input(|i| (i.events.clone(), i.focused));
        if let (false, Some(k)) = (focused, &mut self.key_times) {
            k.clear();
        }
        let mut exit = false;
        let mut skip = false;
        for ev in events {
            if let egui::Event::Key {
                key,
                physical_key,
                pressed,
                repeat,
                ..
            } = ev
            {
                if repeat {
                    continue;
                }
                if let Some(col) = self.opts.keys.iter().position(|k| *k == key) {
                    let at = self
                        .key_times
                        .as_mut()
                        .and_then(|k| k.take(physical_key.unwrap_or(key), pressed, frame));
                    let t = at.map_or(t, |at| self.clock_at(at) - self.opts.offset_ms);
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
        let y_at = |p: f64| hit_y - ((p - now) / self.opts.scroll_ms) as f32 * span;
        let monotonic = self.monotonic;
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

        // Fakes (never judged) and mines, under the notes.
        let visible = |y: f32| y > full.top() - 60.0 && y < full.bottom() + 60.0;
        for f in &self.fakes {
            let r = cols[f.col];
            let head = y_of(f.time);
            let tail = f.end.map_or(head, y_of);
            if !visible(head) && !visible(tail) && !(tail < full.top() && head > full.bottom()) {
                continue;
            }
            if head < hit_y - 1.0 || f.end.is_some_and(|_| tail < hit_y) {
                let h = skin.note_height * scale;
                let top = tail.min(head) - h;
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(r.left() + 1.0, top.max(full.top() - 60.0)),
                        Pos2::new(r.right() - 1.0, head.min(hit_y)),
                    ),
                    Rounding::same(2.0 * scale),
                    Color32::from_white_alpha(40),
                );
            }
        }
        for (c, list) in self.mines.iter().enumerate() {
            let r = cols[c];
            for &(time, hit) in &list[self.next_mine[c]..] {
                let y = y_of(time);
                if y < full.top() - 60.0 {
                    if monotonic {
                        break;
                    }
                    continue;
                }
                if hit || !visible(y) {
                    continue;
                }
                let s = (r.width() * 0.28).min(26.0 * scale);
                let ctr = Pos2::new(r.center().x, y - s);
                let pts = vec![
                    Pos2::new(ctr.x, ctr.y - s),
                    Pos2::new(ctr.x + s, ctr.y),
                    Pos2::new(ctr.x, ctr.y + s),
                    Pos2::new(ctr.x - s, ctr.y),
                ];
                painter.add(egui::Shape::convex_polygon(
                    pts,
                    Color32::from_rgb(150, 20, 30),
                    Stroke::new(2.0_f32, Color32::from_rgb(255, 120, 120)),
                ));
            }
        }

        // Notes.
        // Scroll position usually only grows with time, so the first note past
        // the top of the screen ends the column (not with negative SV).
        let horizon = now + self.opts.scroll_ms * 1.05;
        for c in 0..KEYS {
            let r = cols[c];
            let start_idx = self.next[c];
            for &i in &self.by_col[c][start_idx..] {
                let n = &self.chart.notes[i];
                let (start_pos, end_pos) = self.note_pos[i];
                if start_pos > horizon {
                    if monotonic {
                        break;
                    }
                    continue;
                }
                if self.state[i].done {
                    continue;
                }
                let held = self.holding[c] == Some(i);
                let head_y = if held { hit_y } else { y_at(start_pos) };
                match n.end {
                    Some(_) => {
                        let tail_y = y_at(end_pos).max(full.top() - 50.0);
                        draw_ln(&painter, skin, tex, c, r, head_y, tail_y, scale);
                        if self.roll[i] {
                            // Start above the head note (skin images can be taller than note_height).
                            let head_img = if skin.images.head[c].is_some() {
                                &skin.images.head[c]
                            } else {
                                &skin.images.note[c]
                            };
                            let head_h =
                                tex.get(head_img)
                                    .map_or(skin.note_height * scale, |(_, size)| {
                                        size[1] / size[0].max(1.0) * skin.note_scale_width() * scale
                                    });
                            // Etterna's roll body (DivideByZero, which
                            // MultiplyByZero uses): per note width of 64 px, a
                            // 14x6 dash in the middle every 32 px and a pair of
                            // 6x14 side bars every 64 px, nothing in between.
                            // The pattern is fixed on screen, scaled to the
                            // column, and pinned to the roll so it scrolls with
                            // it even while the head sits on the hit line.
                            let u = r.width() / 64.0;
                            let d = (32.0 * u / span) as f64 * self.opts.scroll_ms;
                            let p0 = start_pos;
                            let top_of_head = head_y - head_h - 2.0;
                            let first = ((hit_y - top_of_head) / span) as f64 * self.opts.scroll_ms
                                + now
                                - p0;
                            let k0 = ((first / d).ceil() as i64).max(1);
                            let white = Color32::from_white_alpha(235);
                            for k in k0..k0 + 2000 {
                                let p = p0 + k as f64 * d;
                                let y = hit_y - ((p - now) / self.opts.scroll_ms) as f32 * span;
                                if y <= tail_y || y < full.top() - 20.0 * u {
                                    if monotonic {
                                        break;
                                    }
                                    continue;
                                }
                                if y >= top_of_head {
                                    continue;
                                }
                                let cx = r.center().x;
                                painter.rect_filled(
                                    Rect::from_center_size(
                                        Pos2::new(cx, y),
                                        Vec2::new(14.0 * u, 6.0 * u),
                                    ),
                                    Rounding::ZERO,
                                    white,
                                );
                                if k % 2 == 1 {
                                    for x in [r.left() + 6.0 * u, r.right() - 6.0 * u] {
                                        painter.rect_filled(
                                            Rect::from_center_size(
                                                Pos2::new(x, y),
                                                Vec2::new(6.0 * u, 14.0 * u),
                                            ),
                                            Rounding::ZERO,
                                            white,
                                        );
                                    }
                                }
                            }
                        }
                    }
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
        let total_mines: usize = self.mines.iter().map(Vec::len).sum();
        if total_mines > 0 {
            painter.text(
                Pos2::new(rx, y),
                Align2::RIGHT_TOP,
                format!("Mines  {}", self.mines_hit),
                FontId::proportional(15.0),
                Color32::from_rgb(255, 120, 120),
            );
        }
        if let Some(at) = self.last_mine {
            let a = 1.0 - at.elapsed().as_secs_f32() / 0.3;
            if a > 0.0 {
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(left, full.top()),
                        Pos2::new(left + pf_w, full.bottom()),
                    ),
                    Rounding::ZERO,
                    Color32::from_rgba_unmultiplied(255, 40, 40, (a * 50.0) as u8),
                );
            }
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
            format!("{}{}", self.rules.name(), rate_label(self.opts.rate)),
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
                egui::RichText::new(format!(
                    "{}{}",
                    match r.rules {
                        Rules::Osu { .. } => r.rules.name(),
                        Rules::Etterna { .. } => format!("{} · Wife3", r.rules.name()),
                    },
                    rate_label(self.opts.rate)
                ))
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
                        ui.label("Manip");
                        match r.manip {
                            Some(Manip { score, pairs, .. }) => {
                                let col = if score < 10.0 {
                                    Color32::from_rgb(110, 225, 110)
                                } else if score < 30.0 {
                                    Color32::from_rgb(255, 215, 90)
                                } else {
                                    Color32::from_rgb(240, 70, 70)
                                };
                                ui.label(
                                    egui::RichText::new(format!("{score:.0} / 100"))
                                        .color(col),
                                )
                                .on_hover_text(format!(
                                    "From {pairs} pairs of notes in different columns 10-200 ms apart: the share of their notes you pressed together with a neighbour (less than a quarter of the gap apart, or in the wrong order). 0 = no manip, 100 = every note mashed together, like a trill played as chords."
                                ));
                            }
                            None => {
                                ui.label("–").on_hover_text(
                                    "Not enough fast note pairs in this play to tell (20 needed)",
                                );
                            }
                        }
                        ui.end_row();
                        if let Some(Manip {
                            accuracy: Some(acc),
                            best: Some(best),
                            ..
                        }) = r.manip
                        {
                            ui.label("Manip accuracy");
                            let col = if acc >= 90.0 {
                                Color32::from_rgb(110, 225, 110)
                            } else if acc >= 70.0 {
                                Color32::from_rgb(255, 215, 90)
                            } else {
                                Color32::from_rgb(240, 70, 70)
                            };
                            ui.label(egui::RichText::new(format!("{acc:.2}%")).color(col))
                                .on_hover_text(format!(
                                    "How well your mashed notes were judged. Pressed together, a pair is best hit exactly halfway between its two notes: missing the middle lowers this, and so does mashing notes so far apart that even the middle only gives a 100 or 50. 100% = every mash perfect. Best possible with every mash dead centre: {best:.2}%."
                                ));
                            ui.end_row();
                        }
                        if let Some(rs) = r.rush {
                            ui.label("Too fast / slow");
                            let v = rs.score();
                            let col = if v.abs() < 5.0 {
                                Color32::from_rgb(110, 225, 110)
                            } else if v.abs() < 15.0 {
                                Color32::from_rgb(255, 215, 90)
                            } else {
                                Color32::from_rgb(240, 70, 70)
                            };
                            ui.label(egui::RichText::new(format!("{v:+.1}")).color(col))
                                .on_hover_text(format!(
                                    "Hits worse than Great (osu!: 100 or 50), weighted by how dense the notes around them are. Early ones count as too fast (+), late ones as too slow (-).\nToo fast: +{:.1} ({} hits)\nToo slow: -{:.1} ({} hits)",
                                    rs.fast, rs.fast_n, rs.slow, rs.slow_n
                                ));
                            ui.end_row();
                        }
                        let (ghost, presses) = r.vibro;
                        if presses > 0 {
                            ui.label("Vibro");
                            let v = ghost as f64 / presses as f64 * 100.0;
                            let col = if v < 5.0 {
                                Color32::from_rgb(110, 225, 110)
                            } else if v < 15.0 {
                                Color32::from_rgb(255, 215, 90)
                            } else {
                                Color32::from_rgb(240, 70, 70)
                            };
                            ui.label(egui::RichText::new(format!("{v:.0} / 100")).color(col))
                                .on_hover_text(format!(
                                    "{ghost} of your {presses} key presses hit no note: spamming a key leaves these behind. 0 = every press hit a note."
                                ));
                            ui.end_row();
                        }
                        if r.mines.1 > 0 {
                            ui.label("Mines");
                            ui.label(format!("{} hit of {}", r.mines.0, r.mines.1))
                                .on_hover_text(if r.rules.is_etterna() {
                                    "Each mine hit costs 7 Wife3 points (a note is worth 2)"
                                } else {
                                    "osu! has no mines: counted, but accuracy and combo are unchanged"
                                });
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
    rate: f64,
    pitch: bool,
) -> Result<(rodio::OutputStream, rodio::Sink), String> {
    let (stream, handle) =
        rodio::OutputStream::try_default().map_err(|e| format!("no audio output ({e})"))?;
    let sink = rodio::Sink::try_new(&handle).map_err(|e| e.to_string())?;
    let source = if (rate - 1.0).abs() > 1e-9 {
        load_audio_rate(path, rate, pitch)?
    } else {
        load_audio(path)?
    };
    sink.pause();
    sink.set_volume(volume);
    sink.append(source);
    Ok((stream, sink))
}

/// The song as a source the player can seek in (Space skips). rodio's Ogg
/// Vorbis decoder can't seek, so .ogg files are decoded into memory first
/// (a few seconds of decoding at most, ~40 MB for a 4-minute song); other
/// formats stream from disk.
fn load_audio(path: &std::path::Path) -> Result<Box<dyn rodio::Source<Item = i16> + Send>, String> {
    use rodio::Source;
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let decoder = rodio::Decoder::new(BufReader::new(file))
        .map_err(|e| format!("cannot decode {}: {e}", path.display()))?;
    let ogg = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ogg") || e.eq_ignore_ascii_case("oga"));
    if !ogg {
        return Ok(Box::new(decoder));
    }
    let (channels, rate) = (decoder.channels(), decoder.sample_rate());
    let samples: Vec<i16> = decoder.collect();
    Ok(Box::new(rodio::buffer::SamplesBuffer::new(
        channels, rate, samples,
    )))
}

/// The song at a rate, decoded into memory. Its timeline is in real time
/// (a 120 s song at 1.2x lasts 100 s), like the chart loaded at that rate.
/// `pitch`: play the samples faster (pitch goes up, like a record played faster);
/// otherwise time-stretch them so the pitch stays (like DT).
fn load_audio_rate(
    path: &std::path::Path,
    rate: f64,
    pitch: bool,
) -> Result<Box<dyn rodio::Source<Item = i16> + Send>, String> {
    use rodio::Source;
    let file = File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let decoder = rodio::Decoder::new(BufReader::new(file))
        .map_err(|e| format!("cannot decode {}: {e}", path.display()))?;
    let (channels, sr) = (decoder.channels(), decoder.sample_rate());
    let samples: Vec<i16> = decoder.collect();
    Ok(Box::new(if pitch {
        rodio::buffer::SamplesBuffer::new(channels, (sr as f64 * rate).round() as u32, samples)
    } else {
        rodio::buffer::SamplesBuffer::new(
            channels,
            sr,
            stretch(&samples, channels as usize, sr, rate),
        )
    }))
}

/// Time-stretch interleaved samples to play `rate` times as fast at the same
/// pitch (WSOLA, the method SoundTouch and most rhythm games use): 46 ms
/// windowed pieces of the song are laid down overlapping by half, each taken
/// from within 10 ms of where it belongs, at the spot whose waveform best
/// continues the previous piece.
pub fn stretch(samples: &[i16], channels: usize, sr: u32, rate: f64) -> Vec<i16> {
    let ch = channels.max(1);
    let frames = samples.len() / ch;
    let n = (((sr as f64 * 0.046) as usize).max(64)) & !1;
    let hs = n / 2;
    let tol = (sr as f64 * 0.010) as isize;
    if frames < 2 * n {
        return samples.to_vec();
    }
    let mono: Vec<f32> = (0..frames)
        .map(|i| {
            samples[i * ch..i * ch + ch]
                .iter()
                .map(|&x| x as f32)
                .sum::<f32>()
                / ch as f32
        })
        .collect();
    // Periodic Hann: two of them half a window apart add up to exactly 1.
    let win: Vec<f32> = (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / n as f32).cos())
        .collect();
    let out_frames = (frames as f64 / rate) as usize;
    let mut out = vec![0f32; (out_frames + n) * ch];
    let last = (frames - n) as isize;
    // Similarity of the piece at `cand` to the one at `target` (hs samples,
    // every `step`th one), normalised by the candidate's energy.
    let score = |target: usize, cand: usize, step: usize| -> f32 {
        let (mut dot, mut e) = (0f32, 1e-3f32);
        let mut j = 0;
        while j < hs {
            let b = mono[cand + j];
            dot += mono[target + j] * b;
            e += b * b;
            j += step;
        }
        dot / e.sqrt()
    };
    let mut prev: isize = 0;
    let mut k = 0usize;
    loop {
        let out_pos = k * hs;
        if out_pos >= out_frames {
            break;
        }
        let nominal = ((out_pos as f64 * rate) as isize).min(last);
        let pos = if k == 0 {
            0
        } else {
            let target = prev + hs as isize;
            if target + hs as isize > frames as isize {
                nominal
            } else {
                let (lo, hi) = ((nominal - tol).max(0), (nominal + tol).min(last));
                let (mut best, mut best_s) = (nominal, f32::MIN);
                let mut c = lo;
                while c <= hi {
                    let s = score(target as usize, c as usize, 4);
                    if s > best_s {
                        (best, best_s) = (c, s);
                    }
                    c += 4;
                }
                let (lo2, hi2) = ((best - 3).max(lo), (best + 3).min(hi));
                for c in lo2..=hi2 {
                    let s = score(target as usize, c as usize, 1);
                    if s > best_s {
                        (best, best_s) = (c, s);
                    }
                }
                best
            }
        };
        let p = pos as usize;
        for i in 0..n {
            if p + i >= frames || out_pos + i >= out_frames + n {
                break;
            }
            // The very first piece starts at full volume rather than fading in.
            let w = if k == 0 && i < hs { 1.0 } else { win[i] };
            for c in 0..ch {
                out[(out_pos + i) * ch + c] += samples[(p + i) * ch + c] as f32 * w;
            }
        }
        prev = pos;
        k += 1;
    }
    out.truncate(out_frames * ch);
    out.into_iter()
        .map(|x| x.round().clamp(-32768.0, 32767.0) as i16)
        .collect()
}

// ------------------------------------------------------------ shared drawing

/// " · 1.20x" at a rate, nothing at 1.0x.
fn rate_label(rate: f64) -> String {
    if (rate - 1.0).abs() > 1e-9 {
        format!(" · {rate:.2}x")
    } else {
        String::new()
    }
}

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
        specials: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use josu_core::sm::{Special, SpecialKind};

    fn special_play(allow: bool) -> Play {
        let mut chart = demo_chart();
        chart.notes = vec![
            crate::chart::Note {
                col: 0,
                start: 1000.0,
                end: None,
            },
            crate::chart::Note {
                col: 1,
                start: 2000.0,
                end: None,
            },
        ];
        let sp = |kind, col, time| Special {
            kind,
            col,
            time,
            end: None,
        };
        chart.specials = vec![
            sp(SpecialKind::Lift, 1, 2000.0),
            sp(SpecialKind::Mine, 2, 3000.0),
            sp(SpecialKind::Mine, 3, 3000.0),
            sp(SpecialKind::Fake, 0, 1500.0),
        ];
        let opts = PlayOptions {
            keys: [Key::D, Key::F, Key::J, Key::K],
            scroll_ms: 450.0,
            offset_ms: 0.0,
            auto_offset: false,
            volume: 0.0,
            sv: true,
            rules: Some(Rules::Etterna { judge: 4 }),
            allow_special: allow,
            rate: 1.0,
            rate_pitch: false,
        };
        Play::new(chart, None, opts)
    }

    /// A press is judged when the key moved, not when its frame came around.
    #[cfg(windows)]
    #[test]
    fn presses_are_judged_when_made() {
        let mut p = special_play(false);
        // The first note (1000 ms) was pressed 4 ms late, 30 ms ago.
        let now = Instant::now();
        p.lead_in = 0.0;
        p.audio_started = true;
        p.clock_origin = now - Duration::from_millis(1034);
        p.key_times = Some(KeyTimes::heard(&[crate::keys::Stamp {
            scan: 0x20,
            down: true,
            at: now - Duration::from_millis(30),
        }]));
        let input = egui::RawInput {
            focused: true,
            events: vec![egui::Event::Key {
                key: Key::D,
                physical_key: Some(Key::D),
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
            ..Default::default()
        };
        let (skin, tex) = (Skin::default(), Textures::default());
        let _ = egui::Context::default().run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                p.ui(ui, &skin, &tex);
            });
        });
        assert_eq!(p.all_errors.len(), 1);
        assert!((p.all_errors[0] - 4.0).abs() < 0.01, "{:?}", p.all_errors);
    }

    /// Runs the player's real frame loop without a window and prints how it
    /// keeps its pace: JOSU_TEST_FRAMES=1 with --nocapture.
    #[test]
    fn frame_pace() {
        if std::env::var_os("JOSU_TEST_FRAMES").is_none() {
            return;
        }
        for changes in [0, 30_000] {
            let mut p = special_play(false);
            p.chart.scroll = (0..changes)
                .map(|i| crate::chart::Seg {
                    time: i as f64,
                    pos: i as f64,
                    mult: 1.0,
                })
                .collect();
            let ctx = egui::Context::default();
            let (skin, tex) = (Skin::default(), Textures::default());
            let mut times = Vec::new();
            let mut last = Instant::now();
            for _ in 0..1500 {
                let _ = ctx.run(egui::RawInput::default(), |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        p.ui(ui, &skin, &tex);
                    });
                });
                times.push(last.elapsed().as_secs_f64() * 1000.0);
                last = Instant::now();
            }
            times.drain(..100);
            let mean = times.iter().sum::<f64>() / times.len() as f64;
            times.sort_by(f64::total_cmp);
            println!(
                "{changes} speed changes: mean {mean:.3} ms, median {:.3}, 99% {:.3}",
                times[times.len() / 2],
                times[times.len() * 99 / 100]
            );
        }
    }

    /// Seeking works for the audio file in JOSU_TEST_AUDIO (skipped when unset).
    #[test]
    fn audio_seeks() {
        use rodio::Source;
        let Some(path) = std::env::var_os("JOSU_TEST_AUDIO") else {
            return;
        };
        let mut d = load_audio(std::path::Path::new(&path)).unwrap();
        d.try_seek(Duration::from_secs(30)).expect("seek");
        assert!(d.next().is_some());
    }

    #[test]
    fn mines_and_lifts() {
        let mut p = special_play(true);
        p.press(0, 1000.0);
        p.release(0, 1050.0);
        // The lift ignores the press and is judged on release.
        p.press(1, 2000.0);
        assert_eq!(p.counts.iter().sum::<usize>(), 1);
        p.release(1, 2003.0);
        assert_eq!(p.counts[Judgement::Max as usize], 2);
        // Holding column 2 into its mine sets it off; column 3's is avoided.
        p.press(2, 2900.0);
        p.tick(2960.0);
        assert_eq!(p.mines_hit, 0, "a held key waits for the mine to arrive");
        p.tick(3001.0);
        p.tick(3200.0);
        assert_eq!(p.mines_hit, 1);
        assert!((p.wife - (4.0 + WIFE_MINE)).abs() < 1e-9);
        // The fake is never judged.
        p.tick(10_000.0);
        assert_eq!(p.remaining, 0);
        assert_eq!(p.counts[Judgement::Miss as usize], 0);
    }

    #[test]
    fn rolls_need_taps() {
        let mut chart = demo_chart();
        chart.notes = vec![
            crate::chart::Note {
                col: 0,
                start: 1000.0,
                end: Some(3000.0),
            },
            crate::chart::Note {
                col: 1,
                start: 1000.0,
                end: Some(3000.0),
            },
        ];
        chart.specials = vec![
            Special {
                kind: SpecialKind::Roll,
                col: 0,
                time: 1000.0,
                end: Some(3000.0),
            },
            Special {
                kind: SpecialKind::Roll,
                col: 1,
                time: 1000.0,
                end: Some(3000.0),
            },
        ];
        let mut opts = special_play(true).opts;
        opts.allow_special = true;
        let mut p = Play::new(chart, None, opts);
        p.press(0, 1000.0);
        p.press(1, 1000.0);
        p.release(0, 1050.0);
        p.release(1, 1050.0);
        // Column 0 keeps tapping; column 1 stops.
        for k in 1..=5 {
            let t = 1000.0 + 400.0 * k as f64;
            p.press(0, t);
            p.release(0, t + 30.0);
            p.tick(t + 40.0);
        }
        p.tick(3100.0);
        assert_eq!(p.holds, (1, 1));
        assert_eq!(p.remaining, 0);
    }

    /// JOSU_TEST_AUDIO=<song> cargo test -p josu-app stretch_real_song -- --nocapture
    #[test]
    fn stretch_real_song() {
        use rodio::Source;
        let Some(p) = std::env::var_os("JOSU_TEST_AUDIO") else {
            return;
        };
        let p = std::path::PathBuf::from(p);
        for pitch in [true, false] {
            let t = std::time::Instant::now();
            let src = load_audio_rate(&p, 1.3, pitch).unwrap();
            let secs = src.total_duration().map(|d| d.as_secs_f64());
            println!(
                "pitch {pitch}: loaded in {:.2}s, length {secs:?}",
                t.elapsed().as_secs_f64()
            );
        }
        let d = rodio::Decoder::new(std::io::BufReader::new(File::open(&p).unwrap())).unwrap();
        let (ch, sr) = (d.channels() as usize, d.sample_rate() as f64);
        let n = d.count();
        println!("1.0x length {:.2}s", n as f64 / ch as f64 / sr);
    }

    #[test]
    fn stretch_keeps_pitch_and_scales_length() {
        let sr = 44_100u32;
        // 2 s of a 441 Hz sine, stereo.
        let samples: Vec<i16> = (0..sr as usize * 2)
            .flat_map(|i| {
                let v = (10_000.0
                    * (2.0 * std::f64::consts::PI * 441.0 * i as f64 / sr as f64).sin())
                    as i16;
                [v, v]
            })
            .collect();
        let crossings = |s: &[i16]| {
            let m: Vec<i16> = s.iter().step_by(2).copied().collect();
            m.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count() as f64
                / (m.len() as f64 / sr as f64)
        };
        for rate in [0.8, 1.25, 1.5] {
            let out = stretch(&samples, 2, sr, rate);
            let want = (sr as f64 * 2.0 / rate) as usize * 2;
            assert_eq!(out.len(), want, "length at {rate}");
            // Same frequency: about 882 zero crossings a second.
            let f = crossings(&out[2000..out.len() - 2000]);
            assert!((f - 882.0).abs() < 15.0, "{rate}: {f} crossings/s");
        }
    }

    /// The same mashed play under osu! OD 1 and Etterna J4: the results'
    /// manip accuracy follows the rules, what goes into your skills doesn't.
    #[test]
    fn lenient_rules_dont_inflate_skills() {
        use crate::chart::Note;
        let play = |rules: Rules| {
            let mut p = special_play(false);
            // A 1/4 trill, 120 ms per note, between columns 0 and 1.
            p.chart.notes = (0..41)
                .map(|k| Note {
                    col: k % 2,
                    start: 1000.0 + 120.0 * k as f64,
                    end: None,
                })
                .collect();
            p.chart.specials.clear();
            p.opts.rules = Some(rules);
            let mut p = Play::new(p.chart.clone(), None, p.opts.clone());
            // Mashed as chords, 40 ms late from the middle of each pair.
            for k in 0..41 {
                let pair = k - k % 2;
                let t = 1000.0 + 120.0 * pair as f64 + 60.0 + 40.0;
                p.press(k % 2, t);
                p.release(k % 2, t + 5.0);
            }
            p.finish(false);
            p.results.take().unwrap()
        };
        let lenient = play(Rules::Osu { od: 1.0 });
        let strict = play(Rules::Etterna { judge: 4 });
        let (lm, sm) = (lenient.manip.unwrap(), strict.manip.unwrap());
        assert!(lm.score > 90.0 && sm.score > 90.0, "both see the manip");
        assert!(
            lm.accuracy.unwrap() > sm.accuracy.unwrap() + 10.0,
            "OD 1 is kinder on the results: {:?} vs {:?}",
            lm.accuracy,
            sm.accuracy
        );
        // What your skills use is the same either way.
        assert!((lenient.wife_j4 - strict.wife_j4).abs() < 1e-9);
        assert_eq!(lenient.manip_acc_j4, strict.manip_acc_j4);
        assert_eq!(lenient.manip_acc_j4, sm.accuracy);
        println!(
            "OD 1: manip acc {:.1}% | J4: {:.1}% | skills use {:.1}% (Wife3 J4 {:.1}%)",
            lm.accuracy.unwrap(),
            sm.accuracy.unwrap(),
            lenient.manip_acc_j4.unwrap(),
            lenient.wife_j4
        );
    }

    #[test]
    fn rush_score() {
        use crate::chart::Note;
        let osu = Rules::Osu { od: 8.0 }; // Great window 73 ms
                                          // A slow part (1 note/s) then a dense one (10 notes/s).
        let mut notes: Vec<Note> = (0..5)
            .map(|k| Note {
                col: 0,
                start: 1000.0 * k as f64,
                end: None,
            })
            .collect();
        notes.extend((0..20).map(|k| Note {
            col: k % 4,
            start: 10_000.0 + 100.0 * k as f64,
            end: None,
        }));
        let on_time: Vec<Option<f64>> = notes.iter().map(|n| Some(n.start)).collect();
        let rs = rush(&notes, &on_time, osu).unwrap();
        assert_eq!((rs.fast, rs.slow, rs.score()), (0.0, 0.0, 0.0));
        // One 100 ms early hit in the slow part, one 100 ms late in the dense part:
        // the late one weighs more, so the score comes out negative.
        let mut p = on_time.clone();
        p[2] = Some(notes[2].start - 100.0);
        p[15] = Some(notes[15].start + 100.0);
        let rs = rush(&notes, &p, osu).unwrap();
        assert_eq!((rs.fast_n, rs.slow_n), (1, 1));
        assert!(rs.slow > rs.fast && rs.score() < 0.0, "{rs:?}");
        // Misses don't count.
        let none: Vec<Option<f64>> = vec![None; notes.len()];
        assert_eq!(rush(&notes, &none, osu), None);
    }

    #[test]
    fn ghost_presses_count_as_vibro() {
        let mut p = special_play(false);
        p.press(0, 1000.0); // hits the note
        p.release(0, 1010.0);
        p.press(0, 1100.0); // nothing left in column 0
        p.release(0, 1110.0);
        p.press(1, 0.0); // far too early for the note at 2000
        assert_eq!(p.ghost, 2);
    }

    #[test]
    fn offset_weight_by_ur() {
        assert_eq!(offset_weight(100.0), 1.0);
        assert_eq!(offset_weight(150.0), 1.0);
        assert!((offset_weight(375.0) - 0.5).abs() < 1e-9);
        assert_eq!(offset_weight(759.1), 0.0);
    }

    #[test]
    fn manip_score() {
        use crate::chart::Note;
        let osu = Rules::Osu { od: 8.0 };
        // A 1/4 trill at 100 ms per note between columns 0 and 1.
        let notes: Vec<Note> = (0..41)
            .map(|k| Note {
                col: k % 2,
                start: 1000.0 + 100.0 * k as f64,
                end: None,
            })
            .collect();
        // Played on time: no manip, so no manip accuracy.
        let clean: Vec<Option<f64>> = notes.iter().map(|n| Some(n.start + 5.0)).collect();
        let m = manip(&notes, &clean, osu).unwrap();
        assert_eq!((m.score, m.pairs, m.accuracy), (0.0, 40, None));
        // Mashed as chords, dead centre: every other 100 ms pair pressed at
        // once 50 ms from both notes (a 200 at OD 8 at best).
        let mashed: Vec<Option<f64>> = notes
            .iter()
            .enumerate()
            .map(|(k, n)| Some(n.start - (k % 2) as f64 * 100.0 + 50.0))
            .collect();
        let m = manip(&notes, &mashed, osu).unwrap();
        // All but the last note are in a squeezed pair.
        assert!((m.score - 40.0 / 41.0 * 100.0).abs() < 1e-9, "{}", m.score);
        let two_hundred = 200.0 / 300.0 * 100.0;
        assert!((m.accuracy.unwrap() - two_hundred).abs() < 1e-9);
        assert_eq!(m.accuracy, m.best); // centred: as good as mashing gets
                                        // Same mash 30 ms late: off the middle, worse than the best.
        let late: Vec<Option<f64>> = mashed.iter().map(|p| p.map(|t| t + 30.0)).collect();
        let m = manip(&notes, &late, osu).unwrap();
        assert!(m.accuracy.unwrap() < m.best.unwrap());
        // A tight 20 ms trill mashed in the middle is still all 300s.
        let fast: Vec<Note> = (0..41)
            .map(|k| Note {
                col: k % 2,
                start: 1000.0 + 20.0 * k as f64,
                end: None,
            })
            .collect();
        let fast_mash: Vec<Option<f64>> = fast
            .iter()
            .enumerate()
            .map(|(k, n)| Some(n.start - (k % 2) as f64 * 20.0 + 10.0))
            .collect();
        let m = manip(&fast, &fast_mash, osu).unwrap();
        assert_eq!(m.accuracy, Some(100.0));
        // One mashed pair in the whole trill: 2 of 41 notes.
        let mut one = clean.clone();
        one[11] = one[10];
        let m = manip(&notes, &one, osu).unwrap();
        assert!((m.score - 2.0 / 41.0 * 100.0).abs() < 1e-9, "{}", m.score);
        // Etterna: Wife3 per note.
        let m = manip(&notes, &mashed, Rules::Etterna { judge: 4 }).unwrap();
        let w = wife3(50.0, 1.0) / 2.0 * 100.0;
        assert!((m.accuracy.unwrap() - w).abs() < 1e-9);
        // Too few pairs: no score.
        assert_eq!(manip(&notes[..10], &clean[..10], osu), None);
    }

    #[test]
    fn skip_stops_before_mines() {
        let mut chart = demo_chart();
        chart.notes = vec![crate::chart::Note {
            col: 0,
            start: 30_000.0,
            end: None,
        }];
        chart.specials = vec![Special {
            kind: SpecialKind::Mine,
            col: 2,
            time: 12_000.0,
            end: None,
        }];
        let mut opts = special_play(true).opts;
        opts.allow_special = true;
        let p = Play::new(chart.clone(), None, opts.clone());
        assert_eq!(p.skip_target(), Some(12_000.0 - SKIP_LEAD_MS));
        opts.allow_special = false; // no mines: skip to the note
        let p = Play::new(chart, None, opts);
        assert_eq!(p.skip_target(), Some(30_000.0 - SKIP_LEAD_MS));
    }

    #[test]
    fn specials_off_plays_as_before() {
        let mut p = special_play(false);
        p.press(1, 2000.0); // the lift is a plain tap
        assert_eq!(p.counts[Judgement::Max as usize], 1);
        p.press(2, 3000.0);
        assert_eq!(p.mines_hit, 0);
    }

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
        // lazer's windows at OD 10, as its song select shows them.
        assert_eq!(
            Rules::Osu { od: 10.0 }.windows(),
            [13.5, 34.5, 67.5, 97.5, 121.5, 158.5]
        );
        assert_eq!(Rules::Osu { od: 8.0 }.windows()[1], 40.5);
        // ... and at OD 0.
        assert_eq!(
            Rules::Osu { od: 0.0 }.windows(),
            [22.5, 64.5, 97.5, 127.5, 151.5, 188.5]
        );
        // At OD 2 the MAX window is wider than stable's fixed 16 ms.
        assert_eq!(
            Rules::Osu { od: 2.0 }.windows(),
            [21.5, 58.5, 91.5, 121.5, 145.5, 182.5]
        );
        let j9 = Rules::Etterna { judge: 9 }.windows();
        assert!((j9[0] - 4.5).abs() < 1e-9 && (j9[3] - 27.0).abs() < 1e-9 && j9[4] == 180.0);
    }
}
