//! Port of DanOverlay `08_isor_engine/strain.py` (biomechanical strain layer)
//! with its default `BIO_CONFIG`. The corrections all have gain 0 there, so they
//! are left out.

use std::collections::HashMap;

use super::num::{np_mean, py_sum, round_n};
use super::parser::Row;

struct BioRow {
    t: f64,
    mask: usize,
    size: usize,
    lc: usize,
    rc: usize,
    hands: [usize; 2],
    nps: [f64; 4],
}

fn bitcount(m: usize) -> usize {
    (m & 15).count_ones() as usize
}

fn build_bio_rows(rows: &[Row]) -> Vec<BioRow> {
    let mut merged: Vec<(f64, Vec<i64>)> = Vec::new();
    for r in rows {
        let mut cols = r.cols.clone();
        cols.sort();
        if let Some(last) = merged.last_mut() {
            if (r.t - last.0).abs() <= 2.0 {
                for c in cols {
                    if !last.1.contains(&c) {
                        last.1.push(c);
                    }
                }
                last.1.sort();
                continue;
            }
        }
        merged.push((r.t, cols));
    }
    merged
        .into_iter()
        .filter_map(|(t, cols)| {
            let mut mask = 0usize;
            for c in cols {
                if (0..=3).contains(&c) {
                    mask |= 1 << c;
                }
            }
            if mask == 0 {
                return None;
            }
            let (l, r) = (mask & 0b0011, mask & 0b1100);
            Some(BioRow {
                t,
                mask,
                size: bitcount(mask),
                lc: bitcount(l),
                rc: bitcount(r),
                hands: [l, r],
                nps: [0.0; 4],
            })
        })
        .collect()
}

fn gate(x: f64, a: f64, b: f64) -> f64 {
    if b <= a {
        return if x >= b { 1.0 } else { 0.0 };
    }
    ((x - a) / (b - a)).clamp(0.0, 1.0)
}

fn inv_gate(x: f64, a: f64, b: f64) -> f64 {
    1.0 - gate(x, a, b)
}

fn strain_rate(dt: f64, base: f64, offset: f64, power: f64, cap: f64) -> f64 {
    let eff = (dt + offset).max(16.0);
    let v = (base / eff).powf(power);
    if v.is_finite() {
        cap.min(v)
    } else {
        0.0
    }
}

fn decay(state: f64, input: f64, dt: f64, tau: f64) -> f64 {
    let d = if dt > 0.0 { dt } else { 0.0 };
    state * (-d / tau).exp() + input
}

fn quantile(s: &[f64], q: f64) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let t = q * (s.len() - 1) as f64;
    let lo = t as usize;
    let hi = (lo + 1).min(s.len() - 1);
    let w = t - lo as f64;
    s[lo] * (1.0 - w) + s[hi] * w
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s
}

pub const STREAMS: [&str; 7] = [
    "speed",
    "hand",
    "jack",
    "chordjack",
    "tech",
    "stamina",
    "course",
];
const TAUS: [(f64, f64, f64); 7] = [
    (200.0, 2500.0, 0.75),
    (240.0, 3000.0, 0.78),
    (280.0, 2500.0, 0.85),
    (260.0, 3000.0, 0.80),
    (450.0, 3500.0, 0.70),
    (1200.0, 10000.0, 0.58),
    (30000.0, 120000.0, 0.35),
];
const WEIGHTS: [f64; 7] = [0.22, 0.18, 0.16, 0.16, 0.12, 0.11, 0.05];
const WINDOWS: [f64; 4] = [250.0, 500.0, 1000.0, 4000.0];

#[derive(Clone, Debug, Default)]
pub struct Summary {
    pub q97: f64,
    pub aggregate: f64,
}

#[derive(Clone, Debug, Default)]
pub struct BioRes {
    pub bio_numeric: f64,
    pub raw_agg: f64,
    pub summaries: Vec<Summary>,
    pub stats: HashMap<&'static str, f64>,
}

impl BioRes {
    pub fn stat(&self, k: &str) -> f64 {
        self.stats.get(k).copied().unwrap_or(0.0)
    }
}

