//! Ratings at a music rate (0.9x, 1.2x, …).
//!
//! - Star rating: rosu-pp at that clock rate (osu!'s own calculation).
//! - MSD: MinaCalc at that rate (Etterna's own calculation).
//! - Reform dan: DanOverlay's native estimator on the chart sped up to that
//!   rate. DanOverlay's Python version has its own rate handling (rate
//!   features, anchors at the HT/DT rates); this is a close approximation of
//!   it, kept monotonic: a faster rate never shows an easier dan.

use std::path::Path;

use serde_json::json;

use crate::dan::DanResult;
use crate::danov;

/// Ratings of one map at one rate.
#[derive(Debug, Clone)]
pub struct RateInfo {
    pub rate: f64,
    pub stars: Option<f64>,
    /// Overall MSD and the seven skillsets (stream, jumpstream, handstream,
    /// stamina, jackspeed, chordjack, technical).
    pub msd: Option<(f64, [f64; 7])>,
    pub dan: Result<DanResult, String>,
}

/// The .osu text with every time divided by `rate` (and BPMs multiplied),
/// so the chart plays at that rate at 1.0x.
pub fn scale_osu(text: &str, rate: f64) -> String {
    let mut out = String::with_capacity(text.len());
    let mut section = "";
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') && t.ends_with(']') {
            section = match t {
                "[TimingPoints]" => "timing",
                "[HitObjects]" => "hits",
                "[JosuScroll]" => "scroll",
                "[JosuSpecial]" => "special",
                _ => "",
            };
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let scaled = match section {
            "timing" => scale_timing(t, rate),
            "hits" => scale_hit(t, rate),
            "scroll" => scale_fields(t, rate, &[0], false),
            "special" => scale_fields(t, rate, &[2, 3], true),
            _ => None,
        };
        out.push_str(scaled.as_deref().unwrap_or(line));
        out.push('\n');
    }
    out
}

fn scale_timing(line: &str, rate: f64) -> Option<String> {
    let mut p: Vec<String> = line.split(',').map(str::to_string).collect();
    if p.len() < 2 {
        return None;
    }
    let time: f64 = p[0].trim().parse().ok()?;
    let beat: f64 = p[1].trim().parse().ok()?;
    p[0] = format!("{}", time / rate);
    if beat > 0.0 {
        p[1] = format!("{}", beat / rate); // inherited (negative) points are SV: unchanged
    }
    Some(p.join(","))
}

/// Divide the numeric fields at `idx` (those present) by `rate`.
fn scale_fields(line: &str, rate: f64, idx: &[usize], round: bool) -> Option<String> {
    let mut p: Vec<String> = line.split(',').map(str::to_string).collect();
    for &i in idx {
        if let Some(v) = p.get(i).and_then(|v| v.trim().parse::<f64>().ok()) {
            p[i] = if round {
                ((v / rate).round() as i64).to_string()
            } else {
                format!("{}", v / rate)
            };
        }
    }
    Some(p.join(","))
}

fn scale_hit(line: &str, rate: f64) -> Option<String> {
    let mut p: Vec<String> = line.split(',').map(str::to_string).collect();
    if p.len() < 4 {
        return None;
    }
    let time: f64 = p[2].trim().parse().ok()?;
    let kind: i64 = p[3].trim().parse().ok()?;
    p[2] = ((time / rate).round() as i64).to_string();
    if kind & 128 != 0 && p.len() > 5 {
        let mut ext: Vec<String> = p[5].split(':').map(str::to_string).collect();
        if let Some(end) = ext.first().and_then(|e| e.trim().parse::<f64>().ok()) {
            ext[0] = ((end / rate).round() as i64).to_string();
            p[5] = ext.join(":");
        }
    }
    Some(p.join(","))
}

