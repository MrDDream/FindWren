//! Index en mémoire : une table compacte (struct-of-arrays) par volume.
//!
//! Chaque entrée occupe une quarantaine d'octets plus son nom. Les noms sont
//! rangés bout à bout dans une arène UTF-8, doublée d'une copie en minuscules
//! de même longueur pour la recherche insensible à la casse.

use std::collections::HashMap;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::categories::{category_of, Category};

/// Index « aucun » (parent de la racine).
pub const NONE: u32 = u32::MAX;

pub mod flag {
    pub const DIR: u8 = 1;
    pub const HIDDEN: u8 = 2;
    pub const SYSTEM: u8 = 4;
    pub const DELETED: u8 = 8;
    /// Exclu par une règle de l'utilisateur (lui et tout ce qu'il contient).
    pub const EXCLUDED: u8 = 16;
}

/// Séparateur de chemin de la plateforme.
#[cfg(windows)]
pub const SEP: char = '\\';
#[cfg(not(windows))]
pub const SEP: char = '/';

/// Référence stable (pendant la session) vers une entrée : volume sur 16 bits, index sur 32 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EntryRef(pub u64);

impl EntryRef {
    #[inline]
    pub fn new(vol: u16, idx: u32) -> Self {
        EntryRef(((vol as u64) << 32) | idx as u64)
    }
    #[inline]
    pub fn vol(self) -> u16 {
        (self.0 >> 32) as u16
    }
    #[inline]
    pub fn idx(self) -> u32 {
        self.0 as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VolumeKind {
    /// Volume NTFS lu via la MFT et suivi par le journal USN.
    Ntfs,
    /// Volume parcouru récursivement (exFAT, FAT32, réseau, Linux…).
    Scan,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeInfo {
    /// Identifiant de configuration : `C:`, `\\NAS\docker`, `/home/moi`…
    pub key: String,
    pub kind: VolumeKind,
    /// Système de fichiers (NTFS, exFAT, SMB…).
    pub fs: String,
    /// Identifiant du journal USN au moment de la lecture (NTFS).
    pub usn_journal_id: u64,
    /// Prochain USN à lire pour rattraper les changements (NTFS).
    pub next_usn: i64,
    /// Horodatage (secondes Unix) de la dernière analyse complète.
    pub scanned_at: i64,
}

/// Abaisse la casse caractère par caractère en conservant la longueur en octets,
/// pour que les positions trouvées dans la copie minuscule restent valables dans le nom.
pub fn push_lower_same_len(s: &str, out: &mut Vec<u8>) {
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c.to_ascii_lowercase() as u8);
            continue;
        }
        let mut it = c.to_lowercase();
        let l = it.next().unwrap_or(c);
        let ch = if it.next().is_none() && l.len_utf8() == c.len_utf8() { l } else { c };
        let mut buf = [0u8; 4];
        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    }
}

pub fn to_lower_same_len(s: &str) -> String {
    let mut v = Vec::with_capacity(s.len());
    push_lower_same_len(s, &mut v);
    // Sûr : on n'a poussé que des caractères UTF-8 complets.
    String::from_utf8(v).unwrap_or_default()
}

/// Table d'un volume.
#[derive(Debug, Default)]
pub struct VolumeIndex {
    pub info: Option<VolumeInfo>,
    names: Vec<u8>,
    lower: Vec<u8>,
    name_off: Vec<u32>,
    name_len: Vec<u16>,
    parent: Vec<u32>,
    size: Vec<u64>,
    mtime: Vec<i64>,
    ctime: Vec<i64>,
    flags: Vec<u8>,
    cat: Vec<u8>,
    /// Numéro d'enregistrement MFT (ou 0) de chaque entrée.
    frn: Vec<u64>,
    /// Numéro d'enregistrement MFT → index.
    by_frn: HashMap<u64, u32>,
    deleted: usize,
}

impl VolumeIndex {
    /// Crée un volume dont l'entrée 0 est la racine, nommée `root` (`C:`, `/home/moi`…).
    pub fn new(info: VolumeInfo, root: &str, root_frn: u64) -> Self {
        let mut v = VolumeIndex { info: Some(info), ..Default::default() };
        v.push(NONE, root, flag::DIR, 0, 0, 0, root_frn);
        v
    }

