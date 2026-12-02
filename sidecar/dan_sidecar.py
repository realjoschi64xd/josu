"""josu dan sidecar: runs DanOverlay's analyze_map() on maps sent over stdin.

Protocol (one JSON object per line):
  in : {"id": 7, "path": "C:/.../map.osu", "rate": 1.0, "engine": "isor"}
  out: {"id": 7, "ok": true, "result": {...analyze_map payload...}}
       {"id": 7, "ok": false, "error": "..."}
First line written is {"ready": true} once DanOverlay has loaded.

Usage: python dan_sidecar.py <path to Dan-Overlay/src>
"""

import json
import os
import sys
import traceback


def main() -> int:
    if len(sys.argv) < 2:
        print("usage: dan_sidecar.py <Dan-Overlay/src>", file=sys.stderr)
        return 2
    src = os.path.abspath(sys.argv[1])
    sys.path.insert(0, src)

    # DanOverlay logs with print(); keep real stdout for the protocol only.
    out = sys.stdout
    sys.stdout = sys.stderr

    import pipeline  # noqa: E402  (DanOverlay's src/pipeline.py)

    # DanOverlay ships prebuilt msd.exe / msd527.exe / qsr.exe in tools/bin. Those stay
    # off unless the user opts in, since msd.exe has no source in the repo. Instead,
    # MSD comes from josu-msd.exe (MinaCalc v515 built from source), if it is built.
    import minacalc_bridge
    import display_scores

    use_bins = os.environ.get("JOSU_ALLOW_DANOVERLAY_BINARIES") == "1"
    msd_source = "danoverlay" if use_bins and minacalc_bridge._CLI_PATH else None
    if not use_bins:
        josu_root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        josu_msd = os.environ.get("JOSU_MSD_EXE") or os.path.join(
            josu_root, "target", "release", "josu-msd.exe"
        )
        minacalc_bridge._CLI_PATH = josu_msd if os.path.isfile(josu_msd) else None
        msd_source = "josu-msd" if minacalc_bridge._CLI_PATH else None
        # Display-only metrics (msd527 / Quaver SR) need the other prebuilt binaries.
        display_scores.collect = lambda *a, **k: {
            "display_metric": "off", "display_msd": None, "display_qsr": None
        }

    def send(obj):
        out.write(json.dumps(obj, default=str, allow_nan=False) + "\n")
        out.flush()

    send({"ready": True, "msd": msd_source})
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        req_id = None
        try:
            req = json.loads(line)
            req_id = req.get("id")
            rate = req.get("rate")
            mod = "NM"
            if rate is not None and abs(float(rate) - 1.0) < 1e-6:
                rate = None
            result = pipeline.analyze_map(
                req["path"], mod=mod, rate=rate, engine=req.get("engine") or "isor"
            )
            if isinstance(result, dict) and result.get("error"):
                send({"id": req_id, "ok": False, "error": str(result["error"])})
            else:
                send({"id": req_id, "ok": True, "result": _clean(result)})
        except Exception as exc:  # keep serving the next map
            traceback.print_exc(file=sys.stderr)
            send({"id": req_id, "ok": False, "error": f"{type(exc).__name__}: {exc}"})
    return 0


def _clean(value):
    """Replace NaN/inf (not valid JSON) with null, recursively."""
    if isinstance(value, float):
        return value if value == value and abs(value) != float("inf") else None
    if isinstance(value, dict):
        return {str(k): _clean(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)):
        return [_clean(v) for v in value]
    return value


if __name__ == "__main__":
    sys.exit(main())
