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
    /// Share of the notes (0-1) that scroll more than 10 % faster or slower
    /// than the map's main speed (BPM changes x SV, as osu!mania scrolls).
    /// None in scan caches from before it was measured.
    #[serde(default)]
    pub sv: Option<f32>,
}

impl MapInfo {
    pub fn is_mania(&self) -> bool {
        self.mode == 3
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
    };
    // time, beat length, uninherited
    let mut points: Vec<(f64, f64, bool)> = Vec::new();
    let mut josu_scroll: Vec<(f64, f64)> = Vec::new();
    let mut times: Vec<f64> = Vec::new();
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
    }
    info
}

/// Share of the notes at `times` whose scroll speed is more than 10 % off
/// the map's main speed. Speed = BPM / main BPM x SV, like osu!mania
/// (`[JosuScroll]`, a converted Quaver chart's exact speeds, wins if given).
fn sv_share(points: &mut [(f64, f64, bool)], josu: &[(f64, f64)], times: &mut [f64]) -> f32 {
    if times.is_empty() {
        return 0.0;
    }
    times.sort_by(f64::total_cmp);
    let (first, last) = (times[0], times[times.len() - 1]);
    // (start, speed) segments, in time order.
    let mut segs: Vec<(f64, f64)> = Vec::new();
    if !josu.is_empty() {
        segs = josu.to_vec();
        segs.sort_by(|a, b| a.0.total_cmp(&b.0));
    } else {
        // Uninherited points first when two share a time.
        points.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.2.cmp(&a.2)));
        let Some(&(_, b0, _)) = points.iter().find(|p| p.2 && p.1 > 0.0) else {
            return 0.0;
        };
        // Main BPM: the one covering the most of the notes' time span.
        let mut spans: Vec<(f64, f64)> = Vec::new(); // (bpm, ms)
        let reds: Vec<(f64, f64)> = points
            .iter()
            .filter(|p| p.2 && p.1 > 0.0)
            .map(|p| (p.0, 60_000.0 / p.1))
            .collect();
        for (i, &(t, bpm)) in reds.iter().enumerate() {
            let end = reds.get(i + 1).map_or(last, |n| n.0).min(last);
            let start = if i == 0 { first } else { t.max(first) };
            if end > start {
                match spans.iter_mut().find(|s| (s.0 - bpm).abs() < 1e-6) {
                    Some(s) => s.1 += end - start,
                    None => spans.push((bpm, end - start)),
                }
            }
        }
        let main = spans
            .iter()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map_or(60_000.0 / b0, |s| s.0);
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
            segs.push((t, bpm / main * sv));
        }
    }
    let speed_at = |t: f64| -> f64 {
        let i = segs.partition_point(|s| s.0 <= t);
        if i == 0 {
            segs.first().map_or(1.0, |s| s.1)
        } else {
            segs[i - 1].1
        }
    };
    let off = times
        .iter()
        .filter(|&&t| (speed_at(t) - 1.0).abs() > 0.10)
        .count();
    off as f32 / times.len() as f32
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
    fn sv_share_counts_speed_changes() {
        // Constant: none.
        assert_eq!(sv_map("0,500,4,1,0,100,1,0\n"), 0.0);
        // SV 0.5x from the middle (notes at 6000+): half the notes.
        assert_eq!(
            sv_map("0,500,4,1,0,100,1,0\n5900,-200,4,1,0,100,0,0\n"),
            0.5
        );
        // A BPM change for the last 5 notes: they scroll 2x, a quarter.
        assert_eq!(
            sv_map("0,500,4,1,0,100,1,0\n8400,250,4,1,0,100,1,0\n"),
            0.25
        );
        // Small changes (5 % SV, a few BPM) are ignored.
        assert_eq!(
            sv_map("0,500,4,1,0,100,1,0\n5900,-95.2,4,1,0,100,0,0\n"),
            0.0
        );
        assert_eq!(sv_map("0,500,4,1,0,100,1,0\n5900,480,4,1,0,100,1,0\n"), 0.0);
    }
}
