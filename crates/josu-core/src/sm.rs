//! StepMania / Etterna simfiles (`.sm`, `.ssc`).
//!
//! Each chart is converted to an osu!mania `.osu` text so the rest of josu
//! (dan estimate, MSD, osu! stars, the player) can use it unchanged.
//!
//! Timing follows StepMania: beat 0 is at `-#OFFSET` seconds; a stop pauses
//! after the notes on its beat, a delay before them; beats inside a warp take
//! no time and their notes are skipped, as are notes inside fakes.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default)]
pub struct Timing {
    pub offset: f64,
    /// (beat, bpm), sorted.
    pub bpms: Vec<(f64, f64)>,
    /// (beat, seconds)
    pub stops: Vec<(f64, f64)>,
    pub delays: Vec<(f64, f64)>,
    /// (beat, length in beats)
    pub warps: Vec<(f64, f64)>,
    pub fakes: Vec<(f64, f64)>,
}

#[derive(Clone, Debug)]
pub struct SmChart {
    pub steps_type: String,
    pub keys: usize,
    pub description: String,
    pub difficulty: String,
    pub meter: String,
    pub credit: String,
    /// (column, start ms, end ms for holds)
    pub notes: Vec<(usize, f64, Option<f64>)>,
    /// BPM changes as (ms, bpm), for the .osu timing points.
    pub bpm_times: Vec<(f64, f64)>,
    /// Etterna-only objects, which don't count toward difficulty.
    pub specials: Vec<Special>,
}

