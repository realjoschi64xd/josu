# josu

osu!mania companion toolkit in Rust, with a C API. First feature: **dan estimates for your whole library**, using [DanOverlay](https://github.com/acarranzao1a-png/Dan-Overlay)'s estimator (MIT).

## Layout

| Path | What |
|---|---|
| `crates/josu-core` | Library: `.osu` reader, stable/lazer library scan, dan engine (`danov/` = native port), C ABI (`ffi.rs`) |
| `crates/josu-app` | `josu-app` desktop app (egui): library table and a Settings tab for folders |
| `crates/josu-cli` | `josu` command-line tool |
| `crates/josu-msd` | MinaCalc v515 (Etterna MSD) built from source; replaces DanOverlay's prebuilt `msd.exe` |
| `include/josu.h` | C header for `josu_core.dll` / `josu_core.lib` |
| `sidecar/dan_sidecar.py` | Optional: runs DanOverlay's Python `analyze_map()` over stdin/stdout JSON |
| `tools/parity` | Dumps DanOverlay's intermediate values and compares the native port against them |
| `third_party/Dan-Overlay` | DanOverlay source (git clone) |

## How dans are computed

`crates/josu-core/src/danov` is a Rust port of DanOverlay's estimator: the parser, features, Sunny SR, biomech strain, MinaCalc MSD (linked in-process), the ISOR engine with its ridge/RBF/tree models, the legacy SR-ruler engine, and the Celestial, Signicial, Shoegazer, LN Course and 7K rulers. It needs no Python and runs no external programs. Model files are compiled into the library.

Routing is the same as DanOverlay's default: ISOR for 4K maps with LN ratio <= 0.18, the legacy engine for 7K and LN-heavy maps.

The port reproduces Python's float behaviour (`round()`, `sum()`, NumPy's pairwise sums and percentiles) so results come out identical rather than merely close:

| Check | Maps | Identical |
|---|---|---|
| Dan-course maps, every intermediate stage (`tools/parity`) | 319 | 319 |
| Random library sample (249 4K, 50 7K) | 299 | 299 |
| Whole stable library vs the sidecar, all dan sets | 5,589 | 5,588 (the other one is a sidecar MSD failure) |

The full library (about 10,000 maps) rates in about a minute with `--all-sets`, against several minutes for the sidecar.

The native engine only rates at 1.0x. For rates, `--engine sidecar` still runs DanOverlay's Python code: one Python process per worker, with maps sent and results returned as JSON lines.

DanOverlay's prebuilt `.exe` files (`msd.exe`, `msd527.exe`, `qsr.exe`) are **not** run by default. MSD comes from `josu-msd.exe` instead. Set `JOSU_ALLOW_DANOVERLAY_BINARIES=1` to use DanOverlay's own binaries.

Accuracy on the dan-course maps in one local library (154 maps whose difficulty name gives their Reform dan):

| MSD source | Exact tier | Within 1 tier |
|---|---|---|
| none | 26% | 80% |
| `josu-msd`, goal 0.93, raw MSD (default) | 60% | 95% |
| `josu-msd`, goal 1.0, SSR | 40% | 88% |

`josu-msd` reads `JOSU_MSD_GOAL` / `JOSU_MSD_MODE` when DanOverlay calls it with no arguments.

Dan sets returned:
- **Reform** (1st–10th, Alpha–Kappa) and **Celestial**: always.
- **Signicial**, **Shoegazer**, **LN Course**: on LN-heavy maps always, on other 4K maps with `--all-sets`.
- **7K tiers** (0th–10th, Gamma, Azimuth, Zenith, Stellium): on 7K maps (`--keys 7` or `--keys 0`).

## Build

Needs Rust and LLVM (libclang, for building MinaCalc). The DanOverlay checkout and Python 3 with `numpy` are only needed for `--engine sidecar` and `tools/parity`.

```powershell
git clone --depth 1 https://github.com/acarranzao1a-png/Dan-Overlay.git third_party/Dan-Overlay
cargo build --release
```

## Desktop app

Open `target\release\josu-app.exe`, or the `josu` shortcut on the desktop.

