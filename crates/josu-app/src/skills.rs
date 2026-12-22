//! Your skills and map suggestions.
//!
//! Every finished play is saved to `scores.jsonl` with Etterna's score rating
//! (SSR) per skillset: MinaCalc run on the chart at the play's rate with your
//! Wife3 (J4) accuracy as the goal, as Etterna rates scores. Your rating in
//! each skillset combines your best play on each map the way Etterna combines
//! scores into a player rating. Plays with a manip score of 30 or more don't
//! count.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

use josu_core::batch::Rated;
use serde::{Deserialize, Serialize};

/// The seven MinaCalc skillsets, in its order.
pub const SKILLS: [&str; 7] = josu_core::danov::msd::SKILLS;

/// Skill index of manip, after the seven skillsets.
pub const MANIP: usize = 7;
/// Skill index of LN (maps with many long notes).
pub const LN: usize = 8;
/// Skill index of SV (maps whose scroll speed changes a lot).
pub const SV: usize = 9;
/// Wife3 J4 % from which you handled a map's SV well.
pub const SV_WIFE: f64 = 90.0;
/// Skill index of jackspeed.
pub const JACKSPEED: usize = 4;
/// A skillset can be called your weakest once you've played this many maps
/// that are mainly it: before that it's low because it's hardly been tested.
pub const SKILL_MIN_MAPS: usize = 5;
/// SV suggestions go at most this much MSD above your SV rating's range.
const SV_LIFT_MAX: f64 = 2.0;
/// The four map types, by DanOverlay's name (`primary_role`) and ours.
pub const TYPES: [(&str, &str); 4] = [
    ("jack", "Jack"),
    ("speed", "Speed"),
    ("tech", "Tech"),
    ("stamina", "Stamina"),
];

/// A map type gets a rating once you've played this many maps of it.
pub const TYPE_MIN_MAPS: usize = 3;

/// LN plays count from this Wife3 J4 accuracy (%)...
pub const LN_WIFE: f64 = 70.0;
/// ...your LN level is the average of your best this many...
pub const LN_TOP: usize = 5;
/// ...once there are at least this many (one easy map isn't a level).
pub const LN_MIN_PLAYS: usize = 3;

/// Skillsets whose maps are mashable (trills, jumptrills, streams): what
/// manip training suggests.
const MASHABLE: [usize; 4] = [0, 1, 2, 6];

/// Plays with at least this manip score don't count toward your skills.
pub const MANIP_LIMIT: f64 = 30.0;

/// One finished play.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Score {
    /// Unix seconds.
    pub time: u64,
    pub path: PathBuf,
    pub artist: String,
    pub title: String,
    pub version: String,
    pub rate: f64,
    /// The rules it was judged by, e.g. "Etterna J4".
    pub rules: String,
    /// Accuracy under those rules (%).
    pub accuracy: f64,
    /// Wife3 at J4 (%), whatever the rules were.
    pub wife: f64,
    pub manip: Option<f64>,
    /// Manip accuracy (%) when something was mashed.
    #[serde(default)]
    pub manip_acc: Option<f64>,
    /// Share of the map's notes that are long notes (0-1).
    #[serde(default)]
    pub ln: Option<f64>,
    /// osu! star rating of the map at the rate played.
    #[serde(default)]
    pub stars: Option<f64>,
    /// Share of the map's notes off its main scroll speed (0-1, see
    /// `MapInfo::sv`), and whether you played with the map's SV on.
    #[serde(default)]
    pub sv: Option<f64>,
    #[serde(default)]
    pub sv_on: Option<bool>,
    /// Which SV measure `sv` came from (`josu_core::osu::SV_VER`).
    #[serde(default)]
    pub sv_ver: u8,
    /// What kind of map it is, by DanOverlay (`primary_role`, see [`TYPES`]).
    #[serde(default)]
    pub role: Option<String>,
    /// Score rating: overall, then the seven skillsets.
    pub ssr: Option<[f64; 8]>,
}

impl Score {
    pub fn counts(&self) -> bool {
        self.ssr.is_some() && self.manip.is_none_or(|m| m < MANIP_LIMIT)
    }
}

