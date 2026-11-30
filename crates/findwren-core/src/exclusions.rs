//! Exclusions : dossiers précis et motifs à jokers (`**\node_modules`, `*.tmp`).
//!
//! Les entrées exclues sont marquées dans l'index (drapeau `EXCLUDED`) ; la recherche
//! écarte ces entrées et tout ce qui se trouve en dessous.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::index::{flag, to_lower_same_len, VolumeIndex};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExclusionKind {
    /// Motif à jokers.
    Pattern,
    /// Dossier précis.
    Folder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exclusion {
    pub kind: ExclusionKind,
    pub value: String,
}

impl Exclusion {
    /// Déduit le type : un motif contient `*` ou `?`, sinon c'est un dossier.
    pub fn guess(value: &str) -> Self {
        let value = value.trim().to_owned();
        let kind =
            if value.contains('*') || value.contains('?') { ExclusionKind::Pattern } else { ExclusionKind::Folder };
        Exclusion { kind, value }
    }
}

/// Exclusions compilées.
#[derive(Debug, Clone, Default)]
pub struct Exclusions {
    globs: Option<GlobSet>,
    /// Dossiers normalisés : minuscules, séparateur `/`, sans séparateur final.
    folders: Vec<String>,
}

fn normalize(p: &str) -> String {
    let s = to_lower_same_len(p).replace('\\', "/");
    let t = s.trim_end_matches('/');
    if t.is_empty() {
        s
    } else {
        t.to_owned()
    }
}

impl Exclusions {
    pub fn new(list: &[Exclusion]) -> Self {
        let mut b = GlobSetBuilder::new();
        let mut any = false;
        let mut folders = Vec::new();
        for e in list {
            match e.kind {
                ExclusionKind::Folder => folders.push(normalize(&e.value)),
                ExclusionKind::Pattern => {
                    let pat = to_lower_same_len(&e.value).replace('\\', "/");
                    // Un motif sans dossier (`*.tmp`) s'applique au nom, où qu'il soit.
                    let pat = if pat.contains('/') { pat } else { format!("**/{pat}") };
                    match GlobBuilder::new(&pat).literal_separator(false).build() {
                        Ok(g) => {
                            b.add(g);
                            any = true;
                        }
                        Err(err) => log::warn!("motif d'exclusion ignoré « {} » : {err}", e.value),
                    }
                }
            }
        }
        Exclusions { globs: if any { b.build().ok() } else { None }, folders }
    }

    pub fn is_empty(&self) -> bool {
        self.globs.is_none() && self.folders.is_empty()
    }

    /// Le chemin (quelconque) est-il exclu lui-même ?
    pub fn matches(&self, path: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let p = normalize(path);
        if self.folders.contains(&p) {
            return true;
        }
        self.globs.as_ref().is_some_and(|g| g.is_match(&p))
    }

    /// Le chemin est-il exclu, lui ou un de ses dossiers parents ?
    pub fn covers(&self, path: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let p = normalize(path);
        if self.folders.iter().any(|f| p == *f || (p.starts_with(f.as_str()) && p[f.len()..].starts_with('/'))) {
            return true;
        }
        let Some(g) = &self.globs else { return false };
        // Teste chaque préfixe de dossier.
        let mut end = 0;
        while let Some(pos) = p[end..].find('/') {
            let prefix = &p[..end + pos];
            if !prefix.is_empty() && g.is_match(prefix) {
                return true;
            }
            end += pos + 1;
        }
        g.is_match(&p)
    }

    /// Calcule, sans modifier le volume, quelles entrées sont exclues (à faire sous verrou de lecture).
    pub fn marks(&self, v: &VolumeIndex) -> Vec<bool> {
        let n = v.slots() as u32;
        if self.is_empty() {
            return vec![false; n as usize];
        }
        (0..n).into_par_iter().with_min_len(4096).map(|i| !v.is_deleted(i) && self.matches(&v.path(i))).collect()
    }

    /// Applique des marques calculées par [`Exclusions::marks`] ; les entrées ajoutées depuis
    /// (au-delà de `marks`) sont évaluées ici. Renvoie le nombre d'entrées exclues.
    pub fn apply_marks(&self, v: &mut VolumeIndex, marks: &[bool]) -> usize {
        let n = v.slots();
        let mut count = 0;
        for i in 0..n {
            let m = match marks.get(i) {
                Some(&m) => m,
                None => !self.is_empty() && !v.is_deleted(i as u32) && self.matches(&v.path(i as u32)),
            };
            let f = v.flags(i as u32);
            let nf = if m { f | flag::EXCLUDED } else { f & !flag::EXCLUDED };
            if nf != f {
                v.set_flags(i as u32, nf);
            }
            count += m as usize;
        }
        count
    }

    /// Recalcule le drapeau `EXCLUDED` de toutes les entrées d'un volume.
    pub fn apply(&self, v: &mut VolumeIndex) -> usize {
        let marks = self.marks(v);
        self.apply_marks(v, &marks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ex() -> Exclusions {
        Exclusions::new(&[
            Exclusion::guess(r"C:\Windows\WinSxS"),
            Exclusion::guess(r"**\node_modules"),
            Exclusion::guess("**\\.git"),
            Exclusion::guess("*.tmp"),
        ])
    }

    #[test]
    fn guess_kind() {
        assert_eq!(Exclusion::guess("*.tmp").kind, ExclusionKind::Pattern);
        assert_eq!(Exclusion::guess(r"D:\Temp").kind, ExclusionKind::Folder);
    }

    #[test]
    fn matching() {
        let e = ex();
        assert!(e.matches(r"c:\windows\winsxs"));
        assert!(e.matches(r"E:\Dev\app\node_modules"));
        assert!(e.matches(r"E:\Dev\app\.git"));
        assert!(e.matches(r"C:\Users\moi\a.TMP"));
        assert!(!e.matches(r"E:\Dev\app\src"));
        assert!(e.covers(r"E:\Dev\app\node_modules\react\index.js"));
        assert!(e.covers(r"C:\Windows\WinSxS\amd64\x.dll"));
        assert!(!e.covers(r"C:\Windows\System32\x.dll"));
        assert!(e.covers("/home/moi/projet/.git/HEAD"));
    }
}
