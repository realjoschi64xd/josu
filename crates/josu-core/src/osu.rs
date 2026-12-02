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
    };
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
    info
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
}