    pub fn with_capacity(info: VolumeInfo, root: &str, root_frn: u64, n: usize) -> Self {
        let mut v = VolumeIndex {
            info: Some(info),
            names: Vec::with_capacity(n * 16),
            lower: Vec::with_capacity(n * 16),
            name_off: Vec::with_capacity(n),
            name_len: Vec::with_capacity(n),
            parent: Vec::with_capacity(n),
            size: Vec::with_capacity(n),
            mtime: Vec::with_capacity(n),
            ctime: Vec::with_capacity(n),
            flags: Vec::with_capacity(n),
            cat: Vec::with_capacity(n),
            frn: Vec::with_capacity(n),
            by_frn: HashMap::with_capacity(if root_frn != 0 { n } else { 0 }),
            deleted: 0,
        };
        v.push(NONE, root, flag::DIR, 0, 0, 0, root_frn);
        v
    }

    pub fn info(&self) -> &VolumeInfo {
        self.info.as_ref().expect("volume sans informations")
    }

    pub fn info_mut(&mut self) -> &mut VolumeInfo {
        self.info.as_mut().expect("volume sans informations")
    }

    fn push_name(&mut self, name: &str) -> (u32, u16) {
        // Un nom NTFS fait au plus 255 unités UTF-16, soit 765 octets UTF-8.
        let name = if name.len() > 4096 {
            let mut end = 4096;
            while !name.is_char_boundary(end) {
                end -= 1;
            }
            &name[..end]
        } else {
            name
        };
        let off = self.names.len() as u32;
        self.names.extend_from_slice(name.as_bytes());
        push_lower_same_len(name, &mut self.lower);
        debug_assert_eq!(self.names.len(), self.lower.len());
        (off, name.len() as u16)
    }

    /// Ajoute une entrée et renvoie son index.
    #[allow(clippy::too_many_arguments)]
    pub fn push(&mut self, parent: u32, name: &str, flags: u8, size: u64, mtime: i64, ctime: i64, frn: u64) -> u32 {
        let idx = self.parent.len() as u32;
        let (off, len) = self.push_name(name);
        let lower = &self.lower[off as usize..off as usize + len as usize];
        let cat = category_of(std::str::from_utf8(lower).unwrap_or(""), flags & flag::DIR != 0);
        self.name_off.push(off);
        self.name_len.push(len);
        self.parent.push(parent);
        self.size.push(size);
        self.mtime.push(mtime);
        self.ctime.push(ctime);
        self.flags.push(flags);
        self.cat.push(cat as u8);
        self.frn.push(frn);
        if frn != 0 {
            self.by_frn.insert(frn, idx);
        }
        idx
    }

    /// Nombre d'emplacements (entrées supprimées comprises).
    #[inline]
    pub fn slots(&self) -> usize {
        self.parent.len()
    }

    /// Nombre d'entrées vivantes.
    pub fn live(&self) -> usize {
        self.parent.len() - self.deleted
    }

    #[inline]
    pub fn name(&self, i: u32) -> &str {
        let o = self.name_off[i as usize] as usize;
        let l = self.name_len[i as usize] as usize;
        // Sûr : l'arène ne contient que des noms UTF-8 complets.
        std::str::from_utf8(&self.names[o..o + l]).unwrap_or("")
    }

    #[inline]
    pub fn lower_name(&self, i: u32) -> &[u8] {
        let o = self.name_off[i as usize] as usize;
        let l = self.name_len[i as usize] as usize;
        &self.lower[o..o + l]
    }

    #[inline]
    pub fn parent(&self, i: u32) -> u32 {
        self.parent[i as usize]
    }
    #[inline]
    pub fn size(&self, i: u32) -> u64 {
        self.size[i as usize]
    }
    #[inline]
    pub fn mtime(&self, i: u32) -> i64 {
        self.mtime[i as usize]
    }
    #[inline]
    pub fn ctime(&self, i: u32) -> i64 {
        self.ctime[i as usize]
    }
    #[inline]
    pub fn flags(&self, i: u32) -> u8 {
        self.flags[i as usize]
    }
    #[inline]
    pub fn is_dir(&self, i: u32) -> bool {
        self.flags[i as usize] & flag::DIR != 0
    }
    #[inline]
    pub fn is_deleted(&self, i: u32) -> bool {
        self.flags[i as usize] & flag::DELETED != 0
    }
    #[inline]
    pub fn category(&self, i: u32) -> Category {
        Category::from_u8(self.cat[i as usize])
    }
    #[inline]
    pub fn frn(&self, i: u32) -> u64 {
        self.frn[i as usize]
    }

