//! Port of DanOverlay's legacy engine (`pipeline._analyze_map_impl_inner`) at
//! 1.0x NM: SR-ruler Reform rank (`rank_engine`), MinaCalc role estimate
//! (`minacalc_estimator`, primary role only), the merge with its marathon
//! correction, Celestial / Signicial / Shoegazer / LN Course, and the 7K path.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::{json, Value};

use super::classifier::{classify_family, Family};
use super::features::{extract_features, Feats};
use super::msd::{Msd, SKILLS};
use super::num::{py_sum, round0, round_n};
use super::parser::{Domain, Parsed};
use super::rhythm::classify_from_parsed;
use super::sunny::PrimarySr;

macro_rules! data {
    ($f:literal) => {{
        static V: OnceLock<Value> = OnceLock::new();
        V.get_or_init(|| {
            serde_json::from_str(include_str!(concat!("../../data/danoverlay/", $f))).expect($f)
        })
    }};
}

fn fnum(v: &Value) -> Option<f64> {
    v.as_f64()
}

/// Python repr of a float (`str(round(x, n))`).
fn py_repr(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e16 {
        format!("{x:.1}")
    } else {
        format!("{x}")
    }
}

// ── shared ruler logic ──────────────────────────────────────────────────

type Bounds = Vec<(f64, f64, f64)>;

fn midpoint_bounds(table: &[(f64, f64)]) -> Bounds {
    let means: Vec<f64> = table.iter().map(|t| t.0).collect();
    let n = means.len();
    (0..n)
        .map(|i| {
            let lo = if i > 0 {
                (means[i - 1] + means[i]) / 2.0
            } else {
                means[0]
                    - if n > 1 {
                        (means[1] - means[0]) / 2.0
                    } else {
                        1.0
                    }
            };
            let hi = if i < n - 1 {
                (means[i] + means[i + 1]) / 2.0
            } else {
                means[n - 1]
                    + if n > 1 {
                        (means[n - 1] - means[n - 2]) / 2.0
                    } else {
                        1.0
                    }
            };
            (lo, hi, table[i].1)
        })
        .collect()
}

fn monotone(table: &mut [(f64, f64)], eps: f64) {
    for i in 1..table.len() {
        if table[i].0 <= table[i - 1].0 {
            table[i].0 = table[i - 1].0 + eps;
        }
    }
}

/// Boundary interpolation shared by every SR ruler; `cap` is the top value.
fn ruler_dp(sr: f64, b: &Bounds, cap: f64) -> Option<f64> {
    if sr < b[0].0 {
        return Some(0.5f64.max(b[0].2));
    }
    let last = b[b.len() - 1];
    if sr >= last.1 {
        return Some(cap.min(last.2 + 0.99));
    }
    for &(lo, hi, dp) in b {
        if lo <= sr && sr < hi {
            return Some(dp + (sr - lo) / (hi - lo).max(1e-6));
        }
    }
    None
}

fn cos_conf(dp: f64) -> f64 {
    let frac = dp - dp.trunc();
    let dist = (frac - 0.5).abs();
    (0.5 * (1.0 + (std::f64::consts::PI * dist / 0.5).cos())).clamp(0.0, 1.0)
}

// ── rank_engine ─────────────────────────────────────────────────────────

const DAN_ORDER: [&str; 20] = super::isor::DAN_ORDER;

fn reform_bounds(skillset: Option<&str>) -> &'static Bounds {
    static C: OnceLock<HashMap<&'static str, Bounds>> = OnceLock::new();
    let all = C.get_or_init(|| {
        let d = data!("sr_means.json");
        let gen = &d["general"];
        let mut out = HashMap::new();
        for key in ["__general__", "jack", "speed", "stamina", "tech"] {
            let ov = if key == "__general__" {
                &Value::Null
            } else {
                &d["skillsets"][key]
            };
            let mut t: Vec<(f64, f64)> = DAN_ORDER
                .iter()
                .enumerate()
                .map(|(i, dan)| {
                    (
                        ov.get(*dan)
                            .and_then(fnum)
                            .unwrap_or_else(|| gen[*dan].as_f64().unwrap()),
                        (i + 1) as f64,
                    )
                })
                .collect();
            monotone(&mut t, 0.01);
            out.insert(key, midpoint_bounds(&t));
        }
        out
    });
    &all[skillset
        .filter(|s| all.contains_key(s))
        .unwrap_or("__general__")]
}

fn sr_to_dp(sr: f64, skillset: Option<&str>) -> f64 {
    let b = reform_bounds(skillset);
    ruler_dp(sr, b, 20.99).unwrap_or(b[b.len() - 1].2)
}

fn dp_to_label(dp: f64) -> (String, &'static str) {
    let s = super::isor::tier_short(dp);
    (super::isor::dan_display(s), s)
}

fn dp_to_sublevel(dp: f64) -> &'static str {
    if dp >= 1.0 {
        super::isor::sublevel(dp)
    } else {
        "Low"
    }
}

fn family_to_skillset(f: &str) -> Option<&'static str> {
    match f {
        "jack" => Some("jack"),
        "speed" | "stream" => Some("speed"),
        "stamina" => Some("stamina"),
        "tech" => Some("tech"),
        _ => None,
    }
}

fn jack_peak_bonus(s: &PrimarySr, family: &str) -> f64 {
    if family != "jack" || s.total_notes_eff as f64 > 15000.0 {
        return 0.0;
    }
    let sr = s.sr;
    let (start, scale, cap) = if sr >= 11.0 {
        (64.5, 0.031, if sr < 12.0 { 0.35 } else { 0.20 })
    } else if sr >= 9.0 {
        (58.0, 0.020, 0.25)
    } else if sr >= 7.0 {
        (50.0, 0.020, 0.30)
    } else {
        (48.0, 0.015, 0.20)
    };
    f64::min(cap, (s.jbar_max - start).max(0.0) * scale)
}

#[derive(Clone, Debug)]
pub struct Rank {
    pub dp: f64,
    pub dan_label: String,
    pub dan_short: &'static str,
    pub sublevel: &'static str,
    pub confidence: f64,
    pub sr: f64,
    pub family: String,
    pub corrections: Vec<String>,
    pub skillset_ruler: &'static str,
}

