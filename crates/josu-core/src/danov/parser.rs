//! Port of DanOverlay `parser.py` (`parsear_osu_v2`) and `validator.py`.

use super::num::{py_float, py_int_float, round0};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Tap,
    LnStart,
    LnEnd,
}

#[derive(Clone, Debug)]
pub struct NoteEvent {
    pub time_ms: i64,
    pub col: i64,
    pub kind: EventKind,
    pub ln_start_ms: i64,
    pub ln_end_ms: i64,
    pub duration_ms: i64,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub t: f64,
    pub cols: Vec<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    /// (time_ms, col), sorted, deduplicated, LN tails included.
    pub notes: Vec<(i64, i64)>,
    pub note_events: Vec<NoteEvent>,
    pub rows: Vec<Row>,
    pub bpm: f64,
    pub bpm_min: i64,
    pub bpm_max: i64,
    pub bpm_common: i64,
    pub od: f64,
    pub hp: f64,
    pub title: String,
    pub artist: String,
    pub version: String,
    pub creator: String,
    pub beatmap_id: String,
    pub note_count: usize,
    pub ln_count: usize,
    pub ln_ratio: f64,
    pub drain_time_s: f64,
    pub warnings: Vec<String>,
    pub rejected: bool,
    pub mode: i64,
    pub keycount_native: i64,
}

/// Decode like Python `open(..., encoding="utf-8", errors="ignore")`.
pub fn decode_ignore(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => String::from_utf8_lossy(bytes).replace('\u{FFFD}', ""),
    }
}

/// Lines as Python's universal-newline `readlines()` + `strip()` would see them.
pub fn py_lines(text: &str) -> impl Iterator<Item = &str> {
    text.split(['\n', '\r']).map(|l| l.trim())
}

fn after_colon(line: &str) -> &str {
    line.split_once(':').map(|(_, v)| v).unwrap_or("")
}

pub fn build_rows(notes: &[(f64, i64)], tolerance_ms: f64) -> Vec<Row> {
    if notes.is_empty() {
        return Vec::new();
    }
    let mut ordered = notes.to_vec();
    ordered.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let tol = tolerance_ms.max(0.0).trunc();
    let mut rows = Vec::new();
    let mut t0 = ordered[0].0.trunc();
    let mut cols = vec![ordered[0].1];
    for &(t, c) in &ordered[1..] {
        let t = t.trunc();
        if (t - t0).abs() <= tol {
            if !cols.contains(&c) {
                cols.push(c);
            }
        } else {
            cols.sort();
            rows.push(Row {
                t: t0,
                cols: std::mem::take(&mut cols),
            });
            t0 = t;
            cols.push(c);
        }
    }
    cols.sort();
    rows.push(Row { t: t0, cols });
    rows
}

