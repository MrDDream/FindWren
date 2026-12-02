//! Parcours récursif parallèle d'un dossier (volumes non NTFS, partages réseau, Linux).

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;

use parking_lot::Mutex;

use crate::exclusions::Exclusions;
use crate::index::{flag, VolumeIndex, VolumeInfo, VolumeKind, NONE};

struct RawEntry {
    name: String,
    flags: u8,
    size: u64,
    mtime: i64,
    ctime: i64,
    /// Identifiant temporaire du dossier (0 pour un fichier).
    tmp: u32,
}

struct Listing {
    parent_tmp: u32,
    entries: Vec<RawEntry>,
}

pub fn unix_secs(t: std::io::Result<SystemTime>) -> i64 {
    match t {
        Ok(t) => match t.duration_since(SystemTime::UNIX_EPOCH) {
            Ok(d) => d.as_secs() as i64,
            Err(e) => -(e.duration().as_secs() as i64),
        },
        Err(_) => 0,
    }
}

#[cfg(windows)]
pub fn attr_flags(md: &std::fs::Metadata, _name: &str) -> u8 {
    use std::os::windows::fs::MetadataExt;
    let a = md.file_attributes();
    let mut f = 0;
    if a & 0x2 != 0 {
        f |= flag::HIDDEN;
    }
    if a & 0x4 != 0 {
        f |= flag::SYSTEM;
    }
    f
}

#[cfg(not(windows))]
pub fn attr_flags(_md: &std::fs::Metadata, name: &str) -> u8 {
    if name.starts_with('.') {
        flag::HIDDEN
    } else {
        0
    }
}

/// Options d'une analyse.
pub struct ScanOptions<'a> {
    pub exclusions: &'a Exclusions,
    pub cancel: &'a AtomicBool,
    /// Appelé régulièrement avec le nombre d'entrées vues.
    pub progress: Option<&'a (dyn Fn(usize) + Sync)>,
}

/// Résultat d'une analyse.
pub struct ScanOutput {
    pub index: VolumeIndex,
    /// Dossiers illisibles (accès refusé, réseau coupé…).
    pub failed_dirs: usize,
}

/// Pool dédié aux parcours : leurs lectures bloquantes (disques lents, partages réseau)
/// ne doivent pas occuper les threads qui servent aux recherches.
fn walk_pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8))
            .thread_name(|i| format!("findwren-parcours-{i}"))
            .build()
            .expect("pool de parcours")
    })
}

/// Analyse `root` et construit la table du volume. Échoue si la racine elle-même est illisible.
pub fn scan(root: &Path, info: VolumeInfo, opts: &ScanOptions) -> std::io::Result<ScanOutput> {
    // Racine d'un serveur (`\\NAS`) : ses dossiers partagés tiennent lieu de sous-dossiers.
    let shares = match crate::netshare::server_root(&root.to_string_lossy()) {
        Some(server) => {
            let list = crate::netshare::list_shares(&server).map_err(std::io::Error::other)?;
            if list.is_empty() {
                return Err(std::io::Error::other("aucun dossier partagé visible sur ce serveur"));
            }
            Some(list)
        }
        None => None,
    };
    if shares.is_none() {
        let meta = std::fs::metadata(root)?;
        if !meta.is_dir() {
            return Err(std::io::Error::other("la racine n'est pas un dossier"));
        }
        // La racine doit pouvoir être listée : sinon le résultat serait vide et remplacerait un bon index.
        std::fs::read_dir(root)?;
    }
    let listings: Mutex<Vec<Listing>> = Mutex::new(Vec::new());
    let next_tmp = AtomicU32::new(2); // 1 = racine
    let seen = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);

    type Ctx<'s> = (&'s Mutex<Vec<Listing>>, &'s AtomicU32, &'s AtomicUsize, &'s AtomicUsize, &'s ScanOptions<'s>);

    fn visit<'s>(s: &rayon::Scope<'s>, dir: std::path::PathBuf, tmp: u32, ctx: &'s Ctx<'s>) {
        let (listings, next_tmp, seen, failed, opts) = *ctx;
        if opts.cancel.load(Ordering::Relaxed) {
            return;
        }
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(_) => {
                // Accès refusé, dossier disparu, réseau coupé…
                failed.fetch_add(1, Ordering::Relaxed);
                return;
            }
        };
        let mut entries = Vec::new();
        let mut subdirs = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(ft) = e.file_type() else { continue };
            let path = e.path();
            if opts.exclusions.matches(&path.to_string_lossy()) {
                continue;
            }
            let md = match e.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let is_dir = ft.is_dir() && !ft.is_symlink();
            let mut flags = attr_flags(&md, &name);
            let mut tmp = 0;
            if is_dir {
                flags |= flag::DIR;
                tmp = next_tmp.fetch_add(1, Ordering::Relaxed);
                subdirs.push((path, tmp));
            }
            let mtime = unix_secs(md.modified());
            let ctime = match md.created() {
                Ok(t) => unix_secs(Ok(t)),
                Err(_) => mtime,
            };
            entries.push(RawEntry { name, flags, size: if is_dir { 0 } else { md.len() }, mtime, ctime, tmp });
        }
        let n = seen.fetch_add(entries.len(), Ordering::Relaxed) + entries.len();
        if let Some(p) = opts.progress {
            if n / 20_000 != (n - entries.len()) / 20_000 {
                p(n);
            }
        }
        // La liste du parent est publiée avant que ses sous-dossiers ne soient lus :
        // l'ordre du vecteur respecte donc toujours parent avant enfants.
        listings.lock().push(Listing { parent_tmp: tmp, entries });
        for (p, t) in subdirs {
            s.spawn(move |s| visit(s, p, t, ctx));
        }
    }

    let ctx: Ctx = (&listings, &next_tmp, &seen, &failed, opts);
    walk_pool().install(|| {
        rayon::scope(|s| match &shares {
            None => visit(s, root.to_path_buf(), 1, &ctx),
            Some(list) => {
                let mut entries = Vec::new();
                let mut subdirs = Vec::new();
                for name in list {
                    // Chemin formé à la main : `Path::join` sur un `\\serveur` sans partage est ambigu.
                    let path = std::path::PathBuf::from(format!(
                        "{}\\{name}",
                        root.to_string_lossy().trim_end_matches(['\\', '/'])
                    ));
                    if opts.exclusions.matches(&path.to_string_lossy()) {
                        continue;
                    }
                    let md = std::fs::metadata(&path).ok();
                    let mtime = md.as_ref().map_or(0, |m| unix_secs(m.modified()));
                    let tmp = next_tmp.fetch_add(1, Ordering::Relaxed);
                    entries.push(RawEntry { name: name.clone(), flags: flag::DIR, size: 0, mtime, ctime: mtime, tmp });
                    subdirs.push((path, tmp));
                }
                listings.lock().push(Listing { parent_tmp: 1, entries });
                let ctx = &ctx;
                for (p, t) in subdirs {
                    s.spawn(move |s| visit(s, p, t, ctx));
                }
            }
        })
    });
    if opts.cancel.load(Ordering::Relaxed) {
        return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, "analyse annulée"));
    }

    let listings = listings.into_inner();
    let total: usize = listings.iter().map(|l| l.entries.len()).sum();
    let root_name = root.to_string_lossy().into_owned();
    let mut v = VolumeIndex::with_capacity(VolumeInfo { kind: VolumeKind::Scan, ..info }, &root_name, 0, total + 1);
    let mut map = vec![NONE; next_tmp.load(Ordering::Relaxed) as usize];
    map[1] = 0;
    for l in listings {
        let parent = map[l.parent_tmp as usize];
        if parent == NONE {
            continue;
        }
        for e in l.entries {
            let idx = v.push(parent, &e.name, e.flags, e.size, e.mtime, e.ctime, 0);
            if e.tmp != 0 {
                map[e.tmp as usize] = idx;
            }
        }
    }
    Ok(ScanOutput { index: v, failed_dirs: failed.into_inner() })
}

