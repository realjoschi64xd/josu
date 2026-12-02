//! Port of DanOverlay `isor_engine.analyze_beatmap_prototype` at rate 1.0 (NM),
//! plus `celestial_estimator.estimate_from_isor_dp`.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use super::classifier::classify_family;
use super::features::{extract_features, Feats};
use super::msd::Msd;
use super::num::{
    np_mean, np_percentile_sorted, np_std, np_sum, py_sum, round_n, search_left, sigmoid,
};
use super::parser::{Domain, Parsed, Row};
use super::rhythm::classify_from_parsed;
use super::strain::{biomech, BioRes, STREAMS};
use super::sunny::PrimarySr;

pub const DAN_ORDER: [&str; 20] = [
    "1st", "2nd", "3rd", "4th", "5th", "6th", "7th", "8th", "9th", "10th", "Alpha", "Beta",
    "Gamma", "Delta", "Epsilon", "Zeta", "Eta", "Theta", "Iota", "Kappa",
];

pub fn dan_display(short: &str) -> String {
    if short.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
        format!("{short} Dan")
    } else {
        short.to_string()
    }
}

pub fn sublevel(dp: f64) -> &'static str {
    let frac = round_n(dp - dp.floor(), 2);
    for (lo, hi, l) in [
        (0.0, 0.2, "Low"),
        (0.2, 0.4, "Mid-Low"),
        (0.4, 0.6, "Mid"),
        (0.6, 0.8, "Mid-High"),
        (0.8, 1.0, "High"),
    ] {
        if lo <= frac && frac <= hi {
            return l;
        }
    }
    "High"
}

pub fn tier_short(dp: f64) -> &'static str {
    let i = ((dp as i64) - 1).clamp(0, 19) as usize;
    DAN_ORDER[i]
}

type Ruler = Vec<(f64, f64, f64)>;

fn boundaries(means: &[f64]) -> Ruler {
    let n = means.len();
    (0..n)
        .map(|i| {
            let lo = if i > 0 {
                (means[i - 1] + means[i]) / 2.0
            } else {
                means[0] - (means[1] - means[0]) / 2.0
            };
            let hi = if i < n - 1 {
                (means[i] + means[i + 1]) / 2.0
            } else {
                means[n - 1] + (means[n - 1] - means[n - 2]) / 2.0
            };
            (lo, hi, (i + 1) as f64)
        })
        .collect()
}

fn interpolate(val: f64, b: &Ruler) -> f64 {
    if val < b[0].0 {
        let t = ((val - (b[0].0 - 1.0)) / 1.0).max(0.0);
        return 1.0 + t * 0.20;
    }
    if val >= b[b.len() - 1].1 {
        return 20.99;
    }
    for &(lo, hi, base) in b {
        if lo <= val && val < hi {
            return base + (val - lo) / (hi - lo).max(1e-6);
        }
    }
    20.0
}

fn isotonic(values: &[f64]) -> Vec<f64> {
    let mut blocks: Vec<Vec<f64>> = values.iter().map(|v| vec![*v]).collect();
    let mean = |b: &Vec<f64>| py_sum(b.iter().copied()) / b.len() as f64;
    let mut changed = true;
    while changed {
        changed = false;
        let mut i = 0;
        while i + 1 < blocks.len() {
            if mean(&blocks[i]) > mean(&blocks[i + 1]) {
                let nb = blocks.remove(i + 1);
                blocks[i].extend(nb);
                changed = true;
            } else {
                i += 1;
            }
        }
    }
    let mut out: Vec<f64> = Vec::new();
    for b in &blocks {
        let m = mean(b);
        for _ in 0..b.len() {
            let mut v = m;
            if let Some(&l) = out.last() {
                if v <= l {
                    v = l + 0.005;
                }
            }
            out.push(v);
        }
    }
    out
}

