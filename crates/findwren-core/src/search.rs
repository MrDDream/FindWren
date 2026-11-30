//! Exécution des recherches : balayage parallèle de l'index, filtres, tri et lignes à afficher.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use memchr::memmem;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::categories::{big_category_of, extension_of, is_windows_managed, BigCategory, Category};
use crate::index::{flag, to_lower_same_len, EntryRef, Index, VolumeIndex, NONE};
use crate::query::{glob_match, Kind, Query, Range, TermKind};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortKey {
    #[default]
    Name,
    Path,
    Size,
    Mtime,
    Ctime,
    Ext,
    /// Les noms commençant par la requête d'abord, puis les plus récents.
    Relevance,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchOptions {
    pub sort: SortKey,
    pub desc: bool,
    pub include_hidden: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions { sort: SortKey::Name, desc: false, include_hidden: false }
    }
}

/// Résultat d'une recherche : références triées et compteurs par famille.
#[derive(Debug, Clone, Default)]
pub struct SearchResult {
    pub refs: Vec<EntryRef>,
    /// Nombre de correspondances par [`Category`] avant le filtre « Type ».
    pub counts: [usize; 9],
    pub elapsed_ms: f64,
    pub generation: u64,
}

/// Requête prête à être exécutée sur un index donné.
pub struct Compiled {
    terms: Vec<CTerm>,
    exts: Vec<Vec<u8>>,
    size: Option<Range<u64>>,
    mtime: Option<Range<i64>>,
    ctime: Option<Range<i64>>,
    /// `None` : pas de filtre « dans » ; sinon cibles résolues (éventuellement vide : aucun résultat).
    within: Option<Vec<EntryRef>>,
    path_contains: Vec<memmem::Finder<'static>>,
    cats: Vec<Category>,
    kind: Kind,
    /// Chemins (minuscules) renvoyés par la recherche dans le contenu.
    content_paths: Option<Arc<HashSet<String>>>,
    pub highlight: Option<String>,
    /// Premier mot positif, pour le tri par pertinence.
    first_needle: Option<Vec<u8>>,
}

struct CTerm {
    kind: TermKind,
    negate: bool,
    pat: Vec<u8>,
    finder: memmem::Finder<'static>,
}

impl Compiled {
    pub fn new(q: &Query, index: &Index) -> Self {
        let within = if q.within.is_empty() {
            None
        } else {
            Some(q.within.iter().filter_map(|p| index.resolve_path(p)).collect())
        };
        Compiled {
            terms: q
                .terms
                .iter()
                .map(|t| CTerm {
                    kind: t.kind.clone(),
                    negate: t.negate,
                    pat: t.needle.as_bytes().to_vec(),
                    finder: memmem::Finder::new(t.needle.as_bytes()).into_owned(),
                })
                .collect(),
            exts: q.exts.iter().map(|e| e.as_bytes().to_vec()).collect(),
            size: q.size,
            mtime: q.mtime,
            ctime: q.ctime,
            within,
            path_contains: q.path_contains.iter().map(|p| memmem::Finder::new(p.as_bytes()).into_owned()).collect(),
            cats: q.cats.clone(),
            kind: q.kind,
            content_paths: None,
            highlight: q.highlight_needle().map(str::to_owned),
            first_needle: q
                .terms
                .iter()
                .find(|t| !t.negate && t.kind == TermKind::Substring)
                .map(|t| t.needle.as_bytes().to_vec()),
        }
    }

    /// Restreint aux chemins trouvés par la recherche plein texte.
    pub fn with_content_paths(mut self, paths: Arc<HashSet<String>>) -> Self {
        self.content_paths = Some(paths);
        self
    }
}

/// Mémo par entrée pour les tests portant sur les dossiers parents (0 inconnu, 1 oui, 2 non).
struct Memo(Vec<AtomicU8>);

impl Memo {
    fn new(n: usize) -> Self {
        Memo((0..n).map(|_| AtomicU8::new(0)).collect())
    }

