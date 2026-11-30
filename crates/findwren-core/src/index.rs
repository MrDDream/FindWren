//! Index en mémoire : une table compacte (struct-of-arrays) par volume.
//!
//! Chaque entrée occupe environ 60 octets plus deux fois son nom : les noms sont
//! rangés bout à bout dans une arène UTF-8, doublée d'une copie en minuscules
//! de même longueur pour la recherche insensible à la casse. Chaque dossier tient
//! la liste chaînée de ses enfants, ce qui rend la résolution de chemins immédiate
//! et permet de supprimer un dossier avec tout son contenu.

use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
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

/// Numéro d'enregistrement MFT → index(es). Les numéros sont denses (0 … nombre
/// d'enregistrements) : un simple tableau suffit, avec une table annexe pour les liens
/// physiques supplémentaires et les numéros hors norme.
#[derive(Debug, Default)]
struct FrnMap {
    primary: Vec<u32>,
    big: HashMap<u64, u32>,
    /// Liens physiques supplémentaires (un même fichier présent dans plusieurs dossiers).
    extra: HashMap<u64, Vec<u32>>,
}

/// Au-delà, les numéros vont dans une table de hachage (évite un tableau démesuré).
const FRN_DENSE_MAX: u64 = 1 << 27;

impl FrnMap {
    fn with_capacity(n: usize) -> Self {
        FrnMap { primary: Vec::with_capacity(n), ..Default::default() }
    }

    fn get(&self, frn: u64) -> Option<u32> {
        let v = if frn < FRN_DENSE_MAX {
            self.primary.get(frn as usize).copied().unwrap_or(NONE)
        } else {
            self.big.get(&frn).copied().unwrap_or(NONE)
        };
        (v != NONE).then_some(v)
    }

    fn set_primary(&mut self, frn: u64, idx: u32) {
        if frn < FRN_DENSE_MAX {
            let k = frn as usize;
            if k >= self.primary.len() {
                self.primary.resize(k + 1, NONE);
            }
            self.primary[k] = idx;
        } else if idx == NONE {
            self.big.remove(&frn);
        } else {
            self.big.insert(frn, idx);
        }
    }

    fn insert(&mut self, frn: u64, idx: u32) {
        if frn == 0 {
            return;
        }
        match self.get(frn) {
            None => self.set_primary(frn, idx),
            Some(p) if p == idx => {}
            Some(_) => {
                let e = self.extra.entry(frn).or_default();
                if !e.contains(&idx) {
                    e.push(idx);
                }
            }
        }
    }

    fn remove(&mut self, frn: u64, idx: u32) {
        if frn == 0 {
            return;
        }
        if self.get(frn) == Some(idx) {
            let next = match self.extra.get_mut(&frn) {
                Some(e) if !e.is_empty() => {
                    let n = e.remove(0);
                    if e.is_empty() {
                        self.extra.remove(&frn);
                    }
                    n
                }
                _ => NONE,
            };
            self.set_primary(frn, next);
        } else if let Some(e) = self.extra.get_mut(&frn) {
            e.retain(|&x| x != idx);
            if e.is_empty() {
                self.extra.remove(&frn);
            }
        }
    }

    fn all(&self, frn: u64) -> Vec<u32> {
        let mut out: Vec<u32> = self.get(frn).into_iter().collect();
        if let Some(e) = self.extra.get(&frn) {
            out.extend_from_slice(e);
        }
        out
    }
}

