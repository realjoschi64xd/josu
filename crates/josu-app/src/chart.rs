//! A playable osu!mania chart: notes per column plus the audio file.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Note {
    pub col: usize,
    /// Start time in ms (song time).
    pub start: f64,
    /// End time for long notes.
    pub end: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Chart {
    pub path: PathBuf,
    #[allow(dead_code)]
    pub keys: usize,
    pub od: f64,
    pub audio_filename: String,
    pub notes: Vec<Note>,
    pub artist: String,
    pub title: String,
    pub version: String,
    /// Scroll curve from BPM changes and SV, sorted by time. Empty = constant.
    pub scroll: Vec<Seg>,
    pub creator: String,
    pub hp: f64,
    pub beatmap_id: i64,
    pub set_id: i64,
    /// Background image file name from [Events] (empty if none).
    pub background: String,
    /// (min, max, main) BPM; main is the one covering the most time.
    pub bpm: (f64, f64, f64),
    /// Etterna-only objects (mines, fakes, lifts) from `[JosuSpecial]`.
    /// Used only with "Allow special" on.
    pub specials: Vec<josu_core::sm::Special>,
}

/// From `time` on, notes move at `mult` times the base speed; `pos` is the
/// scroll position (in ms at 1x) reached at `time`.
#[derive(Clone, Copy, Debug)]
pub struct Seg {
    pub time: f64,
    pub pos: f64,
    pub mult: f64,
}

/// osu!mania scroll speed over time: (BPM / main BPM) x SV, where SV comes
/// from inherited (green) lines and resets at every red line. The main BPM is
/// the one the map spends the most time in.
/// (min, max, main) BPM from the red lines; main covers the most time.
fn bpm_range(points: &[(f64, f64, bool)], end: f64) -> (f64, f64, f64) {
    let mut reds: Vec<(f64, f64)> = points
        .iter()
        .filter(|p| p.2 && p.1 > 0.0)
        .map(|p| (p.0, p.1))
        .collect();
    reds.sort_by(|a, b| a.0.total_cmp(&b.0));
    if reds.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut spent: Vec<(f64, f64)> = Vec::new();
    for (i, &(t, len)) in reds.iter().enumerate() {
        let until = reds.get(i + 1).map_or(end, |r| r.0).max(t);
        match spent.iter_mut().find(|s| (s.0 - len).abs() < 1e-3) {
            Some(s) => s.1 += until - t,
            None => spent.push((len, until - t)),
        }
    }
    let main = spent
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(reds[0].1, |s| s.0);
    let bpm = |len: f64| 60000.0 / len;
    let min = reds.iter().map(|r| bpm(r.1)).fold(f64::INFINITY, f64::min);
    let max = reds.iter().map(|r| bpm(r.1)).fold(0.0, f64::max);
    (min, max, bpm(main))
}

fn scroll_curve(points: &mut [(f64, f64, bool)], end: f64) -> Vec<Seg> {
    // Red lines before green lines at the same time, so the green one wins.
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.2.cmp(&a.2)));
    let reds: Vec<(f64, f64)> = points
        .iter()
        .filter(|p| p.2 && p.1 > 0.0)
        .map(|p| (p.0, p.1))
        .collect();
    if reds.is_empty() {
        return Vec::new();
    }
    let mut spent: Vec<(f64, f64)> = Vec::new(); // (beat length, ms spent)
    for (i, &(t, len)) in reds.iter().enumerate() {
        let until = reds.get(i + 1).map_or(end, |r| r.0).max(t);
        match spent.iter_mut().find(|s| (s.0 - len).abs() < 1e-3) {
            Some(s) => s.1 += until - t,
            None => spent.push((len, until - t)),
        }
    }
    let base = spent
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(reds[0].1, |s| s.0);

    let mut segs: Vec<Seg> = Vec::new();
    let mut beat = reds[0].1;
    let mut sv: f64;
    for &(t, len, red) in points.iter() {
        if red {
            if len <= 0.0 {
                continue;
            }
            beat = len;
            sv = 1.0;
        } else if len < 0.0 {
            sv = (-100.0 / len).clamp(0.01, 10.0);
        } else {
            continue;
        }
        let mult = (base / beat * sv).clamp(0.0, 1e6);
        let pos = segs.last().map_or(0.0, |s| s.pos + (t - s.time) * s.mult);
        match segs.last_mut() {
            Some(s) if s.time == t => s.mult = mult,
            _ => segs.push(Seg { time: t, pos, mult }),
        }
    }
    segs
}

