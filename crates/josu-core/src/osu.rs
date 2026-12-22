//! Minimal .osu reader: just enough metadata to list and filter mania maps.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapInfo {
    pub path: PathBuf,
    pub artist: String,
    pub title: String,
    pub version: String,
    pub creator: String,
    pub beatmap_id: Option<i64>,
    /// 0 = std, 1 = taiko, 2 = catch, 3 = mania.
    pub mode: u8,
    /// Key count for mania (CircleSize).
    pub keys: u8,
    pub notes: u32,
    pub long_notes: u32,
    /// For a chart converted from another game (Etterna), the original file;
    /// `path` is then the converted .osu.
    #[serde(default)]
    pub source: Option<PathBuf>,
    /// Share of the notes (0-1) read while the scroll speed (BPM changes x
    /// SV) is changing by more than 10 % (see `sv_share`). None in scan
    /// caches from before it was measured.
    #[serde(default)]
    pub sv: Option<f32>,
    /// Which SV measure `sv` came from ([`SV_VER`]).
    #[serde(default)]
    pub sv_ver: u8,
    /// How fast the map's long one-key runs are, in ms between notes (see
    /// `run_gap`; 1000 = none). None in scan caches from before it was
    /// measured.
    #[serde(default)]
    pub run_gap: Option<f32>,
}

/// One-key runs with less than this many ms between notes are vibro: too
/// fast to tap (143 BPM 1/4 jacks), so they're shaken.
pub const VIBRO_MS: f64 = 105.0;

impl MapInfo {
    pub fn is_mania(&self) -> bool {
        self.mode == 3
    }

    /// The map is vibro at this rate.
    pub fn is_vibro(&self, rate: f64) -> bool {
        self.run_gap.is_some_and(|g| g as f64 / rate < VIBRO_MS)
    }

    pub fn display_name(&self) -> String {
        format!("{} - {} [{}]", self.artist, self.title, self.version)
    }

    pub fn ln_ratio(&self) -> f32 {
        if self.notes == 0 {
            0.0
        } else {
            self.long_notes as f32 / self.notes as f32
        }
    }
}

/// True if the first bytes look like an .osu file (used for lazer's hashed file store).
pub fn sniff(bytes: &[u8]) -> bool {
    let b = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let b = b.trim_ascii_start();
    b.starts_with(b"osu file format")
}

pub fn read(path: &Path) -> Option<MapInfo> {
    let bytes = fs::read(path).ok()?;
    if !sniff(&bytes) {
        return None;
    }
    let text = String::from_utf8_lossy(&bytes);
    Some(parse(path.to_path_buf(), &text))
}

pub fn parse(path: PathBuf, text: &str) -> MapInfo {
    let mut info = MapInfo {
        path,
        artist: String::new(),
        title: String::new(),
        version: String::new(),
        creator: String::new(),
        beatmap_id: None,
        mode: 0,
        keys: 0,
        notes: 0,
        long_notes: 0,
        source: None,
        sv: None,
        sv_ver: 0,
        run_gap: None,
    };
    // time, beat length, uninherited
    let mut points: Vec<(f64, f64, bool)> = Vec::new();
    let mut josu_scroll: Vec<(f64, f64)> = Vec::new();
    let mut times: Vec<f64> = Vec::new();
    let mut xs: Vec<(f64, f64)> = Vec::new();
    let mut section = "";
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = match &line[1..line.len() - 1] {
                "General" => "General",
                "Metadata" => "Metadata",
                "Difficulty" => "Difficulty",
                "HitObjects" => "HitObjects",
                "TimingPoints" => "TimingPoints",
                "JosuScroll" => "JosuScroll",
                _ => "",
            };
            continue;
        }
        if section == "HitObjects" {
            // x,y,time,type,hitSound,...  bit 7 (128) = mania hold note.
            if let Some(kind) = line.split(',').nth(3).and_then(|t| t.parse::<u32>().ok()) {
                info.notes += 1;
                if kind & 128 != 0 {
                    info.long_notes += 1;
                }
                if let Some(t) = line
                    .split(',')
                    .nth(2)
                    .and_then(|t| t.trim().parse::<f64>().ok())
                {
                    times.push(t);
                    let x = line.split(',').next().map(|x| x.trim().parse::<f64>());
                    if let Some(Ok(x)) = x {
                        xs.push((x, t));
                    }
                }
            }
            continue;
        }
        if section == "TimingPoints" || section == "JosuScroll" {
            let p: Vec<&str> = line.split(',').map(str::trim).collect();
            let (Some(Ok(t)), Some(Ok(v))) = (
                p.first().map(|s| s.parse::<f64>()),
                p.get(1).map(|s| s.parse::<f64>()),
            ) else {
                continue;
            };
            if !t.is_finite() || !v.is_finite() {
                continue;
            }
            if section == "JosuScroll" {
                josu_scroll.push((t, v));
            } else {
                let red = p.get(6).map_or(v > 0.0, |u| *u == "1");
                points.push((t, v, red));
            }
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match (section, key) {
            ("General", "Mode") => info.mode = value.parse().unwrap_or(0),
            ("Metadata", "Artist") => info.artist = value.to_string(),
            ("Metadata", "Title") => info.title = value.to_string(),
            ("Metadata", "Version") => info.version = value.to_string(),
            ("Metadata", "Creator") => info.creator = value.to_string(),
            ("Metadata", "BeatmapID") => info.beatmap_id = value.parse().ok().filter(|&id| id > 0),
            ("Difficulty", "CircleSize") => {
                info.keys = value.parse::<f32>().map(|k| k.round() as u8).unwrap_or(0)
            }
            _ => {}
        }
    }
    if info.mode == 3 {
        info.sv = Some(sv_share(&mut points, &josu_scroll, &mut times));
        info.sv_ver = SV_VER;
        info.run_gap = Some(run_gap(&xs, info.keys));
    }
    info
}