/// Kinds of [`Special`] objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialKind {
    /// Don't press: hitting it costs points.
    Mine,
    /// Shown but never judged (`F`, or a note inside a fake / warp section).
    Fake,
    /// Judged on release instead of press. It is also a normal tap in the
    /// converted notes, so ratings treat it as one.
    Lift,
    /// A roll: a long note you keep tapping instead of holding. It is also a
    /// normal long note in the converted notes, so ratings treat it as one.
    Roll,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Special {
    pub kind: SpecialKind,
    pub col: usize,
    pub time: f64,
    /// End of a fake hold.
    pub end: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Simfile {
    pub title: String,
    pub subtitle: String,
    pub artist: String,
    pub title_translit: String,
    pub artist_translit: String,
    pub credit: String,
    pub music: String,
    pub charts: Vec<SmChart>,
}

/// Key count of a StepMania steps type (None = not a keyed mode josu handles).
pub fn keys_of(steps_type: &str) -> Option<usize> {
    Some(match steps_type.trim().to_ascii_lowercase().as_str() {
        "dance-single" => 4,
        "pump-single" => 5,
        "dance-solo" => 6,
        "kb7-single" => 7,
        "dance-double" => 8,
        "pump-double" => 10,
        _ => return None,
    })
}

/// `#TAG:value;` pairs in file order, comments removed.
fn tags(text: &str) -> Vec<(String, String)> {
    let clean: String = text
        .lines()
        .map(|l| match l.find("//") {
            Some(i) => &l[..i],
            None => l,
        })
        .collect::<Vec<_>>()
        .join("\n");
    let mut out = Vec::new();
    let mut rest = clean.as_str();
    while let Some(i) = rest.find('#') {
        rest = &rest[i + 1..];
        let Some(colon) = rest.find(':') else { break };
        // A '#' inside a value (e.g. a title) has no ':' before the next ';'.
        let semi = rest.find(';').unwrap_or(rest.len());
        if colon > semi {
            rest = &rest[semi.min(rest.len())..];
            continue;
        }
        let name = rest[..colon].trim().to_ascii_uppercase();
        // The value ends at ';', or at the next tag if a ';' is missing.
        let after = &rest[colon + 1..];
        let end = match (after.find(';'), after.find("\n#")) {
            (Some(s), Some(h)) => s.min(h),
            (Some(s), None) => s,
            (None, Some(h)) => h,
            (None, None) => after.len(),
        };
        out.push((name, after[..end].to_string()));
        rest = &after[end..];
    }
    out
}

fn pairs(v: &str) -> Vec<(f64, f64)> {
    let mut p: Vec<(f64, f64)> = v
        .split(',')
        .filter_map(|kv| {
            let (a, b) = kv.split_once('=')?;
            let (a, b) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
            (a.is_finite() && b.is_finite()).then_some((a, b))
        })
        .collect();
    p.sort_by(|a, b| a.0.total_cmp(&b.0));
    p
}

fn set_timing(t: &mut Timing, name: &str, v: &str) -> bool {
    match name {
        "OFFSET" => t.offset = v.trim().parse().unwrap_or(0.0),
        "BPMS" => t.bpms = pairs(v),
        "STOPS" | "FREEZES" => t.stops = pairs(v),
        "DELAYS" => t.delays = pairs(v),
        "WARPS" => t.warps = pairs(v),
        "FAKES" => t.fakes = pairs(v),
        _ => return false,
    }
    true
}

impl Timing {
    /// Seconds from beat 0 to `beat`, counting BPMs only (no stops or warps).
    fn raw(&self, beat: f64) -> f64 {
        let first = self.bpms.first().map_or(120.0, |b| b.1);
        if beat <= 0.0 {
            return if first > 0.0 {
                beat * 60.0 / first
            } else {
                0.0
            };
        }
        let mut t = 0.0;
        for (i, &(b, bpm)) in self.bpms.iter().enumerate() {
            // Segment i runs from its beat (the first one from beat 0) to the next change.
            let from = if i == 0 { 0.0 } else { b.max(0.0) };
            let to = self
                .bpms
                .get(i + 1)
                .map_or(f64::INFINITY, |n| n.0)
                .min(beat);
            if bpm > 0.0 && to > from {
                t += (to - from) * 60.0 / bpm;
            }
        }
        t
    }

    fn in_ranges(r: &[(f64, f64)], beat: f64) -> bool {
        r.iter().any(|&(b, len)| beat >= b && beat < b + len)
    }

    /// Whether a note on this beat is skipped (inside a warp or fake section,
    /// or a negative-BPM section).
    pub fn skipped(&self, beat: f64) -> bool {
        if Self::in_ranges(&self.warps, beat) || Self::in_ranges(&self.fakes, beat) {
            return true;
        }
        let bpm = self
            .bpms
            .iter()
            .take_while(|b| b.0 <= beat)
            .last()
            .map_or(1.0, |b| b.1);
        bpm <= 0.0
    }

    /// Song time in ms of a note on `beat`.
    pub fn ms(&self, beat: f64) -> f64 {
        let mut t = self.raw(beat);
        for &(b, len) in &self.warps {
            if beat > b {
                t -= self.raw(beat.min(b + len)) - self.raw(b);
            }
        }
        t += self
            .stops
            .iter()
            .filter(|s| s.0 < beat)
            .map(|s| s.1)
            .sum::<f64>();
        t += self
            .delays
            .iter()
            .filter(|s| s.0 <= beat)
            .map(|s| s.1)
            .sum::<f64>();
        (t - self.offset) * 1000.0
    }
}

type Notes = Vec<(usize, f64, Option<f64>)>;

fn parse_notes(data: &str, keys: usize, timing: &Timing) -> (Notes, Vec<Special>) {
    let mut notes = Vec::new();
    let mut specials = Vec::new();
    let special = |kind, col, time, end| Special {
        kind,
        col,
        time,
        end,
    };
    // Open holds: (start, inside a fake section).
    let mut open: Vec<Option<(f64, bool)>> = vec![None; keys];
    let mut roll = vec![false; keys];
    for (m, measure) in data.split(',').enumerate() {
        let rows: Vec<&str> = measure
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let n = rows.len();
        for (r, row) in rows.iter().enumerate() {
            let beat = m as f64 * 4.0 + 4.0 * r as f64 / n as f64;
            let skip = timing.skipped(beat);
            let t = timing.ms(beat);
            for (c, ch) in row.chars().take(keys).enumerate() {
                match ch {
                    '1' | 'L' if !skip => {
                        notes.push((c, t, None));
                        if ch == 'L' {
                            specials.push(special(SpecialKind::Lift, c, t, None));
                        }
                    }
                    '1' | 'L' | 'F' => specials.push(special(SpecialKind::Fake, c, t, None)),
                    'M' if !skip => specials.push(special(SpecialKind::Mine, c, t, None)),
                    '2' | '4' => {
                        open[c] = Some((t, skip));
                        roll[c] = ch == '4';
                    }
                    '3' => match open[c].take() {
                        Some((s, false)) => {
                            notes.push((c, s, (t > s).then_some(t)));
                            if roll[c] && t > s {
                                specials.push(special(SpecialKind::Roll, c, s, Some(t)));
                            }
                        }
                        Some((s, true)) => {
                            specials.push(special(SpecialKind::Fake, c, s, (t > s).then_some(t)))
                        }
                        None => {}
                    },
                    _ => {}
                }
            }
        }
    }
    // Holds without a tail count as taps.
    for (c, s) in open.into_iter().enumerate() {
        match s {
            Some((s, false)) => notes.push((c, s, None)),
            Some((s, true)) => specials.push(special(SpecialKind::Fake, c, s, None)),
            None => {}
        }
    }
    notes.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    specials.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.col.cmp(&b.col)));
    (notes, specials)
}