pub fn parse_text(text: &str) -> Parsed {
    let mut p = Parsed {
        bpm: 120.0,
        mode: 3,
        keycount_native: 4,
        od: 8.0,
        hp: 8.0,
        ..Default::default()
    };
    let mut all_bpms: Vec<f64> = Vec::new();
    let mut section = String::new();
    let mut notes: Vec<(i64, i64)> = Vec::new();
    let mut events: Vec<NoteEvent> = Vec::new();
    let mut object_count = 0usize;

    for line in py_lines(text) {
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line.to_string();
            continue;
        }
        if line.starts_with("//") {
            continue;
        }
        match section.as_str() {
            "[General]" => {
                if line.starts_with("Mode:") {
                    if let Some(v) = py_int_float(after_colon(line)) {
                        p.mode = v;
                    }
                }
            }
            "[Metadata]" => {
                let v = after_colon(line).trim().to_string();
                if line.starts_with("Title:") {
                    p.title = v;
                } else if line.starts_with("Artist:") {
                    p.artist = v;
                } else if line.starts_with("Version:") {
                    p.version = v;
                } else if line.starts_with("Creator:") {
                    p.creator = v;
                } else if line.starts_with("BeatmapID:") {
                    p.beatmap_id = v;
                }
            }
            "[Difficulty]" => {
                if line.starts_with("CircleSize:") {
                    if let Some(cs) = py_float(after_colon(line)) {
                        if cs.is_finite() {
                            p.keycount_native = (round0(cs) as i64).max(1);
                        }
                    }
                } else if line.starts_with("OverallDifficulty:") {
                    if let Some(v) = py_float(after_colon(line)) {
                        p.od = v;
                    }
                } else if line.starts_with("HPDrainRate:") {
                    if let Some(v) = py_float(after_colon(line)) {
                        p.hp = v;
                    }
                }
            }
            "[TimingPoints]" => {
                let parts: Vec<&str> = line.split(',').collect();
                if parts.len() >= 7 {
                    let uninherited = py_int_float(parts[6]).unwrap_or(0);
                    if let Some(bl) = py_float(parts[1]) {
                        if uninherited == 1 && bl > 0.0 {
                            let b = 60000.0 / bl;
                            if all_bpms.is_empty() {
                                p.bpm = b;
                            }
                            all_bpms.push(b);
                        }
                    }
                }
            }
            "[HitObjects]" => {
                let parts: Vec<&str> = line.split(',').collect();
                if parts.len() < 5 {
                    p.warnings.push("hitobject invalido".into());
                    continue;
                }
                let x = py_int_float(parts[0]);
                let t = py_int_float(parts[2]);
                let obj_type = py_int_float(parts[3]).unwrap_or(0);
                let (Some(x), Some(t)) = (x, t) else {
                    p.warnings.push("hitobject no parseable".into());
                    continue;
                };
                let kc = p.keycount_native;
                let xc = if !(0..512).contains(&x) {
                    p.warnings
                        .push(format!("x out of bounds ({x}), clamped to [0,511]"));
                    x.clamp(0, 511)
                } else {
                    x
                };
                let col_native = ((xc * kc).div_euclid(512)).clamp(0, kc - 1);
                let col = ((col_native * kc).div_euclid(kc)).clamp(0, kc - 1);
                object_count += 1;
                let tap = |notes: &mut Vec<(i64, i64)>, events: &mut Vec<NoteEvent>| {
                    notes.push((t, col));
                    events.push(NoteEvent {
                        time_ms: t,
                        col,
                        kind: EventKind::Tap,
                        ln_start_ms: 0,
                        ln_end_ms: 0,
                        duration_ms: 0,
                    });
                };
                if obj_type & 128 != 0 {
                    p.ln_count += 1;
                    if parts.len() < 6 {
                        p.warnings.push("LN missing endTime, treated as tap".into());
                        tap(&mut notes, &mut events);
                        continue;
                    }
                    let end_raw = parts[5].split(':').next().unwrap_or("");
                    match py_int_float(end_raw) {
                        None => {
                            p.warnings
                                .push("LN with invalid endTime, treated as tap".into());
                            tap(&mut notes, &mut events);
                        }
                        Some(te) if te <= t => {
                            p.warnings
                                .push("LN endTime <= start, treated as tap".into());
                            tap(&mut notes, &mut events);
                        }
                        Some(te) => {
                            notes.push((t, col));
                            let mk = |time_ms, kind| NoteEvent {
                                time_ms,
                                col,
                                kind,
                                ln_start_ms: t,
                                ln_end_ms: te,
                                duration_ms: te - t,
                            };
                            events.push(mk(t, EventKind::LnStart));
                            notes.push((te, col));
                            events.push(mk(te, EventKind::LnEnd));
                        }
                    }
                } else if obj_type & 1 != 0 {
                    tap(&mut notes, &mut events);
                }
            }
            _ => {}
        }
    }

    notes.sort();
    let before = notes.len();
    notes.dedup();
    if notes.len() != before {
        p.warnings.push(format!(
            "{} duplicate notes deduplicated",
            before - notes.len()
        ));
    }
    let fnotes: Vec<(f64, i64)> = notes.iter().map(|&(t, c)| (t as f64, c)).collect();
    let mut rows = build_rows(&fnotes, 0.0);

    p.rejected = p.mode != 3;
    if p.rejected {
        notes.clear();
        events.clear();
        rows.clear();
    }
    p.note_count = notes.len();
    let first = notes.first().map(|n| n.0).unwrap_or(0);
    let last = notes.last().map(|n| n.0).unwrap_or(0);
    p.drain_time_s = ((last - first) as f64 / 1000.0).max(0.0);
    p.ln_ratio = p.ln_count as f64 / object_count.max(1) as f64;

    let rounded: Vec<i64> = if all_bpms.is_empty() {
        vec![round0(p.bpm) as i64]
    } else {
        all_bpms.iter().map(|&b| round0(b) as i64).collect()
    };
    p.bpm_min = *rounded.iter().min().unwrap();
    p.bpm_max = *rounded.iter().max().unwrap();
    // Counter.most_common(1): highest count, first seen wins ties.
    let mut counts: Vec<(i64, usize)> = Vec::new();
    for &b in &rounded {
        match counts.iter_mut().find(|e| e.0 == b) {
            Some(e) => e.1 += 1,
            None => counts.push((b, 1)),
        }
    }
    let mut best = counts[0];
    for &e in &counts[1..] {
        if e.1 > best.1 {
            best = e;
        }
    }
    p.bpm_common = best.0;

    events.sort_by_key(|e| (e.time_ms, e.col));
    p.notes = notes;
    p.note_events = events;
    p.rows = rows;
    p
}