/// Star rating, MSD and Reform dan of the map at `path` at `rate`.
pub fn rate_info(path: &Path, rate: f64) -> RateInfo {
    let bytes = std::fs::read(path).unwrap_or_default();
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let stars = rosu_pp::Beatmap::from_bytes(&bytes).ok().and_then(|map| {
        use rosu_pp::model::beatmap::TooSuspicious;
        match map.check_suspicion() {
            Ok(()) | Err(TooSuspicious::Density) => {}
            Err(_) => return None,
        }
        Some(
            rosu_pp::Difficulty::new()
                .clock_rate(rate)
                .calculate(&map)
                .stars(),
        )
    });
    let msd = danov::msd::calc_rate(&text, rate as f32)
        .filter(|m| m.overall > 0.0)
        .map(|m| (m.overall, m.skills));
    let scaled = scale_osu(&text, rate);
    let dan = std::panic::catch_unwind(|| {
        danov::analyze_bytes_with(scaled.as_bytes(), danov::Engine::AllSets)
    })
    .map_err(|_| "the dan estimator crashed on this map".to_string())
    .and_then(|r| r.map_err(|e| e.to_string()))
    .map(|mut v| {
        // The exact MSD at this rate, rather than the sped-up file's.
        if let Some((overall, skills)) = msd {
            v["overall_msd"] = json!(overall);
            let names = danov::msd::SKILLS;
            v["skillsets"] = json!(names
                .iter()
                .zip(skills)
                .map(|(k, x)| (k.to_string(), json!(x)))
                .collect::<serde_json::Map<_, _>>());
        }
        DanResult::from_payload(v)
    });
    RateInfo {
        rate,
        stars,
        msd,
        dan,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_times_and_bpm() {
        let osu = "[General]\nPreviewTime: 3000\n\n[TimingPoints]\n1000,500,4,1,0,100,1,0\n2000,-50,4,1,0,100,0,0\n\n[HitObjects]\n64,192,1500,1,0,0:0:0:0:\n192,192,3000,128,0,4500:0:0:0:0:\n";
        let s = scale_osu(osu, 1.5);
        assert!(s.contains("PreviewTime: 3000")); // untouched
        assert!(
            s.contains("\n666.6666666666666,333.3333333333333,4,1,0,100,1,0\n"),
            "{s}"
        );
        assert!(s.contains("\n1333.3333333333333,-50,4,1"), "{s}"); // SV kept
        assert!(s.contains("\n64,192,1000,1,0,0:0:0:0:\n"), "{s}");
        assert!(s.contains("\n192,192,2000,128,0,3000:0:0:0:0:\n"), "{s}");
        let s = scale_osu(
            "[JosuScroll]\n3000,1.5\n\n[JosuSpecial]\nmine,2,3000\nroll,1,1500,4500\n",
            1.5,
        );
        assert!(s.contains("\n2000,1.5\n"), "{s}");
        assert!(s.contains("\nmine,2,2000\n"), "{s}");
        assert!(s.contains("\nroll,1,1000,3000\n"), "{s}");
    }
}

#[cfg(test)]
mod real_map {
    /// JOSU_TEST_MAP=<.osu> cargo test -p josu-core rate_on_real_map -- --nocapture
    #[test]
    fn rate_on_real_map() {
        let Some(p) = std::env::var_os("JOSU_TEST_MAP") else {
            return;
        };
        let p = std::path::PathBuf::from(p);
        let mut last_dp = 0.0;
        for r in [1.0, 1.2, 1.5] {
            let i = super::rate_info(&p, r);
            let d = i.dan.as_ref().unwrap();
            println!(
                "{r}: stars {:?} msd {:?} dan {:?} {:?} dp {:?}",
                i.stars,
                i.msd.map(|m| m.0),
                d.reform,
                d.sublevel,
                d.dp
            );
            let dp = d.dp.unwrap_or(0.0);
            assert!(dp >= last_dp - 0.5, "dan went down a lot with rate");
            last_dp = dp;
        }
        let base = crate::danov::analyze_path(&p, crate::danov::Engine::AllSets).unwrap();
        println!(
            "library 1.0: msd {} dan {} dp {}",
            base["overall_msd"], base["dan_label"], base["dp"]
        );
    }
}