pub fn scores_file(data_dir: &Path) -> PathBuf {
    data_dir.join("scores.jsonl")
}

pub fn load(file: &Path) -> Vec<Score> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

pub fn append(file: &Path, s: &Score) -> std::io::Result<()> {
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?;
    writeln!(f, "{}", serde_json::to_string(s).unwrap_or_default())
}

/// Etterna's score rating for a play of `chart` at `rate` with `wife` % (J4).
pub fn ssr(chart: &Path, rate: f64, wife: f64) -> Option<[f64; 8]> {
    if wife < 50.0 {
        return None; // too far off to say anything about skill
    }
    let text = std::fs::read(chart).ok()?;
    let text = String::from_utf8_lossy(&text);
    let m = josu_core::danov::msd::calc_ssr(&text, rate as f32, (wife / 100.0) as f32)?;
    (m.overall > 0.0).then(|| {
        let mut v = [m.overall; 8];
        v[1..].copy_from_slice(&m.skills);
        v
    })
}

/// osu!'s star rating (lazer's, via rosu-pp) of `chart` at `rate`.
pub fn stars(chart: &Path, rate: f64) -> Option<f64> {
    use rosu_pp::model::beatmap::TooSuspicious;
    let map = rosu_pp::Beatmap::from_path(chart).ok()?;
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
}

/// Fill in what older saved plays lack (star rating, LN share). Returns
/// whether anything changed, so the file can be rewritten once.
pub fn backfill(scores: &mut [Score]) -> bool {
    let mut changed = false;
    for s in scores.iter_mut() {
        if s.stars.is_none() {
            if let Some(v) = stars(&s.path, s.rate) {
                s.stars = Some(v);
                changed = true;
            }
        }
        if s.ln.is_none() || s.sv.is_none() || s.sv_ver != josu_core::osu::SV_VER {
            if let Some(m) = josu_core::osu::read(&s.path) {
                s.ln = Some(m.ln_ratio() as f64);
                s.sv = m.sv.map(|v| v as f64);
                s.sv_ver = m.sv_ver;
                changed = true;
            }
        }
    }
    changed
}

/// Write all plays back (after [`backfill`]).
pub fn save_all(file: &Path, scores: &[Score]) -> std::io::Result<()> {
    let text: String = scores
        .iter()
        .map(|s| serde_json::to_string(s).unwrap_or_default() + "\n")
        .collect();
    let tmp = file.with_extension("jsonl.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(tmp, file)
}

fn erfc(x: f64) -> f64 {
    // Abramowitz-Stegun 7.1.26 on |x|, mirrored for negative x.
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t
        + 0.254829592)
        * t
        * (-x * x).exp();
    if x >= 0.0 {
        y
    } else {
        2.0 - y
    }
}

/// Etterna's way of combining score ratings into one player rating: the
/// highest rating r for which your scores above r "outweigh" 2^(r/10).
pub fn aggregate(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let (mut rating, mut res) = (0.0f64, 10.24f64);
    loop {
        loop {
            rating += res;
            let sum: f64 = v
                .iter()
                .map(|&x| (2.0 / erfc(0.1 * (x - rating)) - 2.0).max(0.0))
                .sum();
            if 2f64.powf(rating * 0.1) >= sum {
                break;
            }
        }
        if res > 0.01 {
            rating -= res;
            res /= 2.0;
        } else {
            break;
        }
    }
    rating * 1.05
}