    /// Vrai si `i` ou un de ses ancêtres vérifie `pred`.
    fn any_ancestor(&self, v: &VolumeIndex, i: u32, pred: &dyn Fn(u32) -> bool) -> bool {
        let mut chain: [u32; 64] = [NONE; 64];
        let mut n = 0;
        let mut cur = i;
        let mut answer = false;
        while cur != NONE && n < 64 {
            match self.0[cur as usize].load(Ordering::Relaxed) {
                1 => {
                    answer = true;
                    break;
                }
                2 => break,
                _ => {}
            }
            if pred(cur) {
                self.0[cur as usize].store(1, Ordering::Relaxed);
                answer = true;
                break;
            }
            chain[n] = cur;
            n += 1;
            cur = v.parent(cur);
        }
        let val = if answer { 1 } else { 2 };
        for &c in &chain[..n] {
            self.0[c as usize].store(val, Ordering::Relaxed);
        }
        answer
    }
}

struct VolCtx<'a> {
    v: &'a VolumeIndex,
    targets: Option<Vec<u32>>,
    blocked: Memo,
    blocked_mask: u8,
    path_memos: Vec<Memo>,
}

#[inline]
fn in_range<T: PartialOrd>(r: &Option<Range<T>>, x: T) -> bool {
    match r {
        None => true,
        Some(r) => x >= r.min && x <= r.max,
    }
}

impl Compiled {
    fn matches(&self, ctx: &VolCtx, i: u32) -> bool {
        let v = ctx.v;
        let f = v.flags(i);
        if f & flag::DELETED != 0 || i == 0 {
            return false;
        }
        let is_dir = f & flag::DIR != 0;
        match self.kind {
            Kind::Files if is_dir => return false,
            Kind::Dirs if !is_dir => return false,
            _ => {}
        }
        if self.size.is_some() && (is_dir || !in_range(&self.size, v.size(i))) {
            return false;
        }
        if !in_range(&self.mtime, v.mtime(i)) || !in_range(&self.ctime, v.ctime(i)) {
            return false;
        }
        let name = v.lower_name(i);
        if !self.exts.is_empty() {
            if is_dir {
                return false;
            }
            let ext = extension_of(std::str::from_utf8(name).unwrap_or("")).as_bytes();
            if !self.exts.iter().any(|e| e == ext) {
                return false;
            }
        }
        for t in &self.terms {
            let hit = match t.kind {
                TermKind::Substring => t.finder.find(name).is_some(),
                TermKind::Glob => glob_match(&t.pat, name),
                TermKind::PathSubstring => {
                    let p = v.lower_path(i).replace('/', "\\");
                    t.finder.find(p.as_bytes()).is_some()
                }
                TermKind::PathGlob => {
                    let p = v.lower_path(i).replace('/', "\\");
                    glob_match(&t.pat, p.as_bytes())
                }
            };
            if hit == t.negate {
                return false;
            }
        }
        if let Some(targets) = &ctx.targets {
            let mut ok = false;
            for a in v.ancestors(v.parent(i)) {
                if targets.contains(&a) {
                    ok = true;
                    break;
                }
            }
            if !ok {
                return false;
            }
        }
        for (k, finder) in self.path_contains.iter().enumerate() {
            let memo = &ctx.path_memos[k];
            let p = v.parent(i);
            if p == NONE || !memo.any_ancestor(v, p, &|a| finder.find(v.lower_name(a)).is_some()) {
                return false;
            }
        }
        // Entrées exclues, cachées ou système (elles-mêmes ou un de leurs dossiers parents).
        let blocked = ctx.blocked_mask;
        if f & blocked != 0 {
            return false;
        }
        let p = v.parent(i);
        if p != NONE && ctx.blocked.any_ancestor(v, p, &|a| a != 0 && v.flags(a) & blocked != 0) {
            return false;
        }
        if let Some(paths) = &self.content_paths {
            if is_dir || !paths.contains(&v.lower_path(i)) {
                return false;
            }
        }
        true
    }
}

