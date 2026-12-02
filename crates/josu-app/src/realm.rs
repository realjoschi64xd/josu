//! Finds a lazer beatmap's audio file by reading lazer's own database.
//!
//! lazer stores every file under the SHA-256 of its contents
//! (`files/a/ab/abcdef…`), so a `.osu` file's `AudioFilename: audio.mp3` says
//! nothing about where the mp3 is. The mapping "this set's audio.mp3 is file
//! abcdef…" lives in `client.realm`. This is a small read-only reader for the
//! parts of the Realm file format needed to get it: the `BeatmapSet.Files`
//! lists of `RealmNamedFileUsage { File, Filename }`, and `File { Hash }`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Each set's files by name, and which set every file hash belongs to.
#[derive(Default)]
pub struct LazerFiles {
    files_dir: PathBuf,
    /// Lower-cased file name -> hash, per set.
    sets: Vec<HashMap<String, String>>,
    /// File hash -> indexes into `sets` (a file can be shared).
    owner: HashMap<String, Vec<usize>>,
}

impl LazerFiles {
    /// Reads `client.realm` next to the `files` folder.
    pub fn load(files_dir: &Path) -> Result<LazerFiles, String> {
        let realm = files_dir
            .parent()
            .ok_or("no parent folder")?
            .join("client.realm");
        let bytes = std::fs::read(&realm).map_err(|e| format!("{}: {e}", realm.display()))?;
        let db = Realm { b: &bytes };
        let mut out = LazerFiles {
            files_dir: files_dir.to_path_buf(),
            ..Default::default()
        };
        let hashes = db.table("class_File", &["Hash"])?;
        let uses = db.table("class_RealmNamedFileUsage", &["File", "Filename"])?;
        let sets = db.table("class_BeatmapSet", &["Files"])?;
        let hash: HashMap<i64, &str> = hashes
            .iter()
            .filter_map(|(k, v)| Some((*k, v[0].as_str()?)))
            .collect();
        let usage: HashMap<i64, (i64, &str)> = uses
            .iter()
            .filter_map(|(k, v)| Some((*k, (v[0].as_int()?, v[1].as_str()?))))
            .collect();
        for (_, v) in &sets {
            let Some(list) = v[0].as_int() else { continue };
            let mut files = HashMap::new();
            for key in db.list(list as usize)? {
                // Links store the target's key + 1 (0 = null).
                let Some((file, name)) = usage.get(&key) else {
                    continue;
                };
                if let Some(h) = hash.get(&(file - 1)) {
                    files.insert(name.to_lowercase(), h.to_string());
                }
            }
            let i = out.sets.len();
            for h in files.values() {
                out.owner.entry(h.clone()).or_default().push(i);
            }
            out.sets.push(files);
        }
        Ok(out)
    }

    pub fn path_of(&self, hash: &str) -> Option<PathBuf> {
        let p = self
            .files_dir
            .join(hash.get(..1)?)
            .join(hash.get(..2)?)
            .join(hash);
        p.is_file().then_some(p)
    }

    /// The file named `name` in the set that `osu` (a path inside the files
    /// folder, named by its hash) belongs to.
    pub fn sibling(&self, osu: &Path, name: &str) -> Option<PathBuf> {
        let hash = osu.file_name()?.to_str()?;
        let name = name.to_lowercase();
        self.owner
            .get(hash)?
            .iter()
            .find_map(|&s| self.sets[s].get(&name))
            .and_then(|h| self.path_of(h))
    }
}

#[derive(Debug)]
enum Val {
    Int(i64),
    Str(Option<String>),
}

impl Val {
    fn as_int(&self) -> Option<i64> {
        match self {
            Val::Int(i) => Some(*i),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) => s.as_deref(),
            _ => None,
        }
    }
}

struct Header {
    inner: bool,
    refs: bool,
    ctx: bool,
    width: usize,
    size: usize,
}

const TYPE_STRING: i64 = 2;

struct Realm<'a> {
    b: &'a [u8],
}

