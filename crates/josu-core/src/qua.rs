//! Quaver `.qua` charts, converted to osu!mania `.osu` files.
//!
//! A `.qua` is YAML written by Quaver, which leaves out every field that has
//! its default value (a `StartTime` of 0, an SV `Multiplier` of 0, …). Only
//! the block style Quaver writes is read: `Key: value` lines at the top level
//! and `- ` list items with two-space indented fields.
//!
//! Scroll speed doesn't map onto osu! timing points (Quaver SVs carry over
//! BPM changes, can be 0 or negative, and with
//! `BPMDoesNotAffectScrollVelocity` BPM changes don't move notes faster), so
//! the converted file also gets a `[JosuScroll]` section with the exact
//! scroll speed over time, which josu's player reads. osu! and other tools
//! skip the unknown section.

use std::fs;
use std::path::{Path, PathBuf};

/// Tag on converted files, so josu knows where they came from.
pub const OSU_TAG: &str = "josu-quaver";

#[derive(Debug, Default, Clone)]
pub struct Note {
    pub lane: usize,
    pub start: f64,
    /// Long note end (None for a tap).
    pub end: Option<f64>,
}

#[derive(Debug, Default, Clone)]
pub struct Qua {
    pub keys: usize,
    pub title: String,
    pub artist: String,
    pub creator: String,
    pub difficulty: String,
    pub source: String,
    pub tags: String,
    pub audio: String,
    pub background: String,
    pub preview: f64,
    pub map_id: i64,
    pub set_id: i64,
    /// (time, bpm)
    pub bpms: Vec<(f64, f64)>,
    /// (time, multiplier)
    pub svs: Vec<(f64, f64)>,
    pub initial_sv: f64,
    pub bpm_affects_sv: bool,
    pub notes: Vec<Note>,
    /// Uses timing groups (per-note scroll speeds josu can't show).
    pub timing_groups: bool,
}

/// A scalar value: unquotes '…' and "…".
fn scalar(v: &str) -> String {
    let v = v.trim();
    if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        return v[1..v.len() - 1].replace("''", "'");
    }
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let mut out = String::new();
        let mut it = v[1..v.len() - 1].chars();
        while let Some(c) = it.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match it.next() {
                Some('n') => out.push(' '),
                Some('t') => out.push(' '),
                Some(o) => out.push(o),
                None => {}
            }
        }
        return out;
    }
    v.to_string()
}

fn num(v: &str) -> f64 {
    v.trim()
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
        .unwrap_or(0.0)
}

pub fn parse(text: &str) -> Option<Qua> {
    let text = text.trim_start_matches('\u{feff}');
    let mut q = Qua {
        initial_sv: 1.0,
        ..Default::default()
    };
    let mut mode = String::new();
    let mut has_initial = false;
    // Current top-level list and the fields of the item being read.
    let mut section = String::new();
    let mut item: Vec<(String, String)> = Vec::new();
    let mut item_indent: Option<usize> = None;

    let flush = |section: &str, item: &mut Vec<(String, String)>, q: &mut Qua| {
        if item.is_empty() {
            return;
        }
        let get = |k: &str| item.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
        let start = get("StartTime").map_or(0.0, num);
        match section {
            "TimingPoints" => {
                let bpm = get("Bpm").map_or(0.0, num);
                if bpm > 0.0 {
                    q.bpms.push((start, bpm));
                }
            }
            "SliderVelocities" => q.svs.push((start, get("Multiplier").map_or(0.0, num))),
            "HitObjects" => {
                let lane = get("Lane").map_or(0.0, num) as usize;
                let end = get("EndTime").map_or(0.0, num);
                if lane >= 1 {
                    q.notes.push(Note {
                        lane: lane - 1,
                        start,
                        end: (end > start).then_some(end),
                    });
                }
            }
            _ => {}
        }
        item.clear();
    };

    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let first = line.as_bytes()[0];
        if first != b' ' && first != b'-' {
            // Top-level key.
            flush(&section, &mut item, &mut q);
            let Some((k, v)) = line.split_once(':') else {
                section.clear();
                continue;
            };
            let v = v.trim();
            section = if v.is_empty() {
                k.to_string()
            } else {
                String::new()
            };
            item_indent = None;
            let s = scalar(v);
            match k {
                "AudioFile" => q.audio = s,
                "BackgroundFile" => q.background = s,
                "SongPreviewTime" => q.preview = num(&s),
                "MapId" => q.map_id = num(&s) as i64,
                "MapSetId" => q.set_id = num(&s) as i64,
                "Mode" => mode = s,
                "Title" => q.title = s,
                "Artist" => q.artist = s,
                "Source" => q.source = s,
                "Tags" => q.tags = s,
                "Creator" => q.creator = s,
                "DifficultyName" => q.difficulty = s,
                "BPMDoesNotAffectScrollVelocity" => {
                    q.bpm_affects_sv = !s.eq_ignore_ascii_case("true")
                }
                "InitialScrollVelocity" => {
                    q.initial_sv = num(&s);
                    has_initial = true;
                }
                "TimingGroups" => q.timing_groups = true,
                _ => {}
            }
            continue;
        }
        if !matches!(
            section.as_str(),
            "TimingPoints" | "SliderVelocities" | "HitObjects"
        ) {
            continue;
        }
        // "- Key: v" starts an item; "  Key: v" continues it; deeper lines
        // (key sounds) are skipped. Older files indent the whole list.
        let indent = line.len() - line.trim_start_matches(' ').len();
        let rest = &line[indent..];
        let field = if let Some(f) = rest.strip_prefix("- ") {
            if item_indent.is_none() {
                item_indent = Some(indent);
            }
            if item_indent != Some(indent) {
                continue;
            }
            flush(&section, &mut item, &mut q);
            f
        } else if item_indent.is_some_and(|i| indent == i + 2) && !rest.starts_with('-') {
            rest
        } else {
            continue;
        };
        if let Some((k, v)) = field.split_once(':') {
            item.push((k.trim().to_string(), scalar(v)));
        }
    }
    flush(&section, &mut item, &mut q);

    q.keys = match mode.as_str() {
        "Keys1" => 1,
        "Keys2" => 2,
        "Keys3" => 3,
        "Keys4" => 4,
        "Keys5" => 5,
        "Keys6" => 6,
        "Keys7" => 7,
        "Keys8" => 8,
        "Keys9" => 9,
        "Keys10" => 10,
        _ => return None,
    };
    // Without the flag (older maps), BPM changes affect scroll speed and the
    // starting SV is 1.
    if !has_initial {
        q.initial_sv = 1.0;
    }
    if !text.contains("BPMDoesNotAffectScrollVelocity") {
        q.bpm_affects_sv = true;
    }
    q.notes.retain(|n| n.lane < q.keys);
    q.notes
        .sort_by(|a, b| a.start.total_cmp(&b.start).then(a.lane.cmp(&b.lane)));
    q.bpms.sort_by(|a, b| a.0.total_cmp(&b.0));
    q.svs.sort_by(|a, b| a.0.total_cmp(&b.0));
    (!q.notes.is_empty()).then_some(q)
}