pub fn compute_rank(s: &PrimarySr, f: &Feats, cls: &Family, d: &Domain) -> Rank {
    let sr = s.sr;
    let family = cls.family.as_str();
    let fconf = cls.confidence;
    let mut skillset = if fconf >= 0.50 {
        family_to_skillset(family)
    } else {
        None
    };
    let (sj_jbar, sj_share, sj_pbar) = (s.jbar_max, s.jbar_share, s.pbar_max);
    let pbar_taper = if sj_pbar > 55.0 {
        ((65.0 - sj_pbar) / 10.0).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let sr_taper = if sr > 10.5 {
        ((11.5 - sr) / 1.0).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let sj_taper = pbar_taper * sr_taper;
    let is_sj = sj_jbar >= 70.0 && sj_share >= 0.55 && sj_taper > 0.0;
    let mut corrections = Vec::new();
    let dp;
    if is_sj {
        let jb = jack_peak_bonus(s, "jack");
        let extra = f64::min(0.65, (sj_jbar - 72.0).max(0.0) * 0.060) * sj_taper;
        let total = jb + extra;
        dp = sr_to_dp(sr + total, Some("jack"));
        skillset = Some("jack");
        corrections.push(format!("speedjack_rescue:+{}", py_repr(round_n(total, 3))));
    } else {
        let jb = jack_peak_bonus(s, family);
        let mut stam = 0.0;
        let bpm = d.bpm;
        let drain = d.drain_time_s;
        if family == "stamina" && bpm >= 240.0 && drain >= 120.0 {
            let chord = f.get("jump_ratio") + f.get("hand_ratio") + f.get("quad_ratio");
            if f.get("stream_purity") >= 0.40 && chord <= 0.40 && f.get("density_cv") <= 0.30 {
                stam = f64::min(0.20, (bpm - 240.0) * 0.005);
                let no = sr_to_dp(sr + jb, skillset);
                for _ in 0..3 {
                    let yes = sr_to_dp(sr + jb + stam, skillset);
                    if (yes as i64) - (no as i64) >= 2 {
                        stam = round_n(stam * 0.5, 4);
                    } else {
                        break;
                    }
                }
            }
        }
        if jb > 0.0 {
            corrections.push(format!("jack_peak_bonus:+{jb:.3}"));
        }
        if stam > 0.0 {
            corrections.push(format!("stamina_rescue:+{stam:.3}"));
        }
        dp = sr_to_dp(sr + jb + stam, skillset);
    }
    let note_conf = (d.note_count as f64 / 200.0).min(1.0);
    let ln_mult = match d.ln_confidence {
        "degraded" => 0.75,
        "gray" => 0.45,
        "out_of_domain" => 0.15,
        _ => 1.0,
    };
    let confidence = round_n((fconf * ln_mult * note_conf).min(1.0), 3);
    let dp = round_n(dp, 2);
    let (dan_label, dan_short) = dp_to_label(dp);
    Rank {
        dp,
        dan_label,
        dan_short,
        sublevel: dp_to_sublevel(dp),
        confidence,
        sr: round_n(sr, 4),
        family: family.to_string(),
        corrections,
        skillset_ruler: skillset.unwrap_or("general"),
    }
}

// ── minacalc_estimator (primary role) ───────────────────────────────────

const ROLES: [&str; 4] = ["jack", "speed", "tech", "stamina"];

fn lookup_role(value: f64, th: &Value) -> (usize, f64, f64) {
    struct Band {
        idx: usize,
        lo: f64,
        c: f64,
        hi: f64,
        n: i64,
        flag: String,
        disp: f64,
    }
    let bands: Vec<Band> = DAN_ORDER
        .iter()
        .enumerate()
        .filter_map(|(i, d)| th.get(*d).map(|t| (i, t)))
        .map(|(idx, t)| Band {
            idx,
            lo: t["lower"].as_f64().unwrap_or(0.0),
            c: t["center"].as_f64().unwrap_or(0.0),
            hi: t["upper"].as_f64().unwrap_or(0.0),
            n: t.get("sample_count").and_then(Value::as_i64).unwrap_or(1),
            flag: t
                .get("risk_flag")
                .and_then(Value::as_str)
                .unwrap_or("weak")
                .to_string(),
            disp: t.get("dispersion").and_then(Value::as_f64).unwrap_or(0.0),
        })
        .collect();
    if bands.is_empty() {
        return (0, 0.5, 0.0);
    }
    let position = |b: &Band| {
        let pos = if value <= b.c {
            0.5 * (value - b.lo) / (b.c - b.lo).max(0.001)
        } else {
            0.5 + 0.5 * (value - b.c) / (b.hi - b.c).max(0.001)
        };
        round_n(pos.clamp(0.0, 1.0), 3)
    };
    let quality = |b: &Band| {
        if b.n < 2 || b.flag == "weak" {
            0.65
        } else if b.flag == "dispersed" || b.disp > 3.0 {
            0.80
        } else {
            1.0
        }
    };
    let center_conf = |b: &Band| {
        let hw = ((b.hi - b.lo) / 2.0).max(0.001);
        (1.0 - (value - b.c).abs() / hw).clamp(0.0, 1.0)
    };
    let containing: Vec<&Band> = bands
        .iter()
        .filter(|b| b.lo <= value && value <= b.hi)
        .collect();
    let pick = |cands: &[&Band]| -> usize {
        let mut bi = 0;
        for i in 1..cands.len() {
            if (value - cands[i].c).abs() < (value - cands[bi].c).abs() {
                bi = i;
            }
        }
        bi
    };
    if containing.len() == 1 {
        let b = containing[0];
        (b.idx, position(b), round_n(center_conf(b) * quality(b), 3))
    } else if containing.len() > 1 {
        let b = containing[pick(&containing)];
        (
            b.idx,
            position(b),
            round_n(center_conf(b) * quality(b) * 0.70, 3),
        )
    } else {
        let all: Vec<&Band> = bands.iter().collect();
        let b = all[pick(&all)];
        let hw = ((b.hi - b.lo) / 2.0).max(0.001);
        let base = (1.0 - (value - b.c).abs() / hw).max(0.0) * 0.5;
        (b.idx, position(b), round_n(base * quality(b), 3))
    }
}

fn mina_sublevel(pos: f64) -> &'static str {
    if pos < 0.20 {
        "Low"
    } else if pos < 0.40 {
        "Mid-Low"
    } else if pos < 0.60 {
        "Mid"
    } else if pos < 0.80 {
        "Mid-High"
    } else {
        "High"
    }
}

/// `_composite_dan`: returns the composite dan index.
fn composite_idx(est: &[(usize, f64, f64)]) -> usize {
    let mut e = est.to_vec();
    e.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let spread = e[e.len() - 1].0 - e[0].0;
    let idx = if spread <= 2 {
        let tw = py_sum(e.iter().map(|x| x.2.max(0.05)));
        let wi = py_sum(e.iter().map(|x| (x.0 as f64 + x.1) * x.2.max(0.05))) / tw;
        round0(wi) as i64
    } else {
        let mut best = e[0];
        for x in &e[1..] {
            if x.2 > best.2 {
                best = *x;
            }
        }
        let mut i = best.0 as i64;
        if spread >= 5 {
            i = (i - 1).max(0);
        }
        i
    };
    idx.clamp(0, 19) as usize
}

fn struct_conf_mod(primary: &str, f: &Feats) -> f64 {
    if f.0.is_empty() {
        return 1.0;
    }
    let mut m = 1.0;
    match primary {
        "jack" => {
            let jd = f.get("jack_density");
            if jd < 0.03 {
                m *= 0.60;
            } else if jd < 0.06 {
                m *= 0.80;
            }
        }
        "speed" => {
            let sp = f.get("stream_purity");
            if sp < 0.25 {
                m *= 0.70;
            } else if sp < 0.40 {
                m *= 0.85;
            }
        }
        "stamina" => {
            if f.get("duration_s") < 50.0 {
                m *= 0.70;
            } else if f.get("stamina_index") < 0.15 {
                m *= 0.75;
            }
        }
        "tech" => {
            if f.get("pattern_irregularity") < 0.04 {
                m *= 0.80;
            }
        }
        _ => {}
    }
    f64::max(0.5, m)
}

fn microshift(primary: &str, f: &Feats) -> f64 {
    if f.0.is_empty() {
        return 0.0;
    }
    let mut s: f64 = 0.0;
    match primary {
        "jack" => {
            let (jd, cc) = (f.get("jack_density"), f.get("chord_complexity"));
            if jd > 0.25 {
                s += 0.25;
            } else if jd > 0.15 && cc < 0.10 {
                s += 0.15;
            }
            if jd < 0.03 {
                s -= 0.25;
            }
        }
        "speed" => {
            if f.get("stream_purity") > 0.80 {
                s += 0.15;
            }
            if f.get("density_cv") > 0.50 {
                s -= 0.20;
            }
        }
        "stamina" => {
            let dur = f.get("duration_s");
            if f.get("stamina_index") > 0.70 {
                s += 0.20;
            }
            if dur < 60.0 {
                s -= 0.30;
            } else if dur < 90.0 {
                s -= 0.10;
            }
        }
        "tech" => {
            if f.get("pattern_irregularity") > 0.15 {
                s += 0.15;
            }
            if f.get("transition_var") > 0.65 {
                s += 0.10;
            }
        }
        _ => {}
    }
    s.clamp(-0.5, 0.5)
}

fn jack_dominance_shift(f: &Feats) -> f64 {
    if f.0.is_empty() {
        return 0.0;
    }
    let jr = f.get("jack_ratio");
    if jr < 0.55 {
        return 0.0;
    }
    f64::min(0.25, f.get("density_cv").min(1.0) * 0.45 * jr)
}

fn argmax_first(keys: &[&'static str], v: &HashMap<&str, f64>) -> &'static str {
    let mut best = keys[0];
    for &k in &keys[1..] {
        if v[k] > v[best] {
            best = k;
        }
    }
    best
}

/// `minacalc_estimator.estimate` reduced to what the merge exposes.
pub struct Mina {
    pub primary_role: &'static str,
    pub dp: f64,
    pub dan_label: String,
    pub dan_short: &'static str,
    pub sublevel: &'static str,
    pub confidence: f64,
    pub family: &'static str,
    pub skillsets: Vec<(&'static str, f64)>,
    pub overall_msd: f64,
}

pub fn mina_estimate(m: &Msd, f: &Feats) -> Option<Mina> {
    let scales = data!("role_scales.json");
    let g = |k: &str| m.get(k);
    let mut rs: HashMap<&str, f64> = HashMap::new();
    rs.insert("jack", g("jackspeed").max(g("chordjack")));
    rs.insert("tech", g("technical"));
    rs.insert("speed", g("stream").max(g("jumpstream")));
    rs.insert("stamina", 0.7 * g("stamina") + 0.3 * g("handstream"));
    let rs_order: [&'static str; 4] = ["jack", "tech", "speed", "stamina"];
    let th = &scales["thresholds"];
    let mut conf: HashMap<&str, f64> = HashMap::new();
    let mut est: HashMap<&str, (usize, f64, f64)> = HashMap::new();
    let mut roles: Vec<&'static str> = Vec::new();
    for r in ROLES {
        let t = &th[r];
        if t.as_object().is_none_or(|o| o.is_empty()) {
            continue;
        }
        let e = lookup_role(rs[r], t);
        est.insert(r, e);
        conf.insert(r, e.2);
        roles.push(r);
    }
    if roles.is_empty() {
        return None;
    }
    let max_anchor = |r: &str| {
        scales["scales"][r]
            .as_object()
            .map(|o| {
                o.values()
                    .map(|e| e.get("role_score").and_then(Value::as_f64).unwrap_or(1.0))
                    .fold(f64::NEG_INFINITY, f64::max)
            })
            .filter(|v| v.is_finite())
            .unwrap_or(1.0)
    };
    let bias = |r: &str| -> Option<(&str, f64, f64)> {
        match r {
            "jack" => Some(("jack_density", 0.10, 0.15)),
            "speed" => Some(("stream_purity", 0.65, 0.15)),
            "stamina" => Some(("stamina_index", 0.50, 0.10)),
            "tech" => Some(("pattern_irregularity", 0.10, 0.10)),
            _ => None,
        }
    };
    let has_feats = !f.0.is_empty();
    let mut combined: HashMap<&str, f64> = HashMap::new();
    for &r in &roles {
        let norm = rs[r] / max_anchor(r).max(0.001);
        let mut score = norm * (0.1 + 0.9 * conf[r]);
        if let Some((feat, thr, bonus)) = bias(r) {
            if has_feats && f.get(feat) > thr {
                score += bonus;
            }
        }
        combined.insert(r, score);
    }
    let max_non_jack = rs_order
        .iter()
        .filter(|r| **r != "jack")
        .map(|r| rs[r])
        .fold(f64::NEG_INFINITY, f64::max);
    if max_non_jack > rs["jack"] + 6.0 {
        let norm = rs["jack"] / max_anchor("jack").max(0.001);
        combined.insert(
            "jack",
            norm * (0.1 + 0.9 * conf.get("jack").copied().unwrap_or(0.0)),
        );
    }
    let leader = argmax_first(&roles, &combined);
    let mut raw_vals: Vec<f64> = rs_order.iter().map(|r| rs[r]).collect();
    raw_vals.sort_by(|a, b| b.total_cmp(a));
    let raw_leader = argmax_first(&rs_order, &rs);
    let mut ov: Option<&str> = None;
    if (raw_leader == "tech" || raw_leader == "jack")
        && raw_vals[0] - raw_vals[1] >= 2.7
        && leader != raw_leader
    {
        ov = Some(raw_leader);
    }
    if ov.is_none()
        && (leader == "tech" || leader == "jack")
        && conf.get(leader).copied().unwrap_or(1.0) < 0.6
    {
        let wr = rs[leader];
        for cand in ["tech", "jack"] {
            if cand != leader && rs[cand] - wr >= 4.0 {
                ov = Some(cand);
                break;
            }
        }
    }
    if let Some(o) = ov {
        if combined.contains_key(o) {
            let v = combined[leader] + 0.01;
            combined.insert(o, v);
        }
    }
    let primary = argmax_first(&roles, &combined);
    let (p_idx, p_pos, p_conf) = est[primary];
    let mut shift = microshift(primary, f);
    if primary == "jack" {
        shift = (shift + jack_dominance_shift(f)).clamp(-0.5, 0.5);
    }
    let eff = p_idx as f64 + p_pos + shift;
    let adj_idx = (eff.trunc() as i64).clamp(0, 19) as usize;
    let adj_pos = round_n((eff - eff.trunc()).clamp(0.0, 0.99), 3);
    let comp = composite_idx(&roles.iter().map(|r| est[r]).collect::<Vec<_>>());
    let use_comp = p_conf < 0.5 && comp == 7 && adj_idx <= 5;
    let (fin_idx, fin_pos) = if use_comp {
        (comp, 0.5)
    } else {
        (adj_idx, adj_pos)
    };
    let agreeing = roles
        .iter()
        .filter(|r| (est[*r].0 as i64 - fin_idx as i64).abs() <= 1)
        .count();
    let agreement = agreeing as f64 / roles.len().max(1) as f64;
    let confidence = round_n(agreement * struct_conf_mod(primary, f), 3);
    let short = DAN_ORDER[fin_idx];
    Some(Mina {
        primary_role: primary,
        dp: round_n(1.0 + fin_idx as f64 + fin_pos, 2),
        dan_label: super::isor::dan_display(short),
        dan_short: short,
        sublevel: mina_sublevel(fin_pos),
        confidence,
        family: match primary {
            "jack" => "jack",
            "tech" => "tech",
            "speed" => "stream",
            "stamina" => "stamina",
            _ => "hybrid",
        },
        skillsets: SKILLS.iter().map(|k| (*k, round_n(m.get(k), 2))).collect(),
        overall_msd: round_n(m.overall, 2),
    })
}

// ── alt dan sets ────────────────────────────────────────────────────────

fn chart_type(family: &str) -> Option<&'static str> {
    match family {
        "jack" => Some("jack"),
        "speed" => Some("speed"),
        "stamina" => Some("stamina"),
        "tech" => Some("tech"),
        _ => None,
    }
}

/// Celestial ruler: 35 slots, every slot needs an SR (else no ruler);
/// a chart type overrides via `sr_by_type`, falling back to the general mean.
fn cel_bounds(slots: &[Value], ty: Option<&str>) -> Option<Bounds> {
    let mut general: Vec<(f64, f64)> = Vec::new();
    for (i, slot) in slots.iter().enumerate() {
        let v = slot.get("sr_mean").and_then(fnum).filter(|v| *v != 0.0)?;
        general.push((v, (i + 1) as f64));
    }
    monotone(&mut general, 0.001);
    let Some(t) = ty else {
        return Some(midpoint_bounds(&general));
    };
    let mut table = Vec::new();
    for (i, slot) in slots.iter().enumerate() {
        let ts = slot.get("sr_by_type").and_then(|m| m.get(t)).and_then(fnum);
        let gs = general[i].0;
        table.push((ts.unwrap_or(gs), (i + 1) as f64)); // shrinkage 1.0
    }
    monotone(&mut table, 0.001);
    Some(midpoint_bounds(&table))
}

const CEL_TIERS: [(&str, &str); 7] = [
    ("Beginner", "B"),
    ("Intermediate", "Int"),
    ("Expert", "E"),
    ("Mastery", "M"),
    ("Ascension", "A"),
    ("Transcendence", "T"),
    ("Singularity", "S"),
];
const CEL_CATS: [&str; 5] = ["I", "II", "III", "IV", "V"];

fn celestial_slots() -> &'static Vec<Value> {
    static S: OnceLock<Vec<Value>> = OnceLock::new();
    S.get_or_init(|| {
        let p = data!("celestial_profiles.json");
        CEL_TIERS
            .iter()
            .flat_map(|(t, _)| {
                CEL_CATS.iter().map(move |c| {
                    p.get(*t)
                        .and_then(|x| x.get(*c))
                        .cloned()
                        .unwrap_or(Value::Null)
                })
            })
            .collect()
    })
}

pub fn celestial(skills: &[(&str, f64)], sr: Option<f64>, family: &str) -> Option<Value> {
    let slots = celestial_slots();
    if let Some(sr) = sr.filter(|s| *s > 0.0) {
        let b = cel_bounds(slots, chart_type(family)).or_else(|| cel_bounds(slots, None));
        if let Some(b) = b {
            if let Some(raw) = ruler_dp(sr, &b, 35.99) {
                let beyond = raw > 35.99;
                let dpc = raw.clamp(0.5, 35.99);
                let idx = ((dpc as i64) - 1).clamp(0, 34) as usize;
                let (tier, ts) = CEL_TIERS[idx / 5];
                let cat = CEL_CATS[idx % 5];
                let conf = if idx < b.len() {
                    let (lo, hi, _) = b[idx];
                    let frac = ((sr - lo) / (hi - lo).max(0.001)).clamp(0.0, 1.0);
                    round_n(
                        (0.5 * (1.0 + (std::f64::consts::PI * (frac - 0.5) * 2.0).cos()))
                            .clamp(0.1, 1.0),
                        3,
                    )
                } else {
                    0.5
                };
                return Some(
                    json!({"tier": tier, "category": cat, "short": format!("{ts}-{cat}"), "label": format!("{tier} {cat}"),
                    "confidence": round_n(conf, 3), "dp_celestial": round_n(round_n(dpc, 3), 3), "beyond": beyond}),
                );
            }
        }
    }
    // MSD distance fallback
    let msd: HashMap<&str, f64> = skills.iter().copied().collect();
    let mo = SKILLS
        .iter()
        .map(|k| msd.get(k).copied().unwrap_or(0.0))
        .fold(0.0f64, f64::max);
    if mo < 0.5 {
        return None;
    }
    let mut best: Option<(usize, f64)> = None;
    let mut best_d = f64::INFINITY;
    for (i, slot) in slots.iter().enumerate() {
        if slot.is_null() {
            continue;
        }
        let po = slot.get("overall_msd").and_then(fnum).unwrap_or(0.0);
        let dist = if po <= 0.0 {
            f64::INFINITY
        } else {
            let od = (mo - po).powi(2) * 4.0;
            let (mut sd, mut tw) = (0.0, 0.0);
            for k in SKILLS {
                let pv = slot["skillsets"].get(k).and_then(fnum).unwrap_or(0.0);
                let mv = msd.get(k).copied().unwrap_or(0.0);
                let w = pv / po.max(0.001);
                sd += w * (mv - pv).powi(2);
                tw += w;
            }
            if tw > 0.0 {
                sd /= tw;
            }
            (od + sd).max(0.0).sqrt()
        };
        if dist < best_d {
            best_d = dist;
            best = Some((i, dist));
        }
    }
    let (i, dist) = best?;
    let slot = &slots[i];
    let bw = slot.get("upper").and_then(fnum).unwrap_or(0.0)
        - slot.get("lower").and_then(fnum).unwrap_or(0.0);
    let bw = if bw <= 0.001 { 1.0 } else { bw };
    let conf = round_n((-(dist / bw.max(0.001)).powi(2)).exp().clamp(0.0, 1.0), 3);
    let po = slot.get("overall_msd").and_then(fnum).unwrap_or(0.0);
    let mut dp = (i + 1) as f64;
    if po > 0.0 {
        let bw2 = slot.get("upper").and_then(fnum).unwrap_or(po)
            - slot.get("lower").and_then(fnum).unwrap_or(po);
        let diff = (mo - po) / bw2.max(0.001);
        dp += (diff * 0.5).clamp(-0.5, 0.5);
    }
    let (tier, ts) = CEL_TIERS[i / 5];
    let cat = CEL_CATS[i % 5];
    Some(
        json!({"tier": tier, "category": cat, "short": format!("{ts}-{cat}"), "label": format!("{tier} {cat}"),
        "confidence": conf, "dp_celestial": round_n(round_n(dp, 3), 3), "beyond": false}),
    )
}

/// MSD-overall fallback shared by Signicial / Shoegazer / LN Course.
fn msd_ruler_dp(skills: &[(&str, f64)], slots: &[(&str, &Value)]) -> Option<f64> {
    let overall = skills.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
    if skills.is_empty() || overall < 1.0 {
        return None;
    }
    let ruler: Vec<(f64, f64)> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, (_, s))| {
            s.get("overall_msd")
                .and_then(fnum)
                .filter(|v| *v > 0.0)
                .map(|v| (v, (i + 1) as f64))
        })
        .collect();
    if ruler.len() < 2 {
        return None;
    }
    if overall <= ruler[0].0 {
        return Some(ruler[0].1);
    }
    let (sl, dl) = ruler[ruler.len() - 1];
    if overall >= sl {
        let step = sl - ruler[ruler.len() - 2].0;
        return Some(if step > 0.0 {
            dl + (overall - sl) / step
        } else {
            dl
        });
    }
    for w in ruler.windows(2) {
        let ((lo, dlo), (hi, dhi)) = (w[0], w[1]);
        if lo <= overall && overall <= hi {
            return Some(dlo + (overall - lo) / (hi - lo) * (dhi - dlo));
        }
    }
    None
}

const SIG_KEYS: [(&str, &str, &str, &str); 18] = [
    ("I", "Stage I", "I", "Prelude"),
    ("II", "Stage II", "II", "Abnormality"),
    ("III", "Stage III", "III", "Termination"),
    ("IV", "Stage IV", "IV", "Resuscitation"),
    ("V", "Stage V", "V", "Disturbance"),
    ("VI", "Stage VI", "VI", "Revitalization"),
    ("VII", "Stage VII", "VII", "Motivation"),
    ("VIII", "Stage VIII", "VIII", "Misfortune"),
    ("IX", "Stage IX", "IX", "Catastrophe"),
    ("X", "Stage X", "X", "Finale"),
    ("XI", "Alpha", "α", ""),
    ("XII", "Beta", "β", ""),
    ("XIII", "Gamma", "γ", ""),
    ("XIV", "Delta", "δ", ""),
    ("LastStage", "Epsilon", "ε", ""),
    ("ExtraStageI", "Zeta", "ζ", ""),
    ("ExtraStageII", "Eta", "η", ""),
    ("ExtraStageIII", "Theta", "θ", ""),
];

/// Signicial's ruler: stages missing from the profile are skipped (dp keeps the stage index).
fn sig_bounds(ty: Option<&str>) -> Option<Bounds> {
    let p = data!("signicial_profiles.json");
    let general: Vec<(f64, f64)> = SIG_KEYS
        .iter()
        .enumerate()
        .filter_map(|(i, k)| {
            p.get(k.0)
                .and_then(|s| s.get("sr_mean"))
                .and_then(fnum)
                .filter(|v| *v > 0.0)
                .map(|v| (v, (i + 1) as f64))
        })
        .collect();
    let mut table: Vec<(f64, f64)> = match ty {
        None => general.clone(),
        Some(t) => {
            let mut g = general.clone();
            if g.len() < 2 {
                g.clear();
            }
            monotone(&mut g, 0.001);
            let gmap: HashMap<i64, f64> = g.iter().map(|(sr, dp)| (*dp as i64, *sr)).collect();
            SIG_KEYS
                .iter()
                .enumerate()
                .filter_map(|(i, k)| {
                    let slot = p.get(k.0)?;
                    let dp = (i + 1) as f64;
                    let ts = slot.get("sr_by_type").and_then(|m| m.get(t)).and_then(fnum);
                    let gs = gmap.get(&(i as i64 + 1)).copied();
                    let sr = match (ts, gs) {
                        (Some(a), Some(b)) => Some(0.6 * a + 0.4 * b),
                        (Some(a), None) => Some(a),
                        (None, b) => b,
                    };
                    sr.filter(|v| *v > 0.0).map(|v| (v, dp))
                })
                .collect()
        }
    };
    if table.len() < 2 {
        return None;
    }
    monotone(&mut table, 0.001);
    Some(midpoint_bounds(&table))
}

pub fn signicial(skills: &[(&str, f64)], sr: Option<f64>, family: &str) -> Option<Value> {
    let mut dp: Option<f64> = None;
    if let Some(sr) = sr.filter(|s| *s > 0.0) {
        let b = sig_bounds(chart_type(family)).or_else(|| sig_bounds(None));
        dp = b.and_then(|b| ruler_dp(sr, &b, 18.99));
    }
    if dp.is_none() && !skills.is_empty() {
        let p = data!("signicial_profiles.json");
        let slots: Vec<(&str, &Value)> = SIG_KEYS
            .iter()
            .map(|k| (k.0, p.get(k.0).unwrap_or(&Value::Null)))
            .collect();
        dp = msd_ruler_dp(skills, &slots);
    }
    let dp = dp?;
    let beyond = dp > 18.99;
    let dp = dp.max(1.0);
    let idx = ((dp.floor() as i64) - 1).clamp(0, 17) as usize;
    let k = SIG_KEYS[idx];
    Some(
        json!({"stage_key": k.0, "label": k.1, "short": k.2, "subtitle": k.3, "confidence": round_n(cos_conf(dp), 4),
        "dp_signicial": round_n(round_n(dp, 3), 3), "beyond": beyond}),
    )
}

const SHOE_KEYS: [(&str, &str, &str); 12] = [
    ("1st", "1st Dan", "1"),
    ("2nd", "2nd Dan", "2"),
    ("3rd", "3rd Dan", "3"),
    ("4th", "4th Dan", "4"),
    ("5th", "5th Dan", "5"),
    ("6th", "6th Dan", "6"),
    ("7th", "7th Dan", "7"),
    ("8th", "8th Dan", "8"),
    ("9th", "9th Dan", "9"),
    ("10th", "10th Dan", "10"),
    ("Luminal", "Luminal", "☆"),
    ("Tachyon", "Tachyon", "ε"),
];

fn simple_bounds(slots: &[(&str, &Value)]) -> Option<Bounds> {
    let mut t: Vec<(f64, f64)> = slots
        .iter()
        .enumerate()
        .filter_map(|(i, (_, s))| {
            s.get("sr_mean")
                .and_then(fnum)
                .filter(|v| *v > 0.0)
                .map(|v| (v, (i + 1) as f64))
        })
        .collect();
    if t.len() < 2 {
        return None;
    }
    monotone(&mut t, 0.001);
    Some(midpoint_bounds(&t))
}

pub fn shoegazer(skills: &[(&str, f64)], sr: Option<f64>) -> Option<Value> {
    let p = data!("shoegazer_profiles.json");
    let slots: Vec<(&str, &Value)> = SHOE_KEYS
        .iter()
        .map(|k| (k.0, p.get(k.0).unwrap_or(&Value::Null)))
        .collect();
    let mut dp = None;
    if let Some(sr) = sr.filter(|s| *s > 0.0) {
        dp = simple_bounds(&slots).and_then(|b| ruler_dp(sr, &b, 12.99));
    }
    if dp.is_none() && !skills.is_empty() {
        dp = msd_ruler_dp(skills, &slots);
    }
    let dp = dp?;
    let beyond = dp > 12.99;
    let dp = dp.max(1.0);
    let k = SHOE_KEYS[((dp as i64) - 1).clamp(0, 11) as usize];
    Some(
        json!({"stage_key": k.0, "label": k.1, "short": k.2, "confidence": round_n(cos_conf(dp), 4),
        "dp_shoegazer": round_n(round_n(dp, 3), 3), "beyond": beyond}),
    )
}

const LN_KEYS: [(&str, &str, &str); 16] = [
    ("1st", "1st Dan", "1"),
    ("2nd", "2nd Dan", "2"),
    ("3rd", "3rd Dan", "3"),
    ("4th", "4th Dan", "4"),
    ("5th", "5th Dan", "5"),
    ("6th", "6th Dan", "6"),
    ("7th", "7th Dan", "7"),
    ("8th", "8th Dan", "8"),
    ("9th", "9th Dan", "9"),
    ("10th", "10th Dan", "10"),
    ("Yoake", "夜明け Yoake", "夜明"),
    ("Yuugure", "夕暮れ Yuugure", "夕暮"),
    ("Yoru", "夜 Yoru", "夜"),
    ("Yami", "闇 Yami", "闇"),
    ("Yume", "夢 Yume", "夢"),
    ("Yokaze", "夜風 Yokaze", "風"),
];

pub fn classify_ln_family(f: &Feats) -> &'static str {
    let (ln, sim, rel, cv) = (
        f.get("ln_ratio"),
        f.get("simultaneous_hold"),
        f.get("release_density"),
        f.get("ln_duration_cv"),
    );
    if rel > 3.5 && ln > 0.50 {
        "speed_density"
    } else if ln > 0.85 && sim > 0.30 {
        "inverse"
    } else if ln < 0.55 && cv > 0.50 {
        "jack_technical"
    } else {
        "allround"
    }
}