const SR_MEANS: [(&str, [f64; 20]); 5] = [
    (
        "jack",
        [
            2.34, 2.35, 3.17, 3.48, 3.98, 4.75, 4.97, 5.84, 5.85, 6.30, 6.45, 6.78, 6.95, 7.85,
            8.76, 9.35, 10.38, 10.96, 12.27, 13.13,
        ],
    ),
    (
        "speed",
        [
            2.94, 3.50, 3.78, 4.16, 4.86, 5.10, 5.25, 5.45, 5.70, 6.00, 6.55, 6.80, 7.45, 7.76,
            9.16, 9.55, 10.05, 10.67, 11.16, 12.05,
        ],
    ),
    (
        "stamina",
        [
            3.38, 3.48, 3.79, 4.69, 5.23, 5.65, 5.75, 6.15, 6.26, 6.45, 6.58, 6.88, 7.35, 7.85,
            8.92, 9.60, 9.96, 10.81, 11.66, 12.41,
        ],
    ),
    (
        "tech",
        [
            2.84, 3.08, 3.09, 3.90, 4.18, 4.50, 5.43, 5.69, 6.31, 6.55, 6.62, 6.85, 7.30, 8.17,
            9.22, 9.60, 10.25, 10.64, 11.69, 12.10,
        ],
    ),
    (
        "general",
        [
            2.94, 3.23, 3.51, 4.16, 4.71, 5.12, 5.36, 5.80, 6.00, 6.25, 6.50, 6.80, 7.35, 7.85,
            9.00, 9.40, 10.13, 10.74, 11.68, 12.25,
        ],
    ),
];
const CHOKE_MEANS: [(&str, [f64; 20]); 5] = [
    (
        "speed",
        [
            11.5, 13.0, 14.5, 16.0, 18.0, 18.5, 19.2, 19.8, 20.4, 21.0, 25.2, 26.5, 28.0, 30.0,
            31.8, 35.0, 36.5, 41.5, 45.0, 49.0,
        ],
    ),
    (
        "stamina",
        [
            12.9, 15.4, 15.5, 17.8, 23.0, 20.6, 22.3, 23.5, 24.5, 24.0, 24.4, 25.5, 28.5, 31.4,
            34.0, 38.6, 42.7, 40.3, 45.9, 50.0,
        ],
    ),
    (
        "jack",
        [
            10.5, 12.0, 10.5, 13.1, 14.3, 14.4, 17.9, 19.5, 20.5, 24.8, 24.8, 26.5, 27.2, 31.0,
            34.0, 35.2, 39.1, 45.0, 49.3, 53.7,
        ],
    ),
    (
        "tech",
        [
            10.5, 12.0, 10.5, 13.1, 14.3, 14.4, 17.9, 19.5, 20.5, 21.8, 22.5, 23.8, 26.0, 26.8,
            29.8, 36.0, 39.2, 39.3, 42.4, 46.6,
        ],
    ),
    (
        "general",
        [
            11.5, 13.5, 14.5, 16.0, 18.5, 19.5, 20.5, 21.5, 22.5, 22.8, 24.2, 25.0, 27.0, 30.0,
            32.5, 35.5, 38.5, 42.0, 46.0, 50.5,
        ],
    ),
];
const MSD_MEANS: [f64; 20] = [
    13.5, 15.5, 16.8, 18.5, 20.5, 22.0, 23.5, 24.8, 25.8, 26.8, 27.5, 28.5, 30.5, 33.0, 36.0, 37.8,
    40.5, 43.5, 46.5, 50.0,
];

struct Rulers {
    sr: HashMap<&'static str, Ruler>,
    choke: HashMap<&'static str, Ruler>,
    msd: Ruler,
    celestial: Ruler,
}

fn rulers() -> &'static Rulers {
    static R: OnceLock<Rulers> = OnceLock::new();
    R.get_or_init(|| {
        let sr = SR_MEANS.iter().map(|(k, m)| (*k, boundaries(m))).collect();
        let choke = CHOKE_MEANS
            .iter()
            .map(|(k, m)| {
                let mono: Vec<f64> = isotonic(m).into_iter().map(|v| round_n(v, 3)).collect();
                (*k, boundaries(&mono))
            })
            .collect();
        let cel: Value =
            serde_json::from_str(include_str!("../../data/danoverlay/celestial_ruler.json"))
                .unwrap();
        let means: Vec<f64> = cel["slot_means"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        Rulers {
            sr,
            choke,
            msd: boundaries(&MSD_MEANS),
            celestial: boundaries(&means),
        }
    })
}

// ── models ───────────────────────────────────────────────────────────────

fn vecf(v: &Value) -> Vec<f64> {
    v.as_array()
        .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0)).collect())
        .unwrap_or_default()
}

struct Lin {
    mean: Vec<f64>,
    scale: Vec<f64>,
    beta: Vec<f64>,
}

struct Ridge {
    high: Lin,
    rbf_mean: Vec<f64>,
    rbf_scale: Vec<f64>,
    rbf_centers: Vec<Vec<f64>>,
    rbf_gamma: f64,
    rbf_beta: Vec<f64>,
    rbf_b0: f64,
    p2_keys: Vec<String>,
    p2_alpha: f64,
    p2_mid: Lin,
    p2_gate: Lin,
    anchor_c: Vec<f64>,
    anchor_w: f64,
    anchor_a: Vec<f64>,
    lin_base: HashMap<String, Vec<f64>>,
    blend_k: f64,
    blend_x0: f64,
}

fn ridge() -> &'static Ridge {
    static M: OnceLock<Ridge> = OnceLock::new();
    M.get_or_init(|| {
        let m: Value =
            serde_json::from_str(include_str!("../../data/danoverlay/vsrg_ridge_model.json"))
                .unwrap();
        let lin = |v: &Value| Lin {
            mean: vecf(&v["mean"]),
            scale: vecf(&v["scale"]),
            beta: vecf(&v["beta"]),
        };
        let r = &m["rbf_low"];
        let p2 = &m["p2"];
        let an = &m["anchors"];
        Ridge {
            high: lin(&m["high"]),
            rbf_mean: vecf(&r["mean"]),
            rbf_scale: vecf(&r["scale"]),
            rbf_centers: r["centers"].as_array().unwrap().iter().map(vecf).collect(),
            rbf_gamma: r["gamma"].as_f64().unwrap(),
            rbf_beta: vecf(&r["beta"]),
            rbf_b0: r["beta0"].as_f64().unwrap_or(0.0),
            p2_keys: p2["texture_keys"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| k.as_str().unwrap().to_string())
                .collect(),
            p2_alpha: p2["alpha"].as_f64().unwrap_or(0.0),
            p2_mid: lin(&p2["mid"]),
            p2_gate: lin(&p2["gate"]),
            anchor_c: vecf(&an["centers"]),
            anchor_w: an["w"].as_f64().filter(|w| *w != 0.0).unwrap_or(0.5),
            anchor_a: vecf(&an["coef"]),
            lin_base: m["lin_base"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), vecf(v)))
                .collect(),
            blend_k: m["lin_blend"]["k"].as_f64().unwrap_or(8.0),
            blend_x0: m["lin_blend"]["x0"].as_f64().unwrap_or(11.0),
        }
    })
}