impl Chart {
    /// Share of the notes that are long notes (0-1).
    pub fn ln_share(&self) -> f64 {
        let n = self.notes.len().max(1) as f64;
        self.notes.iter().filter(|x| x.end.is_some()).count() as f64 / n
    }

    /// The chart sped up to `rate` (1.2 = 20 % faster): every time divided by
    /// the rate, so it plays at that speed in real milliseconds. Done on the
    /// loaded chart, not the text, so nothing is rounded: SV that lands
    /// exactly on a note (teleports, stops) stays exactly on it.
    pub fn load_rate(path: &Path, rate: f64) -> Result<Chart, String> {
        let mut c = Chart::load_1x(path)?;
        if (rate - 1.0).abs() > 1e-9 && rate > 0.0 {
            for n in &mut c.notes {
                n.start /= rate;
                n.end = n.end.map(|e| e / rate);
            }
            for x in &mut c.specials {
                x.time /= rate;
                x.end = x.end.map(|e| e / rate);
            }
            for g in &mut c.scroll {
                g.time /= rate;
                g.pos /= rate;
            }
            c.bpm = (c.bpm.0 * rate, c.bpm.1 * rate, c.bpm.2 * rate);
        }
        Ok(c)
    }

    fn load_1x(path: &Path) -> Result<Chart, String> {
        let bytes =
            std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_start_matches('\u{feff}');
        let mut section = "";
        let (mut keys, mut od, mut mode) = (0usize, 5.0f64, 0u32);
        let (mut audio, mut artist, mut title, mut version) =
            (String::new(), String::new(), String::new(), String::new());
        let mut notes = Vec::new();
        let mut timing: Vec<(f64, f64, bool)> = Vec::new();
        let mut etterna = false;
        // Exact scroll speeds from a converted Quaver chart: (time, multiplier).
        let mut josu_scroll: Vec<(f64, f64)> = Vec::new();
        let mut specials: Vec<josu_core::sm::Special> = Vec::new();
        let (mut creator, mut hp, mut beatmap_id, mut set_id, mut background) =
            (String::new(), 5.0f64, 0i64, -1i64, String::new());
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with("//") {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = match line {
                    "[General]" => "general",
                    "[Metadata]" => "meta",
                    "[Difficulty]" => "diff",
                    "[HitObjects]" => "hits",
                    "[TimingPoints]" => "timing",
                    "[Events]" => "events",
                    "[JosuScroll]" => "josuscroll",
                    "[JosuSpecial]" => "josuspecial",
                    _ => "",
                };
                continue;
            }
            if section == "timing" {
                // time,beatLength,meter,sampleSet,sampleIndex,volume,uninherited,effects
                let p: Vec<&str> = line.split(',').map(str::trim).collect();
                if let (Some(Ok(t)), Some(Ok(len))) = (
                    p.first().map(|s| s.parse::<f64>()),
                    p.get(1).map(|s| s.parse::<f64>()),
                ) {
                    if t.is_finite() && len.is_finite() {
                        let red = p.get(6).map_or(len > 0.0, |u| *u == "1");
                        timing.push((t, len, red));
                    }
                }
                continue;
            }
            if section == "josuspecial" {
                // kind,column,time[,end]
                use josu_core::sm::{Special, SpecialKind};
                let p: Vec<&str> = line.split(',').map(str::trim).collect();
                let kind = match p[0] {
                    "mine" => Some(SpecialKind::Mine),
                    "fake" => Some(SpecialKind::Fake),
                    "lift" => Some(SpecialKind::Lift),
                    "roll" => Some(SpecialKind::Roll),
                    _ => None,
                };
                let num = |i: usize| p.get(i).and_then(|v| v.parse::<f64>().ok());
                if let (Some(kind), Some(col), Some(time)) = (kind, num(1), num(2)) {
                    if col >= 0.0 && time.is_finite() {
                        specials.push(Special {
                            kind,
                            col: col as usize,
                            time,
                            end: num(3).filter(|e| *e > time),
                        });
                    }
                }
                continue;
            }
            if section == "josuscroll" {
                if let Some((t, m)) = line.split_once(',') {
                    if let (Ok(t), Ok(m)) = (t.trim().parse::<f64>(), m.trim().parse::<f64>()) {
                        if t.is_finite() && m.is_finite() {
                            josu_scroll.push((t, m));
                        }
                    }
                }
                continue;
            }
            if section == "events" {
                // Background: 0,0,"file.jpg",x,y
                let p: Vec<&str> = line.splitn(4, ',').collect();
                if background.is_empty() && p.len() >= 3 && p[0].trim() == "0" {
                    background = p[2].trim().trim_matches('"').to_string();
                }
                continue;
            }
            if section == "hits" {
                let p: Vec<&str> = line.split(',').collect();
                if p.len() < 4 || keys == 0 {
                    continue;
                }
                let (Ok(x), Ok(t), Ok(ty)) = (
                    p[0].trim().parse::<f64>(),
                    p[2].trim().parse::<f64>(),
                    p[3].trim().parse::<u32>(),
                ) else {
                    continue;
                };
                if !t.is_finite() || !x.is_finite() {
                    continue; // e.g. "NaN" times from broken editors
                }
                let col =
                    ((x * keys as f64 / 512.0).floor() as i64).clamp(0, keys as i64 - 1) as usize;
                let end = if ty & 128 != 0 {
                    p.get(5)
                        .and_then(|e| e.split(':').next())
                        .and_then(|e| e.trim().parse::<f64>().ok())
                        .filter(|e| e.is_finite() && *e > t)
                } else {
                    None
                };
                notes.push(Note { col, start: t, end });
                continue;
            }
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            match (section, k) {
                ("general", "AudioFilename") => audio = v.to_string(),
                ("general", "Mode") => mode = v.parse().unwrap_or(0),
                ("meta", "Artist") => artist = v.to_string(),
                ("meta", "Title") => title = v.to_string(),
                ("meta", "Version") => version = v.to_string(),
                ("meta", "Creator") => creator = v.to_string(),
                ("meta", "BeatmapID") => beatmap_id = v.parse().unwrap_or(0),
                ("meta", "BeatmapSetID") => set_id = v.parse().unwrap_or(-1),
                ("diff", "HPDrainRate") => hp = v.parse().unwrap_or(5.0),
                ("meta", "Tags") => {
                    etterna = v.split_whitespace().any(|t| t == josu_core::sm::OSU_TAG)
                }
                ("diff", "CircleSize") => {
                    keys = v.parse::<f64>().map(|c| c.round() as usize).unwrap_or(0)
                }
                ("diff", "OverallDifficulty") => od = v.parse().unwrap_or(5.0),
                _ => {}
            }
        }
        if mode != 3 {
            return Err("not an osu!mania map".into());
        }
        if keys != 4 {
            return Err(format!("{keys}K map: the player only supports 4K for now"));
        }
        if notes.is_empty() {
            return Err("the map has no notes".into());
        }
        notes.sort_by(|a, b| a.start.total_cmp(&b.start).then(a.col.cmp(&b.col)));
        // Two notes on the same column at the same time can't both be hit.
        notes.dedup_by(|b, a| a.col == b.col && (a.start - b.start).abs() < 1.0);
        let end = notes
            .iter()
            .map(|n| n.end.unwrap_or(n.start))
            .fold(0.0, f64::max);
        // Etterna is played at a constant speed (CMod), so its BPM changes
        // don't change scroll speed here either.
        let bpm = bpm_range(&timing, end);

