"""Dump DanOverlay's intermediate values per map, for checking the Rust port.

Usage: python dump_reference.py <josu root> <maps.txt> <out.jsonl>

maps.txt has one .osu path per line. Each output line is one map:
  {"path", "stages": {stage: value}, "final": analyze_map(engine=isor) payload}
MSD comes from josu-msd.exe, like the sidecar.
"""

import json
import math
import os
import sys


def clean(v):
    if isinstance(v, float):
        return v if math.isfinite(v) else None
    if isinstance(v, dict):
        return {str(k): clean(x) for k, x in v.items()}
    if isinstance(v, (list, tuple)):
        return [clean(x) for x in v]
    if hasattr(v, "tolist"):
        return clean(v.tolist())
    if hasattr(v, "item"):
        return clean(v.item())
    return v


def main():
    root, maps_file, out_file = sys.argv[1:4]
    src = os.path.join(root, "third_party", "Dan-Overlay", "src")
    sys.path.insert(0, src)
    real_stdout = sys.stdout
    sys.stdout = sys.stderr

    import pipeline
    import minacalc_bridge
    import display_scores
    import isor_engine

    minacalc_bridge._CLI_PATH = os.path.join(root, "target", "release", "josu-msd.exe")
    display_scores.collect = lambda *a, **k: {"display_metric": "off", "display_msd": None, "display_qsr": None}

    stages = {}

    def record(name, fn, many=False):
        def wrapper(*a, **k):
            out = fn(*a, **k)
            if many:
                stages.setdefault(name, []).append(clean(out))
            else:
                stages[name] = clean(out)
            return out
        return wrapper

    # Patch the names isor_engine looks up at call time.
    for name, many in [
        ("analyze_primary_sr", False), ("calculate_msd", False), ("extract_features", False),
        ("biomech_numeric", False), ("extract_choke_and_local_strains", False),
        ("classify_from_parsed", False), ("classify_family", True),
        ("compute_triangulated_rank", False), ("apply_ridge_correction", False),
        ("_curve_stats", False), ("_rice_model_predict", False), ("_rice_model_vector", False),
        ("_mask_transition_entropy", False),
    ]:
        setattr(isor_engine, name, record(name, getattr(isor_engine, name), many))

    import parser as dparser
    import validator as dvalidator

    paths = [l.strip() for l in open(maps_file, encoding="utf-8") if l.strip()]
    with open(out_file, "w", encoding="utf-8") as out:
        for i, path in enumerate(paths):
            stages.clear()
            try:
                parsed = dparser.parsear_osu_v2(path, enforce_mode_mania=True)
                stages["parsed"] = clean({
                    "note_count": parsed["note_count"], "rows": len(parsed["rows"]),
                    "ln_count": parsed["ln_count"], "ln_ratio": parsed["ln_ratio"],
                    "drain_time_s": parsed["drain_time_s"], "bpm": parsed["bpm"],
                    "bpm_min": parsed["bpm_min"], "bpm_max": parsed["bpm_max"],
                    "bpm_common": parsed["bpm_common"], "od": parsed["od"],
                    "keycount_native": parsed["keycount_native"], "rejected": parsed["rejected"],
                    "warnings": len(parsed["warnings"]),
                    "first_notes": parsed["notes"][:20],
                })
                stages["domain"] = clean(dvalidator.validate_domain(parsed))
                pipeline._impl_cache.clear()
                final = pipeline.analyze_map(path, engine="isor")
                final = {k: v for k, v in final.items() if k not in ("nps_curve", "strain_graph")}
                rec = {"path": path, "stages": dict(stages), "final": clean(final)}
            except Exception as exc:  # keep going
                rec = {"path": path, "error": f"{type(exc).__name__}: {exc}"}
            out.write(json.dumps(rec) + "\n")
            if (i + 1) % 25 == 0:
                print(f"{i + 1}/{len(paths)}", file=sys.stderr, flush=True)
    sys.stdout = real_stdout


if __name__ == "__main__":
    main()