struct Rice {
    gate: (f64, f64),
    feature_names: Vec<String>,
    curve_names: Vec<String>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    base: f64,
    lr: f64,
    /// node: (feature, threshold, left, right, value, is_leaf)
    trees: Vec<Vec<(usize, f64, usize, usize, f64, bool)>>,
}

fn rice() -> &'static Rice {
    static M: OnceLock<Rice> = OnceLock::new();
    M.get_or_init(|| {
        let m: Value =
            serde_json::from_str(include_str!("../../data/danoverlay/rice_model.json")).unwrap();
        let names = |v: &Value| {
            v.as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_str().unwrap().to_string())
                .collect()
        };
        let g = vecf(&m["gate"]);
        let trees = m["trees"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                t.as_array()
                    .unwrap()
                    .iter()
                    .map(|n| {
                        let a = n.as_array().unwrap();
                        let leaf = match &a[5] {
                            Value::Bool(b) => *b,
                            v => v.as_f64().unwrap_or(0.0) != 0.0,
                        };
                        let u = |v: &Value| v.as_f64().unwrap_or(0.0).max(0.0) as usize;
                        (
                            u(&a[0]),
                            a[1].as_f64().unwrap_or(0.0),
                            u(&a[2]),
                            u(&a[3]),
                            a[4].as_f64().unwrap_or(0.0),
                            leaf,
                        )
                    })
                    .collect()
            })
            .collect();
        Rice {
            gate: (g[0], g[1]),
            feature_names: names(&m["feature_names"]),
            curve_names: names(&m["curve_names"]),
            mean: vecf(&m["mean"]),
            scale: vecf(&m["scale"]),
            base: m["base"].as_f64().unwrap(),
            lr: m["learning_rate"].as_f64().unwrap(),
            trees,
        }
    })
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    let mut s = 0.0;
    for (x, y) in a.iter().zip(b) {
        s += x * y;
    }
    s
}

// ── stages ───────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct Choke {
    pub choke: f64,
    pub mean_nps: f64,
    pub burst_ratio: f64,
    pub min_col_delta: f64,
    pub jack_burst_density: f64,
}

pub fn choke_info(notes: &[(i64, i64)], drain_s: f64) -> Choke {
    if notes.is_empty() || drain_s <= 0.0 {
        return Choke {
            burst_ratio: 1.0,
            min_col_delta: 9999.0,
            ..Default::default()
        };
    }
    let times: Vec<i64> = notes.iter().map(|n| n.0).collect();
    let (tmin, tmax) = (times[0], times[times.len() - 1]);
    let total = notes.len();
    let mean_nps = total as f64 / drain_s.max(1.0);
    let (mut mx, mut l, mut r) = (0usize, 0usize, 0usize);
    let mut t = tmin;
    while t <= tmax {
        while l < times.len() && times[l] < t {
            l += 1;
        }
        while r < times.len() && times[r] <= t + 10000 {
            r += 1;
        }
        mx = mx.max(r - l);
        t += 250;
    }
    let choke = mx as f64 / 10.0;
    let burst = choke / mean_nps.max(1.0);
    let mut cols: Vec<(i64, Vec<i64>)> = Vec::new();
    for &(tv, c) in notes {
        match cols.iter_mut().find(|e| e.0 == c) {
            Some(e) => e.1.push(tv),
            None => cols.push((c, vec![tv])),
        }
    }
    let mut min_d: Option<i64> = None;
    let mut jb = 0usize;
    for (_, ts) in &mut cols {
        ts.sort();
        for i in 1..ts.len() {
            let d = ts[i] - ts[i - 1];
            min_d = Some(min_d.map_or(d, |m| m.min(d)));
            if d as f64 <= 120.0 {
                jb += 1;
            }
        }
    }
    Choke {
        choke: round_n(choke, 2),
        mean_nps: round_n(mean_nps, 2),
        burst_ratio: round_n(burst, 3),
        min_col_delta: round_n(min_d.map(|d| d as f64).unwrap_or(9999.0), 1),
        jack_burst_density: round_n(jb as f64 / (total as f64).max(1.0), 3),
    }
}

fn softplus(x: f64, beta: f64) -> f64 {
    let z = beta * x;
    if z > 50.0 {
        return x;
    }
    if z < -50.0 {
        return z.exp() / beta;
    }
    z.exp().ln_1p() / beta
}

#[derive(Clone, Debug, Default)]
pub struct Triang {
    pub dp: f64,
    pub mod_sr: f64,
    pub dp_sr: f64,
    pub dp_choke: f64,
    pub dp_msd: f64,
    pub sk_key: &'static str,
    pub weights: [f64; 3],
}