        let scroll = if !josu_scroll.is_empty() {
            josu_scroll.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut segs: Vec<Seg> = Vec::new();
            for (t, mult) in josu_scroll {
                let pos = segs.last().map_or(0.0, |s| s.pos + (t - s.time) * s.mult);
                segs.push(Seg { time: t, pos, mult });
            }
            segs
        } else if etterna {
            Vec::new()
        } else {
            scroll_curve(&mut timing, end)
        };
        Ok(Chart {
            scroll,
            creator,
            hp,
            beatmap_id,
            set_id,
            background,
            bpm,
            specials,
            path: path.to_path_buf(),
            keys,
            od,
            audio_filename: audio,
            notes,
            artist,
            title,
            version,
        })
    }

    /// The audio file next to the chart, if it exists. (osu! stable keeps it in
    /// the song folder; lazer stores it under a hash, so this fails there.)
    pub fn audio_path(&self) -> Option<PathBuf> {
        if self.audio_filename.is_empty() {
            return None;
        }
        let p = self.path.parent()?.join(&self.audio_filename);
        p.is_file().then_some(p)
    }

    /// Scroll position at song time `t` (ms at 1x speed). Before the first
    /// timing point the first point's speed applies.
    pub fn pos(&self, t: f64) -> f64 {
        let Some(first) = self.scroll.first() else {
            return t;
        };
        let i = self.scroll.partition_point(|s| s.time <= t);
        let s = if i == 0 { first } else { &self.scroll[i - 1] };
        s.pos + (t - s.time) * s.mult
    }

    /// Notes never move back up (no negative scroll speed).
    pub fn monotonic(&self) -> bool {
        self.scroll.iter().all(|s| s.mult >= 0.0)
    }

    /// Time of the last thing that happens in the chart.
    pub fn last_time(&self) -> f64 {
        self.notes
            .iter()
            .map(|n| n.end.unwrap_or(n.start))
            .fold(0.0, f64::max)
    }
}