pub fn biomech(rows_in: &[Row]) -> Option<BioRes> {
    let mut rows = build_bio_rows(rows_in);
    if rows.is_empty() {
        return Some(BioRes {
            bio_numeric: 1.0,
            ..Default::default()
        });
    }
    let n = rows.len();

    // activity
    let (mut inactive, mut breaks) = (0.0f64, 0usize);
    let (active_s, break_density, avg_nps);
    if n < 2 {
        active_s = 1.0;
        break_density = 0.0;
        avg_nps = n as f64;
    } else {
        for i in 1..n {
            let gap = rows[i].t - rows[i - 1].t;
            if gap > 1000.0 {
                inactive += gap - 1000.0;
                breaks += 1;
            }
        }
        let dur = (rows[n - 1].t - rows[0].t - inactive).max(1.0);
        active_s = dur / 1000.0;
        break_density = breaks as f64 / (active_s / 60.0).max(1.0);
        avg_nps = n as f64 / active_s.max(1.0);
    }

    // rolling nps
    let times: Vec<f64> = rows.iter().map(|r| r.t).collect();
    let mut starts = [0usize; 4];
    let mut end = 0usize;
    for i in 0..n {
        let t = times[i];
        while end < n && times[end] <= t + 1e-9 {
            end += 1;
        }
        for (w, &win) in WINDOWS.iter().enumerate() {
            while starts[w] < n && times[starts[w]] <= t - win {
                starts[w] += 1;
            }
            rows[i].nps[w] = (end - starts[w]) as f64 / (win / 1000.0);
        }
    }

    let mut st = [(0.0f64, 0.0f64); 7];
    let mut series: Vec<Vec<f64>> = vec![Vec::with_capacity(n); 7];
    let mut last_col = [f64::NAN; 4];
    let mut last_hand = [f64::NAN; 2];
    let mut prev_hand = [0usize; 2];
    let mut hand_stam = [0.0f64; 2];
    let mut col_counts = [0usize; 4];
    let mut dt_same_vals = Vec::new();
    let mut dt_hand_vals = Vec::new();
    let mut dt_row_vals = Vec::new();
    let mut local_raw = Vec::with_capacity(n);
    let mut mask_counts = [0i64; 16];
    let mut trans_counts = [0i64; 256];
    let mut active_trans: Vec<usize> = Vec::new();
    let mut queue: Vec<(f64, usize, i64)> = Vec::new();
    let mut qh = 0usize;
    let (mut mask_total, mut trans_total) = (0i64, 0i64);
    let mut prev_row_time = rows[0].t - 1000.0;
    let mut prev_dt_row = 1000.0f64;
    let mut prev_mask = 0usize;
    let (mut left_load, mut right_load) = (0.0f64, 0.0f64);
    let (mut chord_rows, mut three_rows, mut rotation_total, mut eligible) =
        (0usize, 0usize, 0usize, 0usize);
    let mut overlap_total = 0.0f64;
    let mut anchor_total = 0.0f64;
    let mut fast_jack_total = 0.0f64;
    let log_base = 24.0f64.ln();

    for row in &rows {
        let t = row.t;
        let dt_row = (t - prev_row_time).max(1.0);
        dt_row_vals.push(dt_row);
        let mask = row.mask;
        let hm = row.hands;
        let mut dt_hand = [f64::NAN; 2];
        let mut rotation = [0.0f64; 2];
        let mut overlap_row = 0usize;
        for h in 0..2 {
            if hm[h] == 0 {
                continue;
            }
            if last_hand[h].is_finite() {
                dt_hand[h] = (t - last_hand[h]).max(1.0);
                dt_hand_vals.push(dt_hand[h]);
                eligible += 1;
                if prev_hand[h] != 0 && (hm[h] & prev_hand[h]) == 0 {
                    rotation[h] = 1.0;
                    rotation_total += 1;
                }
                if hm[h] & prev_hand[h] != 0 {
                    overlap_row += 1;
                }
            }
        }
        let same_hand_overlap = overlap_row as f64 / 2.0;
        overlap_total += same_hand_overlap;

        let mut jack_max = 0.0f64;
        let mut anchor_row = 0.0f64;
        for c in 0..4 {
            if mask & (1 << c) == 0 {
                continue;
            }
            col_counts[c] += 1;
            if last_col[c].is_finite() {
                let ds = (t - last_col[c]).max(1.0);
                dt_same_vals.push(ds);
                anchor_row = anchor_row.max(inv_gate(ds, 220.0, 260.0));
                fast_jack_total += inv_gate(ds, 120.0, 150.0);
                jack_max = jack_max.max(strain_rate(ds, 185.0, 35.0, 1.18, 8.0));
            }
        }
        anchor_total += anchor_row;
        left_load += row.lc as f64;
        right_load += row.rc as f64;
        if row.size >= 2 {
            chord_rows += 1;
        }
        if row.size >= 3 {
            three_rows += 1;
        }

        mask_counts[mask] += 1;
        mask_total += 1;
        let mut code: i64 = -1;
        if prev_mask != 0 {
            let c = (prev_mask << 4) | mask;
            code = c as i64;
            trans_counts[c] += 1;
            trans_total += 1;
            if !active_trans.contains(&c) {
                active_trans.push(c);
            }
        }
        queue.push((t, mask, code));
        while qh < queue.len() && queue[qh].0 < t - 750.0 {
            let (_, om, oc) = queue[qh];
            mask_counts[om] -= 1;
            mask_total -= 1;
            if oc >= 0 {
                let oc = oc as usize;
                trans_counts[oc] -= 1;
                if trans_counts[oc] == 0 {
                    active_trans.retain(|&x| x != oc);
                }
                trans_total -= 1;
            }
            qh += 1;
        }
        let entropy_mask = if mask_total > 0 {
            let mut e = 0.0;
            for &c in &mask_counts {
                if c > 0 {
                    let p = c as f64 / mask_total as f64;
                    e -= p * p.log2();
                }
            }
            (e / 4.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let entropy_trans = if trans_total > 0 && !active_trans.is_empty() {
            let mut e = 0.0;
            for &code in &py_set_order(&active_trans) {
                let c = trans_counts[code];
                if c > 0 {
                    let p = c as f64 / trans_total as f64;
                    e -= p * p.log2();
                }
            }
            (e / 8.0).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let row_chord = (row.size as f64 - 1.0) / 3.0;
        let same_hand_chord = ((row.lc.max(1) - 1) + (row.rc.max(1) - 1)) as f64 / 2.0;
        let mut hand_rates: Vec<f64> = Vec::new();
        for h in 0..2 {
            if hm[h] == 0 {
                continue;
            }
            let hdt = if dt_hand[h].is_finite() {
                dt_hand[h]
            } else {
                1000.0
            };
            let rate = strain_rate(hdt, 180.0, 38.0, 1.10, 8.0);
            hand_rates.push(rate);
            hand_stam[h] = decay(hand_stam[h], rate, hdt, 8000.0);
        }
        for h in 0..2 {
            if hm[h] == 0 {
                hand_stam[h] = decay(hand_stam[h], 0.0, dt_row, 8000.0);
            }
        }
        let hand_max = hand_rates
            .iter()
            .copied()
            .fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))))
            .unwrap_or(0.0);
        let hand_mean = if hand_rates.is_empty() {
            0.0
        } else {
            py_sum(hand_rates.iter().copied()) / hand_rates.len() as f64
        };
        let speed_in =
            0.55 * strain_rate(dt_row, 180.0, 40.0, 1.08, 8.0) + 0.30 * hand_max + 0.15 * hand_mean;
        let jack_in = jack_max * (1.0 + 0.20 * row_chord + 0.15 * anchor_row);
        let mut hand_in = 0.0f64;
        for h in 0..2 {
            if hm[h] == 0 {
                continue;
            }
            let hdt = if dt_hand[h].is_finite() {
                dt_hand[h]
            } else {
                1000.0
            };
            let base = strain_rate(hdt, 180.0, 38.0, 1.10, 8.0);
            let fast = strain_rate(hdt, 205.0, 45.0, 1.05, 8.0);
            hand_in = hand_in.max(0.70 * base + 0.30 * rotation[h] * fast);
        }
        let body = (row.size.max(2) - 2) as f64 * strain_rate(dt_row, 150.0, 80.0, 0.85, 8.0);
        let chord_in = row_chord * (1.0 + 0.18 * speed_in) + 0.22 * same_hand_chord + body;
        let chordjack_in = row_chord * (0.55 * jack_in + 0.30 * same_hand_overlap + 0.15 * hand_in);
        let chaos = if prev_mask != 0 {
            2.0f64.min(((dt_row + 24.0) / (prev_dt_row + 24.0)).log2().abs()) / 2.0
        } else {
            0.0
        };
        let tech_in = 0.32 * chaos
            + 0.24 * entropy_mask
            + 0.24 * entropy_trans
            + 0.20 * if mask != prev_mask { 1.0 } else { 0.0 };
        let _ = chord_in;
        let nps1k = row.nps[2];
        let nps4k = row.nps[3];
        let hs_max = hand_stam[0].max(hand_stam[1]);
        let stamina_in =
            0.40 * nps1k.ln_1p() / log_base + 0.35 * nps4k.ln_1p() / log_base + 0.25 * hs_max;
        let course_in = stamina_in
            * gate(active_s, 90.0, 300.0)
            * (1.0 - 0.25 * gate(break_density, 0.006, 0.018));
        let inputs = [
            speed_in,
            hand_in,
            jack_in,
            chordjack_in,
            tech_in,
            stamina_in,
            course_in,
        ];
        for s in 0..7 {
            let (bt, sut, mix) = TAUS[s];
            st[s].0 = decay(st[s].0, inputs[s], dt_row, bt);
            st[s].1 = decay(st[s].1, inputs[s], dt_row, sut);
            series[s].push(mix * st[s].0 + (1.0 - mix) * st[s].1);
        }
        local_raw.push(py_sum(
            (0..7).map(|s| WEIGHTS[s] * series[s][series[s].len() - 1]),
        ));
        for c in 0..4 {
            if mask & (1 << c) != 0 {
                last_col[c] = t;
            }
        }
        for h in 0..2 {
            if hm[h] != 0 {
                last_hand[h] = t;
                prev_hand[h] = hm[h];
            }
        }
        prev_row_time = t;
        prev_dt_row = dt_row;
        prev_mask = mask;
    }

    let sr = sorted(&local_raw);
    let peak_gap = if sr.is_empty() {
        0.0
    } else {
        let q97 = quantile(&sr, 0.97);
        let q75 = quantile(&sr, 0.75);
        ((q97 - q75) / q97.max(1e-6)).clamp(0.0, 1.0)
    };
    let n1k = sorted(&rows.iter().map(|r| r.nps[2]).collect::<Vec<_>>());
    let n4k = sorted(&rows.iter().map(|r| r.nps[3]).collect::<Vec<_>>());
    let q97_1k = quantile(&n1k, 0.97);
    let q50_1k = quantile(&n1k, 0.50);
    let logs: Vec<f64> = n1k.iter().map(|v| v.max(0.0).ln_1p() / log_base).collect();
    let dr = sorted(&dt_row_vals);
    let dh = sorted(&dt_hand_vals);
    let ds = sorted(&dt_same_vals);
    let nr = n as f64;
    let mut stats: HashMap<&'static str, f64> = HashMap::new();
    for (k, v) in [
        ("break_density", break_density),
        ("active_duration_s", active_s),
        ("avg_nps", avg_nps),
        ("chord_rate", chord_rows as f64 / nr),
        ("three_rate", three_rows as f64 / nr),
        ("overlap_rate", overlap_total / nr),
        (
            "rotation_rate",
            rotation_total as f64 / eligible.max(1) as f64,
        ),
        (
            "same_hand_q10",
            if dh.is_empty() {
                0.0
            } else {
                quantile(&dh, 0.10)
            },
        ),
        (
            "fast_jack_rate",
            fast_jack_total / dt_same_vals.len().max(1) as f64,
        ),
        ("anchor_rate", anchor_total / nr),
        (
            "anchor_imbalance",
            (*col_counts.iter().max().unwrap() as f64 - *col_counts.iter().min().unwrap() as f64)
                / nr,
        ),
        (
            "hand_bias",
            (left_load - right_load).abs() / left_load.max(right_load).max(1e-6),
        ),
        ("peak_to_sustain_gap", peak_gap),
        ("nps1k_q50", q50_1k),
        ("nps1k_q75", quantile(&n1k, 0.75)),
        ("nps1k_q90", quantile(&n1k, 0.90)),
        ("nps4k_q50", quantile(&n4k, 0.50)),
        ("nps4k_q75", quantile(&n4k, 0.75)),
        ("nps4k_q90", quantile(&n4k, 0.90)),
        (
            "nps1k_flatness",
            (q50_1k / q97_1k.max(1e-6)).clamp(0.0, 1.0),
        ),
        (
            "log_nps1k_mean",
            py_sum(logs.iter().copied()) / logs.len().max(1) as f64,
        ),
        ("dt_row_q25", quantile(&dr, 0.25)),
        ("dt_row_q50", quantile(&dr, 0.50)),
        ("dt_row_q75", quantile(&dr, 0.75)),
        ("dt_hand_q25", quantile(&dh, 0.25)),
        ("dt_hand_median", quantile(&dh, 0.50)),
        ("dt_same_q25", quantile(&ds, 0.25)),
        ("dt_same_median", quantile(&ds, 0.50)),
    ] {
        stats.insert(k, v);
    }

    let mut weighted = 0.0f64;
    let mut summaries = Vec::with_capacity(7);
    for s in 0..7 {
        let sm = summarize(&series[s]);
        weighted += WEIGHTS[s] * sm.aggregate;
        summaries.push(sm);
    }
    let section = section_aggregate(&rows, &local_raw);
    let raw_agg = 0.80 * weighted + 0.20 * section;
    let log_raw = raw_agg.max(0.0).ln_1p();
    let pre = (-2.0 + (log_raw - 4.0) / (7.5f64 - 4.0).max(1e-9) * (20.0 - -2.0)).clamp(-2.5, 21.0);
    let numeric = (pre + 0.0).clamp(-2.0, 20.0);
    Some(BioRes {
        bio_numeric: round_n(numeric, 4),
        raw_agg: round_n(raw_agg, 4),
        summaries,
        stats,
    })
}

