//! Port of DanOverlay `rhythm_profile.classify_from_parsed` for parser output,
//! where every note is a tap (no LN kinds, no timing points) and key_count is 4.

use super::num::{py_sum, round0, round_n};
use super::parser::Parsed;

#[derive(Clone)]
struct Frame {
    offset: f64,
    mpb: f64,
    active: usize,
    jacks: usize,
    dir: u8, // 0 none, 1 right, 2 left, 3 inward, 4 outward
    roll: bool,
    cols: Vec<usize>,
}

fn detect_flow(prev: &[usize], cur: &[usize]) -> (u8, bool) {
    if prev.is_empty() || cur.is_empty() {
        return (0, false);
    }
    let (pl, pr) = (prev[0] as i64, *prev.last().unwrap() as i64);
    let (cl, cr) = (cur[0] as i64, *cur.last().unwrap() as i64);
    let (dl, dr) = (cl - pl, cr - pr);
    let dir = if dl > 0 {
        if dr > 0 {
            1
        } else {
            3
        }
    } else if dl < 0 {
        if dr < 0 {
            2
        } else {
            4
        }
    } else if dr < 0 {
        3
    } else if dr > 0 {
        4
    } else {
        0
    };
    (dir, pl > cr || pr < cl)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Rhythm {
    Linear,
    Harmonic,
    Anchor,
}

fn det_stream(f: &[Frame]) -> usize {
    if f.len() < 5 {
        return 0;
    }
    if f[..5].iter().all(|x| x.active == 1 && x.jacks == 0) && f[0].cols[0] != f[4].cols[0] {
        return 5;
    }
    0
}
fn det_anchor(f: &[Frame]) -> usize {
    if f.is_empty() {
        return 0;
    }
    if f[0].jacks > 1 && f[0].mpb < 2000.0 {
        1
    } else {
        0
    }
}
fn det_harmonic(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    let (a, b, c, d) = (&f[0], &f[1], &f[2], &f[3]);
    if a.active > 1
        && a.jacks == 0
        && b.jacks == 0
        && c.jacks == 0
        && d.jacks == 0
        && (b.active > 1 || c.active > 1 || d.active > 1)
    {
        return 4;
    }
    0
}

fn sub_long_jacks(f: &[Frame]) -> usize {
    if f.len() < 5 {
        return 0;
    }
    if f[..5].iter().all(|x| x.jacks > 0) {
        for col in &f[0].cols {
            if f[1..5].iter().all(|x| x.cols.contains(col)) {
                return 5;
            }
        }
    }
    0
}
fn sub_chord_jacks(f: &[Frame]) -> usize {
    if f.len() < 2 {
        return 0;
    }
    let (a, b) = (&f[0], &f[1]);
    if a.active > 2 && b.active > 1 && b.jacks >= 1 && (b.active < a.active || b.jacks < b.active) {
        return 2;
    }
    0
}
fn sub_mini_jacks(f: &[Frame]) -> usize {
    if f.len() < 2 {
        return 0;
    }
    if f[0].jacks > 0 && f[1].jacks == 0 {
        2
    } else {
        0
    }
}
fn sub_handstream(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    if f[0].active == 3 && f[..4].iter().all(|x| x.jacks == 0) {
        4
    } else {
        0
    }
}
fn sub_jumpstream(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    let (a, b, c, d) = (&f[0], &f[1], &f[2], &f[3]);
    if a.active == 2
        && a.jacks == 0
        && b.active == 1
        && b.jacks == 0
        && c.jacks == 0
        && d.jacks == 0
        && c.active < 3
        && d.active < 3
    {
        return 4;
    }
    0
}
fn sub_jump_trill(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    if f[..4].iter().all(|x| x.active == 2) && f[1].roll && f[2].roll && f[3].roll {
        4
    } else {
        0
    }
}
fn sub_split_trill(f: &[Frame]) -> usize {
    if f.len() < 3 {
        return 0;
    }
    let (b, c) = (&f[1], &f[2]);
    if f[..3].iter().all(|x| x.active == 2) && b.jacks == 0 && c.jacks == 0 && !b.roll && !c.roll {
        3
    } else {
        0
    }
}
fn sub_gluts(f: &[Frame]) -> usize {
    if f.len() < 3 {
        return 0;
    }
    if f[1].jacks == 1 && f[2].jacks == 1 {
        for col in &f[0].cols {
            if f[1].cols.contains(col) && f[2].cols.contains(col) {
                return 0;
            }
        }
        return 3;
    }
    0
}
fn sub_quad_stream(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    if f[0].active == 4 && f[2].jacks == 0 && f[3].jacks == 0 {
        4
    } else {
        0
    }
}
fn sub_roll(f: &[Frame]) -> usize {
    if f.len() < 3 {
        return 0;
    }
    if f[..3].iter().all(|x| x.active == 1)
        && (f[..3].iter().all(|x| x.dir == 2) || f[..3].iter().all(|x| x.dir == 1))
    {
        return 3;
    }
    0
}
fn sub_trill(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    if f[1].jacks == 0
        && f[2].jacks == 0
        && f[3].jacks == 0
        && f[0].cols == f[2].cols
        && f[1].cols == f[3].cols
    {
        4
    } else {
        0
    }
}
fn sub_mini_trill(f: &[Frame]) -> usize {
    if f.len() < 4 {
        return 0;
    }
    if f[1].jacks == 0 && f[2].jacks == 0 && f[0].cols == f[2].cols && f[1].cols != f[3].cols {
        4
    } else {
        0
    }
}

type Det = fn(&[Frame]) -> usize;

fn subs(r: Rhythm) -> &'static [(&'static str, Det)] {
    match r {
        Rhythm::Linear => &[
            ("rolls", sub_roll),
            ("trills", sub_trill),
            ("mini_trills", sub_mini_trill),
        ],
        Rhythm::Harmonic => &[
            ("handstream", sub_handstream),
            ("split_trill", sub_split_trill),
            ("jump_trill", sub_jump_trill),
            ("jumpstream", sub_jumpstream),
        ],
        Rhythm::Anchor => &[
            ("long_jacks", sub_long_jacks),
            ("quad_stream", sub_quad_stream),
            ("gluts", sub_gluts),
            ("chord_jacks", sub_chord_jacks),
            ("mini_jacks", sub_mini_jacks),
        ],
    }
}