pub fn triangulate(
    raw_sr: f64,
    s: &PrimarySr,
    ch: &Choke,
    msd: Option<&Msd>,
    family: &str,
    f: &Feats,
) -> Triang {
    let r = rulers();
    let choke = ch.choke;
    let burst = ch.burst_ratio;
    let jbar = s.jbar_max;
    let mut d_burst = 0.08 * sigmoid(burst, 5.0, 1.35) * sigmoid(jbar, 0.08, 60.0);
    let jack_family = if matches!(family, "jack" | "tech" | "hybrid") {
        1.0
    } else {
        0.0
    };
    let jack_gate = jack_family * sigmoid(jbar, 0.5, 55.0);
    let jack_factor = sigmoid(jbar, 0.10, 70.0);
    let mut d_jack = 0.05 * jack_factor * (ch.jack_burst_density * 2.0).min(1.0) * jack_gate;
    let spike = (0.40 * sigmoid(raw_sr, 2.0, 9.7) * softplus(1.15 - burst, 20.0)).min(0.06);
    let mara = sigmoid(f.get("duration_s"), 0.02, 200.0);
    let cv_pen = 1.0 - (f.get("density_cv") / 0.4).min(1.0);
    let d_mara = 0.08 * mara * cv_pen;
    let d_fat = 0.12f64.min(spike + d_mara);
    let mut d_bpm =
        0.06 * sigmoid(f.get("stream_purity"), 20.0, 0.85) * sigmoid(f.get("bpm"), 0.08, 200.0);
    let taper = (1.0 - (raw_sr - 9.0).max(0.0) * 0.12).max(0.25);
    d_burst *= taper;
    d_jack *= taper;
    d_bpm *= taper;
    let mod_sr = raw_sr * (1.0 + d_burst + d_jack + d_bpm - d_fat);

    let jump = f.get("jump_ratio");
    let jd = f.get("jack_density");
    let fam = family.to_lowercase();
    let jg = sigmoid(jbar, 0.5, 55.0);
    let jdg = sigmoid(jd, 40.0, 0.15);
    let mut sk: Vec<(&'static str, f64)> = if fam.contains("jack") {
        vec![("jack", 1.0)]
    } else if fam.contains("tech") {
        vec![("jack", jg), ("tech", 1.0 - jg)]
    } else {
        let rescue = 1.0 - (1.0 - jg) * (1.0 - jdg);
        let (t, lo) = if fam == "stream" || fam == "speed" {
            (sigmoid(jump, 12.0, 0.35), "speed")
        } else if fam == "chordstream" || fam == "stamina" {
            (sigmoid(jump, 12.0, 0.25), "speed")
        } else {
            (sigmoid(jump, 12.0, 0.35), "general")
        };
        vec![
            (lo, (1.0 - t) * (1.0 - rescue)),
            ("stamina", t * (1.0 - rescue)),
            ("jack", rescue),
        ]
    };
    let mut tot = py_sum(sk.iter().map(|e| e.1));
    if tot <= 1e-9 {
        sk = vec![("general", 1.0)];
        tot = 1.0;
    }
    for e in sk.iter_mut() {
        e.1 /= tot;
    }
    let mut sk_key = sk[0].0;
    let mut best = sk[0].1;
    for e in &sk[1..] {
        if e.1 > best {
            best = e.1;
            sk_key = e.0;
        }
    }
    let (mut dp_sr, mut dp_choke) = (0.0, 0.0);
    for &(k, w) in &sk {
        if w <= 1e-9 {
            continue;
        }
        dp_sr += w * interpolate(mod_sr, &r.sr[k]);
        dp_choke += w * interpolate(choke, &r.choke[k]);
    }
    let (dp_msd, has_msd) = match msd {
        Some(m) => (interpolate(m.overall, &r.msd), true),
        None => (dp_sr, false),
    };
    let (w_sr, w_ch, w_msd) = if has_msd {
        let cf = sigmoid(13.0 - choke, 1.0, 0.0);
        let ss = sigmoid(raw_sr - 3.0, 2.0, 0.0);
        let w_sr = (0.50 + 0.25 * cf * ss).min(0.80);
        let dis = sigmoid((dp_sr - dp_choke).abs() - 1.2, 2.0, 0.0);
        let w_msd = (0.20 + 0.15 * dis).min(0.35);
        let w_ch = (1.0 - w_sr - w_msd - 0.0).max(0.05);
        let t = w_sr + w_ch + w_msd + 0.0;
        (w_sr / t, w_ch / t, w_msd / t)
    } else {
        (0.60, 0.40, 0.0)
    };
    let mut raw = w_sr * dp_sr + w_ch * dp_choke + w_msd * dp_msd;
    let low_gate = sigmoid(4.5 - raw, 4.0, 0.0);
    let ldf = sigmoid(16.0 - choke, 0.5, 2.0);
    raw = (raw - 0.20 * low_gate * ldf * (raw - 1.5).max(0.0)).max(1.0);
    let hand = f.get("hand_ratio");
    let win = sigmoid(raw - 9.8, 8.0, 0.0) * sigmoid(12.8 - raw, 8.0, 0.0);
    let a_sig = sigmoid(choke, 3.0, 25.2) * sigmoid(hand, 20.0, 0.15);
    let b_sig = sigmoid(choke, 3.0, 27.2);
    let c_sig = sigmoid(hand, 25.0, 0.12) - 0.5;
    raw += win * (0.20 * a_sig + 0.25 * b_sig + 0.35 * c_sig);
    Triang {
        dp: round_n(raw, 2),
        mod_sr: round_n(mod_sr, 4),
        dp_sr: round_n(dp_sr, 2),
        dp_choke: round_n(dp_choke, 2),
        dp_msd: round_n(dp_msd, 2),
        sk_key,
        weights: [round_n(w_sr, 3), round_n(w_ch, 3), round_n(w_msd, 3)],
    }
}