/// Your rating overall and per skillset.
#[derive(Clone, Debug, Default)]
pub struct Profile {
    pub overall: f64,
    pub skills: [f64; 7],
    /// How many maps you've played that are mainly each skillset.
    pub skill_maps: [usize; 7],
    /// Plays that count, and plays left out for manip.
    pub counted: usize,
    pub manip_skipped: usize,
    /// Manip as a skill of its own: rating from your manipped plays (their
    /// overall score rating, best per map), how many there are, and their
    /// average manip accuracy.
    pub manip: f64,
    pub manip_plays: usize,
    pub manip_acc: Option<f64>,
    /// LN as a skill of its own, in osu! stars (MinaCalc underrates long
    /// notes badly): the average star rating, at the rate played, of your
    /// best LN maps played with at least [`LN_WIFE`] % Wife3 J4 (up to
    /// [`LN_TOP`] maps); how many such plays; the LN share it used.
    pub ln: f64,
    pub ln_plays: usize,
    pub ln_min: f64,
    /// SV as a skill of its own: rated like the skillsets from your plays on
    /// SV maps with the map's SV on (overall score rating, best per map);
    /// how many such plays; the SV share it used.
    pub sv: f64,
    pub sv_plays: usize,
    /// The heaviest SV share (0-1) you've played well ([`SV_WIFE`]).
    pub sv_ok: f64,
    /// Your rating per map type ([`TYPES`]), from your plays on maps with that
    /// role (overall score rating, best per map; 0 until [`TYPE_MIN_MAPS`]),
    /// and how many such maps.
    pub types: [f64; 4],
    pub type_maps: [usize; 4],
    pub sv_min: f64,
}

impl Profile {
    /// `ln_min`: a map is an LN map from this share of long notes (%).
    /// `sv_min`: a map is an SV map from this share of notes off its main
    /// scroll speed (%).
    pub fn from_scores(scores: &[Score], ln_min: f64, sv_min: f64) -> Profile {
        // Best of each map (any rate) per skillset.
        let mut best: HashMap<&Path, [f64; 8]> = HashMap::new();
        let mut p = Profile::default();
        for s in scores {
            if s.ssr.is_none() {
                continue;
            }
            if !s.counts() {
                p.manip_skipped += 1;
                continue;
            }
            p.counted += 1;
            let v = s.ssr.unwrap();
            let b = best.entry(s.path.as_path()).or_insert([0.0; 8]);
            for i in 0..8 {
                b[i] = b[i].max(v[i]);
            }
        }
        for b in best.values() {
            let top = b[1..].iter().cloned().fold(0.0, f64::max);
            for k in 0..7 {
                if b[k + 1] > 0.0 && b[k + 1] >= top * MAINLY {
                    p.skill_maps[k] += 1;
                }
            }
        }
        let mut manip_best: HashMap<&Path, f64> = HashMap::new();
        let mut acc = (0.0f64, 0usize);
        for s in scores {
            if let (Some(m), Some(v)) = (s.manip, s.ssr) {
                if m >= MANIP_LIMIT {
                    p.manip_plays += 1;
                    let b = manip_best.entry(s.path.as_path()).or_insert(0.0);
                    *b = b.max(v[0]);
                    if let Some(a) = s.manip_acc {
                        acc.0 += a;
                        acc.1 += 1;
                    }
                }
            }
        }
        p.manip = aggregate(&manip_best.values().copied().collect::<Vec<_>>());
        p.ln_min = ln_min;
        p.sv_min = sv_min;
        for (t, (role, _)) in TYPES.iter().enumerate() {
            let mut best: HashMap<&Path, f64> = HashMap::new();
            for s in scores {
                if let (Some(v), true) = (s.ssr, s.counts() && s.role.as_deref() == Some(*role)) {
                    let b = best.entry(s.path.as_path()).or_insert(0.0);
                    *b = b.max(v[0]);
                }
            }
            p.type_maps[t] = best.len();
            if best.len() >= TYPE_MIN_MAPS {
                p.types[t] = aggregate(&best.into_values().collect::<Vec<_>>());
            }
        }
        let mut sv_best: HashMap<&Path, f64> = HashMap::new();
        for s in scores {
            if let (Some(sv), Some(v), true) = (s.sv, s.ssr, s.counts() && s.sv_on != Some(false)) {
                if sv * 100.0 >= sv_min {
                    p.sv_plays += 1;
                    if s.wife >= SV_WIFE {
                        p.sv_ok = p.sv_ok.max(sv);
                    }
                    let b = sv_best.entry(s.path.as_path()).or_insert(0.0);
                    *b = b.max(v[0]);
                }
            }
        }
        p.sv = aggregate(&sv_best.values().copied().collect::<Vec<_>>());
        let mut ln_best: HashMap<&Path, f64> = HashMap::new();
        for s in scores {
            let clean = s.manip.is_none_or(|m| m < MANIP_LIMIT) && s.wife >= LN_WIFE;
            if let (Some(l), Some(st), true) = (s.ln, s.stars, clean) {
                if l * 100.0 >= ln_min {
                    p.ln_plays += 1;
                    let b = ln_best.entry(s.path.as_path()).or_insert(0.0);
                    *b = b.max(st);
                }
            }
        }
        let mut top: Vec<f64> = ln_best.into_values().collect();
        top.sort_by(|a, b| b.total_cmp(a));
        top.truncate(LN_TOP);
        p.ln = if top.len() < LN_MIN_PLAYS {
            0.0
        } else {
            top.iter().sum::<f64>() / top.len() as f64
        };
        p.manip_acc = (acc.1 > 0).then(|| acc.0 / acc.1 as f64);
        let col = |i: usize| best.values().map(|b| b[i]).collect::<Vec<_>>();
        p.overall = aggregate(&col(0));
        for k in 0..7 {
            p.skills[k] = aggregate(&col(k + 1));
        }
        p
    }

