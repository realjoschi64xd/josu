//! Port of DanOverlay `feature_extractor.extract_features`.

use std::collections::HashMap;

use super::num::{py_sum, round0, round_n};
use super::parser::{EventKind, Parsed};

#[derive(Clone, Debug, Default)]
pub struct Feats(pub HashMap<String, f64>);

impl Feats {
    pub fn get(&self, k: &str) -> f64 {
        self.0.get(k).copied().unwrap_or(0.0)
    }
    fn set(&mut self, k: &str, v: f64) {
        self.0.insert(k.to_string(), v);
    }
}

fn cv(values: &[f64]) -> f64 {
    if values.len() < 2 {
        return 0.0;
    }
    let n = values.len() as f64;
    let mu = py_sum(values.iter().copied()) / n;
    if mu < 1e-6 {
        return 0.0;
    }
    let var = py_sum(values.iter().map(|v| (v - mu).powi(2))) / n;
    var.sqrt() / mu
}

fn pct(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut s = values.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    let idx = round0((q / 100.0) * (s.len() - 1) as f64).max(0.0) as usize;
    s[idx.min(s.len() - 1)]
}

fn inter_nonempty(a: &[i64], b: &[i64]) -> bool {
    a.iter().any(|x| b.contains(x))
}

pub fn extract_features(p: &Parsed) -> Feats {
    let mut f = Feats::default();
    let notes = &p.notes;
    let rows = &p.rows;
    let bpm = if p.bpm != 0.0 { p.bpm } else { 120.0 };
    let drain_s = p.drain_time_s;
    let note_count = notes.len();
    let row_count = rows.len();

    let (sp, jr, hr, qr) = if row_count > 0 {
        let rc = row_count as f64;
        let cnt = |pred: &dyn Fn(usize) -> bool| {
            rows.iter().filter(|r| pred(r.cols.len())).count() as f64 / rc
        };
        (
            cnt(&|s| s == 1),
            cnt(&|s| s == 2),
            cnt(&|s| s == 3),
            cnt(&|s| s >= 4),
        )
    } else {
        (0.0, 0.0, 0.0, 0.0)
    };

    // columns in first-seen order
    let mut by_col: Vec<(i64, Vec<i64>)> = Vec::new();
    for &(t, c) in notes {
        match by_col.iter_mut().find(|e| e.0 == c) {
            Some(e) => e.1.push(t),
            None => by_col.push((c, vec![t])),
        }
    }
    let (mut jack_hits, mut strict, mut vibro, mut mini, mut pairs) =
        (0usize, 0usize, 0usize, 0usize, 0usize);
    for (_, ts) in &by_col {
        let mut s = ts.clone();
        s.sort();
        for i in 1..s.len() {
            let gap = s[i] - s[i - 1];
            pairs += 1;
            if gap <= 80 {
                vibro += 1;
                strict += 1;
                jack_hits += 1;
            } else if gap <= 120 {
                strict += 1;
                jack_hits += 1;
            } else if gap <= 180 {
                jack_hits += 1;
            }
            if (100..=200).contains(&gap) {
                mini += 1;
            }
        }
    }
    let (jack_ratio, jack_density, vibro_density) = if note_count > 0 && pairs > 0 {
        let pf = pairs as f64;
        (jack_hits as f64 / pf, strict as f64 / pf, vibro as f64 / pf)
    } else {
        (0.0, 0.0, 0.0)
    };
    let minijack_ratio = mini as f64 / pairs.max(1) as f64;
    let anchor_ratio = if note_count > 0 {
        let maxc = by_col.iter().map(|e| e.1.len()).max().unwrap_or(0) as f64;
        let ncols = if by_col.is_empty() { 4 } else { by_col.len() };
        let expected = note_count as f64 / ncols as f64;
        ((maxc - expected) / note_count.max(1) as f64).max(0.0)
    } else {
        0.0
    };

    let transition_var = if rows.len() >= 2 {
        let diffs: Vec<f64> = (1..rows.len())
            .filter_map(|i| {
                let (a, b) = (&rows[i - 1].cols, &rows[i].cols);
                let inter = a.iter().filter(|x| b.contains(x)).count();
                let union = a.len() + b.len() - inter;
                (union > 0).then(|| 1.0 - inter as f64 / union as f64)
            })
            .collect();
        if diffs.is_empty() {
            0.0
        } else {
            py_sum(diffs.iter().copied()) / diffs.len() as f64
        }
    } else {
        0.0
    };

    // NPS windows (500 ms, stride 250)
    let times: Vec<i64> = notes.iter().map(|n| n.0).collect();
    let mut nps_data: Vec<(i64, f64)> = Vec::new();
    if !times.is_empty() {
        let (tmin, tmax) = (times[0], *times.last().unwrap());
        let (mut l, mut r) = (0usize, 0usize);
        let mut t = tmin;
        while t <= tmax {
            while l < times.len() && times[l] < t - 250 {
                l += 1;
            }
            while r < times.len() && times[r] <= t + 250 {
                r += 1;
            }
            nps_data.push((t, (r - l) as f64 / 0.5));
            t += 250;
        }
    }
    let nps_values: Vec<f64> = if nps_data.is_empty() {
        vec![0.0]
    } else {
        nps_data.iter().map(|d| d.1).collect()
    };
    let density_cv = cv(&nps_values);
    let mut ns = nps_values.clone();
    ns.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| ns[((q * ns.len() as f64) as usize).min(ns.len() - 1)];
    let (p90, p50, p95) = (at(0.90), at(0.50), at(0.95));
    let cut = (0.70 * ns.len() as f64) as usize;
    let top30 = &ns[cut..];
    let sustained = if top30.is_empty() {
        0.0
    } else {
        py_sum(top30.iter().copied()) / top30.len() as f64
    };
    let active_vals: Vec<f64> = nps_values.iter().copied().filter(|&v| v > 2.0).collect();
    let active_ratio = active_vals.len() as f64 / nps_values.len().max(1) as f64;
    let active_cv = if active_vals.len() >= 2 {
        cv(&active_vals)
    } else {
        0.0
    };
    let stamina_index = if drain_s > 0.0 && p90 > 0.0 {
        (sustained / p90) * (1.0 + drain_s / 90.0).ln()
    } else {
        0.0
    };
    let burst_ratio = p95 / p50.max(0.01);

    let pattern_irregularity = if !notes.is_empty() && drain_s > 0.0 {
        let (tmin, tmax) = (notes[0].0, notes.last().unwrap().0);
        let mut ents = Vec::new();
        let mut t = tmin;
        let mut ni = 0usize;
        while t <= tmax {
            while ni < notes.len() && notes[ni].0 < t {
                ni += 1;
            }
            let mut cc = [0usize; 4];
            let mut tot = 0usize;
            for &(nt, nc) in &notes[ni..] {
                if nt > t + 2000 {
                    break;
                }
                if (0..=3).contains(&nc) {
                    cc[nc as usize] += 1;
                    tot += 1;
                }
            }
            if tot >= 4 {
                let mut h = 0.0;
                for &c in &cc {
                    if c > 0 {
                        let pr = c as f64 / tot as f64;
                        h -= pr * pr.log2();
                    }
                }
                ents.push(h);
            }
            t += 1000;
        }
        if ents.len() >= 2 {
            cv(&ents)
        } else {
            0.0
        }
    } else {
        0.0
    };

    let timing_irregularity = if row_count >= 3 {
        let gaps: Vec<f64> = (1..rows.len()).map(|i| rows[i].t - rows[i - 1].t).collect();
        cv(&gaps)
    } else {
        0.0
    };

    let frac3 = hr + qr;
    let chord_complexity = if frac3 > 0.0 && row_count > 0 {
        let mut ct: Vec<f64> = rows
            .iter()
            .filter(|r| r.cols.len() >= 3)
            .map(|r| r.t)
            .collect();
        ct.sort_by(|a, b| a.total_cmp(b));
        ct.dedup();
        if ct.is_empty() {
            0.0
        } else {
            let mean = py_sum(nps_values.iter().copied()) / nps_values.len() as f64;
            let during: Vec<f64> = nps_data
                .iter()
                .filter(|(c, _)| {
                    let lo = (*c - 250) as f64;
                    let i = ct.partition_point(|&x| x < lo);
                    i < ct.len() && ct[i] <= (*c + 250) as f64
                })
                .map(|d| d.1)
                .collect();
            if !during.is_empty() && mean > 0.0 {
                let amp = py_sum(during.iter().copied()) / during.len() as f64 / mean;
                frac3 * (1.0 + amp)
            } else {
                frac3
            }
        }
    } else {
        0.0
    };

    for (k, v, d) in [
        ("stream_purity", sp, 4),
        ("jump_ratio", jr, 4),
        ("hand_ratio", hr, 4),
        ("quad_ratio", qr, 4),
        ("jack_ratio", jack_ratio, 4),
        ("jack_density", jack_density, 4),
        ("vibro_density", vibro_density, 4),
        ("anchor_ratio", anchor_ratio, 4),
        ("minijack_ratio", minijack_ratio, 4),
        ("density_cv", density_cv, 4),
        ("transition_var", transition_var, 4),
        ("nps_p50", p50, 3),
        ("nps_p90", p90, 3),
        ("nps_p95", p95, 3),
        ("nps_sustained_top30", sustained, 3),
        ("nps_active_ratio", active_ratio, 4),
        ("nps_active_cv", active_cv, 4),
        ("bpm", bpm, 2),
        ("duration_s", drain_s, 2),
        ("stamina_index", stamina_index, 4),
        ("burst_ratio", burst_ratio, 4),
        ("pattern_irregularity", pattern_irregularity, 4),
        ("timing_irregularity", timing_irregularity, 4),
        ("chord_complexity", chord_complexity, 4),
    ] {
        f.set(k, round_n(v, d));
    }
    ln_features(p, &mut f);
    motion_features(p, &mut f);
    multiscale(p, &mut f);
    peak_stats(p, &mut f);
    per_hand(p, &mut f);
    ergonomics(p, &mut f);
    f
}