pub fn mask_entropy(rows: &[Row]) -> f64 {
    let masks: Vec<u32> = rows
        .iter()
        .map(|r| {
            r.cols
                .iter()
                .fold(0u32, |m, &c| m | (1u32.checked_shl(c as u32).unwrap_or(0)))
        })
        .collect();
    if masks.len() < 10 {
        return 0.0;
    }
    let mut idx: HashMap<(u32, u32), usize> = HashMap::new();
    let mut counts: Vec<usize> = Vec::new();
    for w in masks.windows(2) {
        let i = *idx.entry((w[0], w[1])).or_insert_with(|| {
            counts.push(0);
            counts.len() - 1
        });
        counts[i] += 1;
    }
    let tot = masks.len() - 1;
    let mut h = 0.0;
    for &v in &counts {
        let p = v as f64 / tot as f64;
        h -= p * p.log2();
    }
    let denom = (tot.min(225) as f64).log2();
    if denom > 0.0 {
        h / denom
    } else {
        0.0
    }
}

struct Sub<'a> {
    t: &'a Triang,
    raw_sr: f64,
    ti: f64,
    burst: f64,
    dur: f64,
    quad: f64,
    hand: f64,
    choke: f64,
    bpm: f64,
}

const STAT_KEYS: [&str; 9] = [
    "chord_rate",
    "three_rate",
    "overlap_rate",
    "rotation_rate",
    "fast_jack_rate",
    "anchor_rate",
    "hand_bias",
    "avg_nps",
    "active_duration_s",
];
const SUSTAIN_KEYS: [&str; 15] = [
    "nps1k_q50",
    "nps1k_q75",
    "nps1k_q90",
    "nps4k_q50",
    "nps4k_q75",
    "nps4k_q90",
    "nps1k_flatness",
    "log_nps1k_mean",
    "dt_row_q25",
    "dt_row_q50",
    "dt_row_q75",
    "dt_hand_q25",
    "dt_hand_median",
    "dt_same_q25",
    "dt_same_median",
];

fn or(v: f64, d: f64) -> f64 {
    if v == 0.0 {
        d
    } else {
        v
    }
}

fn ridge_vector(
    bio: &BioRes,
    msd: Option<&Msd>,
    s: &PrimarySr,
    purity: f64,
    sub: &Sub,
) -> Vec<f64> {
    let agg = |i: usize| bio.summaries.get(i).map(|x| x.aggregate).unwrap_or(0.0);
    let q97 = |i: usize| bio.summaries.get(i).map(|x| x.q97).unwrap_or(0.0);
    let st = |k: &str| bio.stat(k);
    let m = |k: &str| msd.map(|m| m.get(k)).unwrap_or(0.0);
    let mut v: Vec<f64> = (0..STREAMS.len()).map(agg).collect();
    let (speed_agg, jack_agg, cj_agg, stam_agg) = (agg(0), agg(2), agg(3), agg(5));
    let log_raw = bio.raw_agg.max(0.0).ln_1p();
    v.push(log_raw);
    for k in STAT_KEYS {
        v.push(st(k));
    }
    for i in 0..STREAMS.len() {
        v.push(q97(i));
    }
    let roles = [
        m("jackspeed").max(m("chordjack")),
        m("stream").max(m("jumpstream")),
        0.7 * m("stamina") + 0.3 * m("handstream"),
        m("technical"),
    ];
    let total = or(py_sum(roles.iter().copied()), 1.0);
    for r in roles {
        v.push(r / total);
    }
    v.extend([s.jbar_max, s.pbar_max, s.xbar_max, s.abar_mean]);
    v.push(m("overall"));
    for k in super::msd::SKILLS {
        v.push(m(k));
    }
    let t = sub.t;
    let br = or(sub.burst, 1.0);
    v.extend([
        st("chord_rate") * st("fast_jack_rate"),
        st("overlap_rate") * st("rotation_rate"),
        jack_agg / (cj_agg + 1e-6),
        speed_agg * purity,
        st("anchor_imbalance"),
        st("peak_to_sustain_gap"),
        st("break_density"),
        st("fast_jack_rate") * (100.0 / (st("same_hand_q10") + 10.0)),
        st("rotation_rate") * sub.ti,
        br * st("peak_to_sustain_gap"),
        st("avg_nps") * sub.dur / 60.0,
        sub.quad * sub.hand,
        st("rotation_rate") * (1.0 - st("overlap_rate")),
        sub.choke / (st("avg_nps") + 1.0),
        (t.dp_sr - t.dp_msd).abs(),
    ]);
    let (dp_sr, dp_choke, dp_msd, mod_sr, raw_sr) =
        (t.dp_sr, t.dp_choke, t.dp_msd, t.mod_sr, sub.raw_sr);
    let (jbar, pbar) = (s.jbar_max, s.pbar_max);
    let mo = m("overall");
    v.extend([
        log_raw.max(0.0).sqrt(),
        log_raw.powi(2),
        raw_sr / (dp_sr + 1e-6),
        dp_choke / (dp_msd + 1e-6),
        mod_sr - raw_sr,
        (dp_sr + dp_choke + dp_msd) / 3.0,
        (dp_msd - dp_sr).max(0.0),
        (dp_sr - dp_msd).max(0.0),
        (dp_choke - dp_sr).max(0.0),
        (jbar - pbar).abs(),
        jbar / (pbar + 1e-6),
        mo / (raw_sr * 3.5 + 1e-6),
    ]);
    let bpm = or(sub.bpm, 180.0);
    let bx = (bpm - 240.0).max(0.0) / 100.0;
    v.extend([
        bx,
        bx * stam_agg,
        bx * speed_agg,
        stam_agg / (dp_choke + 1e-6),
        jack_agg / (dp_choke + 1e-6),
        speed_agg / (dp_sr + 1e-6),
    ]);
    let dur = or(sub.dur, 120.0);
    let avg_nps = st("avg_nps");
    v.extend([
        (dp_choke - dp_sr) * purity,
        (dp_msd - dp_sr) * purity,
        dur.max(0.0).ln_1p() / 180.0f64.ln_1p(),
        bpm / (avg_nps * 12.0 + 1e-6),
    ]);
    v.extend([dp_sr, dp_choke, dp_msd, mod_sr, raw_sr]);
    let q10 = st("same_hand_q10");
    v.push(((q10 - 60.0) / 40.0).clamp(0.0, 1.0));
    for k in SUSTAIN_KEYS {
        v.push(st(k));
    }
    v
}