pub fn ln_course(
    skills: &[(&str, f64)],
    sr: Option<f64>,
    family: &str,
    f: &Feats,
) -> Option<Value> {
    let p = data!("ln_course_profiles.json");
    let fam = p.get("global").filter(|v| v.is_object());
    let fam = fam?;
    let slots: Vec<(&str, &Value)> = LN_KEYS
        .iter()
        .map(|k| (k.0, fam.get(k.0).unwrap_or(&Value::Null)))
        .collect();
    let mut dp = None;
    if let Some(sr) = sr.filter(|s| *s > 0.0) {
        let raw = simple_bounds(&slots).and_then(|b| ruler_dp(sr, &b, 16.99));
        if let Some(raw) = raw {
            let reg = &p["regression"];
            let coefs: Vec<f64> = reg["coefs"]
                .as_array()
                .map(|a| a.iter().filter_map(fnum).collect())
                .unwrap_or_default();
            let order: Vec<&str> = reg["feature_order"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if !coefs.is_empty() && coefs.len() == order.len() {
                let hold = f.get("hold_occupancy");
                let fv = |k: &str| match k {
                    "dp_sr" => raw,
                    "hold_occupancy" => hold,
                    "simultaneous_hold" => f.get("simultaneous_hold"),
                    "release_density" => f.get("release_density"),
                    "ln_duration_cv" => f.get("ln_duration_cv"),
                    "dp_sr_x_hold_occ" => raw * hold,
                    "bias" => 1.0,
                    _ => 0.0,
                };
                dp = Some(
                    py_sum(coefs.iter().zip(&order).map(|(c, k)| c * fv(k))).clamp(1.0, 16.99),
                );
            } else {
                dp = Some(raw);
            }
        }
    }
    if dp.is_none() && !skills.is_empty() {
        dp = msd_ruler_dp(skills, &slots);
    }
    let dp = dp?;
    let beyond = dp > 16.99;
    let dp = dp.max(1.0);
    let k = LN_KEYS[((dp as i64) - 1).clamp(0, 15) as usize];
    let label = match family {
        "allround" => "All-round LN",
        "jack_technical" => "Jack/Technical LN",
        "inverse" => "Inverse/Wall LN",
        "speed_density" => "Speed/Density LN",
        _ => "LN",
    };
    Some(
        json!({"stage_key": k.0, "label": k.1, "short": k.2, "confidence": round_n(cos_conf(dp), 4), "dp_ln": round_n(round_n(dp, 3), 3),
        "ln_family": family, "ln_family_label": label, "beyond": beyond}),
    )
}

// ── pipeline ────────────────────────────────────────────────────────────

pub fn analyze_4k(
    parsed: &Parsed,
    d: &Domain,
    sunny: Result<PrimarySr, String>,
    msd: Option<Msd>,
) -> Result<Value, String> {
    let features = extract_features(parsed);
    let s = match sunny {
        Ok(s) => s,
        Err(e) => {
            return mina_fallback(parsed, d, &features, msd.as_ref())
                .ok_or(format!("primary_sr_error: {e}"))
        }
    };
    let cls = if s.sr < 7.0 {
        let c = classify_from_parsed(parsed);
        if c.confidence < 0.10 {
            classify_family(&s, &features, d.bpm, d.drain_time_s, true)
        } else {
            Family {
                family: c.family.to_string(),
                confidence: c.confidence,
            }
        }
    } else {
        classify_family(&s, &features, d.bpm, d.drain_time_s, true)
    };
    let mut rank = compute_rank(&s, &features, &cls, d);
    let mina = msd.as_ref().and_then(|m| mina_estimate(m, &features));
    let drain = d.drain_time_s;

    if let Some(mi) = &mina {
        // marathon / long-map correction
        let sk: HashMap<&str, f64> = mi.skillsets.iter().copied().collect();
        if drain > 300.0 && !sk.is_empty() {
            let g = |k: &str| sk.get(k).copied().unwrap_or(0.0);
            let mj = g("jackspeed").max(g("chordjack"));
            let ms = g("stream").max(g("jumpstream"));
            let mt = g("technical");
            let mst = 0.7 * g("stamina") + 0.3 * g("handstream");
            let tot = mj + ms + mt + mst;
            if tot > 1.0 && mj.max(ms).max(mt).max(mst) / tot < 0.45 {
                let sr = rank.sr;
                let raw = f64::min(0.65, (drain - 300.0) / 60.0 * 0.080);
                let taper = if sr >= 7.0 {
                    0.0
                } else if sr >= 6.5 {
                    1.0 - (sr - 6.5) / 0.5
                } else {
                    1.0
                };
                let corr = raw * taper;
                if corr > 0.005 {
                    let fam = if rank.family.is_empty() {
                        "hybrid"
                    } else {
                        rank.family.as_str()
                    };
                    let skl = match fam {
                        "jack" | "speed" | "stamina" | "tech" => Some(fam),
                        _ => None,
                    };
                    let new_dp = round_n(sr_to_dp(sr - corr, skl), 2);
                    if new_dp < rank.dp {
                        rank.dp = new_dp;
                        let (l, s2) = dp_to_label(new_dp);
                        rank.dan_label = l;
                        rank.dan_short = s2;
                        rank.sublevel = dp_to_sublevel(new_dp);
                        rank.corrections
                            .push(format!("marathon_duration_penalty:-{corr:.3}"));
                    }
                }
            }
        }
    }

    let primary_sr = if rank.sr != 0.0 { Some(rank.sr) } else { None };
    let (cel, sig, shoe, lnc) = match &mina {
        Some(mi) if !mi.skillsets.is_empty() => {
            let sk = &mi.skillsets;
            let lnc = if d.ln_route == "ln" {
                ln_course(sk, primary_sr, classify_ln_family(&features), &features)
            } else {
                None
            };
            (
                celestial(sk, primary_sr, &rank.family),
                signicial(sk, primary_sr, &rank.family),
                shoegazer(sk, primary_sr),
                lnc,
            )
        }
        _ => (None, None, None, None),
    };
    let bpm = features.get("bpm");
    let or = |v: f64, dflt: f64| if v == 0.0 { dflt } else { v };
    let mut warnings = parsed.warnings.clone();
    warnings.extend(d.warnings.iter().cloned());
    let skills: serde_json::Map<String, Value> = mina
        .as_ref()
        .map(|m| {
            m.skillsets
                .iter()
                .map(|(k, v)| (k.to_string(), json!(v)))
                .collect()
        })
        .unwrap_or_default();
    let mut out = json!({
        "engine": "legacy",
        "native": true,
        "dp": rank.dp,
        "dan_label": rank.dan_label,
        "dan_short": rank.dan_short,
        "sublevel": rank.sublevel,
        "confidence": rank.confidence,
        "sr": rank.sr,
        "family": rank.family,
        "corrections": rank.corrections,
        "duration_s": drain,
        "note_count": d.note_count,
        "peak_nps": features.get("nps_p90"),
        "warnings": warnings,
        "error": null,
        "skillsets": skills,
        "celestial": cel,
        "signicial": sig,
        "shoegazer": shoe,
        "ln_course": lnc,
        "ln_route": d.ln_route,
        "bpm": round_n(bpm, 1),
        "bpm_min": round0(or(parsed.bpm_min as f64, bpm)) as i64,
        "bpm_max": round0(or(parsed.bpm_max as f64, bpm)) as i64,
        "bpm_common": round0(or(parsed.bpm_common as f64, bpm)) as i64,
        "od": round_n(parsed.od, 1),
        "debug": {
            "sr_result": {"jbar_max": s.jbar_max, "pbar_max": s.pbar_max, "xbar_max": s.xbar_max, "abar_mean": s.abar_mean},
            "skillset_ruler": rank.skillset_ruler,
        },
    });
    if let Some(mi) = &mina {
        out["overall_msd"] = json!(mi.overall_msd);
        out["primary_role"] = json!(mi.primary_role);
    }
    Ok(out)
}

/// Pipeline fallback when the SR path fails: the MinaCalc role estimate alone.
fn mina_fallback(
    parsed: &Parsed,
    d: &Domain,
    features: &Feats,
    msd: Option<&Msd>,
) -> Option<Value> {
    let mi = mina_estimate(msd?, features)?;
    let sk = &mi.skillsets;
    let lnc = if d.ln_route == "ln" {
        ln_course(sk, None, classify_ln_family(features), features)
    } else {
        None
    };
    let bpm = features.get("bpm");
    let or = |v: f64, dflt: f64| if v == 0.0 { dflt } else { v };
    let skills: serde_json::Map<String, Value> =
        sk.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
    Some(json!({
        "engine": "legacy",
        "native": true,
        "dp": mi.dp,
        "dan_label": mi.dan_label,
        "dan_short": mi.dan_short,
        "sublevel": mi.sublevel,
        "confidence": mi.confidence,
        "family": mi.family,
        "primary_role": mi.primary_role,
        "overall_msd": mi.overall_msd,
        "skillsets": skills,
        "corrections": [],
        "warnings": ["primary_sr_path_unavailable"],
        "error": null,
        "celestial": celestial(sk, None, ""),
        "signicial": signicial(sk, None, ""),
        "shoegazer": shoegazer(sk, None),
        "ln_course": lnc,
        "ln_route": d.ln_route,
        "bpm": round_n(bpm, 1),
        "bpm_min": round0(or(parsed.bpm_min as f64, bpm)) as i64,
        "bpm_max": round0(or(parsed.bpm_max as f64, bpm)) as i64,
        "bpm_common": round0(or(parsed.bpm_common as f64, bpm)) as i64,
        "od": round_n(parsed.od, 1),
    }))
}

pub fn analyze_7k(
    parsed: &Parsed,
    d: &Domain,
    sunny: Result<PrimarySr, String>,
) -> Result<Value, String> {
    let s = sunny.map_err(|e| format!("7k_algorithm_error: {e}"))?;
    let sr = s.sr;
    let g = &data!("sr_means_7k.json")["general"];
    const ORDER: [&str; 15] = [
        "0th", "1st", "2nd", "3rd", "4th", "5th", "6th", "7th", "8th", "9th", "10th", "Gamma",
        "Azimuth", "Zenith", "Stellium",
    ];
    let med: Vec<f64> = ORDER
        .iter()
        .map(|t| g[*t]["median"].as_f64().unwrap_or(0.0))
        .collect();
    let mut b: Vec<(f64, f64, usize)> = Vec::new();
    for i in 0..med.len() - 1 {
        let lo = (med[i] + med[i + 1]) / 2.0;
        let hi = if i + 2 < med.len() {
            (med[i + 1] + med[i + 2]) / 2.0
        } else {
            med[i + 1] + (med[i + 1] - med[i])
        };
        b.push((lo, hi, i));
    }
    let (mut idx, mut dp, mut beyond) = (None, 0.0, false);
    if sr < b[0].0 {
        idx = Some(0);
    } else if sr >= b[b.len() - 1].1 {
        idx = Some(ORDER.len() - 1);
        let lo = b[b.len() - 1].0;
        let hi = b[b.len() - 1].1.max(sr + 0.01);
        let t = if hi > lo { (sr - lo) / (hi - lo) } else { 0.5 };
        dp = (ORDER.len() - 1) as f64 + t;
        beyond = true;
    } else {
        for &(lo, hi, i) in &b {
            if lo <= sr && sr < hi {
                let t = if hi > lo { (sr - lo) / (hi - lo) } else { 0.5 };
                dp = i as f64 + t;
                idx = Some(i);
                break;
            }
        }
    }
    let idx = match idx {
        Some(i) => i,
        None => {
            dp = 11.0;
            11
        }
    };
    let dp = round_n(dp, 2);
    let frac = round_n(dp - dp.trunc(), 2);
    let mut sub = if frac <= 0.20 {
        "Low"
    } else if frac <= 0.40 {
        "Mid-Low"
    } else if frac <= 0.60 {
        "Mid"
    } else if frac <= 0.80 {
        "Mid-High"
    } else {
        "High"
    };
    let mut tier = ORDER[idx].to_string();
    if idx <= 10 {
        tier.push_str(" Dan");
    }
    if beyond {
        tier = "Beyond Stellium".into();
        sub = "Beyond";
    }
    let common = parsed.bpm_common as f64;
    let bpm_val = if common != 0.0 { common } else { parsed.bpm };
    let bc = if common != 0.0 { common } else { bpm_val };
    let or = |v: f64| if v == 0.0 { bc } else { v };
    Ok(json!({
        "engine": "legacy",
        "native": true,
        "mode": "7k",
        "tier_7k": tier,
        "sublevel_7k": sub,
        "dp_7k": dp,
        "sr": round_n(sr, 2),
        "bpm": round_n(bpm_val, 1),
        "bpm_min": round0(or(parsed.bpm_min as f64)) as i64,
        "bpm_max": round0(or(parsed.bpm_max as f64)) as i64,
        "bpm_common": round0(bc) as i64,
        "od": round_n(parsed.od, 1),
        "note_count": d.note_count,
        "duration_s": d.drain_time_s,
        "warnings": [],
        "debug": {"sr_result": {"jbar_max": s.jbar_max, "pbar_max": s.pbar_max, "xbar_max": s.xbar_max, "abar_mean": s.abar_mean}},
        "error": null,
    }))
}
