"""Compare native (Rust) estimator stages against the Python reference dump."""
import json, sys, collections, math
ref = {json.loads(l)["path"]: json.loads(l) for l in open(sys.argv[1], encoding="utf-8")}
nat = {json.loads(l)["path"]: json.loads(l) for l in open(sys.argv[2], encoding="utf-8")}
TOL = 1e-9
bad = collections.Counter(); seen = collections.Counter(); ex = {}
def cmp(stage, key, a, b, path):
    seen[(stage, key)] += 1
    if isinstance(a, bool) or isinstance(b, bool) or isinstance(a, str) or isinstance(b, str):
        ok = a == b
    elif isinstance(a, (int, float)) and isinstance(b, (int, float)):
        ok = abs(a - b) <= TOL * max(1, abs(a)) or (math.isnan(a) and math.isnan(b))
    else:
        return
    if not ok:
        bad[(stage, key)] += 1
        ex.setdefault((stage, key), (a, b, path))
STAGE_MAP = {"triang": None}
dp_exact = dp_close = tier_eq = cel_eq = n = 0
for p, r in ref.items():
    q = nat.get(p)
    if not q:
        continue
    rs, qs = r["stages"], q.get("stages", {})
    for st, qv in qs.items():
        rv = rs.get(st)
        if st == "triang":
            rv = (r["final"].get("debug") or {}).get("isor") or {}
            rv = {"mod_sr": rv.get("modulated_sr"), "dp_sr": rv.get("dp_sr"), "dp_choke": rv.get("dp_choke"), "dp_msd": rv.get("dp_msd"), "sk_key": rv.get("sk_key"), "ridge_correction": rv.get("ridge_correction")}
        if st == "biomech_numeric" and isinstance(rv, dict):
            for k, v in (qv.get("stats") or {}).items():
                cmp(st, "stats." + k, (rv.get("stats") or {}).get(k), v, p)
        if not isinstance(rv, dict):
            continue
        for k, v in qv.items():
            if k in rv:
                cmp(st, k, rv[k], v, p)
    rf, qf = r["final"], q["final"]
    if rf.get("dp") is None and qf.get("dp") is None:
        continue
    eng = rf.get("engine")
    n += 1
    for sub, dk in (("celestial", "dp_celestial"), ("signicial", "dp_signicial"), ("shoegazer", "dp_shoegazer"), ("ln_course", "dp_ln")):
        a_, b_ = rf.get(sub), qf.get(sub)
        cmp(f"{eng}.{sub}", "present", a_ is not None, b_ is not None, p)
        if isinstance(a_, dict) and isinstance(b_, dict):
            for k in ("label", dk, "confidence", "beyond"):
                cmp(f"{eng}.{sub}", k, a_.get(k), b_.get(k), p)
    a, b = rf.get("dp"), qf.get("dp")
    if a is not None and b is not None:
        dp_exact += a == b; dp_close += abs(a - b) <= 0.05
        tier_eq += rf.get("dan_label") == qf.get("dan_label")
        cel_eq += (rf.get("celestial") or {}).get("label") == (qf.get("celestial") or {}).get("label")
    for k in ("dp", "dan_label", "sublevel", "confidence", "sr", "family", "overall_msd", "primary_role", "engine", "ln_route", "bpm", "bpm_min", "bpm_max", "bpm_common", "od", "note_count", "duration_s"):
        cmp(f"{eng}.final", k, rf.get(k), qf.get(k), p)
    for k in set(rf.get("skillsets") or {}) | set(qf.get("skillsets") or {}):
        cmp(f"{eng}.final", "skillsets." + k, (rf.get("skillsets") or {}).get(k), (qf.get("skillsets") or {}).get(k), p)
print(f"maps: {n}  dp exact {dp_exact}  |d|<=0.05 {dp_close}  reform label equal {tier_eq}  celestial equal {cel_eq}")
for k in sorted(bad, key=lambda k: -bad[k]):
    a, b, p = ex[k]
    print(f"{bad[k]:4d}/{seen[k]:<4d} {k[0]}.{k[1]}: ref={a!r} nat={b!r}  {p[-70:]}")