/// Table d'un volume.
#[derive(Debug, Default)]
pub struct VolumeIndex {
    pub info: Option<VolumeInfo>,
    /// Volume absent pour l'instant (clé débranchée, partage injoignable) : ses entrées sont
    /// gardées pour son retour mais n'apparaissent pas dans les recherches.
    pub offline: bool,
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
    /// Numéro d'enregistrement MFT (ou 0) de chaque entrée ; tous les liens physiques
    /// d'un même fichier portent le même numéro.
    frn: Vec<u64>,
    /// Listes chaînées des enfants de chaque dossier (premier enfant, frère suivant / précédent).
    first_child: Vec<u32>,
    next_sib: Vec<u32>,
    prev_sib: Vec<u32>,
    by_frn: FrnMap,
    deleted: usize,
    /// Octets de noms devenus inutiles (renommages, suppressions), récupérés au compactage.
    dead_bytes: usize,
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
            first_child: Vec::with_capacity(n),
            next_sib: Vec::with_capacity(n),
            prev_sib: Vec::with_capacity(n),
            by_frn: FrnMap::with_capacity(if root_frn != 0 { n } else { 0 }),
            ..Default::default()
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
        if self.names.len() + name.len() > u32::MAX as usize {
            // Arène pleine (plus de 4 Go de noms) : le moteur compacte avant d'en arriver là.
            log::error!("arène de noms pleine : nom « {name} » ignoré");
            return (0, 0);
        }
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
        self.first_child.push(NONE);
        self.next_sib.push(NONE);
        self.prev_sib.push(NONE);
        if parent != NONE && parent < idx {
            self.link(idx);
        }
        self.by_frn.insert(frn, idx);
        idx
    }

    /// Accroche `i` à la liste des enfants de son parent.
    fn link(&mut self, i: u32) {
        let p = self.parent[i as usize];
        if p == NONE || p as usize >= self.slots() || p == i {
            return;
        }
        let first = self.first_child[p as usize];
        self.next_sib[i as usize] = first;
        self.prev_sib[i as usize] = NONE;
        if first != NONE {
            self.prev_sib[first as usize] = i;
        }
        self.first_child[p as usize] = i;
    }

    /// Décroche `i` de la liste des enfants de son parent (sans effet s'il n'y est pas).
    fn unlink(&mut self, i: u32) {
        let p = self.parent[i as usize];
        let (prev, next) = (self.prev_sib[i as usize], self.next_sib[i as usize]);
        if prev != NONE {
            self.next_sib[prev as usize] = next;
        } else if p != NONE && (p as usize) < self.slots() && self.first_child[p as usize] == i {
            self.first_child[p as usize] = next;
        } else if next == NONE {
            return; // pas accroché
        }
        if next != NONE {
            self.prev_sib[next as usize] = prev;
        }
        self.prev_sib[i as usize] = NONE;
        self.next_sib[i as usize] = NONE;
    }

    /// Reconstruit toutes les listes d'enfants à partir des parents.
    fn rebuild_links(&mut self) {
        let n = self.slots();
        self.first_child.clear();
        self.first_child.resize(n, NONE);
        self.next_sib.clear();
        self.next_sib.resize(n, NONE);
        self.prev_sib.clear();
        self.prev_sib.resize(n, NONE);
        // En ordre inverse pour que les enfants restent dans l'ordre d'insertion.
        for i in (0..n as u32).rev() {
            self.link(i);
        }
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

    /// Nombre d'entrées supprimées encore présentes en mémoire.
    pub fn dead(&self) -> usize {
        self.deleted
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

    /// Entrée principale d'un numéro MFT.
    pub fn idx_of_frn(&self, frn: u64) -> Option<u32> {
        self.by_frn.get(frn)
    }

    /// Toutes les entrées (liens physiques) d'un numéro MFT.
    pub fn links_of_frn(&self, frn: u64) -> Vec<u32> {
        self.by_frn.all(frn)
    }

    /// Enfants vivants d'un dossier.
    pub fn children(&self, p: u32) -> impl Iterator<Item = u32> + '_ {
        let mut cur = self.first_child.get(p as usize).copied().unwrap_or(NONE);
        std::iter::from_fn(move || {
            while cur != NONE {
                let c = cur;
                cur = self.next_sib[c as usize];
                if !self.is_deleted(c) {
                    return Some(c);
                }
            }
            None
        })
    }

    /// Chaîne des ancêtres, de l'entrée vers la racine (entrée comprise).
    pub fn ancestors(&self, mut i: u32) -> impl Iterator<Item = u32> + '_ {
        let mut guard = 0;
        std::iter::from_fn(move || {
            if i == NONE || guard > 4096 {
                return None;
            }
            guard += 1;
            let cur = i;
            i = self.parent[cur as usize];
            Some(cur)
        })
    }

    /// Vrai si `a` est `i` ou un de ses ancêtres.
    pub fn is_ancestor_or_self(&self, a: u32, i: u32) -> bool {
        self.ancestors(i).any(|x| x == a)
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

    /// Écrit le chemin en minuscules dans `out` (vidé au préalable), avec `sep` comme séparateur :
    /// sans allocation, pour les recherches qui portent sur le chemin de millions d'entrées.
    pub fn write_lower_path(&self, i: u32, sep: u8, out: &mut Vec<u8>) {
        out.clear();
        let mut chain = [NONE; 128];
        let mut n = 0;
        let mut overflow = Vec::new();
        for a in self.ancestors(i) {
            if n < chain.len() {
                chain[n] = a;
                n += 1;
            } else {
                overflow.push(a);
            }
        }
        for (k, e) in overflow.iter().rev().chain(chain[..n].iter().rev()).enumerate() {
            if k > 0 && !matches!(out.last(), Some(b'/') | Some(b'\\')) {
                out.push(sep);
            }
            // Les séparateurs contenus dans le nom de la racine (`C:\\`, `/home/moi`) sont unifiés.
            out.extend(self.lower_name(*e).iter().map(|&b| if b == b'/' || b == b'\\' { sep } else { b }));
        }
    }

    /// Renomme et/ou déplace une entrée. Un déplacement qui créerait une boucle
    /// (dossier placé sous lui-même) est ignoré.
    pub fn rename(&mut self, i: u32, new_parent: u32, name: &str) {
        if self.name(i) != name {
            self.dead_bytes += self.name_len[i as usize] as usize;
            let (off, len) = self.push_name(name);
            self.name_off[i as usize] = off;
            self.name_len[i as usize] = len;
            let lower = std::str::from_utf8(self.lower_name(i)).unwrap_or("").to_owned();
            self.cat[i as usize] = category_of(&lower, self.is_dir(i)) as u8;
        }
        self.set_parent(i, new_parent);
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

    /// Associe un numéro MFT à une entrée qui n'en avait pas.
    pub fn set_frn(&mut self, i: u32, frn: u64) {
        let old = self.frn[i as usize];
        self.by_frn.remove(old, i);
        self.frn[i as usize] = frn;
        self.by_frn.insert(frn, i);
    }

    pub fn set_parent(&mut self, i: u32, parent: u32) {
        if self.parent[i as usize] == parent {
            return;
        }
        if parent != NONE && self.is_ancestor_or_self(i, parent) {
            log::warn!("déplacement ignoré : « {} » serait placé sous lui-même", self.name(i));
            return;
        }
        self.unlink(i);
        self.parent[i as usize] = parent;
        self.link(i);
    }

    /// Marque une entrée et tout ce qu'elle contient comme supprimés (les emplacements
    /// sont récupérés par [`VolumeIndex::compact`] ou à la sauvegarde). Renvoie le nombre d'entrées retirées.
    pub fn remove(&mut self, i: u32) -> usize {
        if i == 0 || i as usize >= self.slots() || self.is_deleted(i) {
            return 0;
        }
        let mut removed = 0;
        let mut stack = vec![i];
        while let Some(e) = stack.pop() {
            if self.is_deleted(e) {
                continue;
            }
            self.flags[e as usize] |= flag::DELETED;
            self.deleted += 1;
            self.dead_bytes += self.name_len[e as usize] as usize;
            let frn = self.frn[e as usize];
            self.by_frn.remove(frn, e);
            removed += 1;
            let mut c = self.first_child[e as usize];
            while c != NONE {
                stack.push(c);
                c = self.next_sib[c as usize];
            }
        }
        self.unlink(i);
        removed
    }

    /// Cherche l'enfant `lower_name` (déjà en minuscules) du dossier `parent`.
    pub fn find_child(&self, parent: u32, lower_name: &str) -> Option<u32> {
        let needle = lower_name.as_bytes();
        self.children(parent).find(|&c| self.lower_name(c) == needle)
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
                if chain.len() > 4096 {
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
                removed += self.remove(i);
            }
        }
        removed
    }

    /// Vaut-il la peine de compacter (beaucoup d'entrées supprimées ou de noms morts) ?
    pub fn needs_compact(&self) -> bool {
        let n = self.slots().max(1);
        (self.deleted > 20_000 && self.deleted * 5 > n)
            || (self.dead_bytes > 16 << 20 && self.dead_bytes * 5 > self.names.len())
            || self.names.len() > (u32::MAX as usize / 10) * 9
    }

    /// Reconstruit la table sans les entrées supprimées ni les noms morts.
    /// Les index changent : les références ([`EntryRef`]) antérieures deviennent invalides.
    pub fn compact(&mut self) -> usize {
        let n = self.slots();
        let mut remap = vec![NONE; n];
        let mut live = 0u32;
        for i in 0..n as u32 {
            if !self.is_deleted(i) {
                remap[i as usize] = live;
                live += 1;
            }
        }
        let names_live: usize =
            (0..n as u32).filter(|&i| !self.is_deleted(i)).map(|i| self.name_len[i as usize] as usize).sum();
        let mut out = VolumeIndex {
            info: self.info.take(),
            offline: self.offline,
            names: Vec::with_capacity(names_live),
            lower: Vec::with_capacity(names_live),
            name_off: Vec::with_capacity(live as usize),
            name_len: Vec::with_capacity(live as usize),
            parent: Vec::with_capacity(live as usize),
            size: Vec::with_capacity(live as usize),
            mtime: Vec::with_capacity(live as usize),
            ctime: Vec::with_capacity(live as usize),
            flags: Vec::with_capacity(live as usize),
            cat: Vec::with_capacity(live as usize),
            frn: Vec::with_capacity(live as usize),
            ..Default::default()
        };
        for i in 0..n as u32 {
            if self.is_deleted(i) {
                continue;
            }
            let p = self.parent[i as usize];
            let p = if p == NONE || p as usize >= n { NONE } else { remap[p as usize] };
            let off = out.names.len() as u32;
            out.names.extend_from_slice(self.name(i).as_bytes());
            out.lower.extend_from_slice(self.lower_name(i));
            out.name_off.push(off);
            out.name_len.push(self.name_len[i as usize]);
            out.parent.push(p);
            out.size.push(self.size[i as usize]);
            out.mtime.push(self.mtime[i as usize]);
            out.ctime.push(self.ctime[i as usize]);
            out.flags.push(self.flags[i as usize]);
            out.cat.push(self.cat[i as usize]);
            let f = self.frn[i as usize];
            out.frn.push(f);
            out.by_frn.insert(f, remap[i as usize]);
        }
        out.rebuild_links();
        let removed = n - live as usize;
        *self = out;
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
            let p = if p == NONE || p as usize >= self.slots() { NONE } else { remap[p as usize] };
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
            Ok(raw.as_chunks::<N>().0.iter().map(|c| f(*c)).collect())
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
        if n == 0 || n > 200_000_000 || name_bytes > u32::MAX as usize {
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
        if parent.iter().any(|&p| p != NONE && p as usize >= n) {
            return Err(bad("index corrompu (parent hors limites)"));
        }

        let mut v = VolumeIndex { info, ..Default::default() };
        let mut off = 0usize;
        v.names.reserve(name_bytes);
        v.lower.reserve(name_bytes);
        for i in 0..n {
            let l = name_len[i] as usize;
            let name = std::str::from_utf8(names.get(off..off + l).ok_or_else(|| bad("noms tronqués"))?)
                .map_err(|_| bad("nom non UTF-8"))?;
            off += l;
            v.push(parent[i], name, flags[i] & !flag::DELETED, size[i], mtime[i], ctime[i], frn[i]);
        }
        v.rebuild_links();
        let pruned = v.prune_orphans();
        if pruned > 0 {
            log::info!("index chargé : {pruned} entrées orphelines écartées");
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
    /// Incrémenté quand les index d'entrées changent (volume remplacé, retiré ou compacté) :
    /// les [`EntryRef`] obtenues avant ne désignent plus les mêmes entrées.
    layout: u64,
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

    pub fn layout(&self) -> u64 {
        self.layout
    }

    fn bump_layout(&mut self) {
        self.bump();
        self.layout = self.layout.wrapping_add(1);
    }

    /// Compacte les volumes qui en ont besoin ; renvoie le nombre d'emplacements récupérés.
    pub fn compact_if_needed(&mut self) -> usize {
        let mut total = 0;
        for v in self.volumes.iter_mut().flatten() {
            if v.needs_compact() {
                total += v.compact();
            }
        }
        if total > 0 {
            self.bump_layout();
        }
        total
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
        self.bump_layout();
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

    /// Racines (en minuscules) des volumes momentanément absents.
    pub fn offline_roots(&self) -> Vec<String> {
        self.volumes().filter(|(_, v)| v.offline).map(|(_, v)| to_lower_same_len(v.name(0))).collect()
    }

    /// Marque un volume comme absent ou revenu ; renvoie vrai si l'état a changé.
    pub fn set_offline(&mut self, key: &str, offline: bool) -> bool {
        let Some(id) = self.volume_id(key) else { return false };
        let Some(v) = self.volume_mut(id) else { return false };
        if v.offline == offline {
            return false;
        }
        v.offline = offline;
        self.bump();
        true
    }

    pub fn remove_volume(&mut self, key: &str) {
        if let Some(id) = self.volume_id(key) {
            self.volumes[id as usize] = None;
            self.bump_layout();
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

    /// Sérialise chaque volume en mémoire (rapide, à faire sous verrou de lecture) ;
    /// l'écriture sur disque se fait ensuite hors verrou avec [`Index::write_snapshot`].
    pub fn serialize(&self) -> io::Result<Vec<Vec<u8>>> {
        self.volumes()
            .map(|(_, v)| {
                let mut buf = Vec::with_capacity(v.slots() * 40 + v.names.len());
                v.save(&mut buf)?;
                Ok(buf)
            })
            .collect()
    }

    /// Écrit des volumes sérialisés dans `dir/<n>.fwix`, de façon atomique : chaque fichier est
    /// écrit à côté puis renommé, et l'ancien index n'est retiré qu'une fois le nouveau en place.
    pub fn write_snapshot(dir: &Path, volumes: &[Vec<u8>]) -> io::Result<()> {
        std::fs::create_dir_all(dir)?;
        for (k, data) in volumes.iter().enumerate() {
            crate::util::write_atomic(&dir.join(format!("{k}.fwix")), data)?;
        }
        // Fichiers de volumes qui n'existent plus, restes d'écritures interrompues.
        for entry in std::fs::read_dir(dir)? {
            let p = entry?.path();
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let stale = match name.strip_suffix(".fwix") {
                Some(num) => num.parse::<usize>().map_or(true, |k| k >= volumes.len()),
                None => name.ends_with(".tmp"),
            };
            if stale {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(())
    }

    /// Enregistre chaque volume dans `dir/<n>.fwix`.
    pub fn save_dir(&self, dir: &Path) -> io::Result<()> {
        Self::write_snapshot(dir, &self.serialize()?)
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

    #[test]
    fn removing_a_folder_removes_its_content() {
        let mut v = VolumeIndex::new(info("C:"), "C:", 5);
        let d = v.push(0, "Projet", flag::DIR, 0, 0, 0, 30);
        let sub = v.push(d, "src", flag::DIR, 0, 0, 0, 31);
        let f = v.push(sub, "main.rs", 0, 1, 1, 1, 32);
        let other = v.push(0, "autre.txt", 0, 1, 1, 1, 33);
        assert_eq!(v.remove(d), 3);
        assert!(v.is_deleted(sub) && v.is_deleted(f));
        assert!(!v.is_deleted(other));
        assert_eq!(v.idx_of_frn(32), None);
        assert_eq!(v.find_child(0, "projet"), None);
        assert_eq!(v.children(0).collect::<Vec<_>>(), vec![other]);
        assert_eq!(v.live(), 2);
    }

    #[test]
    fn children_follow_renames_and_moves() {
        let mut v = VolumeIndex::new(info("C:"), "C:", 5);
        let a = v.push(0, "A", flag::DIR, 0, 0, 0, 0);
        let b = v.push(0, "B", flag::DIR, 0, 0, 0, 0);
        let f = v.push(a, "Note.txt", 0, 0, 0, 0, 0);
        assert_eq!(v.find_child(a, "note.txt"), Some(f));
        v.rename(f, b, "Rapport.txt");
        assert_eq!(v.find_child(a, "note.txt"), None);
        assert_eq!(v.find_child(b, "rapport.txt"), Some(f));
        assert_eq!(v.resolve_components(&["b", "RAPPORT.TXT"]), Some(f));
        // Un dossier ne peut pas être placé sous lui-même.
        let sub = v.push(a, "sous", flag::DIR, 0, 0, 0, 0);
        v.set_parent(a, sub);
        assert_eq!(v.parent(a), 0);
    }

    #[test]
    fn hard_links_share_a_record_number() {
        let mut v = VolumeIndex::new(info("C:"), "C:", 5);
        let d1 = v.push(0, "System32", flag::DIR, 0, 0, 0, 40);
        let d2 = v.push(0, "WinSxS", flag::DIR, 0, 0, 0, 41);
        let l1 = v.push(d1, "cmd.exe", 0, 10, 0, 0, 77);
        let l2 = v.push(d2, "cmd.exe", 0, 10, 0, 0, 77);
        assert_eq!(v.links_of_frn(77), vec![l1, l2]);
        v.remove(l1);
        assert_eq!(v.idx_of_frn(77), Some(l2));
        assert_eq!(v.links_of_frn(77), vec![l2]);
    }

    #[test]
    fn compaction_keeps_paths_and_record_numbers() {
        let mut v = VolumeIndex::new(info("C:"), "C:", 5);
        let mut keep = Vec::new();
        for k in 0..50u64 {
            let d = v.push(0, &format!("dossier{k}"), flag::DIR, 0, 0, 0, 100 + k);
            let f = v.push(d, &format!("fichier{k}.txt"), 0, k, 0, 0, 1000 + k);
            if k % 2 == 0 {
                v.remove(d);
            } else {
                v.rename(f, d, &format!("renommé{k}.txt"));
                keep.push((v.path(f), 1000 + k));
            }
        }
        let before = v.live();
        let removed = v.compact();
        assert_eq!(removed, 50);
        assert_eq!(v.slots(), before);
        assert_eq!(v.dead(), 0);
        for (path, frn) in keep {
            let i = v.idx_of_frn(frn).unwrap();
            assert_eq!(v.path(i), path);
            let comps: Vec<&str> = path.split(SEP).skip(1).collect();
            assert_eq!(v.resolve_components(&comps), Some(i));
        }
    }

    #[test]
    fn load_rejects_bad_parents_and_drops_orphans() {
        let mut v = VolumeIndex::new(info("/d"), "/d", 0);
        let d = v.push(0, "a", flag::DIR, 0, 0, 0, 0);
        v.push(d, "b", 0, 0, 0, 0, 0);
        v.push(NONE, "orphelin", 0, 0, 0, 0, 0);
        let mut buf = Vec::new();
        v.save(&mut buf).unwrap();
        let w = VolumeIndex::load(&mut buf.as_slice()).unwrap();
        assert_eq!(w.live(), 3);
        // Parent hors limites : refus propre, sans panique.
        let mut bad = buf.clone();
        let n = 4;
        let info_len = u64::from_le_bytes(bad[8..16].try_into().unwrap()) as usize;
        let names = u64::from_le_bytes(bad[24 + info_len..32 + info_len].try_into().unwrap()) as usize;
        let parents = 32 + info_len + names + n * 2;
        bad[parents + 4..parents + 8].copy_from_slice(&999u32.to_le_bytes());
        assert!(VolumeIndex::load(&mut bad.as_slice()).is_err());
    }

    #[test]
    fn snapshot_replaces_files_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let mut idx = Index::new();
        idx.put_volume(VolumeIndex::new(info("A:"), "A:", 0));
        idx.put_volume(VolumeIndex::new(info("B:"), "B:", 0));
        idx.save_dir(dir.path()).unwrap();
        std::fs::write(dir.path().join("0.fwix.tmp"), b"reste").unwrap();
        idx.remove_volume("B:");
        idx.save_dir(dir.path()).unwrap();
        let mut files: Vec<String> =
            std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into()).collect();
        files.sort();
        assert_eq!(files, vec!["0.fwix"]);
        assert_eq!(Index::load_dir(dir.path()).unwrap().volumes().count(), 1);
    }

    #[test]
    fn offline_volumes_and_layout() {
        let mut idx = Index::new();
        idx.put_volume(VolumeIndex::new(info("E:"), "E:", 0));
        let l = idx.layout();
        assert!(idx.set_offline("E:", true));
        assert!(!idx.set_offline("E:", true));
        assert_eq!(idx.offline_roots(), vec!["e:".to_string()]);
        assert_eq!(idx.layout(), l);
        idx.put_volume(VolumeIndex::new(info("E:"), "E:", 0));
        assert_ne!(idx.layout(), l);
    }
}