/// The audio file another copy of the same song points to (reads only the
/// part before [HitObjects]).
pub fn audio_of(path: &Path) -> Option<PathBuf> {
    let text = String::from_utf8_lossy(&std::fs::read(path).ok()?).to_string();
    let name = text
        .lines()
        .take_while(|l| !l.trim().starts_with("[HitObjects]"))
        .find_map(|l| {
            l.trim()
                .strip_prefix("AudioFilename:")
                .map(|v| v.trim().to_string())
        })?;
    let p = path.parent()?.join(name);
    p.is_file().then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chart(scroll: Vec<Seg>) -> Chart {
        Chart {
            path: PathBuf::new(),
            keys: 4,
            od: 8.0,
            audio_filename: String::new(),
            notes: vec![],
            artist: String::new(),
            title: String::new(),
            version: String::new(),
            scroll,
            creator: String::new(),
            hp: 5.0,
            beatmap_id: 0,
            set_id: -1,
            background: String::new(),
            bpm: (0.0, 0.0, 0.0),
            specials: vec![],
        }
    }

    #[test]
    fn sv_and_bpm_changes() {
        // 120 BPM from 0, 0.5x SV at 1 s, 240 BPM (SV reset) at 2 s, map ends at 3 s.
        // 120 BPM covers 2 s vs 1 s, so it's the base speed.
        let mut pts = vec![
            (0.0, 500.0, true),
            (1000.0, -200.0, false),
            (2000.0, 250.0, true),
        ];
        let c = chart(scroll_curve(&mut pts, 3000.0));
        assert_eq!(c.pos(1000.0), 1000.0);
        assert_eq!(c.pos(2000.0), 1500.0); // half speed
        assert_eq!(c.pos(3000.0), 3500.0); // double speed
        assert_eq!(c.pos(-500.0), -500.0); // lead-in uses the first speed
    }

    #[test]
    fn green_line_on_red_line_wins() {
        let mut pts = vec![(0.0, -50.0, false), (0.0, 500.0, true)];
        let c = chart(scroll_curve(&mut pts, 1000.0));
        assert_eq!(c.pos(1000.0), 2000.0);
    }

    /// JOSU_TEST_DIR=folder of converted charts: at 0.8x every chart must
    /// scroll the same as at 1x, just stretched in time.
    #[test]
    fn rate_keeps_scroll_shape() {
        let Ok(dir) = std::env::var("JOSU_TEST_DIR") else {
            return;
        };
        let mut worst: Vec<(f64, String)> = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let (Ok(a), Ok(b)) = (Chart::load_rate(&p, 1.0), Chart::load_rate(&p, 0.8)) else {
                continue;
            };
            if a.scroll.len() < 3 {
                continue;
            }
            let mut err: f64 = 0.0;
            assert_eq!(a.notes.len(), b.notes.len());
            for (na, nb) in a.notes.iter().zip(&b.notes) {
                // Each note at 0.8x sits where it did at 1x, stretched by 1/0.8.
                err = err.max((a.pos(na.start) / 0.8 - b.pos(nb.start)).abs());
            }
            worst.push((err, format!("{} ({} segs)", p.display(), a.scroll.len())));
        }
        worst.sort_by(|x, y| y.0.total_cmp(&x.0));
        for w in worst.iter().take(3) {
            eprintln!("{:10.3} ms  {}", w.0, w.1);
        }
        assert!(worst.first().is_none_or(|w| w.0 < 0.01), "{worst:?}");
    }
}