fn ln_features(p: &Parsed, f: &mut Feats) {
    let starts: Vec<_> = p
        .note_events
        .iter()
        .filter(|e| e.kind == EventKind::LnStart)
        .collect();
    let drain = p.drain_time_s;
    f.set("ln_ratio", round_n(p.ln_ratio, 4));
    let zero = [
        "hold_occupancy",
        "ln_duration_mean_ms",
        "ln_duration_cv",
        "simultaneous_hold",
        "release_density",
        "hold_chord_ratio",
    ];
    if starts.is_empty() || drain < 1.0 {
        for k in zero {
            f.set(k, 0.0);
        }
        return;
    }
    let durs: Vec<i64> = starts
        .iter()
        .map(|e| e.duration_ms)
        .filter(|&d| d > 0)
        .collect();
    let mean = if durs.is_empty() {
        0.0
    } else {
        durs.iter().sum::<i64>() as f64 / durs.len() as f64
    };
    let dcv = if durs.len() >= 2 {
        let mu = durs.iter().sum::<i64>() as f64 / durs.len() as f64;
        if mu < 1e-6 {
            0.0
        } else {
            (py_sum(durs.iter().map(|&v| (v as f64 - mu).powi(2))) / durs.len() as f64).sqrt() / mu
        }
    } else {
        0.0
    };
    let first = p.notes.first().map(|n| n.0).unwrap_or(0);
    let last = p.notes.last().map(|n| n.0).unwrap_or(0);
    let span = (last - first).max(1);
    let mut evs: Vec<(i64, i64)> = Vec::new();
    for e in &starts {
        if e.ln_end_ms > e.ln_start_ms {
            evs.push((e.ln_start_ms, 1));
            evs.push((e.ln_end_ms, -1));
        }
    }
    evs.sort();
    let (mut active, mut seg, mut occ) = (0i64, 0i64, 0i64);
    for (t, d) in evs {
        if active > 0 && t > seg {
            occ += t - seg;
        }
        active += d;
        seg = t;
    }
    let occupancy = (occ as f64 / span as f64).min(1.0);
    let mut sb = starts.clone();
    sb.sort_by_key(|e| e.ln_start_ms);
    let mut sim = 0usize;
    let mut ends: Vec<i64> = Vec::new();
    for e in &sb {
        ends.retain(|&x| x > e.ln_start_ms);
        if !ends.is_empty() {
            sim += 1;
        }
        ends.push(e.ln_end_ms);
    }
    let simultaneous = sim as f64 / sb.len() as f64;
    let n_ends = p
        .note_events
        .iter()
        .filter(|e| e.kind == EventKind::LnEnd)
        .count();
    let release = if drain > 0.0 {
        n_ends as f64 / drain
    } else {
        0.0
    };
    let st: Vec<i64> = starts.iter().map(|e| e.ln_start_ms).collect();
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for &t in &st {
        *counts.entry(t).or_default() += 1;
    }
    let chorded = st.iter().filter(|t| counts[t] >= 2).count();
    f.set("hold_occupancy", round_n(occupancy, 4));
    f.set("ln_duration_mean_ms", round_n(mean, 1));
    f.set("ln_duration_cv", round_n(dcv, 4));
    f.set("simultaneous_hold", round_n(simultaneous, 4));
    f.set("release_density", round_n(release, 3));
    f.set(
        "hold_chord_ratio",
        round_n(chorded as f64 / st.len() as f64, 4),
    );
}