#[derive(Clone, Debug)]
pub struct Domain {
    pub valid: bool,
    pub is_4k: bool,
    pub is_7k: bool,
    pub ln_ratio: f64,
    pub ln_route: &'static str,
    pub ln_confidence: &'static str,
    pub note_count: usize,
    pub drain_time_s: f64,
    pub bpm: f64,
    pub warnings: Vec<String>,
    pub rejection_reason: Option<String>,
}

pub fn validate_domain(p: &Parsed) -> Domain {
    let mut warnings = p.warnings.clone();
    let is_4k = p.keycount_native == 4;
    let is_7k = p.keycount_native == 7;
    let mut reason: Option<String> = None;
    if p.rejected {
        reason = Some(format!(
            "parser rejected: mode={}, keycount={}",
            p.mode, p.keycount_native
        ));
    }
    if p.mode != 3 && reason.is_none() {
        reason = Some(format!("not mania mode (mode={})", p.mode));
    }
    if !(is_4k || is_7k) && reason.is_none() {
        reason = Some(format!("not 4K or 7K (keycount={})", p.keycount_native));
    }
    if p.note_count < 20 && reason.is_none() {
        reason = Some(format!("too few notes ({})", p.note_count));
    }
    if p.drain_time_s < 5.0 && reason.is_none() {
        reason = Some(format!("drain too short ({:.1}s)", p.drain_time_s));
    }
    if p.ln_ratio > 0.45 {
        warnings.push(format!(
            "LN ratio {:.1}% — out of rice domain",
            p.ln_ratio * 100.0
        ));
    }
    let ln_route = if p.ln_ratio <= 0.30 {
        "rice"
    } else if p.ln_ratio <= 0.45 {
        "hybrid"
    } else {
        "ln"
    };
    let ln_confidence = if p.ln_ratio <= 0.10 {
        "high"
    } else if p.ln_ratio <= 0.30 {
        "degraded"
    } else if p.ln_ratio <= 0.45 {
        "gray"
    } else {
        "out_of_domain"
    };
    Domain {
        ln_confidence,
        valid: reason.is_none(),
        is_4k,
        is_7k,
        ln_ratio: p.ln_ratio,
        ln_route,
        note_count: p.note_count,
        drain_time_s: p.drain_time_s,
        bpm: p.bpm,
        warnings,
        rejection_reason: reason,
    }
}