/// The gap (ms) that at least 10 % of the notes keep up in runs of 6 or more
/// on one key: every step of such a run is this fast or faster. `notes` are
/// (x, time). 1000 when there are no such runs.
fn run_gap(notes: &[(f64, f64)], keys: u8) -> f32 {
    const RUN: usize = 6;
    const NONE: f64 = 1000.0;
    let n = keys.max(1) as usize;
    let mut cols: Vec<Vec<f64>> = vec![Vec::new(); n];
    for &(x, t) in notes {
        let c = (x * n as f64 / 512.0).floor().clamp(0.0, (n - 1) as f64);
        cols[c as usize].push(t);
    }
    let mut gaps: Vec<f64> = Vec::with_capacity(notes.len());
    for c in &mut cols {
        c.sort_by(f64::total_cmp);
        // Each note: the best of the runs it's part of.
        let mut best = vec![NONE; c.len()];
        for (i, w) in c.windows(RUN).enumerate() {
            let slowest = w.windows(2).map(|p| p[1] - p[0]).fold(0.0, f64::max);
            for b in &mut best[i..i + RUN] {
                *b = b.min(slowest);
            }
        }
        gaps.extend(best);
    }
    gaps.sort_by(f64::total_cmp);
    gaps.get(gaps.len() / 10).map_or(NONE, |g| *g) as f32
}

/// Version of the SV measure; scan caches and saved plays with another one
/// are measured again.
pub const SV_VER: u8 = 2;