fn apply_ridge(
    base: f64,
    bio: &BioRes,
    msd: Option<&Msd>,
    s: &PrimarySr,
    purity: f64,
    sub: &Sub,
    tex: &Feats,
    entropy: f64,
) -> (f64, f64) {
    let m = ridge();
    let v = ridge_vector(bio, msd, s, purity, sub);
    if v.len() != m.high.mean.len() {
        return (base, 0.0);
    }
    let xh: Vec<f64> = v
        .iter()
        .zip(m.high.mean.iter().zip(&m.high.scale))
        .map(|(x, (mu, sd))| (x - mu) / sd)
        .collect();
    let mut corr_h = (dot(&xh, &m.high.beta) + 0.0).clamp(-1.0, 1.0);
    let mut vl = v.clone();
    vl.push(entropy);
    if vl.len() != m.rbf_mean.len() {
        return (base, 0.0);
    }
    let z: Vec<f64> = vl
        .iter()
        .zip(m.rbf_mean.iter().zip(&m.rbf_scale))
        .map(|(x, (mu, sd))| (x - mu) / sd)
        .collect();
    let mut feat = z.clone();
    for c in &m.rbf_centers {
        let d: Vec<f64> = z.iter().zip(c).map(|(a, b)| (a - b) * (a - b)).collect();
        feat.push((-m.rbf_gamma * np_sum(&d)).exp());
    }
    let corr_l = (dot(&feat, &m.rbf_beta) + m.rbf_b0).clamp(-1.0, 1.0);
    let gate = sigmoid(base, 4.0, 10.0);
    let mut vx = v.clone();
    for k in &m.p2_keys {
        vx.push(tex.get(k));
    }
    if vx.len() == m.p2_mid.mean.len() && m.p2_alpha > 0.0 {
        let n = m.p2_mid.beta.len() - 1;
        let xm: Vec<f64> = vx
            .iter()
            .zip(m.p2_mid.mean.iter().zip(&m.p2_mid.scale))
            .map(|(x, (mu, sd))| (x - mu) / sd)
            .collect();
        let cm = (dot(&xm, &m.p2_mid.beta[..n]) + m.p2_mid.beta[n]).clamp(-1.0, 1.0);
        let mut vg = vx.clone();
        vg.push(base);
        vg.push(base * base / 10.0);
        if vg.len() == m.p2_gate.mean.len() {
            let ng = m.p2_gate.beta.len() - 1;
            let xg: Vec<f64> = vg
                .iter()
                .zip(m.p2_gate.mean.iter().zip(&m.p2_gate.scale))
                .map(|(x, (mu, sd))| (x - mu) / sd)
                .collect();
            let lg = (dot(&xg, &m.p2_gate.beta[..ng]) + m.p2_gate.beta[ng]).clamp(-30.0, 30.0);
            let p = 1.0 / (1.0 + (-lg).exp());
            corr_h = (1.0 - m.p2_alpha * p) * corr_h + m.p2_alpha * p * cm;
        }
    }
    let corr = gate * corr_h + (1.0 - gate) * corr_l;
    (round_n(base + corr, 2), round_n(corr, 3))
}

