/* josu C API. Link against josu_core.dll (josu_core.dll.lib) or josu_core.lib (static). */
#ifndef JOSU_H
#define JOSU_H

#ifdef __cplusplus
extern "C" {
#endif

typedef struct JosuDan JosuDan;

/* Native dan engine (Rust port of DanOverlay; no Python, no extra files).
   Rate 1.0 only. Never returns NULL. */
JosuDan *josu_dan_open_native(void);

/* Python sidecar dan engine (supports rates). josu_root = folder holding sidecar/ and third_party/.
   python may be NULL (uses "python" from PATH). Returns NULL on failure. */
JosuDan *josu_dan_open(const char *josu_root, const char *python);

/* Estimate dans for one .osu file at a rate (1.0 = none).
   Returns JSON, free it with josu_string_free:
   {"ok":true,"dan":{"reform":...,"dp":...,"celestial":...},"raw":{...}}
   {"ok":false,"error":"..."} */
char *josu_dan_analyze(JosuDan *dan, const char *osu_path, double rate);

/* Same, plus Signicial / Shoegazer / LN Course on 4K maps ISOR rated. */
char *josu_dan_analyze_all(JosuDan *dan, const char *osu_path, double rate);

void josu_dan_close(JosuDan *dan);
void josu_string_free(char *s);

#ifdef __cplusplus
}
#endif

#endif /* JOSU_H */