- **Settings**: the library folders. On first launch josu fills these in by checking the default osu! locations and the same paths on other drives. You can add or remove folders, or re-run "Detect automatically". For stable, pick the `Songs` folder; for lazer, pick the `files` folder. Picking the `osu!` / `osu` folder above either one also works. This tab also has the key count, dan sets, parallel jobs and rate-on-launch options.
- **Etterna / StepMania**: add your Etterna `Songs` folder in Settings (josu finds `C:\Games\Etterna\Songs` and the usual install folders on its own). Every `.sm` / `.ssc` chart is converted to an osu!mania file in `%APPDATA%\josu\etterna`, using StepMania timing (offset, BPM changes, stops, delays, warps, fakes). They then get dans, MSD and osu! stars and are playable like any other map, at constant scroll speed as in Etterna. josu's MSD matches Etterna's own on average (median difference 0.03 over 1,033 charts), but single charts can differ by a few points because josu uses a different MinaCalc version than Etterna 0.75. The CLI takes `--etterna <DIR>`.
- **Quaver**: add your Quaver `Songs` folder in Settings (josu finds Quaver in your Steam libraries on its own). Every `.qua` chart (4K and 7K) is converted to an osu!mania file in `%APPDATA%\josu\quaver`, rated like any other map and shown with Game = Quaver. 4K charts are playable with Quaver's scroll speeds: SVs carry over BPM changes as in Quaver, `BPMDoesNotAffectScrollVelocity` and the initial scroll velocity are honoured, and stops (SV 0) and reverse scroll (negative SV) work. The exact speeds go in a `[JosuScroll]` section of the converted file, which osu! ignores. Timing groups (per-note scroll speeds) aren't supported; those charts use the map's main scroll speeds. Judging uses the osu!mania or Etterna rules you choose, not Quaver's. The CLI takes `--quaver <DIR>`.
- **Library**: every rated map, with search, dan / role / skill / game filters and sortable columns. Pack is the Etterna pack folder a chart is in; Mapper is the map's creator (for Etterna: the chart's credit, the simfile's credit, its description, or the `Song (Mapper)` folder name, in that order). Stars is osu!'s own star rating: lazer's current algorithm, computed with `rosu-pp`. MSD is Etterna's overall MSD; hover it to see the per-skillset values. LN is the share of a map's notes that are long notes; the **LN %** range next to the filters shows only maps within it (for example 40–100 % for LN maps, 0–10 % to skip them). Right-click a difficulty to show it in Explorer or copy its path. "Export CSV…" writes the same CSV as the CLI. "Rates…" (next to it, or right-click a difficulty → Rates…) shows the map you last clicked at another rate, 0.5x–2.0x: star rating (osu!'s calculation at that rate, via `rosu-pp`), MSD (MinaCalc at that rate, as in Etterna; hover for the skillsets) and Reform dan, next to its 1.0x values. The dan is DanOverlay's native estimate on the chart sped up to that rate, which is close to but not the same as the Python version's own rate handling; it never shows an easier dan at a faster rate. "▶ Play at 1.20x" in the same window plays the map at that rate: the chart and song are sped up (or slowed down) together before the play starts, so judging windows, the audio offset and Space-skip all stay in real milliseconds, and the rate shows in the play header and on the results screen (R retries at the same rate). "Change pitch with rate" (off by default) makes the song higher when faster and lower when slower; off keeps the pitch with a time stretch (WSOLA, the method SoundTouch uses). Double-clicking a map still plays it at 1.0x.