fn chart(
    steps_type: &str,
    description: &str,
    difficulty: &str,
    meter: &str,
    credit: &str,
    data: &str,
    timing: &Timing,
) -> Option<SmChart> {
    let keys = keys_of(steps_type)?;
    let mut timing = timing.clone();
    if timing.bpms.is_empty() {
        timing.bpms.push((0.0, 120.0));
    }
    let (notes, specials) = parse_notes(data, keys, &timing);
    if notes.is_empty() {
        return None;
    }
    let bpm_times = timing
        .bpms
        .iter()
        .filter(|b| b.1 > 0.0)
        .map(|&(b, bpm)| (timing.ms(b.max(0.0)), bpm))
        .collect();
    Some(SmChart {
        steps_type: steps_type.trim().to_string(),
        keys,
        description: description.trim().to_string(),
        difficulty: difficulty.trim().to_string(),
        meter: meter.trim().to_string(),
        credit: credit.trim().to_string(),
        notes,
        bpm_times,
        specials,
    })
}

pub fn parse(text: &str) -> Simfile {
    let mut sf = Simfile::default();
    let mut song_timing = Timing::default();
    // .ssc: one #NOTEDATA block per chart; timing tags inside override the song's.
    let mut in_chart = false;
    let mut cur: Option<(Timing, [String; 5])> = None; // steps type, description, difficulty, meter, credit
    for (name, v) in tags(text) {
        match name.as_str() {
            "NOTEDATA" => {
                in_chart = true;
                cur = Some((song_timing.clone(), Default::default()));
            }
            "NOTES" | "NOTES2" if !in_chart => {
                // .sm: type:description:difficulty:meter:radar:data
                let p: Vec<&str> = v.splitn(6, ':').collect();
                if p.len() == 6 {
                    if let Some(c) = chart(p[0], p[1], p[2], p[3], "", p[5], &song_timing) {
                        sf.charts.push(c);
                    }
                }
            }
            "NOTES" | "NOTES2" => {
                if let Some((t, f)) = cur.take() {
                    if let Some(c) = chart(&f[0], &f[1], &f[2], &f[3], &f[4], &v, &t) {
                        sf.charts.push(c);
                    }
                }
            }
            _ if in_chart => {
                if let Some((t, f)) = cur.as_mut() {
                    if !set_timing(t, &name, &v) {
                        match name.as_str() {
                            "STEPSTYPE" => f[0] = v.trim().into(),
                            "DESCRIPTION" | "CHARTNAME" => {
                                if f[1].is_empty() {
                                    f[1] = v.trim().into()
                                }
                            }
                            "DIFFICULTY" => f[2] = v.trim().into(),
                            "METER" => f[3] = v.trim().into(),
                            "CREDIT" => f[4] = v.trim().into(),
                            _ => {}
                        }
                    }
                }
            }
            _ => {
                if !set_timing(&mut song_timing, &name, &v) {
                    let v = v.trim().to_string();
                    match name.as_str() {
                        "TITLE" => sf.title = v,
                        "SUBTITLE" => sf.subtitle = v,
                        "ARTIST" => sf.artist = v,
                        "TITLETRANSLIT" => sf.title_translit = v,
                        "ARTISTTRANSLIT" => sf.artist_translit = v,
                        "CREDIT" => sf.credit = v,
                        "MUSIC" => sf.music = v,
                        _ => {}
                    }
                }
            }
        }
    }
    sf
}

pub fn read(path: &Path) -> Option<Simfile> {
    let bytes = std::fs::read(path).ok()?;
    Some(parse(&String::from_utf8_lossy(&bytes)))
}

/// Tag that marks a .osu as converted from a simfile (the player keeps a
/// constant scroll speed for these, as Etterna is played).
pub const OSU_TAG: &str = "josu-etterna";

/// Version (difficulty) name shown for a chart: "Challenge 26 · description".
pub fn version_name(c: &SmChart) -> String {
    let mut v = c.difficulty.clone();
    if !c.meter.is_empty() {
        v = format!("{v} {}", c.meter).trim().to_string();
    }
    if !c.description.is_empty() && !c.description.eq_ignore_ascii_case(&c.difficulty) {
        v = if v.is_empty() {
            c.description.clone()
        } else {
            format!("{v} · {}", c.description)
        };
    }
    v
}

