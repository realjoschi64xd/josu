//! Port of DanOverlay `classifier.classify_family` (family and confidence only).

use std::sync::OnceLock;

use serde::Deserialize;

use super::features::Feats;
use super::num::{py_sum, round_n};
use super::sunny::PrimarySr;

#[derive(Deserialize)]
struct FitModel {
    features: Vec<String>,
    classes: Vec<String>,
    mean: Vec<f64>,
    scale: Vec<f64>,
    coef: Vec<Vec<f64>>,
    intercept: Vec<f64>,
}

fn fit_model() -> &'static FitModel {
    static M: OnceLock<FitModel> = OnceLock::new();
    M.get_or_init(|| {
        serde_json::from_str(include_str!("../../data/danoverlay/classifier_model.json"))
            .expect("classifier_model.json")
    })
}

#[derive(Clone, Debug)]
pub struct Family {
    pub family: String,
    pub confidence: f64,
}

pub fn classify_family(
    s: &PrimarySr,
    f: &Feats,
    bpm_dom: f64,
    drain_dom: f64,
    fitted: bool,
) -> Family {
    if fitted {
        let m = fit_model();
        let z: Vec<f64> = m
            .features
            .iter()
            .zip(m.mean.iter().zip(&m.scale))
            .map(|(k, (mu, sc))| (f.get(k) - mu) / if sc.abs() > 1e-9 { *sc } else { 1.0 })
            .collect();
        let raw: Vec<f64> = m
            .coef
            .iter()
            .zip(&m.intercept)
            .map(|(c, b)| b + py_sum(c.iter().zip(&z).map(|(a, x)| a * x)))
            .collect();
        let top = raw.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let ex: Vec<f64> = raw.iter().map(|r| (r - top).exp()).collect();
        let mut total = py_sum(ex.iter().copied());
        if total == 0.0 {
            total = 1.0;
        }
        let probs: Vec<f64> = ex.iter().map(|e| e / total).collect();
        let mut best = 0;
        for i in 1..probs.len() {
            if probs[i] > probs[best] {
                best = i;
            }
        }
        return Family {
            family: m.classes[best].clone(),
            confidence: round_n(probs[best], 3),
        };
    }

    let bpm = if bpm_dom != 0.0 {
        bpm_dom
    } else {
        f.get("bpm")
    };
    let drain_s = if drain_dom != 0.0 {
        drain_dom
    } else {
        f.get("duration_s")
    };
    let (jbar, pbar, xbar) = (s.jbar_max, s.pbar_max, s.xbar_max);
    let bar_total = jbar + pbar + 1.0;
    let jack_dom = jbar / bar_total;
    let stream_dom = pbar / bar_total;
    let tech_dom = if xbar + bar_total > 0.0 {
        xbar / (xbar + bar_total)
    } else {
        0.0
    };
    let peak_ratio = 1.0; // d83 is always 0 from the bridge

    let stream_purity = f.get("stream_purity");
    let jack_ratio_broad = f.get("jack_ratio");
    let jack_density = {
        let v = f.get("jack_density");
        if v != 0.0 {
            v
        } else {
            jack_ratio_broad
        }
    };
    let vibro_density = f.get("vibro_density");
    let density_cv = f.get("density_cv").min(2.0);
    let transition_var = f.get("transition_var");
    let (jump, hand, quad) = (
        f.get("jump_ratio"),
        f.get("hand_ratio"),
        f.get("quad_ratio"),
    );
    let nps_sustained = f.get("nps_sustained_top30");
    let nps_active_ratio = f.get("nps_active_ratio");
    let nps_active_cv = f.get("nps_active_cv");
    let chord_fraction = jump + hand + quad;
    let anchor_ratio = f.get("anchor_ratio");
    let pattern_irregularity = f.get("pattern_irregularity");
    let timing_irregularity = f.get("timing_irregularity");

    let is_rep = ((0.83 - transition_var).max(0.0) * 12.0).min(1.0);
    let jack_baseline = if bpm > 0.0 {
        (1.0 - (60000.0 / bpm) / 250.0).max(0.0).min(0.9)
    } else {
        0.3
    };
    let jack_excess = (jack_ratio_broad - jack_baseline).max(0.0);
    let bpm_signal = ((bpm - 140.0).max(0.0) / 80.0).min(1.5);

    let jack_score = is_rep * 50.0
        + jack_density * 45.0
        + chord_fraction * 20.0
        + jack_excess * 15.0
        + vibro_density * 20.0
        + anchor_ratio * 15.0
        + jack_dom * 10.0;
    let stream_score = stream_purity * 45.0 + (1.0 - chord_fraction * 3.0).max(0.0) * 15.0
        - chord_fraction * 12.0
        + stream_dom * 20.0
        + (1.0 - density_cv).max(0.0) * 15.0
        + (0.5 - jack_density).max(0.0) * 10.0;
    let tech_score = density_cv * 55.0
        + pattern_irregularity * 25.0
        + nps_active_cv * 20.0
        + tech_dom * 20.0
        + transition_var * 12.0
        + chord_fraction * 8.0;
    let speed_raw = bpm_signal * 42.0
        + stream_purity * 22.0
        + (1.0 - density_cv).max(0.0) * 10.0
        + (peak_ratio - 1.02f64).max(0.0) * 12.0;
    let speed_gate = (1.0 - chord_fraction * 1.8).max(0.25);
    let speed_reg = (1.0 - (density_cv - 0.30).max(0.0) * 2.5).max(0.5);
    let speed_score = speed_raw * speed_gate * speed_reg;
    let drain_gate = (drain_s - 60.0).max(0.0) / 120.0;
    let short_pen = (1.0 - drain_s / 90.0).max(0.0);
    let chord_req = ((chord_fraction - 0.15).max(0.0) / 0.20).min(1.0);
    let stamina_raw = drain_gate * 28.0 + chord_fraction * 25.0 - stream_purity * 20.0
        + nps_active_ratio * 12.0
        + (1.0 - density_cv).max(0.0) * 8.0
        + nps_sustained * 0.3
        + (drain_s / 150.0).min(1.0) * 12.0;
    let mut stamina_score = stamina_raw * chord_req * (1.0 - short_pen * 0.5).max(0.4);
    if is_rep > 0.15 {
        stamina_score *= (1.0 - is_rep * 0.7).max(0.3);
    }
    let scores = [
        ("stream", stream_score),
        ("jack", jack_score),
        ("tech", tech_score),
        ("speed", speed_score),
        ("stamina", stamina_score),
    ];
    let get = |k: &str| scores.iter().find(|s| s.0 == k).map(|s| s.1).unwrap_or(0.0);
    let mut ranked = scores.to_vec();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (top_family, top_score) = ranked[0];
    let second = ranked[1].1;
    let gap = top_score - second;
    let total = py_sum(ranked.iter().map(|r| r.1));
    let mut confidence = (gap / (total * 0.10).max(1.0)).min(1.0);
    let mut family = if confidence < 0.15 {
        confidence = confidence.max(0.1);
        "hybrid"
    } else {
        top_family
    };
    if (family == "hybrid" || family == "stream") && stream_purity < 0.75 {
        let (t, s2) = (get("tech"), get("stream"));
        if t > 0.0 && s2 > 0.0 && t / s2 > 0.75 {
            family = "tech";
            confidence = confidence.max(0.3);
        }
    }
    if family == "stream" && bpm >= 155.0 && stream_purity > 0.70 && chord_fraction < 0.30 {
        let (sp, s2) = (get("speed"), get("stream"));
        if sp > 0.0 && s2 > 0.0 && sp / s2 > 0.35 {
            family = "speed";
            confidence = confidence.max(0.25);
        }
    }
    if family == "jack" && s.total_notes_eff as f64 > 15000.0 {
        family = if get("stamina") > get("tech") {
            "stamina"
        } else {
            "hybrid"
        };
        confidence = confidence.min(0.5);
    }
    if (family == "stream" || family == "tech") && drain_s > 120.0 && chord_fraction > 0.25 {
        let st = get("stamina");
        if st > 0.0 && st > get("stream").max(get("tech")) * 0.85 {
            family = "stamina";
            confidence = confidence.max(0.35);
        }
    }
    if family != "tech"
        && family != "jack"
        && timing_irregularity > 0.4
        && jack_density > 0.08
        && 0.15 < chord_fraction
        && chord_fraction < 0.55
        && 0.40 < stream_purity
        && stream_purity < 0.85
    {
        let t = get("tech");
        let w = get(family);
        if t > 0.0 && w > 0.0 && t > w * 0.75 {
            family = "tech";
            confidence = confidence.max(0.35);
        }
    }
    Family {
        family: family.to_string(),
        confidence: round_n(confidence, 3),
    }
}