    /// The skillset you're weakest in, of those you've played enough maps of
    /// ([`SKILL_MIN_MAPS`]); of all you have any plays for when there's none.
    pub fn weakest(&self) -> usize {
        let lowest = |min_maps: usize| {
            (0..7)
                .filter(|&k| self.skills[k] > 0.0 && self.skill_maps[k] >= min_maps)
                .min_by(|&a, &b| self.skills[a].total_cmp(&self.skills[b]))
        };
        lowest(SKILL_MIN_MAPS).or_else(|| lowest(0)).unwrap_or(0)
    }

    /// Your rating in skill `k`: 0-6 the skillsets, [`MANIP`] manip.
    pub fn rating(&self, k: usize) -> f64 {
        if k == MANIP {
            self.manip
        } else if k == LN {
            self.ln
        } else if k == SV {
            self.sv
        } else {
            self.skills[k]
        }
    }

    /// SV suggestions: MSD ignores SV, so SV plays rate below what your hands
    /// can do. Maps with no more SV than you already play well are suggested
    /// this much harder: half the way to your overall rating, 2 MSD at most.
    /// Gives (heaviest SV share it applies to, MSD to add).
    pub fn sv_lift(&self) -> Option<(f64, f64)> {
        let up = ((self.overall - self.sv) / 2.0).min(SV_LIFT_MAX);
        (self.sv > 0.0 && self.sv_ok > 0.0 && up > 0.05).then_some((self.sv_ok, up))
    }

    /// Your level for a skill and/or map type ([`TYPES`]) pick: the skill's
    /// rating; for just a type, your rating on maps of that type; for neither,
    /// your overall rating. 0 = no plays to tell from.
    pub fn level(&self, skill: Option<usize>, kind: Option<usize>) -> f64 {
        if let Some(k) = skill {
            return self.rating(k);
        }
        match kind.map(|t| self.types[t]) {
            Some(v) if v > 0.0 => v,
            _ => self.overall,
        }
    }
}

/// What a session is for.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Goal {
    WarmUp,
    Train,
    Push,
}

impl Goal {
    pub const ALL: [Goal; 3] = [Goal::WarmUp, Goal::Train, Goal::Push];

    pub fn name(self) -> &'static str {
        match self {
            Goal::WarmUp => "Warm up",
            Goal::Train => "Train",
            Goal::Push => "Push",
        }
    }

    /// MSD range around your rating `r`.
    /// Star rating range around your LN level `r` (stars).
    pub fn range_stars(self, r: f64) -> (f64, f64) {
        match self {
            Goal::WarmUp => (r - 1.0, r - 0.5),
            Goal::Train => (r - 0.3, r + 0.2),
            Goal::Push => (r + 0.2, r + 0.7),
        }
    }

    pub fn range(self, r: f64) -> (f64, f64) {
        match self {
            Goal::WarmUp => (r - 4.0, r - 2.0),
            Goal::Train => (r - 1.0, r + 0.5),
            Goal::Push => (r + 0.5, r + 2.0),
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Goal::WarmUp => "2-4 MSD below your rating: easy enough to get your hands going",
            Goal::Train => "Around your rating: hard enough to improve, easy enough to play well",
            Goal::Push => "0.5-2 MSD above your rating: to raise your ceiling",
        }
    }
}

