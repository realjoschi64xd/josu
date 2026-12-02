//! `parity_dump <maps.txt> <out.jsonl>`: for each .osu path (one per line),
//! writes one JSON line with the native estimator's intermediate stages, for
//! tools/parity/compare.py. With no arguments it reads stdin and writes stdout.
use std::io::{BufRead, BufReader, Write};

use josu_core::danov::{self, isor, msd, parser, strain, sunny};
use serde_json::{json, Value};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let input: Box<dyn BufRead> = match args.first() {
        Some(p) => Box::new(BufReader::new(std::fs::File::open(p).expect("maps file"))),
        None => Box::new(std::io::stdin().lock()),
    };
    let mut out: Box<dyn Write> = match args.get(1) {
        Some(p) => Box::new(std::io::BufWriter::new(
            std::fs::File::create(p).expect("output file"),
        )),
        None => Box::new(std::io::stdout().lock()),
    };
    for line in input.lines() {
        let path = line.unwrap();
        let path = path.trim();
        if path.is_empty() {
            continue;
        }
        let v = run(path).unwrap_or_else(|e| json!({"error": e}));
        let mut o = serde_json::Map::new();
        o.insert("path".into(), json!(path));
        if let Value::Object(m) = v {
            o.extend(m);
        }
        writeln!(out, "{}", Value::Object(o)).unwrap();
    }
}

fn run(path: &str) -> Result<Value, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let p = parser::parse_text(&parser::decode_ignore(&bytes));
    let mut st = serde_json::Map::new();
    st.insert("parsed".into(), json!({"note_count": p.note_count, "rows": p.rows.len(), "ln_count": p.ln_count, "ln_ratio": p.ln_ratio,
        "drain_time_s": p.drain_time_s, "bpm": p.bpm, "bpm_min": p.bpm_min, "bpm_max": p.bpm_max, "bpm_common": p.bpm_common, "od": p.od,
        "keycount_native": p.keycount_native, "rejected": p.rejected}));
    if p.rejected {
        return Ok(json!({"stages": st, "final": {"error": "rejected"}}));
    }
    let d = parser::validate_domain(&p);
    st.insert("domain".into(), json!({"valid": d.valid, "is_4k": d.is_4k, "is_7k": d.is_7k, "ln_ratio": d.ln_ratio, "ln_route": d.ln_route}));
    let fin = match danov::analyze_bytes(&bytes) {
        Ok(v) => v,
        Err(e) => json!({"error": e.to_string()}),
    };
    if d.is_7k || d.ln_ratio > 0.18 {
        return Ok(json!({"stages": st, "final": fin}));
    }
    let s = match sunny::analyze_primary_sr(&bytes) {
        Ok(s) => s,
        Err(e) => return Ok(json!({"stages": st, "final": fin, "sunny_error": e})),
    };
    st.insert("analyze_primary_sr".into(), json!({"sr": s.sr, "jack_ratio": s.jack_ratio, "jbar_max": s.jbar_max, "pbar_max": s.pbar_max,
        "xbar_max": s.xbar_max, "abar_mean": s.abar_mean, "total_notes_eff": s.total_notes_eff, "graph_n": s.graph_values.len()}));
    let m = msd::calc(&String::from_utf8_lossy(&bytes));
    if let Some(m) = &m {
        let mut o = serde_json::Map::new();
        o.insert("overall".into(), json!(m.overall));
        for (i, k) in msd::SKILLS.iter().enumerate() {
            o.insert(k.to_string(), json!(m.skills[i]));
        }
        st.insert("calculate_msd".into(), Value::Object(o));
    }
    if let Some(b) = strain::biomech(&p.rows) {
        st.insert("biomech_numeric".into(), json!({"bio_numeric": b.bio_numeric, "raw_agg": b.raw_agg,
            "stats": b.stats.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<serde_json::Map<_, _>>()}));
    }
    let o = isor::analyze(&p, &d, s, m);
    st.insert("extract_features".into(), json!(o.features.0));
    let c = &o.choke;
    st.insert(
        "extract_choke_and_local_strains".into(),
        json!({"choke_10s_nps": c.choke, "mean_nps": c.mean_nps, "burst_ratio": c.burst_ratio,
        "min_col_delta_ms": c.min_col_delta, "jack_burst_density": c.jack_burst_density}),
    );
    let t = &o.triang;
    st.insert("triang".into(), json!({"mod_sr": t.mod_sr, "dp_sr": t.dp_sr, "dp_choke": t.dp_choke, "dp_msd": t.dp_msd, "sk_key": t.sk_key,
        "ridge_correction": o.ridge_correction}));
    st.insert("_curve_stats".into(), json!(o.curve));
    Ok(json!({"stages": st, "final": fin}))
}