const MUSICAL: [f64; 9] = [1.0, 2.0, 0.5, 1.5, 2.0 / 3.0, 3.0, 1.0 / 3.0, 4.0, 0.25];
const MOTION_KEYS: [&str; 9] = [
    "motion_same_hand",
    "motion_minijack",
    "motion_anchor",
    "motion_one_hand_trill",
    "motion_cross_trill",
    "motion_roll4",
    "motion_rhythm_break",
    "motion_chord_swing",
    "motion_density_swing",
];

fn motion_features(p: &Parsed, f: &mut Feats) {
    for k in MOTION_KEYS {
        f.set(k, 0.0);
    }
    if p.keycount_native != 4 || p.rows.len() < 24 {
        return;
    }
    let rows = &p.rows;
    let n = rows.len();
    let times: Vec<f64> = rows.iter().map(|r| r.t).collect();
    let cols: Vec<&Vec<i64>> = rows.iter().map(|r| &r.cols).collect();
    let gaps: Vec<f64> = (0..n - 1).map(|i| times[i + 1] - times[i]).collect();
    let ok = |g: f64| g > 0.0 && g <= 400.0;
    let mut valid: Vec<f64> = gaps.iter().copied().filter(|&g| ok(g)).collect();
    valid.sort_by(|a, b| a.total_cmp(b));
    let in_pace: Vec<bool> = if valid.is_empty() {
        vec![false; gaps.len()]
    } else {
        let pace = valid[((valid.len() as f64 * 0.25) as usize).min(valid.len() - 1)];
        let limit = pace * 1.6;
        (0..gaps.len())
            .map(|i| {
                let lo = i.saturating_sub(8);
                let hi = (i + 8).min(gaps.len() - 1);
                let mut around: Vec<f64> =
                    gaps[lo..=hi].iter().copied().filter(|&g| ok(g)).collect();
                if around.is_empty() {
                    return false;
                }
                around.sort_by(|a, b| a.total_cmp(b));
                around[around.len() / 2] <= limit
            })
            .collect()
    };
    let weight = |g: f64| 1.0 / g.max(25.0);
    let hand = |c: i64| if c < 2 { 0 } else { 1 };
    let (mut pair_w, mut same_w, mut mj_w, mut anc_w, mut swing_w) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..n - 1 {
        let g = gaps[i];
        if !ok(g) || !in_pace[i] {
            continue;
        }
        let w = weight(g);
        let (a, b) = (cols[i], cols[i + 1]);
        pair_w += w;
        if a.len() != b.len() {
            swing_w += w;
        }
        if a.len() == 1 && b.len() == 1 {
            if a[0] == b[0] {
                mj_w += w;
            } else if hand(a[0]) == hand(b[0]) {
                same_w += w;
            }
        } else if inter_nonempty(a, b) && a != b {
            anc_w += w;
        }
    }
    let (mut rh_w, mut rb_w, mut trip_w, mut trill_w, mut cross_w) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for i in 0..n.saturating_sub(2) {
        let (g0, g1) = (gaps[i], gaps[i + 1]);
        if !ok(g0) || !ok(g1) || !in_pace[i] {
            continue;
        }
        let w = weight(g0.max(g1));
        rh_w += w;
        let ratio = g1 / g0;
        if !MUSICAL.iter().any(|&t| (ratio - t).abs() <= t * 0.08) {
            rb_w += w;
        }
        let (a, b, c) = (cols[i], cols[i + 1], cols[i + 2]);
        if a.len() != 1 || b.len() != 1 || c.len() != 1 {
            continue;
        }
        trip_w += w;
        if a[0] == c[0] && a[0] != b[0] {
            if hand(a[0]) == hand(b[0]) {
                trill_w += w;
            } else {
                cross_w += w;
            }
        }
    }
    let (mut quad_w, mut roll_w) = (0.0, 0.0);
    for i in 0..n.saturating_sub(3) {
        let gs = [gaps[i], gaps[i + 1], gaps[i + 2]];
        if gs.iter().any(|&g| !ok(g)) || !in_pace[i] {
            continue;
        }
        if cols[i..i + 4].iter().any(|c| c.len() != 1) {
            continue;
        }
        let w = weight(gs[0].max(gs[1]).max(gs[2]));
        quad_w += w;
        let s: Vec<i64> = (0..3)
            .map(|k| cols[i + k + 1][0] - cols[i + k][0])
            .collect();
        if s.iter().all(|&v| v == 1) || s.iter().all(|&v| v == -1) {
            roll_w += w;
        }
    }
    let (first, last) = (times[0], times[n - 1]);
    let seconds = (((last - first) / 1000.0).ceil() as i64).max(1) as usize;
    let mut per = vec![0i64; seconds];
    for i in 0..n {
        let idx = (((times[i] - first) / 1000.0) as usize).min(seconds - 1);
        per[idx] += cols[i].len() as i64;
    }
    let active: Vec<i64> = per.into_iter().filter(|&v| v > 0).collect();
    if !active.is_empty() {
        let mean = active.iter().sum::<i64>() as f64 / active.len() as f64;
        if mean > 0.0 {
            let var =
                py_sum(active.iter().map(|&v| (v as f64 - mean).powi(2))) / active.len() as f64;
            f.set("motion_density_swing", round_n(var.sqrt() / mean, 4));
        }
    }
    let share = |a: f64, b: f64| if b > 0.0 { round_n(a / b, 4) } else { 0.0 };
    f.set("motion_same_hand", share(same_w, pair_w));
    f.set("motion_minijack", share(mj_w, pair_w));
    f.set("motion_anchor", share(anc_w, pair_w));
    f.set("motion_one_hand_trill", share(trill_w, trip_w));
    f.set("motion_cross_trill", share(cross_w, trip_w));
    f.set("motion_roll4", share(roll_w, quad_w));
    f.set("motion_rhythm_break", share(rb_w, rh_w));
    f.set("motion_chord_swing", share(swing_w, pair_w));
}