impl Realm<'_> {
    fn header(&self, r: usize) -> Result<Header, String> {
        let h = self.b.get(r..r + 8).ok_or_else(|| format!("bad ref {r}"))?;
        if &h[..4] != b"AAAA" {
            return Err(format!("no array at {r}"));
        }
        let f = h[4];
        Ok(Header {
            inner: f & 0x80 != 0,
            refs: f & 0x40 != 0,
            ctx: f & 0x20 != 0,
            width: (1usize << (f & 7)) >> 1,
            size: (h[5] as usize) << 16 | (h[6] as usize) << 8 | h[7] as usize,
        })
    }

    /// An integer array (signed, or unsigned for cluster keys).
    fn ints(&self, r: usize, unsigned: bool) -> Result<Vec<i64>, String> {
        let h = self.header(r)?;
        let d = r + 8;
        let (w, n) = (h.width, h.size);
        let bytes = self
            .b
            .get(d..d + (n * w).div_ceil(8))
            .ok_or("array past the end of the file")?;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            out.push(match w {
                0 => 0,
                1 | 2 | 4 => {
                    let bit = i * w;
                    ((bytes[bit / 8] >> (bit % 8)) & ((1u8 << w) - 1)) as i64
                }
                8 if unsigned => bytes[i] as i64,
                8 => bytes[i] as i8 as i64,
                16 => {
                    let v = [bytes[2 * i], bytes[2 * i + 1]];
                    if unsigned {
                        u16::from_le_bytes(v) as i64
                    } else {
                        i16::from_le_bytes(v) as i64
                    }
                }
                32 => {
                    let v: [u8; 4] = bytes[4 * i..4 * i + 4].try_into().unwrap();
                    if unsigned {
                        u32::from_le_bytes(v) as i64
                    } else {
                        i32::from_le_bytes(v) as i64
                    }
                }
                64 => i64::from_le_bytes(bytes[8 * i..8 * i + 8].try_into().unwrap()),
                _ => return Err(format!("bad width {w}")),
            });
        }
        Ok(out)
    }

    fn refs(&self, r: usize) -> Result<Vec<usize>, String> {
        Ok(self
            .ints(r, true)?
            .into_iter()
            .map(|v| v as usize)
            .collect())
    }

    fn blob(&self, r: usize) -> Result<&[u8], String> {
        let h = self.header(r)?;
        self.b
            .get(r + 8..r + 8 + h.size)
            .ok_or_else(|| "blob past the end of the file".into())
    }

    /// A string column leaf (short, medium or long strings).
    fn strings(&self, r: usize) -> Result<Vec<Option<String>>, String> {
        let h = self.header(r)?;
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        if !h.refs {
            // Short strings: fixed width, the last byte is the padding.
            let w = h.width;
            let d = r + 8;
            let data = self
                .b
                .get(d..d + w * h.size)
                .ok_or("strings past the end")?;
            return Ok((0..h.size)
                .map(|i| {
                    if w == 0 {
                        return Some(String::new());
                    }
                    let e = &data[i * w..(i + 1) * w];
                    let pad = e[w - 1] as usize;
                    (pad != w).then(|| text(&e[..(w - 1).saturating_sub(pad)]))
                })
                .collect());
        }
        let a = self.refs(r)?;
        if !h.ctx {
            // Medium strings: [end offsets, one blob].
            let offs = self.ints(a[0], true)?;
            let data = self.blob(a[1])?;
            let mut prev = 0usize;
            return Ok(offs
                .into_iter()
                .map(|o| {
                    let o = o as usize;
                    let s = data.get(prev..o.saturating_sub(1)).map(text);
                    prev = o;
                    s
                })
                .collect());
        }
        // Long strings: a blob per element, 0 = null.
        a.into_iter()
            .map(|b| {
                if b == 0 {
                    Ok(None)
                } else {
                    let d = self.blob(b)?;
                    Ok(Some(text(&d[..d.len().saturating_sub(1)])))
                }
            })
            .collect()
    }

    /// Every (key, column refs) leaf of a cluster tree.
    fn leaves(
        &self,
        r: usize,
        offset: i64,
        out: &mut Vec<(Vec<i64>, Vec<usize>)>,
    ) -> Result<(), String> {
        let h = self.header(r)?;
        let a = self.refs(r)?;
        let keys_ref = *a.first().ok_or("empty cluster")?;
        if h.inner {
            // [child key offsets, depth, size, children...]
            let children = a.get(3..).unwrap_or_default();
            let offs: Vec<i64> = if keys_ref & 1 == 1 {
                (0..children.len())
                    .map(|i| (keys_ref >> 1) as i64 * i as i64)
                    .collect()
            } else {
                self.ints(keys_ref, true)?
            };
            for (o, &c) in offs.iter().zip(children) {
                self.leaves(c, offset + o, out)?;
            }
        } else {
            let keys: Vec<i64> = if keys_ref & 1 == 1 {
                (0..(keys_ref >> 1) as i64).collect()
            } else {
                self.ints(keys_ref, true)?
            };
            out.push((
                keys.into_iter().map(|k| k + offset).collect(),
                a[1..].to_vec(),
            ));
        }
        Ok(())
    }

    /// The given columns of every row of a table, by object key.
    fn table(&self, name: &str, cols: &[&str]) -> Result<Vec<(i64, Vec<Val>)>, String> {
        let top_ref = if self.b.get(23).ok_or("not a Realm file")? & 1 == 1 {
            8
        } else {
            0
        };
        if self.b.get(16..20) != Some(b"T-DB") {
            return Err("not a Realm file".into());
        }
        let top = self
            .refs(u64::from_le_bytes(self.b[top_ref..top_ref + 8].try_into().unwrap()) as usize)?;
        let names = self.strings(top[0])?;
        let tables = self.refs(top[1])?;
        let i = names
            .iter()
            .position(|n| n.as_deref() == Some(name))
            .ok_or_else(|| format!("no {name} table"))?;
        let t = self.refs(tables[i])?;
        // Spec: [types, names, attrs, -, -, column keys].
        let spec = self.refs(t[0])?;
        let types = self.ints(spec[0], false)?;
        let col_names = self.strings(spec[1])?;
        let col_keys = self.ints(spec[5], false)?;
        let want: Vec<(usize, bool)> = cols
            .iter()
            .map(|c| {
                let i = col_names
                    .iter()
                    .position(|n| n.as_deref() == Some(*c))
                    .ok_or_else(|| format!("no {name}.{c}"))?;
                // The low 16 bits of a column key are its place in the cluster.
                Ok(((col_keys[i] & 0xFFFF) as usize, types[i] == TYPE_STRING))
            })
            .collect::<Result<_, String>>()?;
        let mut leaves = Vec::new();
        self.leaves(t[2], 0, &mut leaves)?;
        let mut out = Vec::new();
        for (keys, col_refs) in leaves {
            let mut values: Vec<std::vec::IntoIter<Val>> = Vec::new();
            for &(c, is_str) in &want {
                let r = *col_refs.get(c).ok_or("missing column")?;
                let v: Vec<Val> = if is_str {
                    self.strings(r)?.into_iter().map(Val::Str).collect()
                } else {
                    self.ints(r, false)?.into_iter().map(Val::Int).collect()
                };
                values.push(v.into_iter());
            }
            for k in keys {
                out.push((k, values.iter_mut().filter_map(|v| v.next()).collect()));
            }
        }
        Ok(out)
    }

    /// The object keys in a link list (a B+tree of keys).
    fn list(&self, r: usize) -> Result<Vec<i64>, String> {
        if r == 0 {
            return Ok(Vec::new());
        }
        let h = self.header(r)?;
        if h.inner {
            let a = self.refs(r)?;
            let mut out = Vec::new();
            for &c in &a[1..a.len().saturating_sub(1)] {
                out.extend(self.list(c)?);
            }
            Ok(out)
        } else {
            self.ints(r, false)
        }
    }
}