/// Who made a chart: its credit, the simfile's credit, a description that
/// isn't a placeholder (a difficulty name or a number), or the
/// `Song (Mapper)` folder name Etterna packs use. Empty when none of these.
pub fn mapper(sf: &Simfile, c: &SmChart, sm_path: &Path) -> String {
    let placeholder = |s: &str| {
        let l = s.trim().to_lowercase();
        l.is_empty()
            || l.parse::<f64>().is_ok()
            || l == c.difficulty.to_lowercase()
            || [
                "beginner",
                "easy",
                "medium",
                "normal",
                "hard",
                "challenge",
                "expert",
                "edit",
                "insane",
                "novice",
                "basic",
                "difficult",
            ]
            .contains(&l.as_str())
    };
    for s in [&c.credit, &sf.credit, &c.description] {
        if !placeholder(s) {
            return s.trim().to_string();
        }
    }
    // "ANiMA (DourGent)" -> DourGent, unless the parentheses are part of the
    // title, e.g. "Danish DYNAMITE (Däne's OP)".
    let folder = sm_path
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if let (Some(open), true) = (folder.rfind('('), folder.ends_with(')')) {
        let name = folder[open + 1..folder.len() - 1].trim();
        let in_title = sf.title.to_lowercase().contains(&name.to_lowercase())
            || sf.subtitle.to_lowercase().contains(&name.to_lowercase());
        if !name.is_empty() && !in_title && !placeholder(name) {
            return name.to_string();
        }
    }
    String::new()
}

/// osu!mania text for one chart. `music` is written as an absolute path so the
/// file can live anywhere.
pub fn to_osu(sf: &Simfile, c: &SmChart, sm_path: &Path) -> String {
    use std::fmt::Write;
    let one = |s: &str| s.replace(['\r', '\n'], " ");
    let title = if sf.subtitle.is_empty() {
        sf.title.clone()
    } else {
        format!("{} {}", sf.title, sf.subtitle)
    };
    let music: PathBuf = sm_path
        .parent()
        .map(|d| d.join(&sf.music))
        .unwrap_or_default();
    let creator = mapper(sf, c, sm_path);
    let creator = &creator;
    let mut o = String::with_capacity(64 * c.notes.len() + 1024);
    let _ = writeln!(o, "osu file format v14\n\n[General]");
    if !sf.music.is_empty() {
        let _ = writeln!(o, "AudioFilename: {}", music.display());
    }
    let _ = writeln!(o, "AudioLeadIn: 0\nPreviewTime: -1\nMode: 3\n\n[Metadata]");
    let ascii_title = if sf.title_translit.is_empty() {
        &title
    } else {
        &sf.title_translit
    };
    let ascii_artist = if sf.artist_translit.is_empty() {
        &sf.artist
    } else {
        &sf.artist_translit
    };
    let _ = writeln!(
        o,
        "Title:{}\nTitleUnicode:{}\nArtist:{}\nArtistUnicode:{}",
        one(ascii_title),
        one(&title),
        one(ascii_artist),
        one(&sf.artist)
    );
    let _ = writeln!(
        o,
        "Creator:{}\nVersion:{}\nSource:Etterna\nTags:{OSU_TAG} {}",
        one(creator),
        one(&version_name(c)),
        one(&c.steps_type)
    );
    let _ = writeln!(o, "BeatmapID:0\nBeatmapSetID:-1\n\n[Difficulty]\nHPDrainRate:8\nCircleSize:{}\nOverallDifficulty:8\nApproachRate:5\nSliderMultiplier:1\nSliderTickRate:1\n\n[TimingPoints]", c.keys);
    for &(t, bpm) in &c.bpm_times {
        let _ = writeln!(o, "{},{},4,1,0,100,1,0", t.round(), 60_000.0 / bpm);
    }
    if !c.specials.is_empty() {
        // Read by josu's player when "Allow special" is on; osu! and the
        // difficulty calculators skip the unknown section.
        let _ = writeln!(o, "\n[JosuSpecial]");
        for sp in &c.specials {
            let kind = match sp.kind {
                SpecialKind::Mine => "mine",
                SpecialKind::Fake => "fake",
                SpecialKind::Lift => "lift",
                SpecialKind::Roll => "roll",
            };
            let _ = match sp.end {
                Some(e) => writeln!(o, "{kind},{},{},{}", sp.col, sp.time.round(), e.round()),
                None => writeln!(o, "{kind},{},{}", sp.col, sp.time.round()),
            };
        }
    }
    let _ = writeln!(o, "\n[HitObjects]");
    for &(col, s, e) in &c.notes {
        let x = ((col as f64 + 0.5) * 512.0 / c.keys as f64).floor() as i64;
        match e {
            Some(e) => {
                let _ = writeln!(o, "{x},192,{},128,0,{}:0:0:0:0:", s.round(), e.round());
            }
            None => {
                let _ = writeln!(o, "{x},192,{},1,0,0:0:0:0:", s.round());
            }
        }
    }
    o
}