fn multiscale(p: &Parsed, f: &mut Feats) {
    let cols: Vec<&Vec<i64>> = p.rows.iter().map(|r| &r.cols).collect();
    let times: Vec<f64> = p.rows.iter().map(|r| r.t).collect();
    let n = cols.len();
    for w in [8usize, 16, 32, 64] {
        let names = ["chord", "jack", "hand", "anchor", "dens"];
        if n < 64 {
            for nm in names {
                f.set(&format!("ms{w}_{nm}_p95"), 0.0);
                f.set(&format!("ms{w}_{nm}_p50"), 0.0);
            }
            continue;
        }
        let stride = (w / 2).max(1);
        let pairs = (w - 1) as f64;
        let mut v: [Vec<f64>; 5] = Default::default();
        let mut s = 0;
        while s + w <= n {
            let seg = &cols[s..s + w];
            let tot: usize = seg.iter().map(|c| c.len()).sum();
            v[0].push(tot as f64 / w as f64);
            let (mut shared, mut anchor) = (0usize, 0usize);
            for j in 0..w - 1 {
                if inter_nonempty(seg[j], seg[j + 1]) {
                    shared += 1;
                    if seg[j] != seg[j + 1] {
                        anchor += 1;
                    }
                }
            }
            v[1].push(shared as f64 / pairs);
            v[3].push(anchor as f64 / pairs);
            v[2].push(seg.iter().filter(|c| c.len() >= 3).count() as f64 / w as f64);
            let dt = (times[s + w - 1] - times[s]) / 1000.0;
            v[4].push(if dt > 0.02 { tot as f64 / dt } else { 0.0 });
            s += stride;
        }
        for (i, nm) in ["chord", "jack", "hand", "anchor", "dens"]
            .iter()
            .enumerate()
        {
            let vals = &v[i];
            f.set(&format!("ms{w}_{nm}_p95"), round_n(pct(vals, 95.0), 4));
            f.set(&format!("ms{w}_{nm}_p50"), round_n(pct(vals, 50.0), 4));
        }
    }
}

