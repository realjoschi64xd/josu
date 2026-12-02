//! Dan estimates from DanOverlay's estimator.
//!
//! Two backends: the native Rust port (`crate::danov`, the default: no Python,
//! no external binaries, 1.0x only) and the original Python code run as a
//! sidecar (`sidecar/dan_sidecar.py`), kept for rates and for checking the port.

use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct DanConfig {
    /// Python interpreter (e.g. `python` or a venv's python.exe).
    pub python: PathBuf,
    /// Path to `dan_sidecar.py`.
    pub sidecar: PathBuf,
    /// Path to DanOverlay's `src` folder.
    pub danoverlay_src: PathBuf,
}

impl DanConfig {
    /// Defaults relative to a josu checkout: `sidecar/` and `third_party/Dan-Overlay/src`.
    pub fn from_root(root: &Path) -> Self {
        DanConfig {
            python: std::env::var_os("JOSU_PYTHON")
                .map(PathBuf::from)
                .unwrap_or_else(|| "python".into()),
            sidecar: root.join("sidecar").join("dan_sidecar.py"),
            danoverlay_src: root.join("third_party").join("Dan-Overlay").join("src"),
        }
    }
}

/// One dan estimate. `raw` is DanOverlay's full payload; the named fields are the useful bits.
#[derive(Debug, Clone, Serialize)]
pub struct DanResult {
    /// Reform dan label, e.g. "7th Dan" / "Alpha".
    pub reform: Option<String>,
    /// Continuous dan position (DanOverlay's "dp"); good for sorting.
    pub dp: Option<f64>,
    pub sublevel: Option<String>,
    pub confidence: Option<f64>,
    pub celestial: Option<String>,
    pub signicial: Option<String>,
    pub shoegazer: Option<String>,
    pub ln_course: Option<String>,
    pub primary_role: Option<String>,
    pub overall_msd: Option<f64>,
    pub engine: Option<String>,
    #[serde(skip)]
    pub raw: Value,
}

impl DanResult {
    pub fn from_payload(raw: Value) -> Self {
        let s = |v: &Value, k: &str| v.get(k).and_then(value_to_string);
        let f = |v: &Value, k: &str| v.get(k).and_then(Value::as_f64);
        let sub = |k: &str| raw.get(k).filter(|v| v.is_object()).and_then(sub_label);
        DanResult {
            // 7K payloads carry tier_7k / dp_7k / sublevel_7k instead.
            reform: s(&raw, "dan_label").or_else(|| s(&raw, "tier_7k")),
            dp: f(&raw, "dp").or_else(|| f(&raw, "dp_7k")),
            sublevel: s(&raw, "sublevel").or_else(|| s(&raw, "sublevel_7k")),
            confidence: f(&raw, "confidence"),
            celestial: sub("celestial"),
            signicial: sub("signicial"),
            shoegazer: sub("shoegazer"),
            ln_course: sub("ln_course"),
            primary_role: s(&raw, "primary_role"),
            overall_msd: f(&raw, "overall_msd"),
            engine: s(&raw, "engine"),
            raw,
        }
    }
}

fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Alternate dan sets return a dict; pick its display label.
fn sub_label(v: &Value) -> Option<String> {
    ["label", "dan_label", "display", "tier", "name"]
        .iter()
        .find_map(|k| v.get(*k).and_then(value_to_string))
}

#[derive(Debug)]
pub enum DanError {
    Spawn(std::io::Error),
    SidecarDied(String),
    Map(String),
}

