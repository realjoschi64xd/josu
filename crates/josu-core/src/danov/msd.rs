//! MinaCalc MSD the way DanOverlay's `minacalc_bridge` feeds it, computed
//! in-process (same settings as `josu-msd`: goal 0.93, raw MSD by default).

use std::cell::RefCell;
use std::collections::BTreeMap;

use minacalc_rs::{Calc, CalcMode, Note};

use super::num::{py_int_float, round_n};
use super::parser::py_lines;

pub const SKILLS: [&str; 7] = [
    "stream",
    "jumpstream",
    "handstream",
    "stamina",
    "jackspeed",
    "chordjack",
    "technical",
];

#[derive(Clone, Debug)]
pub struct Msd {
    pub overall: f64,
    /// stream, jumpstream, handstream, stamina, jackspeed, chordjack, technical
    pub skills: [f64; 7],
}

impl Msd {
    pub fn get(&self, k: &str) -> f64 {
        if k == "overall" {
            return self.overall;
        }
        SKILLS
            .iter()
            .position(|s| *s == k)
            .map(|i| self.skills[i])
            .unwrap_or(0.0)
    }
}

thread_local! {
    static CALC: RefCell<Option<Calc>> = const { RefCell::new(None) };
}

fn settings() -> (f32, CalcMode) {
    let goal = std::env::var("JOSU_MSD_GOAL")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.93);
    let mode = match std::env::var("JOSU_MSD_MODE").as_deref() {
        Ok("ssr") => CalcMode::Ssr,
        _ => CalcMode::Msd,
    };
    (goal, mode)
}

/// f32 result widened exactly, as josu-msd's JSON hands it to Python.
fn f32_to_py(v: f32) -> f64 {
    v as f64
}

/// MSD at rate 1.0, or None like `minacalc_bridge.calc` returns on failure.
pub fn calc(text_replace: &str) -> Option<Msd> {
    calc_rate(text_replace, 1.0)
}

/// MSD at a music rate (MinaCalc's own rate handling, as in Etterna).
pub fn calc_rate(text_replace: &str, rate: f32) -> Option<Msd> {
    let (goal, mode) = settings();
    calc_with(text_replace, rate, goal, mode)
}

/// Etterna's score rating (SSR) for a score of `wife` (0-1, Wife3 J4) at `rate`.
pub fn calc_ssr(text_replace: &str, rate: f32, wife: f32) -> Option<Msd> {
    calc_with(text_replace, rate, wife.clamp(0.0, 0.99999), CalcMode::Ssr)
}

fn calc_with(text_replace: &str, rate: f32, goal: f32, mode: CalcMode) -> Option<Msd> {
    let mut keycount = 0i64;
    let (mut in_diff, mut in_hits) = (false, false);
    let mut hits: Vec<(i64, i64)> = Vec::new();
    for line in py_lines(text_replace) {
        if line.starts_with('[') && line.ends_with(']') {
            in_diff = line == "[Difficulty]";
            in_hits = line == "[HitObjects]";
            continue;
        }
        if in_diff && line.starts_with("CircleSize:") {
            if let Some(v) = py_int_float(line.split_once(':').map(|x| x.1).unwrap_or("")) {
                keycount = v;
            }
            continue;
        }
        if in_hits && !line.is_empty() {
            let parts: Vec<&str> = line.split(',').collect();
            if parts.len() < 4 {
                continue;
            }
            // int(float()) instead of DanOverlay's int(): fractional times (valid in
            // osu!) made Python skip every note and return no MSD.
            if let (Some(x), Some(t)) = (py_int_float(parts[0]), py_int_float(parts[2])) {
                hits.push((x, t));
            }
        }
    }
    if !(keycount == 4 || keycount == 7) || hits.is_empty() {
        return None;
    }
    let width = 512.0 / keycount as f64;
    // keyed by the rounded time in seconds (f64 bits are ordered for positives)
    let mut rows: BTreeMap<OrdF, u32> = BTreeMap::new();
    for (x, ms) in hits {
        let ts = round_n((ms as f64 / 1.0) / 1000.0, 4);
        let col = (super::num::py_floordiv(x as f64, width) as i64).min(keycount - 1);
        if col < 0 {
            return None;
        }
        *rows.entry(OrdF(ts)).or_insert(0) |= 1 << col;
    }
    // Notes before 0 ms are valid in osu! but rejected by MinaCalc; shift such
    // maps so the first row is at 0 (only the spacing between rows matters).
    let shift = rows.keys().next().map_or(0.0, |t| t.0.min(0.0));
    let notes: Vec<Note> = rows
        .iter()
        .map(|(t, m)| Note {
            notes: *m,
            row_time: (t.0 - shift) as f32,
        })
        .collect();
    let width_bits = rows
        .values()
        .map(|m| 32 - m.leading_zeros())
        .max()
        .unwrap_or(4);
    let keys = match width_bits {
        0..=4 => 4,
        5 | 6 => 6,
        _ => 7,
    };
    CALC.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = Calc::new().ok();
        }
        let calc = c.as_ref()?;
        let mut s = calc.calc_at_rate(&notes, rate, goal, keys, mode).ok()?;
        // MinaCalc skips a file outright (all zeros) when any half-second holds
        // more than 50 rows, e.g. a 7 ms roll. Merge rows that close together into
        // chords, with the smallest window that gets it accepted; ordinary
        // files never hit this.
        let span =
            notes.last().map_or(0.0, |l| l.row_time) - notes.first().map_or(0.0, |f| f.row_time);
        if s.overall == 0.0 && span >= 5.0 {
            for ms in [8.0f32, 10.0, 12.0, 15.0, 20.0, 25.0] {
                let merged = merge_close_rows(&notes, ms / 1000.0);
                if let Ok(m) = calc.calc_at_rate(&merged, rate, goal, keys, mode) {
                    if m.overall > 0.0 {
                        s = m;
                        break;
                    }
                }
            }
        }
        Some(Msd {
            overall: f32_to_py(s.overall),
            skills: [
                s.stream,
                s.jumpstream,
                s.handstream,
                s.stamina,
                s.jackspeed,
                s.chordjack,
                s.technical,
            ]
            .map(f32_to_py),
        })
    })
}

/// Fold each row into the previous kept row when it starts less than `window`
/// seconds after it (columns are OR-ed together).
fn merge_close_rows(notes: &[Note], window: f32) -> Vec<Note> {
    let mut out: Vec<Note> = Vec::with_capacity(notes.len());
    for n in notes {
        match out.last_mut() {
            Some(last) if n.row_time - last.row_time < window => last.notes |= n.notes,
            _ => out.push(Note {
                notes: n.notes,
                row_time: n.row_time,
            }),
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct OrdF(f64);
impl Eq for OrdF {}
impl Ord for OrdF {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.partial_cmp(o).unwrap_or(std::cmp::Ordering::Equal)
    }
}