fn peak_stats(p: &Parsed, f: &mut Feats) {
    let keys = [
        "peak_p50",
        "peak_p90",
        "peak_p95",
        "peak_p98",
        "peak_max",
        "peak_cv",
        "peak_top10",
        "peak_p95_over_mean",
    ];
    for k in keys {
        f.set(k, 0.0);
    }
    let times: Vec<f64> = p.rows.iter().map(|r| r.t).collect();
    if times.len() < 60 {
        return;
    }
    let first = times[0];
    let span = (times[times.len() - 1] - first) / 1000.0;
    if span < 5.0 {
        return;
    }
    let mut buckets = vec![0.0f64; span as usize + 1];
    for (t, r) in times.iter().zip(&p.rows) {
        let idx = (t - first) / 1000.0;
        if idx >= 0.0 && (idx as usize) < buckets.len() {
            buckets[idx as usize] += r.cols.len() as f64;
        }
    }
    let active: Vec<f64> = buckets.into_iter().filter(|&b| b > 0.0).collect();
    if active.len() < 10 {
        return;
    }
    let n = active.len() as f64;
    let mean = py_sum(active.iter().copied()) / n;
    let sd = (py_sum(active.iter().map(|b| (b - mean).powi(2))) / n).sqrt();
    let total = py_sum(active.iter().copied());
    let top = (active.len() / 10).max(1);
    let mut sorted = active.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    f.set("peak_p50", round_n(pct(&active, 50.0), 3));
    f.set("peak_p90", round_n(pct(&active, 90.0), 3));
    f.set("peak_p95", round_n(pct(&active, 95.0), 3));
    f.set("peak_p98", round_n(pct(&active, 98.0), 3));
    f.set("peak_max", round_n(*sorted.last().unwrap(), 3));
    f.set(
        "peak_cv",
        if mean > 0.0 {
            round_n(sd / mean, 4)
        } else {
            0.0
        },
    );
    f.set(
        "peak_top10",
        if total > 0.0 {
            round_n(
                py_sum(sorted[sorted.len() - top..].iter().copied()) / total,
                4,
            )
        } else {
            0.0
        },
    );
    f.set(
        "peak_p95_over_mean",
        if mean > 0.0 {
            round_n(pct(&active, 95.0) / mean, 4)
        } else {
            0.0
        },
    );
}

