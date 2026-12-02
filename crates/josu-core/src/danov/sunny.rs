//! Port of DanOverlay's Sunny SR engine (`sr_core/algorithm.py`, its
//! `osu_file_parser.py`) and the `primary_sr_bridge.analyze_primary_sr` wrapper
//! (native rate 1.0 only).

use super::num::{interp, np_mean, np_sum, round0, round_n, search_left, search_right};

pub struct SunnyNotes {
    pub k: i64,
    /// (column, hit time) in file order.
    pub notes: Vec<(i64, i64)>,
}

/// Sunny's own reader. Mirrors its quirks: strict UTF-8, key count from the last
/// character of the CircleSize line, metadata skipped until `Source:`, and
/// every hit object needs a sixth field.
pub fn parse_sunny(bytes: &[u8]) -> Result<SunnyNotes, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("UnicodeDecodeError: {e}"))?;
    // Universal newlines; each line keeps a trailing '\n' like Python's iterator.
    let norm = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = norm.split_inclusive('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let mut i = 0usize;
    let mut cc: i64 = -1;
    let mut notes = Vec::new();
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if line.contains("[Metadata]") {
            let mut l = line;
            while !l.contains("Source:") {
                if i >= lines.len() {
                    return finish(cc, notes);
                }
                l = lines[i];
                i += 1;
                if l.starts_with('[') {
                    break;
                }
            }
        }
        if line.contains("CircleSize:") {
            let last = line.trim().chars().last().unwrap_or(' ');
            let val = if last == '0' {
                "10".to_string()
            } else {
                last.to_string()
            };
            let v = super::num::py_float(&val)
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("ValueError: could not convert string to float: '{val}'"))?;
            cc = v.trunc() as i64;
        }
        if cc != -1 && line.contains("[HitObjects]") {
            if i >= lines.len() {
                return finish(cc, notes);
            }
            let mut l = lines[i];
            i += 1;
            loop {
                let s = l.trim();
                if !s.is_empty() {
                    let p: Vec<&str> = s.split(',').collect();
                    if cc == 0 {
                        return Err("ZeroDivisionError".into());
                    }
                    let width = 512i64.div_euclid(cc);
                    if width == 0 {
                        return Err("ZeroDivisionError".into());
                    }
                    let err = || format!("bad hit object: {s}");
                    let x = super::num::py_int_float(p[0]).ok_or_else(err)?;
                    // Times go through int(float()) rather than DanOverlay's int(): osu!
                    // accepts fractional times (e.g. "9955.82") and Python's int() rejects
                    // them, which made such maps fall back to the legacy engine.
                    let h = p
                        .get(2)
                        .and_then(|v| super::num::py_int_float(v))
                        .ok_or_else(err)?;
                    p.get(3)
                        .and_then(|v| super::num::py_int(v))
                        .ok_or_else(err)?;
                    p.get(5)
                        .and_then(|v| super::num::py_int_float(v.split(':').next().unwrap_or("")))
                        .ok_or_else(err)?;
                    notes.push((x.div_euclid(width), h));
                }
                if i >= lines.len() {
                    return finish(cc, notes);
                }
                l = lines[i];
                i += 1;
            }
        }
    }
    finish(cc, notes)
}

fn finish(cc: i64, notes: Vec<(i64, i64)>) -> Result<SunnyNotes, String> {
    if notes.is_empty() {
        return Err("ValueError: max() arg is an empty sequence".into());
    }
    if cc < 1 {
        return Err(format!("bad column count {cc}"));
    }
    Ok(SunnyNotes { k: cc, notes })
}

fn smooth_on_corners(x: &[f64], f: &[f64], window: f64, scale: f64, avg: bool) -> Vec<f64> {
    let n = x.len();
    let mut fc = vec![0.0; n];
    let mut acc = 0.0;
    for i in 1..n {
        acc += f[i - 1] * (x[i] - x[i - 1]);
        fc[i] = acc;
    }
    let (x0, xl) = (x[0], x[n - 1]);
    let q = |v: f64| -> f64 {
        let idx = (search_left(x, v) as i64 - 1).clamp(0, n as i64 - 2) as usize;
        fc[idx] + f[idx] * (v - x[idx])
    };
    (0..n)
        .map(|i| {
            let a = (x[i] - window).clamp(x0, xl);
            let b = (x[i] + window).clamp(x0, xl);
            let val = q(b) - q(a);
            if avg {
                let span = b - a;
                if span > 0.0 {
                    val / span
                } else {
                    0.0
                }
            } else {
                scale * val
            }
        })
        .collect()
}

