//! josu skins: colours, sizes and optional images for the 4K player.
//!
//! A skin is a folder under `%APPDATA%\josu\skins\<name>` holding `skin.json`
//! and any images it uses. Sizes are in osu! skin units (the playfield is 480
//! units tall), so values imported from an osu! `skin.ini` keep their meaning.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use serde::{Deserialize, Serialize};

pub const KEYS: usize = 4;

/// Image file names (inside the skin folder) per column.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Images {
    pub note: [Option<String>; KEYS],
    pub head: [Option<String>; KEYS],
    pub body: [Option<String>; KEYS],
    pub tail: [Option<String>; KEYS],
    pub key: [Option<String>; KEYS],
    pub key_down: [Option<String>; KEYS],
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Skin {
    pub name: String,
    /// Column widths in osu! units.
    pub column_width: [f32; KEYS],
    /// Gap between columns in osu! units.
    pub column_spacing: f32,
    /// Hit line, in osu! units from the top (osu! default 402 of 480).
    pub hit_position: f32,
    /// Height of notes drawn without an image, in osu! units.
    pub note_height: f32,
    pub column_color: [[u8; 4]; KEYS],
    pub note_color: [[u8; 4]; KEYS],
    pub ln_body_color: [[u8; 4]; KEYS],
    pub key_color: [[u8; 4]; KEYS],
    pub key_down_color: [[u8; 4]; KEYS],
    pub light_color: [[u8; 4]; KEYS],
    pub judgement_line_color: [u8; 4],
    /// Darkness behind the playfield, 0-255.
    pub background_dim: u8,
    /// Note images are stretched to the column width; their height is scaled
    /// as if they were this wide (osu! `WidthForNoteHeightScale`, 0 = the
    /// narrowest column).
    pub note_height_width: f32,
    /// Draw notes over the keys (osu! `KeysUnderNotes`).
    pub keys_under_notes: bool,
    pub images: Images,
}

impl Default for Skin {
    fn default() -> Self {
        let outer = [235, 235, 245, 255];
        let inner = [90, 190, 255, 255];
        Skin {
            name: "josu".into(),
            column_width: [44.0; KEYS],
            column_spacing: 0.0,
            hit_position: 402.0,
            note_height: 13.0,
            column_color: [[18, 18, 24, 235]; KEYS],
            note_color: [outer, inner, inner, outer],
            ln_body_color: [
                [170, 170, 185, 200],
                [60, 130, 180, 200],
                [60, 130, 180, 200],
                [170, 170, 185, 200],
            ],
            key_color: [[40, 40, 52, 255]; KEYS],
            key_down_color: [[110, 110, 140, 255]; KEYS],
            light_color: [[255, 255, 255, 60]; KEYS],
            judgement_line_color: [255, 255, 255, 160],
            background_dim: 230,
            note_height_width: 0.0,
            keys_under_notes: false,
            images: Images::default(),
        }
    }
}

pub fn c(v: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(v[0], v[1], v[2], v[3])
}

pub fn skins_dir() -> PathBuf {
    crate::data_dir().join("skins")
}

fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || " -_.()".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "skin".into()
    } else {
        s
    }
}

impl Skin {
    pub fn dir(&self) -> PathBuf {
        skins_dir().join(safe_name(&self.name))
    }

    pub fn save(&self) -> std::io::Result<()> {
        let dir = self.dir();
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join("skin.json"),
            serde_json::to_string_pretty(self).unwrap_or_default(),
        )
    }

    pub fn load(name: &str) -> Option<Skin> {
        let p = skins_dir().join(safe_name(name)).join("skin.json");
        let mut s: Skin = serde_json::from_str(&fs::read_to_string(p).ok()?).ok()?;
        s.name = name.to_string();
        Some(s)
    }

    /// Names of the installed skins; the built-in "josu" skin is always first.
    pub fn list() -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(skins_dir())
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().join("skin.json").is_file())
                    .filter_map(|e| Skin::load(&e.file_name().to_string_lossy()).map(|s| s.name))
                    .collect()
            })
            .unwrap_or_default();
        names.sort_by_key(|n| n.to_lowercase());
        names.retain(|n| n != "josu");
        names.insert(0, "josu".into());
        names
    }

    /// Total playfield width in osu! units.
    /// Width that sets the height of note images (see `note_height_width`).
    pub fn note_scale_width(&self) -> f32 {
        if self.note_height_width > 0.0 {
            self.note_height_width
        } else {
            self.column_width
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min)
        }
    }

    pub fn width(&self) -> f32 {
        self.column_width.iter().sum::<f32>() + self.column_spacing * (KEYS as f32 - 1.0)
    }
}

/// GPU textures for a skin's images, with their size in @1x pixels (an
/// `@2x` image counts half its pixel size, as in osu!).
#[derive(Default)]
pub struct Textures {
    map: HashMap<String, (TextureHandle, [f32; 2])>,
    for_skin: Option<Images>,
    for_name: String,
}