fn per_hand(p: &Parsed, f: &mut Feats) {
    let keys = [
        "ph_dens_l",
        "ph_dens_r",
        "ph_chord_l",
        "ph_chord_r",
        "ph_jack_l",
        "ph_jack_r",
        "ph_imbalance",
        "ph_weak_dens",
        "ph_strong_dens",
        "ph_weak_jack",
        "ph_weak_chord",
        "ph_switch_rate",
        "ph_weak_over_strong",
    ];
    for k in keys {
        f.set(k, 0.0);
    }
    let rows = &p.rows;
    let n = rows.len();
    if n < 60 {
        return;
    }
    let span = (rows[n - 1].t - rows[0].t) / 1000.0;
    if span < 5.0 {
        return;
    }
    let (mut nl, mut nr, mut cl, mut cr, mut jl, mut jr, mut sw) =
        (0usize, 0usize, 0usize, 0usize, 0usize, 0usize, 0usize);
    let mut prev: Option<(Vec<i64>, Vec<i64>)> = None;
    for r in rows {
        let left: Vec<i64> = r.cols.iter().copied().filter(|&x| x < 2).collect();
        let right: Vec<i64> = r.cols.iter().copied().filter(|&x| x >= 2).collect();
        nl += left.len();
        nr += right.len();
        if left.len() >= 2 {
            cl += 1;
        }
        if right.len() >= 2 {
            cr += 1;
        }
        if let Some((pl, pr)) = &prev {
            if inter_nonempty(&left, pl) {
                jl += 1;
            }
            if inter_nonempty(&right, pr) {
                jr += 1;
            }
        }
        prev = Some((left, right));
    }
    for i in 0..n - 1 {
        let (a, b) = (&rows[i].cols, &rows[i + 1].cols);
        if !a.is_empty() && !b.is_empty() && (a[0] < 2) != (b[0] < 2) {
            sw += 1;
        }
    }
    let dl = nl as f64 / span;
    let dr = nr as f64 / span;
    let nf = n as f64;
    let denom = (n - 1).max(1) as f64;
    let jlr = round_n(jl as f64 / denom, 4);
    let jrr = round_n(jr as f64 / denom, 4);
    let clr = round_n(cl as f64 / nf, 4);
    let crr = round_n(cr as f64 / nf, 4);
    f.set("ph_dens_l", round_n(dl, 3));
    f.set("ph_dens_r", round_n(dr, 3));
    f.set("ph_chord_l", clr);
    f.set("ph_chord_r", crr);
    f.set("ph_jack_l", jlr);
    f.set("ph_jack_r", jrr);
    let tot = nl + nr;
    f.set(
        "ph_imbalance",
        if tot > 0 {
            round_n((nl as f64 - nr as f64).abs() / tot as f64, 4)
        } else {
            0.0
        },
    );
    f.set("ph_weak_dens", round_n(dl.min(dr), 3));
    f.set("ph_strong_dens", round_n(dl.max(dr), 3));
    f.set("ph_weak_jack", round_n(jlr.min(jrr), 4));
    f.set("ph_weak_chord", round_n(clr.min(crr), 4));
    f.set("ph_switch_rate", round_n(sw as f64 / denom, 4));
    let strong = dl.max(dr);
    f.set(
        "ph_weak_over_strong",
        if strong > 0.0 {
            round_n(dl.min(dr) / strong, 4)
        } else {
            0.0
        },
    );
}

