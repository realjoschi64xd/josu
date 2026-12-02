//! Numeric helpers that reproduce Python / NumPy results exactly, so the port
//! gives the same numbers as DanOverlay (rounding, summation order, percentiles).

/// Python `round(x, n)`: rounds the exact binary value, ties to even.
pub fn round_n(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{x:.n$}").parse().unwrap_or(x)
}

/// Python `round(x)` (no digits): ties to even.
pub fn round0(x: f64) -> f64 {
    x.round_ties_even()
}

/// Python 3.12+ `sum()` of floats (Neumaier compensated summation).
pub fn py_sum<I: IntoIterator<Item = f64>>(it: I) -> f64 {
    let mut s = 0.0f64;
    let mut c = 0.0f64;
    for x in it {
        let t = s + x;
        if s.abs() >= x.abs() {
            c += (s - t) + x;
        } else {
            c += (x - t) + s;
        }
        s = t;
    }
    if c != 0.0 && c.is_finite() {
        s += c;
    }
    s
}

fn pairwise(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        let mut r = 0.0;
        for &v in a {
            r += v;
        }
        r
    } else if n <= 128 {
        let mut r = [a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]];
        let mut i = 8;
        while i < n - (n % 8) {
            for j in 0..8 {
                r[j] += a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res += a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise(&a[..n2]) + pairwise(&a[n2..])
    }
}

/// `np.sum` of a contiguous float64 array.
pub fn np_sum(a: &[f64]) -> f64 {
    0.0 + pairwise(a)
}

/// `np.mean`.
pub fn np_mean(a: &[f64]) -> f64 {
    np_sum(a) / a.len() as f64
}

/// `np.std` (ddof 0).
pub fn np_std(a: &[f64]) -> f64 {
    let m = np_mean(a);
    let d: Vec<f64> = a.iter().map(|v| (v - m) * (v - m)).collect();
    np_mean(&d).sqrt()
}

/// `np.percentile(a, q)` with the default linear method. `sorted` must be ascending.
pub fn np_percentile_sorted(sorted: &[f64], q: f64) -> f64 {
    let n = sorted.len();
    let qq = q / 100.0;
    let vi = (n as f64 - 1.0) * qq;
    let lo = vi.floor();
    let gamma = vi - lo;
    let lo_i = (lo as usize).min(n - 1);
    let hi_i = (lo_i + 1).min(n - 1);
    let a = sorted[lo_i];
    let b = sorted[hi_i];
    let diff = b - a;
    if gamma >= 0.5 {
        b - diff * (1.0 - gamma)
    } else {
        a + diff * gamma
    }
}

/// `np.searchsorted(a, v, side="left")`.
pub fn search_left(a: &[f64], v: f64) -> usize {
    a.partition_point(|&x| x < v)
}

/// `np.searchsorted(a, v, side="right")`.
pub fn search_right(a: &[f64], v: f64) -> usize {
    a.partition_point(|&x| x <= v)
}

/// `np.interp(x, xp, fp)` for one value (xp strictly increasing).
pub fn interp1(x: f64, xp: &[f64], fp: &[f64]) -> f64 {
    let n = xp.len();
    if n == 1 {
        return fp[0];
    }
    if x.is_nan() {
        return x;
    }
    if x < xp[0] {
        return fp[0];
    }
    if x > xp[n - 1] {
        return fp[n - 1];
    }
    let j = search_right(xp, x) - 1; // xp[j] <= x < xp[j+1]
    if j >= n - 1 {
        return fp[n - 1];
    }
    if xp[j] == x {
        return fp[j];
    }
    let slope = (fp[j + 1] - fp[j]) / (xp[j + 1] - xp[j]);
    let mut r = slope * (x - xp[j]) + fp[j];
    if r.is_nan() {
        r = slope * (x - xp[j + 1]) + fp[j + 1];
        if r.is_nan() && fp[j] == fp[j + 1] {
            r = fp[j];
        }
    }
    r
}

pub fn interp(xs: &[f64], xp: &[f64], fp: &[f64]) -> Vec<f64> {
    xs.iter().map(|&x| interp1(x, xp, fp)).collect()
}

/// Logistic `1/(1+exp(-k(x-x0)))` with DanOverlay's ±50 clamp.
pub fn sigmoid(x: f64, k: f64, x0: f64) -> f64 {
    let z = (k * (x - x0)).clamp(-50.0, 50.0);
    1.0 / (1.0 + (-z).exp())
}

/// Python's `float(str)` for the strings osu! files contain.
pub fn py_float(s: &str) -> Option<f64> {
    let t = s.trim();
    let t2: String = if t.contains('_') {
        t.replace('_', "")
    } else {
        t.to_string()
    };
    match t2.to_ascii_lowercase().as_str() {
        "inf" | "+inf" | "infinity" | "+infinity" => return Some(f64::INFINITY),
        "-inf" | "-infinity" => return Some(f64::NEG_INFINITY),
        "nan" | "+nan" | "-nan" => return Some(f64::NAN),
        _ => {}
    }
    if t2.is_empty() || t2.contains(|c: char| c.is_ascii_alphabetic() && c != 'e' && c != 'E') {
        return None;
    }
    t2.parse::<f64>().ok()
}

/// Python's `int(str)` (base 10, surrounding whitespace allowed).
pub fn py_int(s: &str) -> Option<i64> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    if t.is_empty() || t.starts_with('+') {
        return None;
    }
    let t2: String = if t.contains('_') {
        t.replace('_', "")
    } else {
        t.to_string()
    };
    t2.parse::<i64>().ok()
}

/// Python float floor division `a // b`.
pub fn py_floordiv(a: f64, b: f64) -> f64 {
    let mut m = a % b;
    let mut div = (a - m) / b;
    if m != 0.0 && ((b < 0.0) != (m < 0.0)) {
        m += b;
        div -= 1.0;
    }
    let _ = m;
    if div != 0.0 {
        let mut fl = div.floor();
        if div - fl > 0.5 {
            fl += 1.0;
        }
        fl
    } else {
        (0.0f64).copysign(a / b)
    }
}

/// Python `int(float(s))`: truncates toward zero.
pub fn py_int_float(s: &str) -> Option<i64> {
    let v = py_float(s)?;
    if !v.is_finite() {
        return None;
    }
    Some(v.trunc() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounding() {
        assert_eq!(round_n(2.675, 2), 2.67);
        assert_eq!(round_n(0.125, 2), 0.12);
        assert_eq!(round0(2.5), 2.0);
    }
}