/// A suggested map.
#[derive(Clone, Debug)]
pub struct Suggestion {
    /// Index into the library.
    pub idx: usize,
    pub rate: f64,
    /// The skillset's MSD at that rate (estimated when the rate isn't 1.0).
    pub msd: f64,
}

/// A map's MSD in skill `k` and its highest skillset MSD (at 1.0x). For
/// manip: the overall MSD of maps whose main skillset is mashable.
///
/// For LN: the osu! star rating of maps with at least `ln_min` (0-1) long
/// notes. For any skill (None): the overall MSD.
pub fn map_skill_ln(r: &Rated, k: Option<usize>, ln_min: f64, sv_min: f64) -> Option<(f64, f64)> {
    let d = r.result.as_ref().ok()?;
    let Some(k) = k else {
        let o = d.overall_msd?;
        return Some((o, o));
    };
    if k == SV {
        let o = d.overall_msd?;
        return (r.map.sv.unwrap_or(0.0) as f64 >= sv_min).then_some((o, o));
    }
    if k == LN {
        let o = josu_core::batch::osu_stars(d)?;
        return (r.map.ln_ratio() as f64 >= ln_min).then_some((o, o));
    }
    let ss = d.raw.get("skillsets")?.as_object()?;
    let get = |i: usize| ss.get(SKILLS[i]).and_then(|x| x.as_f64()).unwrap_or(0.0);
    let top = (0..7).map(get).fold(0.0, f64::max);
    if k == MANIP {
        let main = (0..7).max_by(|&a, &b| get(a).total_cmp(&get(b)))?;
        return MASHABLE
            .contains(&main)
            .then(|| (d.overall_msd.unwrap_or(top), d.overall_msd.unwrap_or(top)));
    }
    Some((get(k), top))
}

/// A map is mainly a skillset when that one is at least this share of its
/// highest.
const MAINLY: f64 = 0.92;

/// How many times its 1.0x MSD a map has at `rate`, measured with MinaCalc:
/// jackspeed grows in step with the rate (0.49 at 0.5x, 0.80 at 0.8x), the
/// overall MSD of SV maps a bit slower (0.54 at 0.5x, 0.83 at 0.8x, 1.16 at
/// 1.2x, 1.39 at 1.5x). 8 in 10 maps are within about 7 %.
fn msd_at(rate: f64, sv: bool) -> f64 {
    let slope = match (sv, rate < 1.0) {
        (false, _) => 1.0,
        (true, true) => 0.9,
        (true, false) => 0.8,
    };
    1.0 + (rate - 1.0) * slope
}

/// The rate closest to 1.0x (in steps of 0.05, 0.5x-1.5x) that brings an SV
/// or jackspeed map of `v` MSD into `lo..=hi`, or None. These may be slowed
/// down more than others, but never more than they have to be.
fn gentle_rate(v: f64, lo: f64, hi: f64, sv: bool) -> Option<f64> {
    let step = if v > hi { -1.0 } else { 1.0 };
    (0..=10)
        .map(|i| (20.0 + step * i as f64) / 20.0)
        .find(|&r| (lo..=hi).contains(&(v * msd_at(r, sv))))
}