impl Textures {
    /// Load (or keep) textures for `skin`.
    pub fn sync(&mut self, ctx: &egui::Context, skin: &Skin) {
        if self.for_skin.as_ref() == Some(&skin.images) && self.for_name == skin.name {
            return;
        }
        self.map.clear();
        let dir = skin.dir();
        let im = &skin.images;
        for name in im
            .note
            .iter()
            .chain(&im.head)
            .chain(&im.body)
            .chain(&im.tail)
            .chain(&im.key)
            .chain(&im.key_down)
            .flatten()
        {
            if self.map.contains_key(name) {
                continue;
            }
            if let Some((img, [w, h])) = load_image(&dir.join(name)) {
                let density = if name.contains("@2x") { 2.0 } else { 1.0 };
                let size = [w as f32 / density, h as f32 / density];
                let tex = ctx.load_texture(
                    format!("skin:{}:{name}", skin.name),
                    img,
                    TextureOptions::LINEAR,
                );
                self.map.insert(name.clone(), (tex, size));
            }
        }
        self.for_skin = Some(skin.images.clone());
        self.for_name = skin.name.clone();
    }

    pub fn get(&self, name: &Option<String>) -> Option<&(TextureHandle, [f32; 2])> {
        self.map.get(name.as_ref()?)
    }
}

/// Decode an image (by its contents: skins ship TIFFs and JPEGs named
/// `.png`) and shrink it to fit a GPU texture. Returns the original size.
fn load_image(path: &Path) -> Option<(ColorImage, [u32; 2])> {
    let img = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    const MAX: u32 = 4096;
    let img = if w > MAX || h > MAX {
        let f = MAX as f32 / w.max(h) as f32;
        img.resize_exact(
            ((w as f32 * f) as u32).max(1),
            ((h as f32 * f) as u32).max(1),
            image::imageops::FilterType::Triangle,
        )
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some((
        ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()),
        [w, h],
    ))
}

// ---------------------------------------------------------------- osu! import

/// Import the 4K part of an osu! skin folder as a new josu skin.
/// Returns the new skin and notes about anything that was skipped.
pub fn import_osu(folder: &Path) -> Result<(Skin, Vec<String>), String> {
    let ini_path = ["skin.ini", "Skin.ini", "SKIN.ini"]
        .iter()
        .map(|n| folder.join(n))
        .find(|p| p.is_file());
    let mut notes = Vec::new();
    let (general, mania) = match &ini_path {
        Some(p) => {
            let bytes = fs::read(p).map_err(|e| format!("cannot read skin.ini: {e}"))?;
            parse_ini(&String::from_utf8_lossy(&bytes))
        }
        None => {
            notes.push("no skin.ini; only default-named images were imported".into());
            (HashMap::new(), None)
        }
    };
    let folder_name = folder
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "imported".into());
    let base_name = general
        .get("name")
        .filter(|n| !n.is_empty())
        .cloned()
        .unwrap_or(folder_name);
    // Don't overwrite an existing skin with the same name.
    let mut name = base_name.clone();
    let mut i = 2;
    while name == "josu" || skins_dir().join(safe_name(&name)).exists() {
        name = format!("{base_name} ({i})");
        i += 1;
    }

    let mut skin = Skin {
        name,
        ..Skin::default()
    };
    let m = mania.unwrap_or_else(|| {
        notes.push(
            "the skin has no [Mania] section for 4 keys; using josu's sizes and colours".into(),
        );
        HashMap::new()
    });
    let nums = |k: &str| -> Option<Vec<f32>> {
        let v: Vec<f32> = m
            .get(k)?
            .split(',')
            .filter_map(|x| x.trim().parse().ok())
            .collect();
        (!v.is_empty()).then_some(v)
    };
    let colour = |k: &str| -> Option<[u8; 4]> {
        let v: Vec<u8> = m
            .get(k)?
            .split(',')
            .filter_map(|x| x.trim().parse::<f32>().ok())
            .map(|x| x.clamp(0.0, 255.0) as u8)
            .collect();
        match v.len() {
            3 => Some([v[0], v[1], v[2], 255]),
            4.. => Some([v[0], v[1], v[2], v[3]]),
            _ => None,
        }
    };
    if let Some(w) = nums("columnwidth") {
        for c in 0..KEYS {
            skin.column_width[c] = *w.get(c).or(w.last()).unwrap_or(&44.0);
        }
    }
    if let Some(s) = nums("columnspacing") {
        skin.column_spacing = s[0];
    }
    if let Some(h) = nums("hitposition") {
        skin.hit_position = h[0].clamp(240.0, 480.0);
    }
    for c in 0..KEYS {
        if let Some(v) = colour(&format!("colour{}", c + 1)) {
            skin.column_color[c] = v;
        }
        if let Some(v) = colour(&format!("colourlight{}", c + 1)) {
            skin.light_color[c] = [v[0], v[1], v[2], 90];
        }
    }
    if let Some(v) = colour("colourjudgementline") {
        skin.judgement_line_color = v;
    }
    if m.get("judgementline").map(|v| v.trim()) == Some("0") {
        skin.judgement_line_color[3] = 0;
    }
    if let Some(w) = nums("widthfornoteheightscale") {
        skin.note_height_width = w[0].max(0.0);
    }
    skin.keys_under_notes = m.get("keysundernotes").map(|v| v.trim()) == Some("1");

    // Images: the names skin.ini gives, else osu!'s default names for 4K.
    let dir = skin.dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let default_note = |c: usize| {
        if c == 0 || c == 3 {
            "mania-note1"
        } else {
            "mania-note2"
        }
    };
    let default_key = |c: usize| {
        if c == 0 || c == 3 {
            "mania-key1"
        } else {
            "mania-key2"
        }
    };
    let mut copied = 0;
    for c in 0..KEYS {
        let picks: [(&str, String, &mut [Option<String>; KEYS], &str); 6] = [
            (
                "noteimage",
                format!("noteimage{c}"),
                &mut skin.images.note,
                "",
            ),
            (
                "noteimageh",
                format!("noteimage{c}h"),
                &mut skin.images.head,
                "H",
            ),
            (
                "noteimagel",
                format!("noteimage{c}l"),
                &mut skin.images.body,
                "L",
            ),
            (
                "noteimaget",
                format!("noteimage{c}t"),
                &mut skin.images.tail,
                "T",
            ),
            ("keyimage", format!("keyimage{c}"), &mut skin.images.key, ""),
            (
                "keyimaged",
                format!("keyimage{c}d"),
                &mut skin.images.key_down,
                "D",
            ),
        ];
        for (kind, key, slot, suffix) in picks {
            let default = if kind.starts_with("key") {
                format!("{}{suffix}", default_key(c))
            } else {
                format!("{}{suffix}", default_note(c))
            };
            let wanted = m.get(&key).cloned().unwrap_or(default);
            if let Some(src) = find_image(folder, &wanted) {
                let ext = src
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("png")
                    .to_lowercase();
                // Keep "@2x" in the name: it halves the image's size in game.
                let hd = src
                    .file_stem()
                    .is_some_and(|s| s.to_string_lossy().to_lowercase().ends_with("@2x"));
                let file = format!("{kind}{c}{}.{ext}", if hd { "@2x" } else { "" });
                if fs::copy(&src, dir.join(&file)).is_ok() {
                    slot[c] = Some(file);
                    copied += 1;
                }
            }
        }
    }
    if copied == 0 {
        notes.push("no note or key images found; notes are drawn with colours".into());
    }
    skin.save().map_err(|e| format!("cannot save skin: {e}"))?;
    Ok((skin, notes))
}