pub fn read(path: &Path) -> Option<Qua> {
    parse(&String::from_utf8_lossy(&fs::read(path).ok()?))
}

/// The BPM covering the most of the map (Quaver's "common BPM").
fn common_bpm(q: &Qua) -> f64 {
    let end = q
        .notes
        .iter()
        .map(|n| n.end.unwrap_or(n.start))
        .fold(0.0, f64::max);
    let mut spent: Vec<(f64, f64)> = Vec::new();
    for (i, &(t, bpm)) in q.bpms.iter().enumerate() {
        let until = q.bpms.get(i + 1).map_or(end, |b| b.0).max(t);
        match spent.iter_mut().find(|s| (s.0 - bpm).abs() < 1e-6) {
            Some(s) => s.1 += until - t,
            None => spent.push((bpm, until - t)),
        }
    }
    spent
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0.0, |s| s.0)
}

/// Scroll speed over time: (time, multiplier) from each change on.
pub fn scroll(q: &Qua) -> Vec<(f64, f64)> {
    let base = common_bpm(q);
    let mut times: Vec<f64> = q.svs.iter().map(|s| s.0).collect();
    if q.bpm_affects_sv {
        times.extend(q.bpms.iter().map(|b| b.0));
    }
    times.sort_by(f64::total_cmp);
    times.dedup();
    let sv_at = |t: f64| {
        let i = q.svs.partition_point(|s| s.0 <= t);
        if i == 0 {
            q.initial_sv
        } else {
            q.svs[i - 1].1
        }
    };
    let bpm_at = |t: f64| {
        let i = q.bpms.partition_point(|b| b.0 <= t);
        q.bpms.get(i.saturating_sub(1)).map_or(base, |b| b.1)
    };
    let mult = |t: f64| {
        let f = if q.bpm_affects_sv && base > 0.0 {
            bpm_at(t) / base
        } else {
            1.0
        };
        sv_at(t) * f
    };
    let first = times.first().copied().unwrap_or(0.0).min(-10_000.0);
    let mut out = vec![(first, mult(first))];
    for t in times {
        let m = mult(t);
        if out.last().is_some_and(|l| l.1 != m) {
            out.push((t, m));
        }
    }
    out
}

