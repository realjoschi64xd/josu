//! josu-msd: MinaCalc v515 (Etterna MSD) as a stdin/stdout JSON filter, built from
//! MIT source (minacalc-rs). Drop-in for DanOverlay's prebuilt `tools/bin/msd.exe`.
//!
//!   stdin : [{"notes": 9, "time": 1.234}, ...]   notes = column bitmask, time in seconds (already rated)
//!   stdout: {"overall": 27.2, "stream": ..., "version": 515}
//!
//! Usage: josu-msd [goal] [msd|ssr]
//! With no arguments, $JOSU_MSD_GOAL / $JOSU_MSD_MODE are used, else 0.93 msd.
//! (DanOverlay calls msd.exe with no arguments.)

use std::io::{self, Read};

use minacalc_rs::{Calc, CalcMode, Note};
use serde::Deserialize;

#[derive(Deserialize)]
struct Row {
    notes: u32,
    time: f64,
}

fn fail(code: i32, msg: String) -> ! {
    eprintln!("josu-msd: {msg}");
    std::process::exit(code);
}

fn main() {
    let arg = |i: usize, env: &str| std::env::args().nth(i).or_else(|| std::env::var(env).ok());
    let goal: f32 = arg(1, "JOSU_MSD_GOAL")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0.93);
    let mode = match arg(2, "JOSU_MSD_MODE").as_deref() {
        Some("ssr") => CalcMode::Ssr,
        _ => CalcMode::Msd,
    };

    let mut raw = String::new();
    if let Err(e) = io::stdin().read_to_string(&mut raw) {
        fail(2, format!("cannot read stdin: {e}"));
    }
    let rows: Vec<Row> =
        serde_json::from_str(&raw).unwrap_or_else(|e| fail(2, format!("bad input json: {e}")));
    if rows.is_empty() {
        fail(2, "no notes provided".into());
    }

    // Key count from the widest column bitmask; MinaCalc supports 4, 6 and 7 keys.
    let width = rows
        .iter()
        .map(|r| 32 - r.notes.leading_zeros())
        .max()
        .unwrap_or(4);
    let keys = match width {
        0..=4 => 4,
        5 | 6 => 6,
        _ => 7,
    };

    let notes: Vec<Note> = rows
        .iter()
        .map(|r| Note {
            notes: r.notes,
            row_time: r.time as f32,
        })
        .collect();
    let calc = Calc::new().unwrap_or_else(|e| fail(3, format!("cannot create calculator: {e:?}")));
    let s = calc
        .calc_at_rate(&notes, 1.0, goal, keys, mode)
        .unwrap_or_else(|e| fail(3, format!("calculation failed: {e:?}")));

    println!(
        "{}",
        serde_json::json!({
            "overall": s.overall,
            "stream": s.stream,
            "jumpstream": s.jumpstream,
            "handstream": s.handstream,
            "stamina": s.stamina,
            "jackspeed": s.jackspeed,
            "chordjack": s.chordjack,
            "technical": s.technical,
            "version": Calc::version(),
        })
    );
}