fn step_interp(new_x: &[f64], old_x: &[f64], vals: &[f64]) -> Vec<f64> {
    new_x
        .iter()
        .map(|&v| {
            let i = (search_right(old_x, v) as i64 - 1).clamp(0, vals.len() as i64 - 1) as usize;
            vals[i]
        })
        .collect()
}

fn sorted_unique(mut v: Vec<i64>, t: i64) -> Vec<f64> {
    v.retain(|&s| 0 <= s && s <= t);
    v.sort_unstable();
    v.dedup();
    v.into_iter().map(|s| s as f64).collect()
}

pub struct SunnyOut {
    pub sr: f64,
    pub all_corners: Vec<f64>,
    pub d_graph: Vec<f64>,
    pub pbar: Vec<f64>,
    pub abar: Vec<f64>,
    pub jbar: Vec<f64>,
    pub xbar: Vec<f64>,
}

const CROSS: [&[f64]; 11] = [
    &[-1.0],
    &[0.075, 0.075],
    &[0.125, 0.05, 0.125],
    &[0.125, 0.125, 0.125, 0.125],
    &[0.175, 0.25, 0.05, 0.25, 0.175],
    &[0.175, 0.25, 0.175, 0.175, 0.25, 0.175],
    &[0.225, 0.35, 0.25, 0.05, 0.25, 0.35, 0.225],
    &[0.225, 0.35, 0.25, 0.225, 0.225, 0.25, 0.35, 0.225],
    &[0.275, 0.45, 0.35, 0.25, 0.05, 0.25, 0.35, 0.45, 0.275],
    &[
        0.275, 0.45, 0.35, 0.25, 0.275, 0.275, 0.25, 0.35, 0.45, 0.275,
    ],
    &[
        0.325, 0.55, 0.45, 0.35, 0.25, 0.05, 0.25, 0.35, 0.45, 0.55, 0.325,
    ],
];