/// Share of the notes at `times` that you read while the scroll speed is
/// really changing: within the second before the note is hit, the speed
/// (BPM x SV, like osu!mania; `[JosuScroll]` from a Quaver chart wins if
/// given) changes at least 3 times and by more than 10 % in all. A map with
/// a few BPM sections, a single stop, or anti-SV that's slightly off stays
/// low; stutters, ramps and teleports count. Short blips that barely move
/// the notes (a green line a few ms after a red one) are ignored.
fn sv_share(points: &mut [(f64, f64, bool)], josu: &[(f64, f64)], times: &mut [f64]) -> f32 {
    const WINDOW: f64 = 1000.0;
    // At least this many speed changes in that second: SV, not a jump to
    // another constant speed (or two).
    const MIN_CHANGES: usize = 3;
    if times.is_empty() {
        return 0.0;
    }
    times.sort_by(f64::total_cmp);
    // (start, speed) segments, in time order.
    let mut raw: Vec<(f64, f64)> = Vec::new();
    if !josu.is_empty() {
        raw = josu.to_vec();
        raw.sort_by(|a, b| a.0.total_cmp(&b.0));
    } else {
        // Uninherited points first when two share a time.
        points.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.2.cmp(&a.2)));
        let Some(&(_, b0, _)) = points.iter().find(|p| p.2 && p.1 > 0.0) else {
            return 0.0;
        };
        let (mut bpm, mut sv) = (60_000.0 / b0, 1.0);
        for &(t, v, red) in points.iter() {
            if red {
                if v > 0.0 {
                    bpm = 60_000.0 / v;
                }
                sv = 1.0;
            } else if v < 0.0 {
                sv = (-100.0 / v).clamp(0.01, 10.0);
            }
            raw.push((t, bpm * sv));
        }
    }
    // Speeds relative to the one the notes spend the most time at (the first
    // BPM can be a teleport of 1e73 BPM), so "moves the notes by x ms" below
    // is in normal scrolling.
    let (first, last) = (times[0], times[times.len() - 1]);
    let mut spent: std::collections::HashMap<i64, (f64, f64)> = Default::default();
    for (i, &(t, v)) in raw.iter().enumerate() {
        let end = raw.get(i + 1).map_or(last, |n| n.0).min(last);
        let begin = if i == 0 { first } else { t.max(first) };
        if end > begin && v > 0.0 && v.is_finite() {
            let e = spent
                .entry((v.ln() * 50.0).round() as i64)
                .or_insert((v, 0.0));
            e.1 += end - begin;
        }
    }
    if let Some(&(main, _)) = spent.values().max_by(|a, b| a.1.total_cmp(&b.1)) {
        for r in raw.iter_mut() {
            r.1 /= main;
        }
    }
    // Drop blips that aren't SV: a change that moves the notes less than
    // 5 ms worth of scrolling, or a short (< 100 ms, < 30 ms worth) one on
    // its own, with no other change within 0.5 s either side, like a green
    // line a few ms after a red one. Runs of short changes (stutters,
    // teleports) are kept.
    let mut segs: Vec<(f64, f64)> = Vec::new();
    let start = |k: usize| raw.get(k).map_or(f64::INFINITY, |n| n.0);
    for (i, &(t, v)) in raw.iter().enumerate() {
        if let Some(&(_, prev)) = segs.last() {
            let dur = start(i + 1) - t;
            let moved = dur * (v - prev).abs();
            let alone = i > 0 && t - raw[i - 1].0 >= 500.0 && start(i + 2) - start(i + 1) >= 500.0;
            if moved < 5.0 || (alone && dur < 100.0 && moved < 30.0) || (v - prev).abs() < 1e-9 {
                continue;
            }
        }
        segs.push((t, v));
    }
    if segs.len() < 2 {
        return 0.0;
    }
    let changing = |t: f64| -> bool {
        // Segments active during [t - WINDOW, t].
        let a = segs
            .partition_point(|s| s.0 <= t - WINDOW)
            .saturating_sub(1);
        let b = segs.partition_point(|s| s.0 <= t);
        if b == 0 {
            return false;
        }
        let (mut lo, mut hi) = (f64::INFINITY, 0.0f64);
        for s in &segs[a..b] {
            lo = lo.min(s.1.max(0.0));
            hi = hi.max(s.1);
        }
        // Dense: several changes, not one jump to another constant speed.
        let changes =
            segs[a..b].len().saturating_sub(1) + usize::from(segs[a].0 > t - WINDOW && a > 0);
        hi > lo * 1.10 + 1e-9 && changes >= MIN_CHANGES
    };
    let n = times.iter().filter(|&&t| changing(t)).count();
    n as f32 / times.len() as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mania_header_and_notes() {
        let text = "\u{feff}osu file format v14\n\n[General]\nMode: 3\n\n[Metadata]\nTitle:Song\nArtist:Someone\nCreator:me\nVersion:Hard\nBeatmapID:123\n\n[Difficulty]\nCircleSize:4\n\n[HitObjects]\n64,192,1000,1,0,0:0:0:0:\n192,192,1200,128,0,1500:0:0:0:0:\n";
        assert!(sniff(text.as_bytes()));
        let m = parse(PathBuf::from("x.osu"), text);
        assert!(m.is_mania());
        assert_eq!(m.keys, 4);
        assert_eq!(m.notes, 2);
        assert_eq!(m.long_notes, 1);
        assert_eq!(m.beatmap_id, Some(123));
        assert_eq!(m.display_name(), "Someone - Song [Hard]");
    }

    #[test]
    fn rejects_non_osu() {
        assert!(!sniff(b"ID3\x04\x00"));
    }

    fn sv_map(timing: &str) -> f32 {
        let mut hits = String::new();
        for k in 0..20 {
            hits += &format!("64,192,{},1,0,0:0:0:0:\n", 1000 + 500 * k);
        }
        let text = format!(
            "[General]\nMode: 3\n\n[Difficulty]\nCircleSize:4\n\n[TimingPoints]\n{timing}\n[HitObjects]\n{hits}"
        );
        parse(PathBuf::from("x.osu"), &text).sv.unwrap()
    }

    #[test]
    fn vibro_by_one_key_runs() {
        let map = |gap: usize, cols: &[usize]| {
            let hits: String = (0..60)
                .map(|i| {
                    let x = 64 + 128 * cols[i % cols.len()];
                    format!("{x},192,{},1,0,0:0:0:0:\n", 1000 + gap * i)
                })
                .collect();
            let text = format!(
                "[General]\nMode: 3\n\n[Difficulty]\nCircleSize:4\n\n[TimingPoints]\n0,500,4,1,0,100,1,0\n[HitObjects]\n{hits}"
            );
            parse(PathBuf::from("x.osu"), &text)
        };
        let jacks = map(80, &[1]);
        assert_eq!(jacks.run_gap, Some(80.0));
        // Slowed down enough, vibro is just jacks; and the other way round.
        assert!(jacks.is_vibro(1.0) && !jacks.is_vibro(0.75));
        let slow = map(130, &[1]);
        assert!(!slow.is_vibro(1.0) && slow.is_vibro(1.3));
        // Fast streams and doubled notes aren't.
        assert!(!map(40, &[0, 1, 2, 3]).is_vibro(1.0));
        assert!(!map(80, &[0, 0, 2, 2]).is_vibro(1.0));
    }

    #[test]
    fn sv_share_counts_speed_changes() {
        // Notes every 500 ms from 1000 to 10500.
        // Constant: none.
        assert_eq!(sv_map("0,500,4,1,0,100,1,0\n"), 0.0);
        // One SV change to 0.5x at 5900: just another speed, not SV.
        assert_eq!(
            sv_map("0,500,4,1,0,100,1,0\n5900,-200,4,1,0,100,0,0\n"),
            0.0
        );
        // Same for one BPM change.
        assert_eq!(sv_map("0,500,4,1,0,100,1,0\n8400,250,4,1,0,100,1,0\n"), 0.0);
        // Small changes (5 % SV, a few BPM) are ignored.
        assert_eq!(
            sv_map("0,500,4,1,0,100,1,0\n5900,-95.2,4,1,0,100,0,0\n"),
            0.0
        );
        assert_eq!(sv_map("0,500,4,1,0,100,1,0\n5900,480,4,1,0,100,1,0\n"), 0.0);
        // Anti-SV done a bit late: BPM doubles at 5900, the green line that
        // halves it back comes 5 ms later. Barely moves anything: ignored.
        assert_eq!(
            sv_map("0,500,4,1,0,100,1,0\n5900,250,4,1,0,100,1,0\n5905,-200,4,1,0,100,0,0\n"),
            0.0
        );
        // Dense SV: the speed flips every 300 ms all map long.
        let mut dense = String::from("0,500,4,1,0,100,1,0\n");
        for k in 0..40 {
            let v = if k % 2 == 0 { -50.0 } else { -100.0 };
            dense += &format!("{},{v},4,1,0,100,0,0\n", 600 + 300 * k);
        }
        assert_eq!(sv_map(&dense), 0.95); // all but the first note (2 changes so far)
                                          // A short dip (three changes within a second, at 5000-5200) counts
                                          // only around it; a lone stop later doesn't.
        let dip = "0,500,4,1,0,100,1,0\n5000,-125,4,1,0,100,0,0\n5100,-80,4,1,0,100,0,0\n5200,-100,4,1,0,100,0,0\n8000,-10000,4,1,0,100,0,0\n8200,-100,4,1,0,100,0,0\n";
        assert_eq!(sv_map(dip), 0.05); // only the note at 5500
                                       // Stutter SV: 20 ms at 0.3x then back to 1x, every 100 ms.
        let mut stutter = String::from("0,500,4,1,0,100,1,0\n");
        for k in 0..110 {
            stutter += &format!("{},-333.33,4,1,0,100,0,0\n", 600 + 100 * k);
            stutter += &format!("{},-100,4,1,0,100,0,0\n", 620 + 100 * k);
        }
        assert_eq!(sv_map(&stutter), 1.0);
    }
}