/// The chart as an osu!mania file (AudioFilename is an absolute path).
pub fn to_osu(q: &Qua, qua_path: &Path) -> String {
    use std::fmt::Write;
    let one = |s: &str| s.replace(['\r', '\n'], " ");
    let dir = qua_path.parent().map(Path::to_path_buf).unwrap_or_default();
    let audio: PathBuf = dir.join(&q.audio);
    let mut o = String::with_capacity(48 * q.notes.len() + 2048);
    let _ = writeln!(o, "osu file format v14\n\n[General]");
    if !q.audio.is_empty() {
        let _ = writeln!(o, "AudioFilename: {}", audio.display());
    }
    let _ = writeln!(
        o,
        "AudioLeadIn: 0\nPreviewTime: {}\nMode: 3\n\n[Metadata]",
        if q.preview > 0.0 {
            q.preview.round() as i64
        } else {
            -1
        }
    );
    let _ = writeln!(
        o,
        "Title:{t}\nTitleUnicode:{t}\nArtist:{a}\nArtistUnicode:{a}\nCreator:{}\nVersion:{}\nSource:{}\nTags:{OSU_TAG} quaver-{} quaver-set-{} {}",
        one(&q.creator),
        one(&q.difficulty),
        one(&q.source),
        q.map_id,
        q.set_id,
        one(&q.tags),
        t = one(&q.title),
        a = one(&q.artist),
    );
    let _ = writeln!(
        o,
        "BeatmapID:0\nBeatmapSetID:-1\n\n[Difficulty]\nHPDrainRate:8\nCircleSize:{}\nOverallDifficulty:8\nApproachRate:5\nSliderMultiplier:1\nSliderTickRate:1\n",
        q.keys
    );
    if !q.background.is_empty() {
        let _ = writeln!(
            o,
            "[Events]\n0,0,\"{}\",0,0\n",
            dir.join(&q.background).display()
        );
    }
    let _ = writeln!(o, "[TimingPoints]");
    for &(t, bpm) in &q.bpms {
        let _ = writeln!(o, "{},{},4,1,0,100,1,0", t, 60_000.0 / bpm);
    }
    let _ = writeln!(o, "\n[JosuScroll]");
    for (t, m) in scroll(q) {
        let _ = writeln!(o, "{t},{m}");
    }
    let _ = writeln!(o, "\n[HitObjects]");
    for n in &q.notes {
        let x = ((n.lane as f64 + 0.5) * 512.0 / q.keys as f64).floor() as i64;
        match n.end {
            Some(e) => {
                let _ = writeln!(
                    o,
                    "{x},192,{},128,0,{}:0:0:0:0:",
                    n.start.round(),
                    e.round()
                );
            }
            None => {
                let _ = writeln!(o, "{x},192,{},1,0,0:0:0:0:", n.start.round());
            }
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "AudioFile: audio.mp3
BackgroundFile: 'bg ''1''.jpg'
MapId: 5
MapSetId: 2
Mode: Keys4
Title: \"Song: \\\"x\\\"\"
Artist: A
Creator: C
DifficultyName: Hard
BPMDoesNotAffectScrollVelocity: true
InitialScrollVelocity: 2
EditorLayers: []
TimingPoints:
- Bpm: 120
- StartTime: 1000
  Bpm: 240
SliderVelocities:
- StartTime: 500
- StartTime: 1500
  Multiplier: 0.5
HitObjects:
- Lane: 1
  KeySounds: []
- StartTime: 250
  Lane: 4
  EndTime: 750
  KeySounds:
  - Sample: 1
    Volume: 100
- StartTime: 1000
  Lane: 2
";

    #[test]
    fn reads_qua_with_defaults_left_out() {
        let q = parse(SAMPLE).unwrap();
        assert_eq!(q.keys, 4);
        assert_eq!(q.title, "Song: \"x\"");
        assert_eq!(q.background, "bg '1'.jpg");
        assert_eq!(q.bpms, vec![(0.0, 120.0), (1000.0, 240.0)]);
        assert_eq!(q.svs, vec![(500.0, 0.0), (1500.0, 0.5)]);
        assert_eq!(q.notes.len(), 3);
        assert_eq!((q.notes[0].lane, q.notes[0].start), (0, 0.0));
        assert_eq!(q.notes[1].end, Some(750.0));
        assert!(!q.bpm_affects_sv);
        // BPM doesn't affect speed: 2x, stop at 500, half speed at 1500.
        let s = scroll(&q);
        assert_eq!(s[0].1, 2.0);
        assert_eq!(&s[1..], &[(500.0, 0.0), (1500.0, 0.5)]);
    }

    #[test]
    fn reads_indented_lists() {
        let text = "Mode: Keys4
TimingPoints:
  - StartTime: 40
    Bpm: 128
HitObjects:
  - StartTime: 40
    Lane: 2
    EndTime: 274
    KeySounds:
    - Sample: 1
  - Lane: 3
";
        let q = parse(text).unwrap();
        assert_eq!(q.bpms, vec![(40.0, 128.0)]);
        assert_eq!(q.notes.len(), 2);
        assert_eq!((q.notes[0].lane, q.notes[0].start), (2, 0.0));
        assert_eq!((q.notes[1].lane, q.notes[1].end), (1, Some(274.0)));
    }

    #[test]
    fn older_maps_scale_sv_by_bpm() {
        let text = SAMPLE
            .replace("BPMDoesNotAffectScrollVelocity: true\n", "")
            .replace("InitialScrollVelocity: 2\n", "");
        let q = parse(&text).unwrap();
        assert!(q.bpm_affects_sv);
        // Common BPM: 120 covers 0-1000, 240 covers 1000-1000 (map ends at 1000).
        let s = scroll(&q);
        assert_eq!(s[0].1, 1.0);
        assert!(s.contains(&(500.0, 0.0)));
        assert!(s.contains(&(1500.0, 1.0))); // 0.5 x 240/120
    }
}