- **Skills**: your skill per skillset (stream, jumpstream, handstream, stamina, jackspeed, chordjack, technical) and maps to play next. Every finished play is saved to `%APPDATA%\josu\scores.jsonl` and rated the way Etterna rates scores: MinaCalc on the map at the rate you played, with your Wife3 J4 accuracy as the goal. Josu tracks that J4 accuracy on every play whatever rules you play by, so lenient rules (osu! OD 1) don't inflate your skills. Your best play on each map counts, combined into one rating per skillset like Etterna's player rating; your weakest skillset is marked, once you've played at least 5 maps that are mainly that skillset (until then the bar says how many you have, since it's low mostly for lack of plays). On the right are the four map types: jack, speed, tech and stamina, each rated from your plays on maps with that role in the library (your best play on each map, at least 3 maps). Plays with a manip score of 30 or more don't count toward the skillsets: they make up **Manip**, a skill of its own, rated the same way (mash a harder map more cleanly and it goes up), shown with your average manip accuracy (also judged at J4). **What to play** suggests up to 20 maps from your library in a skillset (your weakest by default, or Manip: maps that are mainly stream, jumpstream, handstream or technical) for **Warm up** (2–4 MSD below your rating), **Train** (1 below to 0.5 above) or **Push** (0.5–2 above), optionally at a rate (0.8x–1.5x, MSD estimated) when that brings a map into range, each with a Play button. A map counts as being in a skillset when that skillset is within 8 % of its highest one. The **Skill** list also has Any, and the **Type** list next to it narrows to DanOverlay's four map types (jack, speed, tech, stamina); use either alone or both together, e.g. LN + Tech. With a skill picked, your level in it decides how hard the maps are; with just a type, your rating on maps of that type; with neither, your overall rating. With no plays yet, you set your level by hand. **LN** is a skill of its own too, in osu! stars, because lazer's star rating rates LN maps well and Etterna's calculator badly underrates them: the average star rating (at the rate played) of your best 5 maps with at least 40 % long notes (you set the share) played with 70 %+ Wife3 J4, once there are at least 3 such plays (until then you set your LN level by hand). Those plays also count toward the skillsets, as in Etterna. Pick LN in What to play for LN-heavy maps by star rating; their Dan column shows DanOverlay's LN Course dan where the map has one. **SV** is a skill as well: the library's SV column and SV % filter show the share of a map's notes read during real SV: the scroll speed (BPM changes times SV) changes at least 3 times, by more than 10 %, in the second before the note. A few BPM sections, a lone stop, or slightly-off anti-SV don't make a map an SV map, and tiny blips (a green line a few ms after a red one) are ignored, and the SV skill is rated like the skillsets from your plays on maps from 20 % SV (you set it) with Follow SV on. MSD ignores SV, so compare it with your skillsets to see how much readability costs you. That also makes the SV rating lower than what your hands can do, so SV suggestions with no more SV than you've already played at 90 %+ (Wife3 J4) are a bit harder: halfway from your SV rating to your overall one, 2 MSD at most. Maps with more SV than that keep the normal range. A rate changes how hard the notes are but not how much SV there is, so with Use rates on, SV maps can be slowed down as far as 0.5x to fit your level, but no more than they need, and the least slowed ones come first. Jackspeed maps work the same way. **Hide vibro** (on by default) leaves out maps where 10 % or more of the notes are in runs of 6 or more on one key with less than 105 ms between them (143 BPM 1/4 jacks) at the rate they're suggested at. Suggestions leave out filler difficulties (with Hide fillers on) and show a difficulty that's in your library twice (stable and lazer) once.
- **Skin & play**: the built-in 4K player and its skin. Double-click a difficulty in the Library (or right-click → Play) to play it. You get osu!mania's OD timing windows as osu!lazer has them (MAX/300/200/100/50/miss; unlike stable, MAX also tightens with OD: ±21.5 ms at OD 2, ±13.5 at OD 10), long notes, combo, accuracy, a hit-error bar, and a results screen with grade, mean error, unstable rate and a **Manip** score (0–100). Manip looks at back-to-back notes in different columns 10–200 ms apart: a pair counts as mashed when you pressed it less than a quarter of its gap apart, or in the wrong order. The score is the share of those notes that are in a mashed pair, so 0 = every note pressed with its own timing and 100 = everything mashed together, like a trill played as chords. It needs at least 20 such pairs, otherwise it shows –. When something was mashed, **Manip accuracy** shows how well those mashed notes were judged (osu! accuracy or Wife3, 100% = every mash perfect). Pressed together, a pair is best hit exactly halfway between its two notes, each then off by half the gap: missing the middle lowers it, and so does mashing notes so far apart that even the middle only gives a 100 or 50. Hovering shows the best possible with every mash dead centre. **Too fast / slow** looks at the notes you hit worse than Great (osu!: 100 or 50): early ones push it positive (rushing), late ones negative (dragging), each weighted by how many notes are within half a second of it, so a rushed note in a dense stream counts more than one in a slow part; hovering shows the two parts apart. **Vibro** is the share of your key presses that hit no note, which spamming leaves behind. Notes follow the map's SV and BPM changes like osu!mania (speed = BPM ÷ the map's main BPM × SV); turn that off for constant speed. F11 switches borderless fullscreen (also in Settings). Presses are judged at the moment the key moved, not at the frame they show up in. Library rating pauses while you play and goes on at the results. F3/F4 change scroll speed while playing; Space skips a long intro or break (when the next note is 5 s or more away, it jumps to 1.5 s before it); Esc quits; R retries from the results. Judging is selectable: **osu!mania** at each map's own OD or a fixed OD 0–10, or **Etterna** at J4–J8 or Justice (J9), with Etterna's windows (Marvelous 22.5 / Perfect 45 / Great 90 / Good 135 ms at J4, scaled by the judge; Bad stays 180 ms), Wife3 accuracy, Etterna grades (AA, AAA, …), Good/Bad/Miss breaking combo, and holds judged OK/NG (letting go more than 250 ms early drops the hold). Keys (default D F J K), scroll speed, audio offset and volume are set here and are the same for every skin. **Allow special** (off by default) adds the Etterna-only objects a chart has: mines (red diamonds; pressing within 75 ms of one, or holding its key as it passes, costs 7 Wife3 points, and under osu! rules it is only counted), fakes (faint notes that are never judged), lifts (judged when you let go instead of when you press) and rolls (long notes marked like Etterna's DivideByZero / MultiplyByZero roll: a dash every half note width and side bars every full width, fixed on screen and scrolling with the roll, the same in every song; tap the key again at least every 0.5 s until the end instead of holding it; a gap longer than that drops the roll, NG in Etterna). With the setting off, rolls play as normal long notes. These are kept in a separate `[JosuSpecial]` section of the converted chart, so dans, MSD and stars are the same with the setting on or off.
  - The **josu skin** is colours and sizes you can edit here, with a live preview. "Import osu! skin…" takes an osu! skin folder and copies its 4K `[Mania]` settings (column widths, spacing, hit position, colours) and its note, long-note and key images into a new josu skin. Skins are stored in `%APPDATA%\josu\skins`.
  - "Try it" (or `josu-app --demo`) plays a 30-second test chart with no music.
  - `josu-app --play <map.osu>` opens straight into a map.
  - Music comes from the song folder. lazer has no song folders: it stores every file under the hash of its contents, so for lazer maps josu reads which file is the set's audio from lazer's database (`client.realm`, read-only, on the first lazer play). If that fails, it borrows the audio from a stable copy of the same song.
  - vsync is off and the player runs at up to 1000 fps, so key presses are timed within about 1 ms and the picture isn't held back a refresh.
  - The note clock follows the music's real playback position, so a slow audio start or a stutter can't put notes out of sync. The audio offset is global and shifts only the judging: a positive offset judges your presses that much earlier, while the notes stay on the music. That way it fixes consistently late hits whether you play by ear or by sight. With "Adjust after each play" on (the default), every play with at least 100 hits moves it halfway toward your median hit error, less after a messy play: the full half up to an unstable rate of 150, shrinking to nothing at 600 (the median, so a tired, late stretch doesn't skew it) (at most 30 ms per play), and the results screen shows the change. This also absorbs josu's own output and input latency, which osu! compensates for internally, so your josu offset can differ from your osu! one.

- **Overlays (tosu-compatible)**: while josu is open it serves the same live data API as [tosu](https://github.com/tosuapp/tosu), so stream overlays and apps made for tosu or gosumemory show josu's current map and play: state (song select / playing / results), title, mapper, difficulty, stars, BPM, OD/HP, hits (MAX/300/200/100/50/miss as geki/300/katu/100/50/0), combo, accuracy, rank, unstable rate, hit errors, live pp and FC pp (rosu-pp), key counts, and the map's background, audio and `.osu` file. Endpoints: `ws://127.0.0.1:24050/ws` and `/json` (v1), `ws://127.0.0.1:24050/websocket/v2` and `/json/v2` (v2), `/files/beatmap/background|audio|file`. tosu reads osu!'s memory, so it can't see josu itself; if tosu is running it holds port 24050, josu uses 24051 instead and takes over 24050 once tosu closes. The Settings tab shows the address.

Settings and caches live in `%APPDATA%\josu`. They are kept apart from the CLI's caches, so the app's first run rates the whole library once (about a minute). After that, opening the app only rates maps added since the last run.

## Command line

```powershell
.\target\release\josu.exe dans --jobs 6
```

Scans the default osu! stable and lazer locations, rates every 4K map and writes `dans.csv` sorted by dan. Results are cached in `dans_cache.jsonl`, so re-runs only rate new or changed maps. The library scan is cached in `josu_scan_cache.jsonl`: lazer names files by content hash, so each file is only opened once, ever. A re-scan of about 16,000 maps takes under a second.

Useful flags: `--songs <DIR>`, `--lazer <DIR>`, `--keys 7`, `--all-sets`, `--engine sidecar`, `--limit 50`, `--out file.csv`. Run `josu dans --help` for all of them.

## C API

```c
#include "josu.h"
JosuDan *d = josu_dan_open_native();          /* or josu_dan_open(root, python) for the sidecar */
char *json = josu_dan_analyze(d, "C:/maps/map.osu", 1.0);   /* josu_dan_analyze_all for every set */
/* {"ok":true,"dan":{"reform":"7th Dan","dp":7.38,"celestial":"Mastery I",...},"raw":{...}} */
josu_string_free(json);
josu_dan_close(d);
```

## Parity check

```powershell
python tools/parity/dump_reference.py . tools/parity/data/maps.txt tools/parity/data/reference.jsonl
cargo run --release -p josu-core --example parity_dump -- tools/parity/data/maps.txt tools/parity/data/native.jsonl
python tools/parity/compare.py tools/parity/data/reference.jsonl tools/parity/data/native.jsonl
```

`compare.py` lists every stage value that differs between Python and Rust. It prints nothing beyond the summary line when they all match.