pub fn curve_stats(values: &[f64], times: &[f64]) -> HashMap<&'static str, f64> {
    let mut out = HashMap::new();
    if values.len() < 20 {
        return out;
    }
    let pos: Vec<f64> = values.iter().copied().filter(|&v| v > 0.0).collect();
    if pos.len() < 20 {
        return out;
    }
    let mean = np_mean(&pos);
    let std = np_std(&pos);
    let mut sorted = pos.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let pc = |q| np_percentile_sorted(&sorted, q);
    let p95 = pc(95.0);
    out.insert("curve_mean", round_n(mean, 4));
    out.insert("curve_p50", round_n(pc(50.0), 4));
    out.insert("curve_p90", round_n(pc(90.0), 4));
    out.insert("curve_p95", round_n(p95, 4));
    out.insert("curve_p99", round_n(pc(99.0), 4));
    out.insert("curve_max", round_n(sorted[sorted.len() - 1], 4));
    out.insert(
        "curve_cv",
        if mean > 1e-9 {
            round_n(std / mean, 4)
        } else {
            0.0
        },
    );
    out.insert(
        "curve_peak_ratio",
        if mean > 1e-9 {
            round_n(p95 / mean, 4)
        } else {
            0.0
        },
    );
    let total = np_sum(&pos);
    let top = (pos.len() / 10).max(1);
    out.insert(
        "curve_top10_share",
        if total > 1e-9 {
            round_n(np_sum(&sorted[sorted.len() - top..]) / total, 4)
        } else {
            0.0
        },
    );
    if !times.is_empty() && times.len() == values.len() {
        let mut dt = vec![0.0; times.len()];
        for i in 1..times.len() {
            dt[i] = (times[i] - times[i - 1]).max(0.0);
        }
        let sel: Vec<usize> = (0..values.len()).filter(|&i| values[i] > 0.0).collect();
        let dsel: Vec<f64> = sel.iter().map(|&i| dt[i]).collect();
        if !sel.is_empty() && np_sum(&dsel) > 0.0 {
            let mut order: Vec<usize> = (0..sel.len()).collect();
            order.sort_by(|&a, &b| values[sel[a]].total_cmp(&values[sel[b]]));
            let w: Vec<f64> = order.iter().map(|&i| dsel[i]).collect();
            let ws = np_sum(&w);
            let mut acc = 0.0;
            let cum: Vec<f64> = w
                .iter()
                .map(|x| {
                    acc += x;
                    acc / ws
                })
                .collect();
            let i = search_left(&cum, 0.90).min(order.len() - 1);
            out.insert("curve_tw_p90", round_n(values[sel[order[i]]], 4));
        }
    }
    let third = (pos.len() / 3).max(1);
    let head = np_mean(&pos[..third]);
    let tail = np_mean(&pos[pos.len() - third..]);
    if head > 1e-9 {
        out.insert("curve_late_ratio", round_n(tail / head, 4));
    }
    out
}

fn rice_predict(vec: &[f64]) -> f64 {
    let m = rice();
    let mut total = 0.0;
    for nodes in &m.trees {
        let mut i = 0;
        while !nodes[i].5 {
            let n = nodes[i];
            i = if vec[n.0] <= n.1 { n.2 } else { n.3 };
        }
        total += nodes[i].4;
    }
    m.base + total * m.lr
}

#[derive(Clone, Debug)]
pub struct Celestial {
    pub tier: &'static str,
    pub category: &'static str,
    pub short: String,
    pub label: String,
    pub confidence: f64,
    pub dp_celestial: f64,
    pub beyond: bool,
}

const TIERS: [(&str, &str); 7] = [
    ("Beginner", "B"),
    ("Intermediate", "Int"),
    ("Expert", "E"),
    ("Mastery", "M"),
    ("Ascension", "A"),
    ("Transcendence", "T"),
    ("Singularity", "S"),
];
const CATS: [&str; 5] = ["I", "II", "III", "IV", "V"];

pub fn celestial_slot(dp: f64) -> (&'static str, &'static str, &'static str) {
    let idx = ((dp as i64) - 1).clamp(0, 34) as usize;
    let (t, s) = TIERS[idx / 5];
    (t, CATS[idx % 5], s)
}

pub fn celestial_from_isor_dp(dp: f64) -> Celestial {
    let b = &rulers().celestial;
    let mut t = 0.5;
    let (cel, beyond);
    if dp < b[0].0 {
        cel = 1.0;
        beyond = false;
        t = 0.0;
    } else if dp >= b[b.len() - 1].1 {
        cel = 35.99f64.min(35.0 + (dp - b[b.len() - 1].1) / 2.0);
        beyond = true;
        t = 1.0;
    } else {
        let mut c = 1.0;
        for &(lo, hi, slot) in b {
            if lo <= dp && dp < hi {
                t = (dp - lo) / (hi - lo).max(1e-6);
                c = slot + t;
                break;
            }
        }
        cel = c;
        beyond = false;
    }
    let dpc = cel.clamp(0.5, 35.99);
    let (tier, cat, short) = celestial_slot(dpc);
    let frac = t.clamp(0.0, 1.0);
    let conf = round_n(
        (0.5 * (1.0 + (std::f64::consts::PI * (frac - 0.5) * 2.0).cos())).clamp(0.1, 1.0),
        3,
    );
    Celestial {
        tier,
        category: cat,
        short: format!("{short}-{cat}"),
        label: format!("{tier} {cat}"),
        confidence: conf,
        dp_celestial: round_n(dpc, 3),
        beyond,
    }
}