/// Raccourci pour les tests et les outils.
pub fn scan_simple(root: &Path, key: &str) -> std::io::Result<VolumeIndex> {
    let ex = Exclusions::default();
    let cancel = AtomicBool::new(false);
    Ok(scan(
        root,
        VolumeInfo {
            key: key.to_owned(),
            kind: VolumeKind::Scan,
            fs: String::new(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: chrono::Utc::now().timestamp(),
        },
        &ScanOptions { exclusions: &ex, cancel: &cancel, progress: None },
    )?
    .index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exclusions::Exclusion;
    use std::fs;

    #[test]
    fn scans_a_tree() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path();
        fs::create_dir_all(r.join("Documents/Travail")).unwrap();
        fs::create_dir_all(r.join("projet/node_modules/react")).unwrap();
        fs::write(r.join("Documents/Travail/rapport.pdf"), b"%PDF-1.7 test").unwrap();
        fs::write(r.join("Documents/notes.md"), b"# notes").unwrap();
        fs::write(r.join("projet/node_modules/react/index.js"), b"x").unwrap();
        fs::write(r.join(".cache"), b"x").unwrap();

        let ex = Exclusions::new(&[Exclusion::guess("**/node_modules")]);
        let cancel = AtomicBool::new(false);
        let info = VolumeInfo {
            key: "test".into(),
            kind: VolumeKind::Scan,
            fs: String::new(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: 0,
        };
        let out = scan(r, info, &ScanOptions { exclusions: &ex, cancel: &cancel, progress: None }).unwrap();
        assert_eq!(out.failed_dirs, 0);
        let v = out.index;
        let names: Vec<&str> = (1..v.slots() as u32).map(|i| v.name(i)).collect();
        assert!(names.contains(&"rapport.pdf"));
        assert!(names.contains(&"notes.md"));
        assert!(names.contains(&"projet"));
        assert!(!names.contains(&"node_modules"));
        assert!(!names.contains(&"index.js"));
        let pdf = (1..v.slots() as u32).find(|&i| v.name(i) == "rapport.pdf").unwrap();
        assert_eq!(v.size(pdf), 13);
        assert!(v.path(pdf).ends_with("Travail/rapport.pdf") || v.path(pdf).ends_with("Travail\\rapport.pdf"));
        let hidden = (1..v.slots() as u32).find(|&i| v.name(i) == ".cache").unwrap();
        if cfg!(not(windows)) {
            assert!(v.flags(hidden) & flag::HIDDEN != 0);
        }
    }

    #[test]
    fn missing_root_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        assert!(scan_simple(&dir.path().join("absent"), "x").is_err());
    }
}