fn rhythm_weight(r: Rhythm) -> f64 {
    match r {
        Rhythm::Linear => 1.0 / 3.0,
        Rhythm::Harmonic => 0.65,
        Rhythm::Anchor => 0.90,
    }
}
fn rhythm_family(r: Rhythm) -> &'static str {
    match r {
        Rhythm::Linear => "stream",
        Rhythm::Harmonic => "speed",
        Rhythm::Anchor => "jack",
    }
}
fn sub_family(s: &str) -> Option<&'static str> {
    Some(match s {
        "rolls" => "stream",
        "trills" | "mini_trills" | "split_trill" | "jump_trill" | "chord_roll" | "brackets" => {
            "tech"
        }
        "chord_stream" | "jumpstream" | "double_jump" | "triple_jump" | "light_chords" => "speed",
        "handstream" | "quad_stream" | "dense_chords" => "stamina",
        "long_jacks" | "chord_jacks" | "mini_jacks" | "gluts" => "jack",
        _ => return None,
    })
}

struct Texture {
    rhythm: Rhythm,
    sub: Option<&'static str>,
    volatile: bool,
    start: f64,
    end: f64,
    mpb: f64,
}

struct Profile {
    rhythm: Rhythm,
    dominant: Option<&'static str>,
    bpm: i64,
    volatile: bool,
    coverage: f64,
    importance: f64,
}

pub struct RhythmClass {
    pub family: &'static str,
    pub confidence: f64,
}

fn hybrid() -> RhythmClass {
    RhythmClass {
        family: "hybrid",
        confidence: 0.0,
    }
}