impl Celestial {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "tier": self.tier, "category": self.category, "short": self.short, "label": self.label,
            "confidence": round_n(self.confidence, 3), "dp_celestial": round_n(self.dp_celestial, 3), "beyond": self.beyond,
        })
    }
}

#[derive(Clone, Debug)]
pub struct IsorOut {
    pub dp: f64,
    pub dan_short: &'static str,
    pub dan_label: String,
    pub sublevel: &'static str,
    pub family: String,
    pub family_confidence: f64,
    pub raw_sr: f64,
    pub triang: Triang,
    pub ridge_correction: f64,
    pub choke: Choke,
    pub features: Feats,
    pub msd: Option<Msd>,
    pub sunny: PrimarySr,
    pub curve: HashMap<&'static str, f64>,
}

pub fn analyze(parsed: &Parsed, domain: &Domain, sunny: PrimarySr, msd: Option<Msd>) -> IsorOut {
    let drain_s = parsed.drain_time_s;
    let features = extract_features(parsed);
    let bio = biomech(&parsed.rows);
    let ch = choke_info(&parsed.notes, drain_s);
    let raw_sr = sunny.sr;
    let cls = if raw_sr < 7.0 {
        let c = classify_from_parsed(parsed);
        if c.confidence < 0.10 {
            classify_family(&sunny, &features, domain.bpm, domain.drain_time_s, false)
        } else {
            super::classifier::Family {
                family: c.family.to_string(),
                confidence: c.confidence,
            }
        }
    } else {
        classify_family(&sunny, &features, domain.bpm, domain.drain_time_s, false)
    };
    let disp = classify_family(&sunny, &features, domain.bpm, domain.drain_time_s, true);
    let (family_display, conf_display) = if !disp.family.is_empty() {
        (disp.family.clone(), disp.confidence)
    } else {
        (cls.family.clone(), cls.confidence)
    };

    let mut tri = triangulate(raw_sr, &sunny, &ch, msd.as_ref(), &cls.family, &features);
    let rm = ridge();
    let coef = rm
        .lin_base
        .get(tri.sk_key)
        .or_else(|| rm.lin_base.get("general"))
        .unwrap();
    let base_lin = coef[0] + coef[1] * tri.dp_sr + coef[2] * tri.dp_choke + coef[3] * tri.dp_msd;
    let w = sigmoid(tri.dp, rm.blend_k, rm.blend_x0);
    let mut base = w * base_lin + (1.0 - w) * tri.dp;
    if base > 18.8 {
        let mut gt = ((base - 18.8) / (19.2 - 18.8)).min(1.0);
        gt = 0.5 * (1.0 - (std::f64::consts::PI * gt).cos());
        let lift = (20.2 - tri.dp_sr).max(0.0).min(0.6);
        base = gt * (tri.dp_sr + lift) + (1.0 - gt) * base;
    }
    let (mut dp_ridge, mut ridge_corr) = (base, 0.0);
    if domain.ln_ratio <= 0.18 && base >= 1.2 {
        if let Some(bio) = &bio {
            let sub = Sub {
                t: &tri,
                raw_sr,
                ti: features.get("timing_irregularity"),
                burst: ch.burst_ratio,
                dur: drain_s,
                quad: features.get("quad_ratio"),
                hand: features.get("hand_ratio"),
                choke: ch.choke,
                bpm: parsed.bpm,
            };
            let ent = mask_entropy(&parsed.rows);
            (dp_ridge, ridge_corr) = apply_ridge(
                base,
                bio,
                msd.as_ref(),
                &sunny,
                features.get("stream_purity"),
                &sub,
                &features,
                ent,
            );
        }
    }
    dp_ridge = dp_ridge.min(20.99);
    let mut h = 0.0;
    for (c, a) in rm.anchor_c.iter().zip(&rm.anchor_a) {
        h += a * (-((base - c) / rm.anchor_w).powi(2)).exp();
    }
    dp_ridge = (dp_ridge + h).max(0.0).min(20.99);
    tri.dp = round_n(dp_ridge, 2);

    let curve = curve_stats(&sunny.graph_values, &sunny.graph_times);
    let rc = rice();
    let cur = tri.dp;
    if rc.gate.0 <= cur && cur < rc.gate.1 {
        let mut vals = vec![tri.dp_sr, tri.dp_msd, tri.dp_choke, cur];
        for n in &rc.feature_names {
            vals.push(features.get(n));
        }
        for n in &rc.curve_names {
            vals.push(curve.get(n.as_str()).copied().unwrap_or(0.0));
        }
        let vec: Vec<f64> = vals
            .iter()
            .enumerate()
            .map(|(i, v)| (v - rc.mean[i]) / if rc.scale[i] != 0.0 { rc.scale[i] } else { 1.0 })
            .collect();
        let pred = rice_predict(&vec);
        tri.dp = round_n((pred + 0.5).max(0.0).min(20.99), 2);
    }
    let short = tier_short(tri.dp);
    IsorOut {
        dp: tri.dp,
        dan_short: short,
        dan_label: dan_display(short),
        sublevel: sublevel(tri.dp),
        family: family_display,
        family_confidence: conf_display,
        raw_sr,
        triang: tri,
        ridge_correction: ridge_corr,
        choke: ch,
        features,
        msd,
        sunny,
        curve,
    }
}