fn summarize(values: &[f64]) -> Summary {
    if values.is_empty() {
        return Summary::default();
    }
    let s = sorted(values);
    let n = s.len();
    let (q50, q75, q90, q97) = (
        quantile(&s, 0.5),
        quantile(&s, 0.75),
        quantile(&s, 0.90),
        quantile(&s, 0.97),
    );
    let tail = ((n as f64 * 0.04).ceil() as usize).max(1);
    let tail_mean = np_mean(&s[n - tail..]);
    let pw: Vec<f64> = s.iter().map(|v| v.powf(2.4)).collect();
    let power_mean = np_mean(&pw).powf(1.0 / 2.4);
    let agg =
        0.30 * q97 + 0.22 * q90 + 0.18 * tail_mean + 0.15 * q75 + 0.10 * power_mean + 0.05 * q50;
    Summary {
        q97,
        aggregate: agg,
    }
}

fn section_aggregate(rows: &[BioRow], raw: &[f64]) -> f64 {
    if rows.is_empty() || raw.is_empty() {
        return 0.0;
    }
    let first = rows[0].t;
    let mut sec: Vec<(i64, f64)> = Vec::new();
    let mut sm = raw[0];
    for (i, r) in rows.iter().enumerate() {
        let s = (((r.t - first) / 400.0) as i64).max(0);
        sm += 0.15 * (raw[i] - sm);
        match sec.last_mut() {
            Some(e) if e.0 == s => e.1 = e.1.max(sm),
            _ => match sec.iter_mut().find(|e| e.0 == s) {
                Some(e) => e.1 = e.1.max(sm),
                None => sec.push((s, 0.0f64.max(sm))),
            },
        }
    }
    let mut vals: Vec<f64> = sec.into_iter().map(|e| e.1).filter(|&v| v > 0.0).collect();
    vals.sort_by(|a, b| b.total_cmp(a));
    if vals.is_empty() {
        return 0.0;
    }
    let (mut w, mut tot, mut wt) = (1.0f64, 0.0f64, 0.0f64);
    for v in vals {
        tot += v * w;
        wt += w;
        w *= 0.9;
    }
    tot / wt
}

/// Iteration order of a CPython `set` of small ints, given insertion order of
/// the elements still present. Approximated by ascending value when the table
/// is large enough that there are no collisions, which is the common case.
fn py_set_order(items: &[usize]) -> Vec<usize> {
    let mut v = items.to_vec();
    v.sort_unstable();
    v
}
