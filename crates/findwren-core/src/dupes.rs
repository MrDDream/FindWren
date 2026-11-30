//! Détection des doublons.
//!
//! - Mode « Nom et taille » : regroupement immédiat, sans lire les fichiers.
//! - Mode « Contenu (empreinte) » : mêmes tailles (index, sans E/S) → empreinte partielle
//!   (xxh3 du début et de la fin) → empreinte complète (BLAKE3). Les empreintes complètes
//!   sont mises en cache par (chemin, taille, date de modification).
//! - Les liens physiques d'un même fichier ne sont jamais des doublons : supprimer l'un
//!   ne libère aucune place.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::index::{EntryRef, Index};
use crate::query::{Kind, Query, Range};
use crate::search::{search, Compiled, SearchOptions, SortKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DupMode {
    /// Contenu identique (empreinte).
    Hash,
    /// Même nom et même taille.
    Name,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DupCopy {
    pub id: u64,
    pub path: String,
    pub mtime: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DupGroup {
    pub name: String,
    pub ext: String,
    pub size: u64,
    pub copies: Vec<DupCopy>,
}

impl DupGroup {
    /// Espace récupérable en ne gardant qu'une copie.
    pub fn wasted(&self) -> u64 {
        self.size * (self.copies.len() as u64).saturating_sub(1)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct CacheEntry {
    size: u64,
    mtime: i64,
    /// Empreinte partielle (xxh3 du début et de la fin).
    #[serde(skip_serializing_if = "Option::is_none")]
    partial: Option<u64>,
    /// Empreinte complète (BLAKE3, hexadécimal). `hash` dans les anciennes versions.
    #[serde(alias = "hash", skip_serializing_if = "Option::is_none")]
    full: Option<String>,
}

/// Cache des empreintes, une entrée par fichier.
#[derive(Debug, Default)]
pub struct HashCache {
    map: HashMap<String, CacheEntry>,
    dirty: bool,
}

impl HashCache {
    pub fn load(path: &Path) -> Self {
        let mut map: HashMap<String, CacheEntry> =
            std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // Anciennes clés « p:<chemin> » des empreintes partielles : abandonnées.
        let before = map.len();
        map.retain(|k, _| !k.starts_with("p:"));
        HashCache { dirty: map.len() != before, map }
    }

    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        crate::util::write_atomic(path, &serde_json::to_vec(&self.map).map_err(std::io::Error::other)?)?;
        self.dirty = false;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    fn entry(&self, path: &str, size: u64, mtime: i64) -> Option<&CacheEntry> {
        self.map.get(path).filter(|e| e.size == size && e.mtime == mtime)
    }

    fn slot(&mut self, path: &str, size: u64, mtime: i64) -> &mut CacheEntry {
        self.dirty = true;
        let e = self.map.entry(path.to_owned()).or_default();
        if e.size != size || e.mtime != mtime {
            *e = CacheEntry { size, mtime, ..Default::default() };
        }
        e
    }

    fn partial(&self, path: &str, size: u64, mtime: i64) -> Option<u64> {
        self.entry(path, size, mtime)?.partial
    }

    fn full(&self, path: &str, size: u64, mtime: i64) -> Option<String> {
        self.entry(path, size, mtime)?.full.clone()
    }

    fn put_partial(&mut self, path: &str, size: u64, mtime: i64, h: u64) {
        self.slot(path, size, mtime).partial = Some(h);
    }

    fn put_full(&mut self, path: &str, size: u64, mtime: i64, h: String) {
        self.slot(path, size, mtime).full = Some(h);
    }

    /// Oublie les fichiers qui ne sont plus dans l'index.
    pub fn purge(&mut self, index: &Index) -> usize {
        let before = self.map.len();
        self.map.retain(|p, _| index.resolve_path(p).is_some());
        let removed = before - self.map.len();
        if removed > 0 {
            self.dirty = true;
        }
        removed
    }
}

/// Identifiant physique d'un fichier (pour reconnaître les liens physiques hors NTFS indexé).
#[cfg(unix)]
fn file_identity(path: &str) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path).ok()?;
    (m.nlink() > 1).then(|| (m.dev(), m.ino()))
}

#[cfg(not(unix))]
fn file_identity(_path: &str) -> Option<(u64, u64)> {
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DupOptions {
    pub mode: DupMode,
    /// Taille minimale (octets).
    pub min_size: u64,
    pub include_hidden: bool,
}

impl Default for DupOptions {
    fn default() -> Self {
        DupOptions { mode: DupMode::Hash, min_size: 1, include_hidden: false }
    }
}

/// Avancement : (fichiers traités, fichiers à traiter).
pub type Progress<'a> = &'a (dyn Fn(usize, usize) + Sync);

struct Cand {
    r: EntryRef,
    path: String,
    name: String,
    lower: String,
    size: u64,
    mtime: i64,
}

const PARTIAL: usize = 64 * 1024;

fn partial_hash(path: &str, size: u64) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    let mut buf = vec![0u8; PARTIAL];
    let n = read_full(&mut f, &mut buf)?;
    h.update(&buf[..n]);
    if size > (2 * PARTIAL) as u64 {
        f.seek(SeekFrom::End(-(PARTIAL as i64))).ok()?;
        let n = read_full(&mut f, &mut buf)?;
        h.update(&buf[..n]);
    }
    Some(h.digest())
}

fn read_full(f: &mut File, buf: &mut [u8]) -> Option<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(n)
}

fn full_hash(path: &str, cancel: &AtomicBool) -> Option<String> {
    let mut f = File::open(path).ok()?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                h.update(&buf[..n]);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    Some(h.finalize().to_hex().to_string())
}

/// Cherche les doublons. `pause` est consulté régulièrement (ex. : machine sur batterie).
pub fn find_duplicates(
    index: &RwLock<Index>,
    opts: &DupOptions,
    cache: &Mutex<HashCache>,
    cancel: &AtomicBool,
    pause: &(dyn Fn() -> bool + Sync),
    progress: Progress,
) -> Option<Vec<DupGroup>> {
    // 1. Candidats : fichiers non vides, filtrés comme une recherche (exclusions, fichiers cachés).
    let cands: Vec<Cand> = {
        let idx = index.read();
        if opts.mode == DupMode::Hash {
            cache.lock().purge(&idx);
        }
        let q = Query {
            kind: Kind::Files,
            size: Some(Range { min: opts.min_size.max(1), max: u64::MAX }),
            ..Default::default()
        };
        let c = Compiled::new(&q, &idx);
        let so = SearchOptions { sort: SortKey::Size, desc: true, include_hidden: opts.include_hidden };
        let res = search(&idx, &c, &so, cancel)?;
        // Un seul représentant par fichier physique : les autres liens physiques (même
        // numéro MFT sur le même volume) ne sont pas des copies.
        let mut seen: HashSet<(u16, u64)> = HashSet::new();
        let refs: Vec<EntryRef> = res
            .refs
            .iter()
            .copied()
            .filter(|r| match idx.get(*r) {
                Some((v, i)) if v.frn(i) != 0 => seen.insert((r.vol(), v.frn(i))),
                Some(_) => true,
                None => false,
            })
            .collect();
        // Seules les tailles partagées par au moins deux fichiers nous intéressent.
        let mut by_size: HashMap<u64, u32> = HashMap::new();
        for r in &refs {
            let (v, i) = idx.get(*r)?;
            *by_size.entry(v.size(i)).or_default() += 1;
        }
        refs.iter()
            .filter_map(|r| {
                let (v, i) = idx.get(*r)?;
                (by_size.get(&v.size(i)).copied().unwrap_or(0) > 1).then(|| Cand {
                    r: *r,
                    path: v.path(i),
                    name: v.name(i).to_owned(),
                    lower: String::from_utf8_lossy(v.lower_name(i)).into_owned(),
                    size: v.size(i),
                    mtime: v.mtime(i),
                })
            })
            .collect()
    };

    let mut groups: Vec<Vec<&Cand>> = Vec::new();
    match opts.mode {
        DupMode::Name => {
            let mut m: HashMap<(&str, u64), Vec<&Cand>> = HashMap::new();
            for c in &cands {
                m.entry((c.lower.as_str(), c.size)).or_default().push(c);
            }
            groups.extend(m.into_values().filter(|g| g.len() > 1));
            progress(cands.len(), cands.len());
        }
        DupMode::Hash => {
            let mut by_size: HashMap<u64, Vec<&Cand>> = HashMap::new();
            for c in &cands {
                by_size.entry(c.size).or_default().push(c);
            }
            let total = cands.len();
            let done = std::sync::atomic::AtomicUsize::new(0);
            let wait = || {
                while pause() {
                    if cancel.load(Ordering::Relaxed) {
                        return false;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                !cancel.load(Ordering::Relaxed)
            };
            let size_groups: Vec<Vec<&Cand>> = by_size
                .into_values()
                .map(|g| {
                    // Hors NTFS indexé : liens physiques reconnus par leur identité système.
                    let mut ids = HashSet::new();
                    g.into_iter().filter(|c| file_identity(&c.path).is_none_or(|id| ids.insert(id))).collect::<Vec<_>>()
                })
                .filter(|g| g.len() > 1)
                .collect();
            // 2. Empreinte partielle (peu de threads : les disques n'aiment pas les lectures concurrentes).
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(2)
                .start_handler(|_| crate::platform::set_background_priority())
                .build()
                .ok()?;
            let results: Vec<Vec<Vec<&Cand>>> = pool.install(|| {
                size_groups
                    .into_par_iter()
                    .map(|g| {
                        if !wait() {
                            return Vec::new();
                        }
                        let mut by_partial: HashMap<u64, Vec<&Cand>> = HashMap::new();
                        for c in g {
                            // Les empreintes partielles sont aussi mémorisées : relancer l'analyse
                            // ne relit pas tout le disque.
                            let cached = cache.lock().partial(&c.path, c.size, c.mtime);
                            let h = cached.or_else(|| {
                                let h = partial_hash(&c.path, c.size)?;
                                cache.lock().put_partial(&c.path, c.size, c.mtime, h);
                                Some(h)
                            });
                            if let Some(h) = h {
                                by_partial.entry(h).or_default().push(c);
                            }
                        }
                        let mut out = Vec::new();
                        for pg in by_partial.into_values().filter(|g| g.len() > 1) {
                            // 3. Empreinte complète, sauf si le fichier tient dans l'empreinte partielle.
                            if pg[0].size <= (2 * PARTIAL) as u64 {
                                done.fetch_add(pg.len(), Ordering::Relaxed);
                                out.push(pg);
                                continue;
                            }
                            let mut by_full: HashMap<String, Vec<&Cand>> = HashMap::new();
                            for c in pg {
                                if !wait() {
                                    return Vec::new();
                                }
                                let cached = cache.lock().full(&c.path, c.size, c.mtime);
                                let h = match cached {
                                    Some(h) => Some(h),
                                    None => {
                                        let h = full_hash(&c.path, cancel);
                                        if let Some(h) = &h {
                                            cache.lock().put_full(&c.path, c.size, c.mtime, h.clone());
                                        }
                                        h
                                    }
                                };
                                if let Some(h) = h {
                                    by_full.entry(h).or_default().push(c);
                                }
                                let d = done.fetch_add(1, Ordering::Relaxed) + 1;
                                progress(d, total);
                            }
                            out.extend(by_full.into_values().filter(|g| g.len() > 1));
                        }
                        out
                    })
                    .collect()
            });
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            groups.extend(results.into_iter().flatten());
            progress(total, total);
        }
    }

    let mut out: Vec<DupGroup> = groups
        .into_iter()
        .map(|mut g| {
            g.sort_by_key(|c| c.mtime);
            let first = g[0];
            DupGroup {
                name: first.name.clone(),
                ext: crate::categories::extension_of(&first.lower).to_owned(),
                size: first.size,
                copies: g.iter().map(|c| DupCopy { id: c.r.0, path: c.path.clone(), mtime: c.mtime }).collect(),
            }
        })
        .collect();
    out.sort_by(|a, b| b.wasted().cmp(&a.wasted()).then_with(|| a.name.cmp(&b.name)));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::walk::scan_simple;

    #[test]
    fn finds_duplicates_by_content_and_name() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        std::fs::create_dir_all(r.join("a")).unwrap();
        std::fs::create_dir_all(r.join("b")).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let mut big2 = big.clone();
        big2[150_000] ^= 1; // même début, même fin, contenu différent
        std::fs::write(r.join("a/film.mkv"), &big).unwrap();
        std::fs::write(r.join("b/film.mkv"), &big).unwrap();
        std::fs::write(r.join("b/copie.mkv"), &big).unwrap();
        std::fs::write(r.join("b/piege.mkv"), &big2).unwrap();
        std::fs::write(r.join("a/note.txt"), b"bonjour").unwrap();
        std::fs::write(r.join("b/note.txt"), b"bonsoir").unwrap();

        let mut idx = Index::new();
        idx.put_volume(scan_simple(r, "test").unwrap());
        let idx = RwLock::new(idx);
        let cache = Mutex::new(HashCache::default());
        let cancel = AtomicBool::new(false);

        let g = find_duplicates(&idx, &DupOptions::default(), &cache, &cancel, &|| false, &|_, _| {}).unwrap();
        assert_eq!(g.len(), 1, "{g:?}");
        assert_eq!(g[0].copies.len(), 3);
        assert_eq!(g[0].wasted(), 600_000);

        let opts = DupOptions { mode: DupMode::Name, ..Default::default() };
        let g = find_duplicates(&idx, &opts, &cache, &cancel, &|| false, &|_, _| {}).unwrap();
        let names: Vec<&str> = g.iter().map(|g| g.name.as_str()).collect();
        assert!(names.contains(&"film.mkv") && names.contains(&"note.txt"));
    }

    #[cfg(unix)]
    #[test]
    fn hard_links_are_not_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 13) as u8).collect();
        std::fs::write(r.join("original.bin"), &data).unwrap();
        std::fs::hard_link(r.join("original.bin"), r.join("lien.bin")).unwrap();
        let mut idx = Index::new();
        idx.put_volume(scan_simple(r, "test").unwrap());
        let idx = RwLock::new(idx);
        let cache = Mutex::new(HashCache::default());
        let g = find_duplicates(&idx, &DupOptions::default(), &cache, &AtomicBool::new(false), &|| false, &|_, _| {})
            .unwrap();
        assert!(g.is_empty(), "{g:?}");
        // Une vraie copie, elle, est un doublon.
        std::fs::write(r.join("copie.bin"), &data).unwrap();
        idx.write().put_volume(scan_simple(r, "test").unwrap());
        let g = find_duplicates(&idx, &DupOptions::default(), &cache, &AtomicBool::new(false), &|| false, &|_, _| {})
            .unwrap();
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].copies.len(), 2);
    }

    #[test]
    fn cache_keeps_one_entry_per_file() {
        let mut c = HashCache::default();
        c.put_partial("/a", 10, 1, 42);
        c.put_full("/a", 10, 1, "abc".into());
        assert_eq!(c.len(), 1);
        assert_eq!(c.partial("/a", 10, 1), Some(42));
        // Fichier modifié : l'ancienne empreinte ne vaut plus.
        assert_eq!(c.full("/a", 11, 1), None);
        c.put_partial("/a", 11, 1, 7);
        assert_eq!(c.full("/a", 11, 1), None);
    }
}