fn ergonomics(p: &Parsed, f: &mut Feats) {
    let keys = [
        "erg_travel_mean",
        "erg_travel_p95",
        "erg_travel_max",
        "erg_cut_rate",
        "erg_hold_ratio",
        "erg_release_density",
        "erg_same_col_rate",
        "erg_adjacent_rate",
    ];
    for k in keys {
        f.set(k, 0.0);
    }
    let singles: Vec<i64> = p
        .rows
        .iter()
        .filter(|r| r.cols.len() == 1)
        .map(|r| r.cols[0])
        .collect();
    if singles.len() < 25 {
        return;
    }
    let steps: Vec<i64> = singles.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let n = steps.len() as f64;
    let fsteps: Vec<f64> = steps.iter().map(|&s| s as f64).collect();
    f.set(
        "erg_travel_mean",
        round_n(steps.iter().sum::<i64>() as f64 / n, 4),
    );
    f.set("erg_travel_p95", round_n(pct(&fsteps, 95.0), 4));
    f.set(
        "erg_travel_max",
        round_n(*steps.iter().max().unwrap() as f64, 4),
    );
    f.set(
        "erg_cut_rate",
        round_n(steps.iter().filter(|&&s| s >= 2).count() as f64 / n, 4),
    );
    f.set(
        "erg_same_col_rate",
        round_n(steps.iter().filter(|&&s| s == 0).count() as f64 / n, 4),
    );
    f.set(
        "erg_adjacent_rate",
        round_n(steps.iter().filter(|&&s| s == 1).count() as f64 / n, 4),
    );
    let span = (p.rows[p.rows.len() - 1].t - p.rows[0].t) / 1000.0;
    let total = p.notes.len();
    if span > 1.0 && total > 0 {
        let holds = p.ln_count as f64;
        f.set("erg_hold_ratio", round_n(holds / total as f64, 4));
        f.set("erg_release_density", round_n(holds / span, 4));
    }
}