    pub fn idx_of_frn(&self, frn: u64) -> Option<u32> {
        self.by_frn.get(&frn).copied()
    }

    /// Chaîne des ancêtres, de l'entrée vers la racine (entrée comprise).
    pub fn ancestors(&self, mut i: u32) -> impl Iterator<Item = u32> + '_ {
        let mut guard = 0;
        std::iter::from_fn(move || {
            if i == NONE || guard > 512 {
                return None;
            }
            guard += 1;
            let cur = i;
            i = self.parent[cur as usize];
            Some(cur)
        })
    }

    /// Chemin complet d'une entrée.
    pub fn path(&self, i: u32) -> String {
        let chain: Vec<u32> = self.ancestors(i).collect();
        let mut out = String::with_capacity(chain.len() * 12);
        for (k, &e) in chain.iter().rev().enumerate() {
            if k > 0 && !out.ends_with(SEP) && !out.ends_with('/') && !out.ends_with('\\') {
                out.push(SEP);
            }
            out.push_str(self.name(e));
        }
        out
    }

    /// Chemin du dossier parent (vide pour la racine).
    pub fn dir_path(&self, i: u32) -> String {
        match self.parent[i as usize] {
            NONE => String::new(),
            p => self.path(p),
        }
    }

    /// Chemin en minuscules (pour les comparaisons).
    pub fn lower_path(&self, i: u32) -> String {
        to_lower_same_len(&self.path(i))
    }

    pub fn rename(&mut self, i: u32, new_parent: u32, name: &str) {
        let (off, len) = self.push_name(name);
        self.name_off[i as usize] = off;
        self.name_len[i as usize] = len;
        self.parent[i as usize] = new_parent;
        let lower = std::str::from_utf8(self.lower_name(i)).unwrap_or("").to_owned();
        self.cat[i as usize] = category_of(&lower, self.is_dir(i)) as u8;
    }

    pub fn set_meta(&mut self, i: u32, size: u64, mtime: i64, ctime: i64) {
        self.size[i as usize] = size;
        self.mtime[i as usize] = mtime;
        self.ctime[i as usize] = ctime;
    }

    pub fn set_flags(&mut self, i: u32, flags: u8) {
        let deleted = self.flags[i as usize] & flag::DELETED;
        self.flags[i as usize] = (flags & !flag::DELETED) | deleted;
        let lower = std::str::from_utf8(self.lower_name(i)).unwrap_or("").to_owned();
        self.cat[i as usize] = category_of(&lower, flags & flag::DIR != 0) as u8;
    }

    pub fn set_parent(&mut self, i: u32, parent: u32) {
        self.parent[i as usize] = parent;
    }

    /// Marque une entrée comme supprimée (l'emplacement est récupéré à la sauvegarde).
    pub fn remove(&mut self, i: u32) {
        if i == 0 || self.is_deleted(i) {
            return;
        }
        self.flags[i as usize] |= flag::DELETED;
        self.deleted += 1;
        let frn = self.frn[i as usize];
        if frn != 0 && self.by_frn.get(&frn) == Some(&i) {
            self.by_frn.remove(&frn);
        }
    }

    /// Cherche l'enfant `lower_name` (déjà en minuscules) du dossier `parent`.
    pub fn find_child(&self, parent: u32, lower_name: &str) -> Option<u32> {
        let needle = lower_name.as_bytes();
        (0..self.slots() as u32)
            .find(|&i| self.parent[i as usize] == parent && !self.is_deleted(i) && self.lower_name(i) == needle)
    }

    /// Résout un chemin relatif à la racine du volume (composants déjà séparés).
    pub fn resolve_components(&self, comps: &[&str]) -> Option<u32> {
        let mut cur = 0u32;
        for c in comps {
            if c.is_empty() {
                continue;
            }
            cur = self.find_child(cur, &to_lower_same_len(c))?;
        }
        Some(cur)
    }

    /// Supprime les entrées qui ne remontent pas jusqu'à la racine (parents inconnus ou supprimés).
    pub fn prune_orphans(&mut self) -> usize {
        // 0 inconnu, 1 rattaché, 2 orphelin.
        let n = self.slots();
        let mut state = vec![0u8; n];
        state[0] = 1;
        let mut chain = Vec::new();
        for start in 1..n as u32 {
            if state[start as usize] != 0 {
                continue;
            }
            chain.clear();
            let mut cur = start;
            let verdict = loop {
                if cur == NONE || cur as usize >= n || self.is_deleted(cur) {
                    break 2;
                }
                match state[cur as usize] {
                    0 => {}
                    s => break s,
                }
                if chain.len() > 512 {
                    break 2; // boucle de parents
                }
                state[cur as usize] = 3; // en cours : détecte les cycles
                chain.push(cur);
                cur = self.parent[cur as usize];
                if cur != NONE && (cur as usize) < n && state[cur as usize] == 3 {
                    break 2;
                }
            };
            for &c in &chain {
                state[c as usize] = verdict;
            }
        }
        let mut removed = 0;
        for i in 1..n as u32 {
            if state[i as usize] == 2 && !self.is_deleted(i) {
                self.remove(i);
                removed += 1;
            }
        }
        removed
    }

    /// Sérialise le volume (sans les entrées supprimées) dans un format binaire simple.
    pub fn save(&self, w: &mut impl Write) -> io::Result<()> {
        let info = serde_json::to_vec(&self.info).map_err(io::Error::other)?;
        w.write_all(b"FWIX")?;
        w.write_all(&2u32.to_le_bytes())?;
        w.write_all(&(info.len() as u64).to_le_bytes())?;
        w.write_all(&info)?;

        // Renumérotation sans les entrées supprimées.
        let mut remap = vec![NONE; self.slots()];
        let mut n = 0u32;
        for i in 0..self.slots() as u32 {
            if !self.is_deleted(i) {
                remap[i as usize] = n;
                n += 1;
            }
        }
        w.write_all(&(n as u64).to_le_bytes())?;
        let live = || (0..self.slots() as u32).filter(|&i| !self.is_deleted(i));
        let mut name_bytes = 0u64;
        for i in live() {
            name_bytes += self.name_len[i as usize] as u64;
        }
        w.write_all(&name_bytes.to_le_bytes())?;
        for i in live() {
            w.write_all(self.name(i).as_bytes())?;
        }
        for i in live() {
            w.write_all(&self.name_len[i as usize].to_le_bytes())?;
        }
        for i in live() {
            let p = self.parent[i as usize];
            let p = if p == NONE { NONE } else { remap[p as usize] };
            w.write_all(&p.to_le_bytes())?;
        }
        for i in live() {
            w.write_all(&self.size[i as usize].to_le_bytes())?;
        }
        for i in live() {
            w.write_all(&self.mtime[i as usize].to_le_bytes())?;
        }
        for i in live() {
            w.write_all(&self.ctime[i as usize].to_le_bytes())?;
        }
        for i in live() {
            w.write_all(&[self.flags[i as usize]])?;
        }
        for i in live() {
            w.write_all(&self.frn[i as usize].to_le_bytes())?;
        }
        Ok(())
    }

    pub fn load(r: &mut impl Read) -> io::Result<Self> {
        fn bad(msg: &str) -> io::Error {
            io::Error::new(io::ErrorKind::InvalidData, msg.to_owned())
        }
        fn u64_of(r: &mut impl Read) -> io::Result<u64> {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            Ok(u64::from_le_bytes(b))
        }
        fn vec_of<const N: usize, T>(r: &mut impl Read, n: usize, f: impl Fn([u8; N]) -> T) -> io::Result<Vec<T>> {
            let mut raw = vec![0u8; n * N];
            r.read_exact(&mut raw)?;
            Ok(raw.chunks_exact(N).map(|c| f(c.try_into().unwrap())).collect())
        }

        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if &magic != b"FWIX" {
            return Err(bad("signature d'index invalide"));
        }
        let mut ver = [0u8; 4];
        r.read_exact(&mut ver)?;
        if u32::from_le_bytes(ver) != 2 {
            return Err(bad("version d'index non prise en charge"));
        }
        let info_len = u64_of(r)? as usize;
        if info_len > 1 << 20 {
            return Err(bad("en-tête d'index trop grand"));
        }
        let mut info = vec![0u8; info_len];
        r.read_exact(&mut info)?;
        let info: Option<VolumeInfo> = serde_json::from_slice(&info).map_err(io::Error::other)?;
        let n = u64_of(r)? as usize;
        let name_bytes = u64_of(r)? as usize;
        if n > 200_000_000 || name_bytes > 1 << 34 {
            return Err(bad("index corrompu"));
        }
        let mut names = vec![0u8; name_bytes];
        r.read_exact(&mut names)?;
        let name_len: Vec<u16> = vec_of(r, n, u16::from_le_bytes)?;
        let parent: Vec<u32> = vec_of(r, n, u32::from_le_bytes)?;
        let size: Vec<u64> = vec_of(r, n, u64::from_le_bytes)?;
        let mtime: Vec<i64> = vec_of(r, n, i64::from_le_bytes)?;
        let ctime: Vec<i64> = vec_of(r, n, i64::from_le_bytes)?;
        let flags: Vec<u8> = vec_of(r, n, |b: [u8; 1]| b[0])?;
        let frn: Vec<u64> = vec_of(r, n, u64::from_le_bytes)?;

        let mut v = VolumeIndex { info, ..Default::default() };
        let mut off = 0usize;
        v.names.reserve(name_bytes);
        v.lower.reserve(name_bytes);
        for i in 0..n {
            let l = name_len[i] as usize;
            let name = std::str::from_utf8(names.get(off..off + l).ok_or_else(|| bad("noms tronqués"))?)
                .map_err(|_| bad("nom non UTF-8"))?;
            off += l;
            v.push(parent[i], name, flags[i], size[i], mtime[i], ctime[i], frn[i]);
        }
        Ok(v)
    }
}