/// Up to `n` maps that are mostly skill `k` (None = any) and of type `kind`
/// ([`TYPES`], None = any) with an MSD in `lo..=hi` in that skill, picked at random by `seed`. With `rates`, maps outside the range are
/// offered at the rate (0.8x-1.5x, SV and jackspeed from 0.5x) that brings them into it; MSD grows about
/// in step with the rate, so that MSD is an estimate. `sv_lift` raises the
/// range for maps with little enough SV ([`Profile::sv_lift`]). Without
/// `vibro`, maps that are vibro at the rate they'd be played at are left out.
#[allow(clippy::too_many_arguments)]
pub fn suggest(
    rated: &[Rated],
    k: Option<usize>,
    kind: Option<usize>,
    lo: f64,
    hi: f64,
    rates: bool,
    skip: &HashSet<PathBuf>,
    seed: u64,
    n: usize,
    ln_min: f64,
    sv_min: f64,
    sv_lift: Option<(f64, f64)>,
    vibro: bool,
    keep: &dyn Fn(&Rated) -> bool,
) -> Vec<Suggestion> {
    // Few of these are near most players' level, but slowed down they do the
    // job: SV stays, and jacks stay jacks.
    let gentle = matches!(k, Some(SV | JACKSPEED));
    let mut out: Vec<Suggestion> = Vec::new();
    // The same difficulty in several places (stable and lazer) once.
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    for (idx, r) in rated.iter().enumerate() {
        if r.map.keys != 4 || skip.contains(&r.map.path) || !keep(r) {
            continue;
        }
        if let Some(t) = kind {
            let role = r
                .result
                .as_ref()
                .ok()
                .and_then(|d| d.primary_role.as_deref());
            if role != Some(TYPES[t].0) {
                continue;
            }
        }
        let m = &r.map;
        if !seen.insert((
            m.artist.to_lowercase(),
            m.title.to_lowercase(),
            m.version.to_lowercase(),
        )) {
            continue;
        }
        let Some((v, top)) = map_skill_ln(r, k, ln_min, sv_min) else {
            continue;
        };
        // The map must be mainly this skillset, not just have some of it.
        if v <= 0.0 || v < top * MAINLY {
            continue;
        }
        let up = match sv_lift {
            Some((most, up)) if r.map.sv.unwrap_or(0.0) as f64 <= most + 1e-6 => up,
            _ => 0.0,
        };
        let (lo, hi) = (lo + up, hi + up);
        let fits = |rate: f64| vibro || !m.is_vibro(rate);
        if (lo..=hi).contains(&v) {
            if !fits(1.0) {
                continue;
            }
            out.push(Suggestion {
                idx,
                rate: 1.0,
                msd: v,
            });
        } else if rates {
            let (rate, est) = if gentle {
                let rate = gentle_rate(v, lo, hi, k == Some(SV)).unwrap_or(1.0);
                (rate, v * msd_at(rate, k == Some(SV)))
            } else {
                let want = (lo + hi) / 2.0 / v;
                let rate = ((want * 20.0).round() / 20.0).clamp(0.8, 1.5);
                (rate, v * rate)
            };
            if (rate - 1.0).abs() > 1e-9 && fits(rate) && (lo..=hi).contains(&est) {
                out.push(Suggestion {
                    idx,
                    rate,
                    msd: est,
                });
            }
        }
    }
    // Shuffle (xorshift), maps at 1.0x first; SV and jackspeed in groups by how far
    // from 1.0x they are, so the heavily slowed ones only fill up the list.
    let mut x = seed | 1;
    let mut keyed: Vec<(i32, u64, Suggestion)> = out
        .into_iter()
        .map(|s| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let off = (s.rate - 1.0).abs();
            let group = if gentle {
                (off / 0.15 - 1e-9).ceil() as i32
            } else {
                (off > 1e-9) as i32
            };
            (group, x, s)
        })
        .collect();
    keyed.sort_by_key(|(r, k, _)| (*r, *k));
    keyed.into_iter().take(n).map(|(_, _, s)| s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregate_like_etterna() {
        assert_eq!(aggregate(&[]), 0.0);
        // Many scores at 25 give a rating close to (a bit above) 25.
        let r = aggregate(&vec![25.0; 50]);
        assert!(r > 24.0 && r < 28.0, "{r}");
        // A few great scores don't carry a rating on their own.
        let few = aggregate(&[30.0, 30.0]);
        assert!(few < aggregate(&vec![30.0; 50]), "{few}");
        // More / better scores never lower it.
        assert!(aggregate(&[20.0, 22.0, 25.0]) <= aggregate(&[20.0, 22.0, 25.0, 26.0]));
    }

    #[test]
    fn manipped_plays_dont_count() {
        let s = |manip: Option<f64>, v: f64| Score {
            time: 0,
            path: PathBuf::from(format!("{v}")),
            artist: String::new(),
            title: String::new(),
            version: String::new(),
            rate: 1.0,
            rules: String::new(),
            accuracy: 95.0,
            wife: 95.0,
            manip,
            manip_acc: None,
            ln: Some(v / 100.0),
            stars: None,
            sv: None,
            sv_on: None,
            sv_ver: 0,
            role: None,
            ssr: Some([v; 8]),
        };
        let p = Profile::from_scores(
            &[s(None, 20.0), s(Some(5.0), 21.0), s(Some(55.0), 35.0)],
            40.0,
            20.0,
        );
        assert_eq!((p.counted, p.manip_skipped), (2, 1));
        assert!(p.overall < 30.0, "{}", p.overall);
    }

    #[test]
    fn ln_is_its_own_skill() {
        let s = |ln: f64, v: f64, wife: f64| Score {
            time: 0,
            path: PathBuf::from(format!("{ln}-{v}")),
            artist: String::new(),
            title: String::new(),
            version: String::new(),
            rate: 1.0,
            rules: String::new(),
            accuracy: 95.0,
            wife,
            manip: None,
            manip_acc: None,
            ln: Some(ln),
            stars: Some(v),
            sv: None,
            sv_on: None,
            sv_ver: 0,
            role: None,
            ssr: Some([20.0; 8]),
        };
        // LN level in stars: the average of good LN plays (70 %+ Wife3).
        let scores = [
            s(0.6, 4.0, 90.0),
            s(0.45, 3.0, 85.0),
            s(0.5, 2.0, 75.0),
            s(0.1, 6.0, 95.0),
            s(0.7, 7.0, 60.0),
        ];
        let p = Profile::from_scores(&scores, 40.0, 20.0);
        assert_eq!(p.ln_plays, 3); // not the rice map, not the 60 % one
        assert!((p.ln - 3.0).abs() < 1e-9 && p.rating(LN) == p.ln);
        let (lo, hi) = Goal::Train.range_stars(p.ln);
        assert!(lo < 3.0 && hi > 3.0);
        // Fewer than three LN plays: no level yet.
        let few = Profile::from_scores(&scores, 50.0, 20.0);
        assert_eq!((few.ln_plays, few.ln), (2, 0.0));
    }

    #[test]
    fn sv_is_its_own_skill() {
        let s = |sv: f64, on: Option<bool>, path: &str| Score {
            time: 0,
            path: PathBuf::from(path),
            artist: String::new(),
            title: String::new(),
            version: String::new(),
            rate: 1.0,
            rules: String::new(),
            accuracy: 95.0,
            wife: 95.0,
            manip: None,
            manip_acc: None,
            ln: None,
            stars: None,
            sv: Some(sv),
            sv_on: on,
            sv_ver: 0,
            role: None,
            ssr: Some([20.0; 8]),
        };
        let scores = [
            s(0.5, Some(true), "a"),
            s(0.3, None, "b"),        // older play: SV assumed on
            s(0.6, Some(false), "c"), // SV turned off: doesn't count
            s(0.05, Some(true), "d"), // hardly any SV
        ];
        let p = Profile::from_scores(&scores, 40.0, 20.0);
        assert_eq!(p.sv_plays, 2);
        assert!(p.sv > 0.0 && p.rating(SV) == p.sv);
        // Rates: no slower than needed, and never below 0.5x.
        assert_eq!(gentle_rate(10.0, 9.0, 11.0, true), Some(1.0));
        assert_eq!(gentle_rate(12.0, 9.0, 11.0, true), Some(0.9));
        assert_eq!(gentle_rate(19.0, 9.5, 11.0, true), Some(0.5));
        assert_eq!(gentle_rate(25.0, 9.5, 11.0, true), None);
        assert_eq!(gentle_rate(20.0, 9.5, 11.0, false), Some(0.55));
        assert_eq!(gentle_rate(8.0, 9.0, 11.0, true), Some(1.2));
        // Harder maps only up to the SV played well, and no more than 2 MSD.
        let mut p = Profile {
            overall: 14.0,
            sv: 9.0,
            sv_ok: 0.6,
            ..Default::default()
        };
        assert_eq!(p.sv_lift(), Some((0.6, 2.0)));
        p.sv = 13.0;
        assert_eq!(p.sv_lift(), Some((0.6, 0.5)));
        p.sv = 14.5;
        assert_eq!(p.sv_lift(), None);
        p.sv = 9.0;
        p.sv_ok = 0.0;
        assert_eq!(p.sv_lift(), None);
    }

    #[test]
    fn level_of_a_skill_and_type() {
        let mut p = Profile {
            overall: 18.0,
            ln: 3.5,
            ..Default::default()
        };
        p.skills = [20.0, 17.0, 16.0, 15.0, 11.0, 13.0, 0.0];
        assert_eq!(p.level(None, None), 18.0);
        p.types = [13.0, 20.0, 0.0, 15.0];
        assert_eq!(p.level(None, Some(0)), 13.0);
        assert_eq!(p.level(None, Some(2)), 18.0); // no tech rating: overall
        assert_eq!(p.level(Some(LN), Some(0)), 3.5); // the skill decides
    }

    #[test]
    fn types_go_by_the_maps_role() {
        let s = |role: &str, path: &str, v: f64| Score {
            time: 0,
            path: PathBuf::from(path),
            artist: String::new(),
            title: String::new(),
            version: String::new(),
            rate: 1.0,
            rules: String::new(),
            accuracy: 95.0,
            wife: 95.0,
            manip: None,
            manip_acc: None,
            ln: None,
            stars: None,
            sv: None,
            sv_on: None,
            sv_ver: 0,
            role: Some(role.into()),
            // Technical (6) is the top skillset, but the role decides.
            ssr: Some([v, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, v]),
        };
        let scores = [
            s("jack", "a", 20.0),
            s("jack", "a", 18.0), // same map: only the best counts
            s("jack", "b", 20.0),
            s("jack", "c", 20.0),
            s("speed", "d", 25.0),
        ];
        let p = Profile::from_scores(&scores, 40.0, 20.0);
        assert_eq!(p.type_maps, [3, 1, 0, 0]);
        assert!(p.types[0] > 10.0);
        assert_eq!(p.types[1..], [0.0; 3]); // too few maps
    }

    #[test]
    fn weakest_needs_enough_maps() {
        let mut p = Profile {
            skills: [15.0, 14.0, 13.0, 16.0, 8.0, 9.0, 14.5],
            skill_maps: [15, 24, 2, 40, 3, 1, 40],
            ..Default::default()
        };
        assert_eq!(p.weakest(), 1); // not jackspeed, from 3 maps
        p.skill_maps = [1; 7];
        assert_eq!(p.weakest(), JACKSPEED);
    }

    #[test]
    fn goals_are_ordered() {
        let r = 20.0;
        let (w, t, p) = (
            Goal::WarmUp.range(r),
            Goal::Train.range(r),
            Goal::Push.range(r),
        );
        assert!(w.1 <= t.0 && t.1 <= p.0);
    }

    #[test]
    fn manip_is_its_own_skill() {
        let s = |manip: f64, v: f64| Score {
            time: 0,
            path: PathBuf::from("x"),
            artist: String::new(),
            title: String::new(),
            version: String::new(),
            rate: 1.0,
            rules: String::new(),
            accuracy: 90.0,
            wife: 90.0,
            manip: Some(manip),
            manip_acc: Some(manip),
            ln: None,
            stars: None,
            sv: None,
            sv_on: None,
            sv_ver: 0,
            role: None,
            ssr: Some([v; 8]),
        };
        let p = Profile::from_scores(&[s(50.0, 25.0), s(40.0, 22.0), s(2.0, 18.0)], 40.0, 20.0);
        assert_eq!((p.manip_plays, p.counted), (2, 1));
        assert_eq!(p.manip_acc, Some(45.0));
        assert!(p.rating(MANIP) > 0.0 && p.skills[0] > 0.0);
        assert!(Profile::from_scores(&[s(2.0, 18.0)], 40.0, 20.0).manip == 0.0);
    }
}