/// Lance une recherche. Renvoie `None` si `cancel` passe à vrai pendant l'exécution.
pub fn search(index: &Index, c: &Compiled, opts: &SearchOptions, cancel: &AtomicBool) -> Option<SearchResult> {
    let t0 = Instant::now();
    let mut matches: Vec<(EntryRef, u8)> = Vec::new();
    for (vid, v) in index.volumes() {
        let targets = match &c.within {
            None => None,
            Some(t) => {
                let local: Vec<u32> = t.iter().filter(|r| r.vol() == vid).map(|r| r.idx()).collect();
                if local.is_empty() {
                    continue;
                }
                Some(local)
            }
        };
        let ctx = VolCtx {
            v,
            targets,
            blocked: Memo::new(v.slots()),
            blocked_mask: if opts.include_hidden {
                flag::EXCLUDED
            } else {
                flag::EXCLUDED | flag::HIDDEN | flag::SYSTEM
            },
            path_memos: c.path_contains.iter().map(|_| Memo::new(v.slots())).collect(),
        };
        let part: Vec<(EntryRef, u8)> = (0..v.slots() as u32)
            .into_par_iter()
            .with_min_len(16_384)
            .filter_map(|i| {
                if cancel.load(Ordering::Relaxed) {
                    return None;
                }
                c.matches(&ctx, i).then(|| (EntryRef::new(vid, i), v.category(i) as u8))
            })
            .collect();
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        matches.extend(part);
    }

    let mut counts = [0usize; 9];
    for &(_, cat) in &matches {
        counts[cat as usize] += 1;
    }
    let mut refs: Vec<EntryRef> = if c.cats.is_empty() {
        matches.into_iter().map(|(r, _)| r).collect()
    } else {
        matches.into_iter().filter(|(_, cat)| c.cats.iter().any(|x| *x as u8 == *cat)).map(|(r, _)| r).collect()
    };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    sort_refs(index, &mut refs, opts.sort, opts.desc, c.first_needle.as_deref());
    Some(SearchResult { refs, counts, elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0, generation: index.generation() })
}

/// Trie des références selon une clé.
pub fn sort_refs(index: &Index, refs: &mut [EntryRef], key: SortKey, desc: bool, needle: Option<&[u8]>) {
    use std::cmp::Ordering as O;
    let get = |r: &EntryRef| {
        let v = index.volume(r.vol()).expect("volume");
        (v, r.idx())
    };
    let by_name = |a: &EntryRef, b: &EntryRef| -> O {
        let (va, ia) = get(a);
        let (vb, ib) = get(b);
        va.lower_name(ia).cmp(vb.lower_name(ib)).then_with(|| va.name(ia).cmp(vb.name(ib)))
    };
    match key {
        SortKey::Name => refs.par_sort_unstable_by(|a, b| by_name(a, b).then(a.cmp(b))),
        SortKey::Size => refs.par_sort_unstable_by(|a, b| {
            let (va, ia) = get(a);
            let (vb, ib) = get(b);
            va.size(ia).cmp(&vb.size(ib)).then_with(|| by_name(a, b))
        }),
        SortKey::Mtime => refs.par_sort_unstable_by(|a, b| {
            let (va, ia) = get(a);
            let (vb, ib) = get(b);
            va.mtime(ia).cmp(&vb.mtime(ib)).then_with(|| by_name(a, b))
        }),
        SortKey::Ctime => refs.par_sort_unstable_by(|a, b| {
            let (va, ia) = get(a);
            let (vb, ib) = get(b);
            va.ctime(ia).cmp(&vb.ctime(ib)).then_with(|| by_name(a, b))
        }),
        SortKey::Ext => refs.par_sort_unstable_by(|a, b| {
            let (va, ia) = get(a);
            let (vb, ib) = get(b);
            let ea = extension_of(std::str::from_utf8(va.lower_name(ia)).unwrap_or(""));
            let eb = extension_of(std::str::from_utf8(vb.lower_name(ib)).unwrap_or(""));
            ea.cmp(eb).then_with(|| by_name(a, b))
        }),
        SortKey::Path => {
            let mut keyed: Vec<(String, EntryRef)> = refs
                .par_iter()
                .map(|r| {
                    let (v, i) = get(r);
                    (to_lower_same_len(&v.dir_path(i)), *r)
                })
                .collect();
            keyed.par_sort_unstable_by(|(pa, a), (pb, b)| pa.cmp(pb).then_with(|| by_name(a, b)));
            for (k, (_, r)) in keyed.into_iter().enumerate() {
                refs[k] = r;
            }
        }
        SortKey::Relevance => {
            // Pertinence : nom exact, puis commence par, puis contient ; à égalité, le plus récent.
            refs.par_sort_unstable_by(|a, b| {
                let (va, ia) = get(a);
                let (vb, ib) = get(b);
                let rank = |v: &VolumeIndex, i: u32| -> u8 {
                    match needle {
                        Some(n) if v.lower_name(i) == n => 0,
                        Some(n) if v.lower_name(i).starts_with(n) => 1,
                        Some(_) => 2,
                        None => 2,
                    }
                };
                rank(va, ia)
                    .cmp(&rank(vb, ib))
                    .then_with(|| vb.mtime(ib).cmp(&va.mtime(ia)))
                    .then_with(|| by_name(a, b))
            });
            // L'ordre de pertinence ne s'inverse pas.
            return;
        }
    }
    if desc {
        refs.reverse();
    }
}