pub fn classify_from_parsed(p: &Parsed) -> RhythmClass {
    if p.notes.is_empty() {
        return hybrid();
    }
    let kc = 4usize;
    // time -> columns present (data slots "tap")
    let mut rows: Vec<(f64, [bool; 4])> = Vec::new();
    for &(t, c) in &p.notes {
        let t = t as f64;
        if rows.last().map(|r| r.0) != Some(t) {
            rows.push((t, [false; 4]));
        }
        if (c as usize) < kc && c >= 0 {
            rows.last_mut().unwrap().1[c as usize] = true;
        }
    }
    let first = rows[0].0;
    let last = rows.iter().map(|r| r.0).fold(first, f64::max);
    let total_ms = if last - first != 0.0 {
        last - first
    } else {
        60000.0
    };

    let cols_of = |d: &[bool; 4]| -> Vec<usize> { (0..kc).filter(|&k| d[k]).collect() };
    let mut prev = cols_of(&rows[0].1);
    if prev.is_empty() {
        return hybrid();
    }
    let mut prev_t = first;
    let mut frames = Vec::new();
    for (t, d) in &rows[1..] {
        let active = cols_of(d);
        if active.is_empty() {
            continue;
        }
        let (dir, roll) = detect_flow(&prev, &active);
        let jacks = active.iter().filter(|c| prev.contains(c)).count();
        frames.push(Frame {
            offset: t - first,
            mpb: (t - prev_t) * 4.0,
            active: active.len(),
            jacks,
            dir,
            roll,
            cols: active.clone(),
        });
        prev = active;
        prev_t = *t;
    }
    if frames.is_empty() {
        return hybrid();
    }

    // textures
    let mut tex: Vec<Texture> = Vec::new();
    let prim: [(Rhythm, Det); 3] = [
        (Rhythm::Linear, det_stream),
        (Rhythm::Harmonic, det_harmonic),
        (Rhythm::Anchor, det_anchor),
    ];
    for i in 0..frames.len() {
        let rem = &frames[i..];
        for &(r, det) in &prim {
            let n = det(rem);
            if n == 0 {
                continue;
            }
            let mut best = (n, None);
            for &(name, sf) in subs(r) {
                let m = sf(rem);
                if m > best.0 {
                    best = (m, Some(name));
                }
            }
            let ml = best.0;
            let seg = &rem[..ml];
            let mean = py_sum(seg.iter().map(|s| s.mpb)) / seg.len() as f64;
            let mixed = !seg.iter().all(|s| (s.mpb - mean).abs() < 5.0);
            let end = if ml < rem.len() {
                rem[ml].offset
            } else {
                total_ms
            };
            tex.push(Texture {
                rhythm: r,
                sub: best.1,
                volatile: mixed,
                start: seg[0].offset,
                end,
                mpb: mean,
            });
        }
    }

    // bundles
    struct G {
        anchor: f64,
        sum: f64,
        count: usize,
    }
    let mut stable: Vec<G> = Vec::new();
    let mut vol: Vec<(Rhythm, G)> = Vec::new();
    let mut refs: Vec<(bool, usize)> = Vec::new();
    for t in &tex {
        if t.volatile {
            match vol.iter().position(|v| v.0 == t.rhythm) {
                Some(i) => {
                    vol[i].1.sum += t.mpb;
                    vol[i].1.count += 1;
                    refs.push((true, i));
                }
                None => {
                    vol.push((
                        t.rhythm,
                        G {
                            anchor: t.mpb,
                            sum: t.mpb,
                            count: 1,
                        },
                    ));
                    refs.push((true, vol.len() - 1));
                }
            }
        } else {
            match stable.iter().position(|g| (g.anchor - t.mpb).abs() < 5.0) {
                Some(i) => {
                    stable[i].sum += t.mpb;
                    stable[i].count += 1;
                    refs.push((false, i));
                }
                None => {
                    stable.push(G {
                        anchor: t.mpb,
                        sum: t.mpb,
                        count: 1,
                    });
                    refs.push((false, stable.len() - 1));
                }
            }
        }
    }
    let gbpm = |g: &G| {
        let avg = g.sum / g.count.max(1) as f64;
        if avg > 0.0 {
            round0(60000.0 / avg) as i64
        } else {
            0
        }
    };
    let sb: Vec<i64> = stable.iter().map(gbpm).collect();
    let vb: Vec<i64> = vol.iter().map(|v| gbpm(&v.1)).collect();

    // profiles grouped by (rhythm, volatile, bpm), first-seen order
    struct PG {
        rhythm: Rhythm,
        volatile: bool,
        bpm: i64,
        items: Vec<usize>,
    }
    let mut groups: Vec<PG> = Vec::new();
    for (ti, t) in tex.iter().enumerate() {
        let bpm = if refs[ti].0 {
            vb[refs[ti].1]
        } else {
            sb[refs[ti].1]
        };
        match groups
            .iter_mut()
            .find(|g| g.rhythm == t.rhythm && g.volatile == t.volatile && g.bpm == bpm)
        {
            Some(g) => g.items.push(ti),
            None => groups.push(PG {
                rhythm: t.rhythm,
                volatile: t.volatile,
                bpm,
                items: vec![ti],
            }),
        }
    }
    let mut profiles: Vec<Profile> = groups
        .iter()
        .map(|g| {
            let mut se: Vec<(f64, f64)> = g
                .items
                .iter()
                .map(|&i| (tex[i].start, tex[i].end))
                .collect();
            se.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            let mut total = 0.0f64;
            let (mut cs, mut ce) = se[0];
            for &(s, e) in &se[1..] {
                if ce < e {
                    total += ce - cs;
                    cs = s;
                    ce = e;
                } else {
                    ce = ce.max(e);
                }
            }
            total += ce - cs;
            let mut counter: Vec<(&'static str, usize)> = Vec::new();
            for &i in &g.items {
                if let Some(s) = tex[i].sub {
                    match counter.iter_mut().find(|c| c.0 == s) {
                        Some(c) => c.1 += 1,
                        None => counter.push((s, 1)),
                    }
                }
            }
            counter.sort_by(|a, b| b.1.cmp(&a.1));
            let dominant = counter.first().map(|c| c.0);
            Profile {
                rhythm: g.rhythm,
                dominant,
                bpm: g.bpm,
                volatile: g.volatile,
                coverage: total,
                importance: total * rhythm_weight(g.rhythm) * (g.bpm.max(1) as f64),
            }
        })
        .collect();
    profiles.sort_by(|a, b| b.importance.total_cmp(&a.importance));
    let keep: Vec<bool> = profiles
        .iter()
        .map(|p| {
            !profiles
                .iter()
                .any(|o| o.rhythm == p.rhythm && o.coverage * 0.5 > p.coverage && o.bpm > p.bpm)
        })
        .collect();
    let mut counts: Vec<(Rhythm, usize)> = Vec::new();
    let mut capped: Vec<Profile> = Vec::new();
    for (p, k) in profiles.into_iter().zip(keep) {
        if !k {
            continue;
        }
        let c = match counts.iter_mut().find(|c| c.0 == p.rhythm) {
            Some(c) => c,
            None => {
                counts.push((p.rhythm, 0));
                counts.last_mut().unwrap()
            }
        };
        if c.1 < 3 {
            c.1 += 1;
            capped.push(p);
        }
    }
    capped.sort_by(|a, b| b.importance.total_cmp(&a.importance));
    if capped.is_empty() {
        return hybrid();
    }

    // classify_texture_profile
    let top = capped[0].importance;
    let important: Vec<&Profile> = capped
        .iter()
        .filter(|p| p.importance / top.max(1.0) > 0.5)
        .collect();
    let primary = important.first().copied().unwrap_or(&capped[0]);
    let secondary = important.get(1).copied();
    let mut primary_family = rhythm_family(primary.rhythm);
    if let Some(f) = primary.dominant.and_then(sub_family) {
        primary_family = f;
    }
    let mut is_hybrid = false;
    if let Some(s) = secondary {
        if let Some(d) = s.dominant {
            let sf = sub_family(d).unwrap_or(rhythm_family(s.rhythm));
            if sf != primary_family {
                is_hybrid = true;
            }
        }
    }
    let mut is_tech = primary.volatile || (is_hybrid && primary.bpm < 150);
    if matches!(
        primary.dominant,
        Some(
            "trills"
                | "mini_trills"
                | "split_trill"
                | "jump_trill"
                | "chord_roll"
                | "brackets"
                | "column_lock"
                | "shield"
                | "inverse"
        )
    ) {
        is_tech = true;
    }
    let mut family = if is_hybrid && is_tech {
        "tech"
    } else if is_hybrid {
        "hybrid"
    } else if is_tech {
        "tech"
    } else {
        primary_family
    };
    if (family == "speed" || family == "stream") && p.bpm > 200.0 && p.drain_time_s > 100.0 {
        family = "stamina";
    }
    let total_imp = py_sum(capped.iter().take(5).map(|p| p.importance)) + 1.0;
    let confidence = round_n(primary.importance / total_imp, 2).min(1.0);
    RhythmClass { family, confidence }
}