pub fn calculate(sn: &SunnyNotes) -> Result<SunnyOut, String> {
    let k = sn.k as usize;
    if k > 10 {
        return Err("IndexError: list index out of range".into());
    }
    let od = 9.0f64;
    let mut x = 0.3 * ((64.5 - (od * 3.0).ceil()) / 500.0).powf(0.5);
    x = x.min(0.6 * (x - 0.09) + 0.09);

    let mut note_seq = sn.notes.clone();
    note_seq.sort_by_key(|&(c, h)| (h, c));
    let by_col: Vec<Vec<f64>> = (0..k as i64)
        .map(|c| {
            note_seq
                .iter()
                .filter(|n| n.0 == c)
                .map(|n| n.1 as f64)
                .collect()
        })
        .collect();
    let t_end = note_seq.iter().map(|n| n.1).max().unwrap() + 1;
    let tf = t_end as f64;

    let mut cb = vec![0, t_end];
    let mut ca = vec![0, t_end];
    for &(_, h) in &note_seq {
        cb.extend([h, h + 501, h - 499, h + 1]);
        ca.extend([h, h + 1000, h - 1000]);
    }
    let mut call = cb.clone();
    call.extend(ca.iter().copied());
    let bc = sorted_unique(cb, t_end);
    let a_corners = sorted_unique(ca, t_end);
    let all_corners = sorted_unique(call, t_end);
    let nb = bc.len();

    // key usage
    let mut key_usage = vec![vec![false; nb]; k];
    for c in 0..k {
        for &h in &by_col[c] {
            let li = search_left(&bc, (h - 150.0).max(0.0));
            let ri = search_left(&bc, (h + 150.0).min(tf - 1.0));
            for v in key_usage[c].iter_mut().take(ri).skip(li) {
                *v = true;
            }
        }
    }
    let active: Vec<Vec<usize>> = (0..nb)
        .map(|i| (0..k).filter(|&c| key_usage[c][i]).collect())
        .collect();

    // key usage 400
    let inv = 3.75 / 160000.0;
    let mut ku400 = vec![vec![0.0f64; nb]; k];
    for c in 0..k {
        let cn: Vec<f64> = by_col[c].iter().map(|&h| h.max(0.0)).collect();
        if cn.is_empty() {
            continue;
        }
        let arr = &mut ku400[c];
        let mids: Vec<usize> = cn.iter().map(|&s| search_left(&bc, s)).collect();
        for &m in &mids {
            arr[m] += 3.75;
        }
        for (i, &s) in cn.iter().enumerate() {
            let li = search_left(&bc, s - 400.0);
            let ri = search_left(&bc, s + 400.0);
            let mid = mids[i];
            for j in li..mid {
                let d = bc[j] - s;
                arr[j] += 3.75 - inv * (d * d);
            }
            for j in (mid + 1)..ri {
                let d = bc[j] - s;
                arr[j] += 3.75 - inv * (d * d);
            }
        }
    }

    // anchor
    let mut anchor = vec![0.0; nb];
    let mut counts = vec![0.0f64; k];
    for i in 0..nb {
        for c in 0..k {
            counts[c] = ku400[c][i];
        }
        counts.sort_by(|a, b| b.total_cmp(a));
        let n_nz = counts.iter().filter(|&&v| v > 0.0).count();
        let mut walk = 0.0;
        let mut max_walk = 0.0;
        for j in 0..k.saturating_sub(1) {
            let (c0, c1) = (counts[j], counts[j + 1]);
            let ratio = if c0 > 0.0 { c1 / c0 } else { 0.0 };
            let r = 0.5 - ratio;
            let weight = 1.0 - 4.0 * (r * r);
            let valid = c0 > 0.0 && c1 > 0.0;
            walk += if valid { c0 * weight } else { 0.0 };
            max_walk += if valid { c0 } else { 0.0 };
        }
        let raw = if n_nz > 1 {
            walk / max_walk.max(1e-9)
        } else {
            0.0
        };
        anchor[i] = 1.0 + (raw - 0.18).min(5.0 * (raw - 0.22).powf(3.0));
    }

    // Jbar
    let x025 = x.powf(0.25);
    let mut jks = vec![vec![0.0f64; nb]; k];
    let mut delta_ks = vec![vec![1e9f64; nb]; k];
    for c in 0..k {
        let col = &by_col[c];
        if col.len() < 2 {
            continue;
        }
        for i in 0..col.len() - 1 {
            let (s, e) = (col[i], col[i + 1]);
            let d = 0.001 * (e - s);
            let nerf = 1.0 - 7e-5 * (0.15 + (d - 0.08).abs()).powf(-4.0);
            let val = (1.0 / d) * (1.0 / (d + 0.11 * x025)) * nerf;
            let li = search_left(&bc, s);
            let ri = search_left(&bc, e);
            if ri > li {
                for j in li..ri {
                    jks[c][j] = val;
                    delta_ks[c][j] = d;
                }
            }
        }
    }
    let jbar_ks: Vec<Vec<f64>> = (0..k)
        .map(|c| smooth_on_corners(&bc, &jks[c], 500.0, 0.001, false))
        .collect();
    let jbar_b: Vec<f64> = (0..nb)
        .map(|i| {
            let mut num = 0.0;
            let mut den = 0.0;
            for c in 0..k {
                let w = 1.0 / delta_ks[c][i];
                num += jbar_ks[c][i].max(0.0).powf(5.0) * w;
                den += w;
            }
            (num / den.max(1e-9)).powf(0.2)
        })
        .collect();

    // Xbar
    let cross = CROSS[k];
    let mut xks = vec![vec![0.0f64; nb]; k + 1];
    let mut fast = vec![vec![0.0f64; nb]; k + 1];
    let fc_floor = 0.06f64.max(0.75 * x);
    for kk in 0..=k {
        let pair: Vec<f64> = if kk == 0 {
            by_col[0].clone()
        } else if kk == k {
            by_col[k - 1].clone()
        } else {
            // sorted(col[k-1] + col[k], key=time): stable merge of two sorted lists
            let (a, b) = (&by_col[kk - 1], &by_col[kk]);
            let mut m = Vec::with_capacity(a.len() + b.len());
            let (mut i, mut j) = (0, 0);
            while i < a.len() || j < b.len() {
                if j >= b.len() || (i < a.len() && a[i] <= b[j]) {
                    m.push(a[i]);
                    i += 1;
                } else {
                    m.push(b[j]);
                    j += 1;
                }
            }
            m
        };
        if pair.len() < 2 {
            continue;
        }
        for i in 0..pair.len() - 1 {
            let (s, e) = (pair[i], pair[i + 1]);
            let li = search_left(&bc, s);
            let ri = search_left(&bc, e);
            if ri <= li {
                continue;
            }
            let d = 0.001 * (e - s);
            let mut val = 0.16 * x.max(d).powf(-2.0);
            let fcv = (0.4 * d.max(fc_floor).powf(-2.0) - 80.0).max(0.0);
            let has = |idx: usize, col: i64| col >= 0 && active[idx].contains(&(col as usize));
            let left_inactive = !has(li, kk as i64 - 1) && !has(ri, kk as i64 - 1);
            let right_inactive = !has(li, kk as i64) && !has(ri, kk as i64);
            if left_inactive || right_inactive {
                val *= 1.0 - cross[kk];
            }
            for j in li..ri {
                xks[kk][j] = val;
                fast[kk][j] = fcv;
            }
        }
    }
    let mut x_base = vec![0.0f64; nb];
    for i in 0..nb {
        let mut s = 0.0;
        for kk in 0..=k {
            s += xks[kk][i] * cross[kk];
        }
        x_base[i] = s;
    }
    for kk in 0..k {
        for i in 0..nb {
            x_base[i] += (fast[kk][i] * cross[kk] * fast[kk + 1][i] * cross[kk + 1]).sqrt();
        }
    }
    let xbar_b = smooth_on_corners(&bc, &x_base, 500.0, 0.001, false);

    // Pbar
    let mut p_step = vec![0.0f64; nb];
    if note_seq.len() > 1 {
        let xm1 = x.powf(-1.0);
        let base_inc = (0.08 * xm1 * (1.0 - 24.0 * xm1 * (x / 6.0).powf(2.0))).powf(0.25);
        let spike = 1000.0 * (0.02 * (4.0 / x - 24.0)).powf(0.25);
        for i in 0..note_seq.len() - 1 {
            let hl = note_seq[i].1 as f64;
            let hr = note_seq[i + 1].1 as f64;
            let dt = hr - hl;
            let li = search_left(&bc, hl);
            if dt < 1e-9 {
                let rs = search_right(&bc, hl);
                for j in li..rs.max(li) {
                    p_step[j] += spike;
                }
                continue;
            }
            let ri = search_left(&bc, hr);
            if ri <= li {
                continue;
            }
            let delta = 0.001 * dt;
            let bpm = (7.5 / delta).clamp(0.0, 420.0);
            let primary = 0.10 / (1.0 + (-0.06 * (bpm - 175.0)).exp());
            let secondary = if (200.0..=350.0).contains(&bpm) {
                0.30 * (1.0 - (-0.02 * (bpm - 200.0)).exp())
            } else {
                0.0
            };
            let b = (1.0 + primary + secondary).max(1.0);
            let inc = if delta < 2.0 * x / 3.0 {
                delta.powf(-1.0)
                    * (0.08 * xm1 * (1.0 - 24.0 * xm1 * (delta - x / 2.0).powf(2.0))).powf(0.25)
                    * b
            } else {
                delta.powf(-1.0) * base_inc * b
            };
            let cap = inc.max(inc * 2.0 - 10.0);
            for j in li..ri {
                p_step[j] += (inc * anchor[j]).min(cap);
            }
        }
    }
    let pbar_b = smooth_on_corners(&bc, &p_step, 500.0, 0.001, false);

    // Abar
    let mut dks = vec![vec![0.0f64; nb]; k.saturating_sub(1).max(1)];
    for i in 0..nb {
        let cols = &active[i];
        for j in 0..cols.len().saturating_sub(1) {
            let (k0, k1) = (cols[j], cols[j + 1]);
            let (d0, d1) = (delta_ks[k0][i], delta_ks[k1][i]);
            dks[k0][i] = (d0 - d1).abs() + 0.4 * (d0.max(d1) - 0.11).max(0.0);
        }
    }
    let mut a_step = vec![1.0f64; a_corners.len()];
    for (i, &ac) in a_corners.iter().enumerate() {
        let idx = search_left(&bc, ac).min(nb - 1);
        let cols = &active[idx];
        for j in 0..cols.len().saturating_sub(1) {
            let (k0, k1) = (cols[j], cols[j + 1]);
            let dv = dks[k0][idx];
            let m = delta_ks[k0][idx].max(delta_ks[k1][idx]);
            if dv < 0.02 {
                a_step[i] *= (0.75 + 0.5 * m).min(1.0);
            } else if dv < 0.07 {
                a_step[i] *= (0.65 + 5.0 * dv + 0.5 * m).min(1.0);
            }
        }
    }
    let abar_a = smooth_on_corners(&a_corners, &a_step, 250.0, 1.0, true);

    // C and Ks
    let mut hit_times: Vec<f64> = note_seq.iter().map(|n| n.1 as f64).collect();
    hit_times.sort_by(|a, b| a.total_cmp(b));
    let c_step: Vec<f64> = bc
        .iter()
        .map(|&b| (search_left(&hit_times, b + 500.0) - search_left(&hit_times, b - 500.0)) as f64)
        .collect();
    let ks_step: Vec<f64> = (0..nb).map(|i| (active[i].len().max(1)) as f64).collect();

    let jbar = interp(&all_corners, &bc, &jbar_b);
    let xbar = interp(&all_corners, &bc, &xbar_b);
    let pbar = interp(&all_corners, &bc, &pbar_b);
    let abar = interp(&all_corners, &a_corners, &abar_a);
    let c_arr = step_interp(&all_corners, &bc, &c_step);
    let ks_arr = step_interp(&all_corners, &bc, &ks_step);

    let n = all_corners.len();
    let mut d_all = vec![0.0f64; n];
    for i in 0..n {
        let a3 = abar[i].powf(3.0 / ks_arr[i]);
        let s = (0.4 * (a3 * jbar[i].min(8.0 + 0.85 * jbar[i])).powf(1.5)
            + 0.6 * (abar[i].powf(2.0 / 3.0) * (0.8 * pbar[i])).powf(1.5))
        .powf(2.0 / 3.0);
        let t = (a3 * xbar[i]) / (xbar[i] + s + 1.0);
        d_all[i] = 2.7 * s.sqrt() * t.powf(1.5) + s * 0.27;
    }
    let mut gaps = vec![0.0f64; n];
    if n >= 2 {
        gaps[0] = (all_corners[1] - all_corners[0]) / 2.0;
        gaps[n - 1] = (all_corners[n - 1] - all_corners[n - 2]) / 2.0;
        for i in 1..n - 1 {
            gaps[i] = (all_corners[i + 1] - all_corners[i - 1]) / 2.0;
        }
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| {
        d_all[a]
            .partial_cmp(&d_all[b])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let d_sorted: Vec<f64> = order.iter().map(|&i| d_all[i]).collect();
    let w_sorted: Vec<f64> = order.iter().map(|&i| c_arr[i] * gaps[i]).collect();
    let mut cum = Vec::with_capacity(n);
    let mut acc = 0.0;
    for &w in &w_sorted {
        acc += w;
        cum.push(acc);
    }
    let last = cum[n - 1];
    let norm: Vec<f64> = cum.iter().map(|c| c / last).collect();
    let targets = [0.945, 0.935, 0.925, 0.915, 0.845, 0.835, 0.825, 0.815];
    let idx: Vec<f64> = targets
        .iter()
        .map(|&t| d_sorted[search_left(&norm, t).min(n - 1)])
        .collect();
    let p93 = np_mean(&idx[..4]);
    let p83 = np_mean(&idx[4..]);
    let d5w: Vec<f64> = d_sorted
        .iter()
        .zip(&w_sorted)
        .map(|(d, w)| d.powf(5.0) * w)
        .collect();
    let wm = (np_sum(&d5w) / np_sum(&w_sorted)).powf(0.2);
    let mut sr = 0.88 * p93 * 0.25 + 0.94 * p83 * 0.2 + wm * 0.55;
    let total = note_seq.len() as f64;
    sr *= total / (total + 60.0);
    if sr > 9.0 {
        sr = 9.0 + (sr - 9.0) / 1.2;
    }
    sr *= 0.975;

    // Graph
    let note_times = hit_times;
    let d_pre: Vec<f64> = (0..n)
        .map(|i| {
            let c = all_corners[i];
            let j = search_left(&note_times, c) as i64;
            let m = note_times.len() as i64 - 1;
            let da = (note_times[j.clamp(0, m) as usize] - c).abs();
            let db = (note_times[(j - 1).clamp(0, m) as usize] - c).abs();
            let d = da.min(db);
            let env = 0.5 * (1.0 + (std::f64::consts::PI * (d / 500.0).clamp(0.0, 1.0)).cos());
            d_all[i] * env
        })
        .collect();
    let t0 = all_corners[0];
    let t1 = all_corners[n - 1];
    let len_u = ((t1 + 100.0 - t0) / 100.0).ceil().max(0.0) as usize;
    let uni_t: Vec<f64> = (0..len_u).map(|i| t0 + i as f64 * 100.0).collect();
    let brk: Vec<bool> = uni_t
        .iter()
        .map(|&u| {
            let j = search_left(&note_times, u) as i64;
            let m = note_times.len() as i64 - 1;
            let a = (u - note_times[(j - 1).clamp(0, m) as usize]).abs();
            let b = (u - note_times[j.clamp(0, m) as usize]).abs();
            a.min(b) > 400.0
        })
        .collect();
    let mut uni_d = interp(&uni_t, &all_corners, &d_pre);
    for (v, &b) in uni_d.iter_mut().zip(&brk) {
        if b {
            *v = 0.0;
        }
    }
    let sigma = 8.0f64;
    let radius = (4.0 * sigma + 0.5) as i64;
    let mut kernel: Vec<f64> = (-radius..=radius)
        .map(|v| (-0.5 * ((v as f64 / sigma) * (v as f64 / sigma))).exp())
        .collect();
    let ksum = np_sum(&kernel);
    for v in kernel.iter_mut() {
        *v /= ksum;
    }
    let r = radius as usize;
    let mut padded = vec![0.0; r];
    padded.extend_from_slice(&uni_d);
    padded.extend(std::iter::repeat(0.0).take(r));
    let mut res: Vec<f64> = (0..uni_d.len())
        .map(|i| {
            let mut s = 0.0;
            for (j, kv) in kernel.iter().enumerate() {
                s += padded[i + j] * kv;
            }
            s
        })
        .collect();
    for (v, &b) in res.iter_mut().zip(&brk) {
        if b {
            *v = 0.0;
        }
    }
    let d_graph = interp(&all_corners, &uni_t, &res);

    Ok(SunnyOut {
        sr,
        all_corners,
        d_graph,
        pbar,
        abar,
        jbar,
        xbar,
    })
}

#[derive(Clone, Debug, Default)]
pub struct PrimarySr {
    pub sr: f64,
    pub jack_ratio: f64,
    pub jbar_max: f64,
    pub pbar_max: f64,
    pub xbar_max: f64,
    pub abar_mean: f64,
    pub jbar_share: f64,
    pub total_notes_eff: usize,
    pub graph_values: Vec<f64>,
    pub graph_times: Vec<f64>,
}

fn vmax(v: &[f64]) -> f64 {
    // np.max propagates NaN
    let mut m = f64::NEG_INFINITY;
    for &x in v {
        if x.is_nan() {
            return f64::NAN;
        }
        if x > m {
            m = x;
        }
    }
    m
}

pub fn analyze_primary_sr(bytes: &[u8]) -> Result<PrimarySr, String> {
    let sn = parse_sunny(bytes)?;
    let o = calculate(&sn)?;
    let jbar_max = vmax(&o.jbar);
    let pbar_max = vmax(&o.pbar);
    let xbar_max = vmax(&o.xbar);
    let abar_mean = np_mean(&o.abar);
    let nj = pbar_max + xbar_max;
    let jack_ratio = jbar_max / (jbar_max + nj).max(1e-9);
    let n = o.d_graph.len();
    let (gv, gt) = if n > 1 {
        let idx: Vec<usize> = if n > 300 {
            let step = (n - 1) as f64 / 299.0;
            (0..300)
                .map(|i| {
                    if i == 299 {
                        n - 1
                    } else {
                        round0(i as f64 * step) as usize
                    }
                })
                .collect()
        } else {
            (0..n).collect()
        };
        (
            idx.iter().map(|&i| round_n(o.d_graph[i], 4)).collect(),
            idx.iter().map(|&i| round_n(o.all_corners[i], 2)).collect(),
        )
    } else {
        (Vec::new(), Vec::new())
    };
    Ok(PrimarySr {
        sr: round_n(o.sr, 4),
        jack_ratio: round_n(jack_ratio, 4),
        jbar_max: round_n(jbar_max, 4),
        pbar_max: round_n(pbar_max, 4),
        xbar_max: round_n(xbar_max, 4),
        abar_mean: round_n(abar_mean, 4),
        jbar_share: round_n(jbar_max / (jbar_max + pbar_max + xbar_max + 1.0), 4),
        total_notes_eff: n,
        graph_values: gv,
        graph_times: gt,
    })
}