impl std::fmt::Display for DanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DanError::Spawn(e) => write!(f, "could not start the dan sidecar: {e}"),
            DanError::SidecarDied(e) => write!(f, "dan sidecar stopped: {e}"),
            DanError::Map(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for DanError {}

/// A dan engine: native, or a running sidecar. Not thread-safe; use one per worker thread.
pub struct DanEngine(Backend);

enum Backend {
    Native,
    Sidecar(Sidecar),
}

impl DanEngine {
    /// The native Rust estimator. Only rate 1.0 (NM) is supported.
    pub fn native() -> Self {
        DanEngine(Backend::Native)
    }

    /// The Python sidecar (any rate).
    pub fn start(cfg: &DanConfig) -> Result<Self, DanError> {
        Sidecar::start(cfg).map(|s| DanEngine(Backend::Sidecar(s)))
    }

    pub fn is_native(&self) -> bool {
        matches!(self.0, Backend::Native)
    }

    /// Estimate dans for one .osu file with DanOverlay's default route (ISOR for
    /// 4K, legacy for 7K / LN-heavy). `rate` 1.0 = no rate change.
    pub fn analyze(&mut self, osu_path: &Path, rate: f64) -> Result<DanResult, DanError> {
        match &mut self.0 {
            Backend::Native => native(osu_path, rate, crate::danov::Engine::Default),
            Backend::Sidecar(s) => s.analyze_with(osu_path, rate, "isor"),
        }
    }

    /// Like `analyze`, plus Signicial, Shoegazer and LN Course from the legacy
    /// engine on maps ISOR rated (ISOR leaves those empty).
    pub fn analyze_all_sets(&mut self, osu_path: &Path, rate: f64) -> Result<DanResult, DanError> {
        match &mut self.0 {
            Backend::Native => native(osu_path, rate, crate::danov::Engine::AllSets),
            Backend::Sidecar(s) => s.analyze_all_sets(osu_path, rate),
        }
    }

    /// `engine` is "isor" (default route) or "legacy".
    pub fn analyze_with(
        &mut self,
        osu_path: &Path,
        rate: f64,
        engine: &str,
    ) -> Result<DanResult, DanError> {
        match &mut self.0 {
            Backend::Native => {
                let e = if engine == "legacy" {
                    crate::danov::Engine::Legacy
                } else {
                    crate::danov::Engine::Default
                };
                native(osu_path, rate, e)
            }
            Backend::Sidecar(s) => s.analyze_with(osu_path, rate, engine),
        }
    }
}

fn native(path: &Path, rate: f64, engine: crate::danov::Engine) -> Result<DanResult, DanError> {
    if (rate - 1.0).abs() > 1e-9 {
        return Err(DanError::Map(format!(
            "native engine only supports rate 1.0 (got {rate}); use the sidecar for rates"
        )));
    }
    // A malformed map must not take down the caller's worker thread.
    match std::panic::catch_unwind(|| crate::danov::analyze_path(path, engine)) {
        Ok(r) => r
            .map(DanResult::from_payload)
            .map_err(|e| DanError::Map(e.to_string())),
        Err(_) => Err(DanError::Map("native engine panicked on this map".into())),
    }
}

struct Sidecar {
    child: Child,
    stdin: BufWriter<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Sidecar {
    fn start(cfg: &DanConfig) -> Result<Self, DanError> {
        let mut cmd = Command::new(&cfg.python);
        cmd.arg("-u")
            .arg(&cfg.sidecar)
            .arg(&cfg.danoverlay_src)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().map_err(DanError::Spawn)?;
        let stdin = BufWriter::new(child.stdin.take().expect("piped stdin"));
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut engine = Sidecar {
            child,
            stdin,
            stdout,
            next_id: 0,
        };
        let first = engine.read_line()?;
        if first.get("ready").and_then(Value::as_bool) != Some(true) {
            return Err(DanError::SidecarDied(format!(
                "unexpected handshake: {first}"
            )));
        }
        Ok(engine)
    }

    fn analyze_all_sets(&mut self, osu_path: &Path, rate: f64) -> Result<DanResult, DanError> {
        let mut main = self.analyze_with(osu_path, rate, "isor");
        if let Ok(legacy) = self.analyze_with(osu_path, rate, "legacy") {
            match &mut main {
                Ok(m) => {
                    for key in ["signicial", "shoegazer", "ln_course"] {
                        if m.raw.get(key).is_none_or(Value::is_null) {
                            if let (Some(obj), Some(v)) =
                                (m.raw.as_object_mut(), legacy.raw.get(key))
                            {
                                obj.insert(key.into(), v.clone());
                            }
                        }
                    }
                    *m = DanResult::from_payload(std::mem::take(&mut m.raw));
                }
                // ISOR refused the map (e.g. LN-heavy): fall back to legacy entirely.
                Err(_) => main = Ok(legacy),
            }
        }
        main
    }

    fn analyze_with(
        &mut self,
        osu_path: &Path,
        rate: f64,
        engine: &str,
    ) -> Result<DanResult, DanError> {
        self.next_id += 1;
        let req = json!({ "id": self.next_id, "path": osu_path, "rate": rate, "engine": engine });
        writeln!(self.stdin, "{req}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| DanError::SidecarDied(e.to_string()))?;
        let resp = self.read_line()?;
        if resp.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(DanResult::from_payload(
                resp.get("result").cloned().unwrap_or(Value::Null),
            ))
        } else {
            let msg = resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            Err(DanError::Map(msg.to_string()))
        }
    }

    fn read_line(&mut self) -> Result<Value, DanError> {
        let mut line = String::new();
        loop {
            line.clear();
            let n = self
                .stdout
                .read_line(&mut line)
                .map_err(|e| DanError::SidecarDied(e.to_string()))?;
            if n == 0 {
                let status = self.child.try_wait().ok().flatten();
                return Err(DanError::SidecarDied(format!("exited ({status:?})")));
            }
            // Ignore any stray non-JSON output.
            if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
                return Ok(v);
            }
        }
    }
}

impl Drop for Sidecar {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