/// Ligne envoyée à l'interface.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    pub id: u64,
    pub name: String,
    /// Dossier parent.
    pub dir: String,
    pub path: String,
    pub size: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub is_dir: bool,
    pub hidden: bool,
    pub system: bool,
    pub ext: String,
    pub cat: Category,
    pub big: BigCategory,
    /// Fichier géré par Windows (pagefile.sys…) : pas de corbeille.
    pub managed: bool,
    /// Plage surlignée dans le nom, en unités UTF-16 (indices JavaScript).
    pub hl: Option<(u32, u32)>,
    /// Lettre ou racine du volume.
    pub volume: String,
}

pub fn row(index: &Index, r: EntryRef, highlight: Option<&str>) -> Option<Row> {
    let (v, i) = index.get(r)?;
    let name = v.name(i).to_owned();
    let lower = std::str::from_utf8(v.lower_name(i)).unwrap_or("");
    let hl = highlight.and_then(|n| {
        let start = memmem::find(lower.as_bytes(), n.as_bytes())?;
        let a = name.get(..start)?.encode_utf16().count() as u32;
        let b = a + name.get(start..start + n.len())?.encode_utf16().count() as u32;
        Some((a, b))
    });
    let f = v.flags(i);
    let is_dir = f & flag::DIR != 0;
    Some(Row {
        id: r.0,
        dir: v.dir_path(i),
        path: v.path(i),
        size: v.size(i),
        mtime: v.mtime(i),
        ctime: v.ctime(i),
        is_dir,
        hidden: f & flag::HIDDEN != 0,
        system: f & flag::SYSTEM != 0,
        ext: if is_dir { String::new() } else { extension_of(lower).to_owned() },
        cat: v.category(i),
        big: big_category_of(lower),
        managed: is_windows_managed(lower),
        hl,
        volume: v.name(0).to_owned(),
        name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{VolumeInfo, VolumeKind, SEP};
    use crate::query::{parse, Now};

    fn sample() -> Index {
        let info = VolumeInfo {
            key: "C:".into(),
            kind: VolumeKind::Scan,
            fs: "test".into(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: 0,
        };
        let mut v = VolumeIndex::new(info, "C:", 0);
        let users = v.push(0, "Users", flag::DIR, 0, 0, 0, 0);
        let docs = v.push(users, "Documents", flag::DIR, 0, 0, 0, 0);
        let caps = v.push(users, "Captures", flag::DIR, 0, 0, 0, 0);
        let appdata = v.push(users, "AppData", flag::DIR | flag::HIDDEN, 0, 0, 0, 0);
        v.push(docs, "rapport_annuel_2026.pdf", 0, 2_516_582, 300, 100, 0);
        v.push(docs, "Rapport mensuel.docx", 0, 497_664, 200, 100, 0);
        v.push(docs, "facture.pdf", 0, 217_088, 100, 100, 0);
        v.push(caps, "capture_rapport.png", 0, 862_208, 400, 100, 0);
        v.push(caps, "ecran.jpg", 0, 1_000, 50, 50, 0);
        v.push(appdata, "rapport-cache.tmp", 0, 10, 10, 10, 0);
        v.push(users, "rapports", flag::DIR, 0, 500, 10, 0);
        v.push(0, "film.mkv", 0, 9_019_431_321, 1, 1, 0);
        let mut idx = Index::new();
        idx.put_volume(v);
        idx
    }

    fn names(idx: &Index, q: &str, opts: SearchOptions) -> Vec<String> {
        let c = Compiled::new(&parse(q, Now(0)), idx);
        let res = search(idx, &c, &opts, &AtomicBool::new(false)).unwrap();
        res.refs.iter().map(|r| row(idx, *r, None).unwrap().name).collect()
    }

    #[test]
    fn substring_case_insensitive_sorted_by_name() {
        let idx = sample();
        let got = names(&idx, "RAPPORT", SearchOptions::default());
        assert_eq!(
            got,
            vec!["capture_rapport.png", "rapport mensuel.docx", "rapport_annuel_2026.pdf", "rapports"]
                .iter()
                .map(|s| {
                    // Le nom d'origine garde sa casse.
                    if *s == "rapport mensuel.docx" {
                        "Rapport mensuel.docx".to_string()
                    } else {
                        s.to_string()
                    }
                })
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn hidden_ancestors_are_skipped_unless_asked() {
        let idx = sample();
        assert!(!names(&idx, "cache", SearchOptions::default()).contains(&"rapport-cache.tmp".to_string()));
        let opts = SearchOptions { include_hidden: true, ..Default::default() };
        assert!(names(&idx, "cache", opts).contains(&"rapport-cache.tmp".to_string()));
    }

    #[test]
    fn filters() {
        let idx = sample();
        assert_eq!(names(&idx, "ext:pdf", SearchOptions::default()), vec!["facture.pdf", "rapport_annuel_2026.pdf"]);
        assert_eq!(names(&idx, "taille:>1go", SearchOptions::default()), vec!["film.mkv"]);
        assert_eq!(
            names(&idx, "chemin:captures ext:png;jpg", SearchOptions::default()),
            vec!["capture_rapport.png", "ecran.jpg"]
        );
        assert_eq!(names(&idx, r"dans:C:\Users\Documents !rapport", SearchOptions::default()), vec!["facture.pdf"]);
        assert_eq!(names(&idx, "rapport dossier:", SearchOptions::default()), vec!["rapports"]);
        assert_eq!(names(&idx, "*.jpg", SearchOptions::default()), vec!["ecran.jpg"]);
        assert!(names(&idx, r"dans:C:\Absent", SearchOptions::default()).is_empty());
        let p = format!("users{SEP}captures{SEP}ecr").replace('/', "\\");
        assert_eq!(names(&idx, &p, SearchOptions::default()), vec!["ecran.jpg"]);
    }

    #[test]
    fn sorting_and_counts() {
        let idx = sample();
        let opts = SearchOptions { sort: SortKey::Size, desc: true, ..Default::default() };
        let got = names(&idx, "rapport fichier:", opts);
        assert_eq!(got[0], "rapport_annuel_2026.pdf");
        let c = Compiled::new(&parse("rapport type:doc", Now(0)), &idx);
        let res = search(&idx, &c, &SearchOptions::default(), &AtomicBool::new(false)).unwrap();
        assert_eq!(res.refs.len(), 2);
        assert_eq!(res.counts[Category::Doc as usize], 2);
        assert_eq!(res.counts[Category::Img as usize], 1);
        assert_eq!(res.counts[Category::Dir as usize], 1);
        let rel = names(&idx, "rapport", SearchOptions { sort: SortKey::Relevance, ..Default::default() });
        assert_eq!(rel[0], "rapports");
    }

    #[test]
    fn highlight_in_utf16() {
        let idx = sample();
        let c = Compiled::new(&parse("annuel", Now(0)), &idx);
        let res = search(&idx, &c, &SearchOptions::default(), &AtomicBool::new(false)).unwrap();
        let r = row(&idx, res.refs[0], c.highlight.as_deref()).unwrap();
        assert_eq!(r.hl, Some((8, 14)));
        assert_eq!(r.cat, Category::Doc);
    }

    #[test]
    fn cancellation() {
        let idx = sample();
        let c = Compiled::new(&parse("rapport", Now(0)), &idx);
        assert!(search(&idx, &c, &SearchOptions::default(), &AtomicBool::new(true)).is_none());
    }
}