/// `[General]` keys, and the `[Mania]` section with `Keys: 4` (lowercased keys).
fn parse_ini(text: &str) -> (HashMap<String, String>, Option<HashMap<String, String>>) {
    let mut general = HashMap::new();
    let mut found = None;
    let mut section = String::new();
    let mut cur: HashMap<String, String> = HashMap::new();
    let flush = |section: &str,
                 cur: &mut HashMap<String, String>,
                 found: &mut Option<HashMap<String, String>>| {
        if section == "mania" && found.is_none() && cur.get("keys").map(|k| k.trim()) == Some("4") {
            *found = Some(std::mem::take(cur));
        }
        cur.clear();
    };
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let line = raw.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            flush(&section, &mut cur, &mut found);
            section = line[1..line.len() - 1].trim().to_lowercase();
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_lowercase(), v.trim().to_string());
        if section == "general" {
            general.insert(k, v);
        } else if section == "mania" {
            cur.insert(k, v);
        }
    }
    flush(&section, &mut cur, &mut found);
    (general, found)
}

/// Resolve an osu! skin image name (no extension, maybe in a subfolder),
/// preferring the @2x version.
fn find_image(folder: &Path, name: &str) -> Option<PathBuf> {
    let name = name.trim().replace('\\', "/");
    if name.is_empty() {
        return None;
    }
    let stem = name.trim_end_matches(".png").trim_end_matches(".jpg");
    let candidates = [
        format!("{stem}@2x.png"),
        format!("{stem}.png"),
        format!("{stem}@2x.jpg"),
        format!("{stem}.jpg"),
    ];
    for cand in candidates {
        let p = folder.join(&cand);
        if p.is_file() {
            return Some(p);
        }
        // Case-insensitive match in the target folder (skins come from many OSes).
        let p_dir = p.parent()?.to_path_buf();
        let want = p.file_name()?.to_string_lossy().to_lowercase();
        if let Ok(rd) = fs::read_dir(&p_dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().to_lowercase() == want && e.path().is_file() {
                    return Some(e.path());
                }
            }
        }
    }
    None
}