/// Ensemble des volumes indexés.
#[derive(Debug, Default)]
pub struct Index {
    volumes: Vec<Option<VolumeIndex>>,
    /// Incrémenté à chaque modification : permet de savoir si un résultat est périmé.
    generation: u64,
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn bump(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn volumes(&self) -> impl Iterator<Item = (u16, &VolumeIndex)> {
        self.volumes.iter().enumerate().filter_map(|(i, v)| v.as_ref().map(|v| (i as u16, v)))
    }

    pub fn volume(&self, id: u16) -> Option<&VolumeIndex> {
        self.volumes.get(id as usize).and_then(|v| v.as_ref())
    }

    pub fn volume_mut(&mut self, id: u16) -> Option<&mut VolumeIndex> {
        self.volumes.get_mut(id as usize).and_then(|v| v.as_mut())
    }

    pub fn volume_id(&self, key: &str) -> Option<u16> {
        self.volumes().find(|(_, v)| v.info().key.eq_ignore_ascii_case(key)).map(|(i, _)| i)
    }

    /// Ajoute ou remplace le volume portant la même clé ; renvoie son identifiant.
    pub fn put_volume(&mut self, v: VolumeIndex) -> u16 {
        self.bump();
        if let Some(id) = self.volume_id(&v.info().key) {
            self.volumes[id as usize] = Some(v);
            return id;
        }
        if let Some(free) = self.volumes.iter().position(|v| v.is_none()) {
            self.volumes[free] = Some(v);
            return free as u16;
        }
        self.volumes.push(Some(v));
        (self.volumes.len() - 1) as u16
    }

    pub fn remove_volume(&mut self, key: &str) {
        if let Some(id) = self.volume_id(key) {
            self.volumes[id as usize] = None;
            self.bump();
        }
    }

    /// Nombre total d'entrées vivantes.
    pub fn len(&self) -> usize {
        self.volumes().map(|(_, v)| v.live()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, r: EntryRef) -> Option<(&VolumeIndex, u32)> {
        let v = self.volume(r.vol())?;
        ((r.idx() as usize) < v.slots() && !v.is_deleted(r.idx())).then_some((v, r.idx()))
    }

    pub fn path(&self, r: EntryRef) -> Option<String> {
        self.get(r).map(|(v, i)| v.path(i))
    }

    /// Retrouve l'entrée correspondant à un chemin absolu (insensible à la casse).
    pub fn resolve_path(&self, path: &str) -> Option<EntryRef> {
        let lp = to_lower_same_len(path.trim()).replace('/', "\\");
        let lp = lp.trim_end_matches('\\');
        let mut best: Option<(u16, usize)> = None;
        for (id, v) in self.volumes() {
            let root = to_lower_same_len(v.name(0)).replace('/', "\\");
            let root = root.trim_end_matches('\\');
            let matches = lp == root || (lp.starts_with(root) && lp[root.len()..].starts_with('\\')) || root.is_empty();
            if matches && best.is_none_or(|(_, l)| root.len() > l) {
                best = Some((id, root.len()));
            }
        }
        let (id, rl) = best?;
        let v = self.volume(id)?;
        let rest = &lp[rl..];
        let comps: Vec<&str> = rest.split('\\').filter(|c| !c.is_empty()).collect();
        v.resolve_components(&comps).map(|i| EntryRef::new(id, i))
    }

    /// Enregistre chaque volume dans `dir/<n>.fwix`.
    pub fn save_dir(&self, dir: &Path) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        for entry in std::fs::read_dir(dir)? {
            let p = entry?.path();
            if p.extension().is_some_and(|e| e == "fwix") {
                let _ = std::fs::remove_file(p);
            }
        }
        for (k, (_, v)) in self.volumes().enumerate() {
            let tmp = dir.join(format!("{k}.fwix.tmp"));
            let fin = dir.join(format!("{k}.fwix"));
            {
                let mut w = BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
                v.save(&mut w)?;
                w.flush()?;
            }
            std::fs::rename(tmp, fin)?;
        }
        Ok(())
    }

    /// Charge les volumes enregistrés par [`Index::save_dir`].
    pub fn load_dir(dir: &Path) -> io::Result<Self> {
        let mut idx = Index::new();
        let mut files: Vec<_> = std::fs::read_dir(dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "fwix"))
            .collect();
        files.sort();
        for p in files {
            let mut r = BufReader::with_capacity(1 << 20, std::fs::File::open(&p)?);
            match VolumeIndex::load(&mut r) {
                Ok(v) if v.info.is_some() => {
                    idx.put_volume(v);
                }
                Ok(_) => {}
                Err(e) => log::warn!("index {} ignoré : {e}", p.display()),
            }
        }
        Ok(idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(key: &str) -> VolumeInfo {
        VolumeInfo {
            key: key.into(),
            kind: VolumeKind::Scan,
            fs: "test".into(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: 0,
        }
    }

    #[test]
    fn lower_keeps_length() {
        let s = "Étretat ÇA İstanbul ẞ";
        assert_eq!(to_lower_same_len(s).len(), s.len());
        assert!(to_lower_same_len("RAPPORT.PDF") == "rapport.pdf");
        assert!(to_lower_same_len("Été").starts_with("été"));
    }

    #[test]
    fn paths_and_resolution() {
        let mut v = VolumeIndex::new(info("C:"), "C:", 0);
        let users = v.push(0, "Users", flag::DIR, 0, 0, 0, 0);
        let moi = v.push(users, "moi", flag::DIR, 0, 0, 0, 0);
        let f = v.push(moi, "Rapport.pdf", 0, 42, 1, 1, 0);
        assert_eq!(v.path(f), format!("C:{SEP}Users{SEP}moi{SEP}Rapport.pdf"));
        assert_eq!(v.dir_path(f), format!("C:{SEP}Users{SEP}moi"));
        let mut idx = Index::new();
        let id = idx.put_volume(v);
        assert_eq!(idx.resolve_path("c:\\users\\MOI\\rapport.PDF"), Some(EntryRef::new(id, f)));
        assert_eq!(idx.resolve_path("C:/Users/moi"), Some(EntryRef::new(id, moi)));
        assert_eq!(idx.resolve_path("C:\\absent"), None);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let mut v = VolumeIndex::new(info("/data"), "/data", 0);
        let d = v.push(0, "Docs", flag::DIR, 0, 0, 0, 0);
        let a = v.push(d, "a.txt", 0, 10, 100, 50, 0);
        let b = v.push(d, "b.txt", 0, 20, 200, 60, 0);
        v.remove(a);
        let mut buf = Vec::new();
        v.save(&mut buf).unwrap();
        let w = VolumeIndex::load(&mut buf.as_slice()).unwrap();
        assert_eq!(w.live(), 3);
        let nb = (0..w.slots() as u32).find(|&i| w.name(i) == "b.txt").unwrap();
        assert_eq!(w.size(nb), 20);
        assert_eq!(w.mtime(nb), 200);
        assert_eq!(w.path(nb), v.path(b));
    }

    #[test]
    fn rename_and_remove() {
        let mut v = VolumeIndex::new(info("C:"), "C:", 5);
        let d = v.push(0, "A", flag::DIR, 0, 0, 0, 30);
        let f = v.push(d, "x.TXT", 0, 1, 1, 1, 31);
        assert_eq!(v.idx_of_frn(31), Some(f));
        v.rename(f, 0, "y.pdf");
        assert_eq!(v.name(f), "y.pdf");
        assert_eq!(v.category(f), Category::Doc);
        v.remove(f);
        assert!(v.is_deleted(f));
        assert_eq!(v.idx_of_frn(31), None);
        assert_eq!(v.live(), 2);
    }
}