/// Stable 64-bit FNV-1a (names converted files; must not change between builds).
pub fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    const SM: &str = "#TITLE:Song;\n#ARTIST:Someone;\n#MUSIC:audio.ogg;\n#OFFSET:0.100;\n#BPMS:0.000=120.000,4.000=240.000;\n#STOPS:2.000=0.500;\n\
//--- dance-single ---\n#NOTES:\n     dance-single:\n     Chart Author:\n     Challenge:\n     26:\n     0,0,0,0,0:\n\
1000\n0100\n0010\n0001\n,\n2000\n0000\n3000\n0000\n;\n";

    #[test]
    fn sm_timing() {
        let sf = parse(SM);
        assert_eq!(sf.title, "Song");
        assert_eq!(sf.charts.len(), 1);
        let c = &sf.charts[0];
        assert_eq!(c.keys, 4);
        let t: Vec<f64> = c.notes.iter().map(|n| n.1).collect();
        // 120 BPM = 500 ms/beat, beat 0 at -100 ms; the stop on beat 2 delays beat 3 by 500 ms.
        assert_eq!(t, vec![-100.0, 400.0, 900.0, 1900.0, 2400.0]);
        // Hold from beat 4 (240 BPM after) to beat 6: 2 beats x 250 ms.
        assert_eq!(c.notes[4], (0, 2400.0, Some(2900.0)));
        assert_eq!(version_name(c), "Challenge 26 · Chart Author");
        let osu = to_osu(&sf, c, Path::new("C:/x/song.sm"));
        assert!(osu.contains("CircleSize:4"));
        assert!(osu.contains("64,192,2400,128,0,2900:0:0:0:0:"));
    }

    #[test]
    fn ssc_per_chart_timing_and_warps() {
        let ssc = "#TITLE:S;\n#OFFSET:0;\n#BPMS:0=60;\n#NOTEDATA:;\n#STEPSTYPE:dance-single;\n#DIFFICULTY:Hard;\n#METER:10;\n#BPMS:0=120;\n#WARPS:1=1;\n#NOTES:\n1000\n0100\n0010\n0001\n;\n";
        let sf = parse(ssc);
        let c = &sf.charts[0];
        // Chart BPM 120 overrides the song's 60; the note on beat 1 is warped away
        // and beat 2 comes right after beat 1.
        let t: Vec<f64> = c.notes.iter().map(|n| n.1).collect();
        assert_eq!(t, vec![0.0, 500.0, 1000.0]);
    }

    #[test]
    fn specials_kept_apart_from_notes() {
        let ssc = "#TITLE:S;\n#OFFSET:0;\n#BPMS:0=120;\n#FAKES:3=1;\n#NOTEDATA:;\n\
#STEPSTYPE:dance-single;\n#NOTES:\nM100\n0L00\n00F0\n0001\n;\n";
        let c = &parse(ssc).charts[0];
        // The lift stays a tap for ratings; mines, fakes and the note inside
        // the fake section are not notes.
        let t: Vec<(usize, f64)> = c.notes.iter().map(|n| (n.0, n.1)).collect();
        assert_eq!(t, vec![(1, 0.0), (1, 500.0)]);
        let sp: Vec<(SpecialKind, usize, f64)> =
            c.specials.iter().map(|s| (s.kind, s.col, s.time)).collect();
        assert_eq!(
            sp,
            vec![
                (SpecialKind::Mine, 0, 0.0),
                (SpecialKind::Lift, 1, 500.0),
                (SpecialKind::Fake, 2, 1000.0),
                (SpecialKind::Fake, 3, 1500.0),
            ]
        );
        let osu = to_osu(&parse(ssc), c, Path::new("C:/x/s.ssc"));
        assert!(osu.contains("[JosuSpecial]\nmine,0,0\nlift,1,500\nfake,2,1000\nfake,3,1500\n"));
    }
}
