//! Native port of the DanOverlay dan estimator (no Python, no external binaries).
//!
//! 4K maps with LN ratio <= 0.18 go through ISOR (Reform + Celestial); 7K and
//! LN-heavy maps go through the legacy engine (Reform, Celestial, Signicial,
//! Shoegazer, LN Course, 7K tiers), exactly like DanOverlay's default route.

pub mod classifier;
pub mod features;
pub mod isor;
pub mod legacy;
pub mod msd;
pub mod num;
pub mod parser;
pub mod rhythm;
pub mod strain;
pub mod sunny;

use serde_json::{json, Value};

use num::round_n;

#[derive(Debug)]
pub enum NativeError {
    Io(String),
    /// Map rejected by the parser / domain (not 4K/7K mania, empty, etc).
    Rejected(String),
    Analysis(String),
}

impl std::fmt::Display for NativeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NativeError::Io(e) => write!(f, "io: {e}"),
            NativeError::Rejected(e) => write!(f, "rejected: {e}"),
            NativeError::Analysis(e) => write!(f, "{e}"),
        }
    }
}

/// Which DanOverlay engine to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// DanOverlay's default: ISOR for 4K maps with LN ratio <= 0.18,
    /// legacy for 7K and LN-heavy maps.
    Default,
    /// Always the legacy engine (gives Signicial / Shoegazer / LN Course).
    Legacy,
    /// Default, plus Signicial / Shoegazer / LN Course from the legacy
    /// engine on maps that ISOR rated.
    AllSets,
}

/// Analyze raw .osu bytes at 1.0x NM with DanOverlay's default route.
pub fn analyze_bytes(bytes: &[u8]) -> Result<Value, NativeError> {
    analyze_bytes_with(bytes, Engine::Default)
}

pub fn analyze_bytes_with(bytes: &[u8], engine: Engine) -> Result<Value, NativeError> {
    let r = route(bytes, engine);
    if engine == Engine::AllSets && r.is_err() {
        // Like the sidecar's all-sets mode: if ISOR can't rate the map, use legacy.
        if let Ok(v) = route(bytes, Engine::Legacy) {
            return Ok(v);
        }
    }
    r
}

fn route(bytes: &[u8], engine: Engine) -> Result<Value, NativeError> {
    let text = parser::decode_ignore(bytes);
    let parsed = parser::parse_text(&text);
    if parsed.rejected {
        return Err(NativeError::Rejected(parsed.warnings.join("; ")));
    }
    let domain = parser::validate_domain(&parsed);
    let sunny = sunny::analyze_primary_sr(bytes);
    if domain.is_7k {
        let r = legacy::analyze_7k(&parsed, &domain, sunny).map_err(NativeError::Analysis)?;
        return Ok(if engine == Engine::Legacy {
            r
        } else {
            delegated(r, "7k_out_of_scope")
        });
    }
    let msd = msd::calc(&String::from_utf8_lossy(bytes));
    if engine == Engine::Legacy || domain.ln_ratio > 0.18 {
        let r = legacy::analyze_4k(&parsed, &domain, sunny, msd).map_err(NativeError::Analysis)?;
        return Ok(if engine == Engine::Legacy {
            r
        } else {
            delegated(r, "ln_ratio>0.18")
        });
    }
    let s = sunny
        .clone()
        .map_err(|e| NativeError::Analysis(format!("sunny_error: {e}")))?;
    let out = isor::analyze(&parsed, &domain, s, msd.clone());
    let mut v = payload(&parsed, &domain, &out);
    if engine == Engine::AllSets {
        if let Ok(l) = legacy::analyze_4k(&parsed, &domain, sunny, msd) {
            for k in ["signicial", "shoegazer", "ln_course"] {
                if v[k].is_null() {
                    v[k] = l[k].clone();
                }
            }
        }
    }
    Ok(v)
}

fn delegated(mut r: Value, why: &str) -> Value {
    r["engine_requested"] = json!("isor");
    r["isor_delegated_reason"] = json!(why);
    r
}

pub fn analyze_path(path: &std::path::Path, engine: Engine) -> Result<Value, NativeError> {
    let bytes = std::fs::read(path).map_err(|e| NativeError::Io(e.to_string()))?;
    analyze_bytes_with(&bytes, engine)
}

fn payload(p: &parser::Parsed, d: &parser::Domain, o: &isor::IsorOut) -> Value {
    let skills: serde_json::Map<String, Value> = match &o.msd {
        Some(m) => msd::SKILLS
            .iter()
            .enumerate()
            .map(|(i, k)| (k.to_string(), json!(m.skills[i])))
            .collect(),
        None => Default::default(),
    };
    let bpm = o.features.get("bpm");
    let or = |v: f64, d: f64| if v == 0.0 { d } else { v };
    let drain = d.drain_time_s;
    let nps = if drain > 0.0 {
        d.note_count as f64 / drain
    } else {
        0.0
    };
    let t = &o.triang;
    let mut warnings = p.warnings.clone();
    warnings.extend(d.warnings.iter().cloned());
    json!({
        "engine": "isor",
        "native": true,
        "dp": o.dp,
        "dan_label": o.dan_label,
        "dan_short": o.dan_short,
        "sublevel": o.sublevel,
        "confidence": or(o.family_confidence, 1.0),
        "sr": o.raw_sr,
        "family": o.family,
        "primary_role": o.family,
        "mod": "NM",
        "nps": round_n(nps, 1),
        "duration_s": drain,
        "note_count": d.note_count,
        "warnings": warnings,
        "error": null,
        "overall_msd": o.msd.as_ref().map(|m| m.overall).unwrap_or(0.0),
        "skillsets": skills,
        "celestial": isor::celestial_from_isor_dp(o.dp).to_json(),
        "signicial": null,
        "shoegazer": null,
        "ln_course": null,
        "ln_route": d.ln_route,
        "bpm": round_n(bpm, 1),
        "bpm_min": num::round0(or(p.bpm_min as f64, bpm)) as i64,
        "bpm_max": num::round0(or(p.bpm_max as f64, bpm)) as i64,
        "bpm_common": num::round0(or(p.bpm_common as f64, bpm)) as i64,
        "od": round_n(p.od, 1),
        "debug": {
            "sr_result": {"jbar_max": o.sunny.jbar_max, "pbar_max": o.sunny.pbar_max, "xbar_max": o.sunny.xbar_max, "abar_mean": o.sunny.abar_mean},
            "isor": {
                "weights": {"sr": t.weights[0], "choke": t.weights[1], "msd": t.weights[2]},
                "dp_sr": t.dp_sr, "dp_choke": t.dp_choke, "dp_msd": t.dp_msd,
                "sk_key": t.sk_key, "ridge_correction": o.ridge_correction, "modulated_sr": t.mod_sr,
                "choke": o.choke.choke, "burst_ratio": o.choke.burst_ratio,
            },
            "curve_stats": o.curve,
        },
    })
}
