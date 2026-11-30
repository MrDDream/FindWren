//! Exécution des recherches : balayage parallèle de l'index, filtres, tri et lignes à afficher.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Instant;

use memchr::memmem;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::categories::{big_category_of, extension_of, is_windows_managed, BigCategory, Category};
use crate::index::{flag, to_lower_same_len, EntryRef, Index, VolumeIndex, NONE, SEP};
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
    /// Famille de fichiers (documents, images…), puis extension.
    Type,
    /// Attributs (dossier, caché, système).
    Attrib,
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
    /// Disposition de l'index au moment de la recherche (voir [`Index::layout`]) : si elle a
    /// changé depuis, les références ne sont plus valables et la recherche doit être relancée.
    pub layout: u64,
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
    /// Groupes « OU » : au moins une alternative de chaque groupe doit correspondre.
    any_of: Vec<Vec<Compiled>>,
    attr_on: u8,
    attr_off: u8,
    /// Alternative d'un groupe « OU » : le filtre de type s'y applique entrée par entrée.
    nested: bool,
    /// Expression régulière invalide (signalée à l'interface).
    pub error: Option<String>,
}

struct CTerm {
    kind: TermKind,
    negate: bool,
    /// Motif en minuscules, ou tel que saisi si la casse compte.
    pat: Vec<u8>,
    finder: memmem::Finder<'static>,
    case: bool,
    word: bool,
    regex: Option<regex::bytes::Regex>,
}

/// Le caractère qui précède / suit une occurrence est-il une lettre ou un chiffre ?
fn word_bounded(hay: &[u8], start: usize, end: usize) -> bool {
    let before = std::str::from_utf8(&hay[..start]).ok().and_then(|s| s.chars().next_back());
    let after = std::str::from_utf8(&hay[end..]).ok().and_then(|s| s.chars().next());
    !before.is_some_and(|c| c.is_alphanumeric()) && !after.is_some_and(|c| c.is_alphanumeric())
}

impl CTerm {
    fn of(t: &crate::query::Term, error: &mut Option<String>) -> CTerm {
        let pat = if t.case { t.orig.as_bytes().to_vec() } else { t.needle.as_bytes().to_vec() };
        let regex = match t.kind {
            TermKind::Regex | TermKind::PathRegex => {
                match regex::bytes::RegexBuilder::new(&t.needle).case_insensitive(!t.case).size_limit(1 << 22).build() {
                    Ok(r) => Some(r),
                    Err(e) => {
                        *error = Some(format!("Expression régulière invalide « {} » : {e}", t.needle));
                        None
                    }
                }
            }
            _ => None,
        };
        CTerm {
            kind: t.kind.clone(),
            negate: t.negate,
            finder: memmem::Finder::new(&pat).into_owned(),
            pat,
            case: t.case,
            word: t.word,
            regex,
        }
    }

    /// Recherche du motif dans un texte (mot entier si demandé).
    fn find_in(&self, hay: &[u8]) -> bool {
        if !self.word {
            return self.finder.find(hay).is_some();
        }
        self.finder.find_iter(hay).any(|start| word_bounded(hay, start, start + self.pat.len()))
    }

    fn hit(&self, v: &VolumeIndex, i: u32) -> bool {
        let name = if self.case { v.name(i).as_bytes() } else { v.lower_name(i) };
        match self.kind {
            TermKind::Substring => self.find_in(name),
            TermKind::Glob => {
                if self.case {
                    glob_match(&self.pat, name)
                } else {
                    glob_match(&self.pat, v.lower_name(i))
                }
            }
            TermKind::PathSubstring => with_path(v, i, b'\\', |p| self.finder.find(p).is_some()),
            TermKind::PathGlob => with_path(v, i, b'\\', |p| glob_match(&self.pat, p)),
            TermKind::Regex => self.regex.as_ref().is_some_and(|r| r.is_match(v.name(i).as_bytes())),
            TermKind::PathRegex => self.regex.as_ref().is_some_and(|r| {
                // Chemin en minuscules : l'expression est insensible à la casse sauf `casse:`.
                with_path(v, i, b'\\', |p| r.is_match(p))
            }),
        }
    }
}

impl Compiled {
    pub fn new(q: &Query, index: &Index) -> Self {
        let within = if q.within.is_empty() {
            None
        } else {
            Some(q.within.iter().filter_map(|p| index.resolve_path(p)).collect())
        };
        let mut error = None;
        let terms = q.terms.iter().map(|t| CTerm::of(t, &mut error)).collect();
        let any_of: Vec<Vec<Compiled>> = q
            .any_of
            .iter()
            .map(|g| g.iter().map(|sub| Compiled { nested: true, ..Compiled::new(sub, index) }).collect())
            .collect();
        if error.is_none() {
            error = any_of.iter().flatten().find_map(|c| c.error.clone());
        }
        Compiled {
            terms,
            any_of,
            attr_on: q.attr_on,
            attr_off: q.attr_off,
            nested: false,
            error,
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
        let mut depth = 0;
        let mut cur = i;
        let mut answer = false;
        // Profondeur illimitée ; seuls les 64 premiers maillons sont mémorisés.
        while cur != NONE && depth < 4096 {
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
            if n < chain.len() {
                chain[n] = cur;
                n += 1;
            }
            depth += 1;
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
    /// Drapeaux à ne pas écarter d'office : `attrib:H` demande justement les fichiers cachés.
    fn wanted_flags(&self) -> u8 {
        self.attr_on | self.any_of.iter().flatten().fold(0, |f, c| f | c.wanted_flags())
    }

    /// Critères qui ne portent que sur l'entrée elle-même (utilisés aussi par les alternatives « OU »).
    fn matches_entry(&self, v: &VolumeIndex, i: u32, f: u8) -> bool {
        let is_dir = f & flag::DIR != 0;
        if f & self.attr_on != self.attr_on || f & self.attr_off != 0 {
            return false;
        }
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
            if t.hit(v, i) == t.negate {
                return false;
            }
        }
        if !self.cats.is_empty() && self.nested {
            let c = v.category(i);
            if !self.cats.contains(&c) {
                return false;
            }
        }
        self.any_of.iter().all(|g| g.iter().any(|alt| alt.matches_entry(v, i, f)))
    }

    fn matches(&self, ctx: &VolCtx, i: u32) -> bool {
        let v = ctx.v;
        let f = v.flags(i);
        if f & flag::DELETED != 0 || i == 0 {
            return false;
        }
        let is_dir = f & flag::DIR != 0;
        if !self.matches_entry(v, i, f) {
            return false;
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
            if is_dir || !with_path(v, i, SEP as u8, |p| std::str::from_utf8(p).is_ok_and(|p| paths.contains(p))) {
                return false;
            }
        }
        true
    }
}

thread_local! {
    static PATH_BUF: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(Vec::with_capacity(512));
}

/// Évalue `f` sur le chemin en minuscules de l'entrée, construit dans un tampon par thread.
fn with_path<R>(v: &VolumeIndex, i: u32, sep: u8, f: impl FnOnce(&[u8]) -> R) -> R {
    PATH_BUF.with(|b| {
        let mut b = b.borrow_mut();
        v.write_lower_path(i, sep, &mut b);
        f(&b)
    })
}

/// Lance une recherche. Renvoie `None` si `cancel` passe à vrai pendant l'exécution.
pub fn search(index: &Index, c: &Compiled, opts: &SearchOptions, cancel: &AtomicBool) -> Option<SearchResult> {
    let t0 = Instant::now();
    let mut matches: Vec<(EntryRef, u8)> = Vec::new();
    for (vid, v) in index.volumes() {
        if v.offline {
            continue;
        }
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
            // `attrib:H` / `attrib:S` : les éléments cachés ou système sont justement demandés.
            blocked_mask: if opts.include_hidden {
                flag::EXCLUDED
            } else {
                (flag::EXCLUDED | flag::HIDDEN | flag::SYSTEM) & !c.wanted_flags()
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
    Some(SearchResult {
        refs,
        counts,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        generation: index.generation(),
        layout: index.layout(),
    })
}

/// Les 8 premiers octets, en entier gros-boutiste : même ordre que la comparaison d'octets.
#[inline]
fn prefix8(b: &[u8]) -> u64 {
    let mut a = [0u8; 8];
    let n = b.len().min(8);
    a[..n].copy_from_slice(&b[..n]);
    u64::from_be_bytes(a)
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
    // Tri par clés extraites une fois pour toutes : (clé principale, 8 premiers octets du nom).
    // Les comparaisons se font presque toujours sur des entiers, sans aller lire les noms.
    let by_keys = |refs: &mut [EntryRef], primary: &(dyn Fn(EntryRef, &VolumeIndex, u32) -> u64 + Sync)| {
        let mut keyed: Vec<(u64, u64, EntryRef)> = refs
            .par_iter()
            .map(|r| {
                let (v, i) = get(r);
                (primary(*r, v, i), prefix8(v.lower_name(i)), *r)
            })
            .collect();
        keyed.par_sort_unstable_by(|a, b| {
            a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then_with(|| by_name(&a.2, &b.2)).then(a.2.cmp(&b.2))
        });
        for (k, (_, _, r)) in keyed.into_iter().enumerate() {
            refs[k] = r;
        }
    };
    // Entier signé → non signé en conservant l'ordre.
    let ord_i64 = |x: i64| (x as u64) ^ (1 << 63);
    match key {
        SortKey::Name => by_keys(refs, &|_, _, _| 0),
        SortKey::Size => by_keys(refs, &|_, v, i| v.size(i)),
        SortKey::Mtime => by_keys(refs, &|_, v, i| ord_i64(v.mtime(i))),
        SortKey::Ctime => by_keys(refs, &|_, v, i| ord_i64(v.ctime(i))),
        SortKey::Ext => by_keys(refs, &|_, v, i| {
            prefix8(extension_of(std::str::from_utf8(v.lower_name(i)).unwrap_or("")).as_bytes())
        }),
        SortKey::Type => by_keys(refs, &|_, v, i| {
            let ext = prefix8(extension_of(std::str::from_utf8(v.lower_name(i)).unwrap_or("")).as_bytes());
            ((v.category(i) as u64) << 56) | (ext >> 8)
        }),
        SortKey::Attrib => by_keys(refs, &|_, v, i| (v.flags(i) & (flag::DIR | flag::HIDDEN | flag::SYSTEM)) as u64),
        SortKey::Path => {
            // Les résultats partagent peu de dossiers : on classe une fois chaque dossier parent
            // distinct, puis on trie les résultats par (rang du dossier, nom), sans chaîne par résultat.
            let mut dirs: Vec<(u16, u32)> = refs.iter().map(|r| (r.vol(), get(r).0.parent(r.idx()))).collect();
            dirs.par_sort_unstable();
            dirs.dedup();
            let mut keyed: Vec<(String, (u16, u32))> = dirs
                .into_par_iter()
                .map(|(vol, p)| {
                    let v = index.volume(vol).expect("volume");
                    let path = if p == NONE { String::new() } else { to_lower_same_len(&v.path(p)) };
                    (path, (vol, p))
                })
                .collect();
            keyed.par_sort_unstable();
            let rank: HashMap<(u16, u32), u32> =
                keyed.into_iter().enumerate().map(|(k, (_, d))| (d, k as u32)).collect();
            by_keys(refs, &|r, v, i| rank.get(&(r.vol(), v.parent(i))).copied().unwrap_or(0) as u64);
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
#[derive(Debug, Clone, Serialize, Deserialize)]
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
            ["capture_rapport.png", "rapport mensuel.docx", "rapport_annuel_2026.pdf", "rapports"]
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

    #[test]
    fn sort_by_path_groups_folders() {
        let idx = sample();
        let got: Vec<String> = {
            let c = Compiled::new(&parse("fichier:", Now(0)), &idx);
            let opts = SearchOptions { sort: SortKey::Path, include_hidden: true, ..Default::default() };
            let res = search(&idx, &c, &opts, &AtomicBool::new(false)).unwrap();
            res.refs.iter().map(|r| row(&idx, *r, None).unwrap().path).collect()
        };
        let mut sorted = got.clone();
        sorted.sort_by_key(|p| {
            let (d, n) = p.rsplit_once(SEP).unwrap();
            (d.to_lowercase(), n.to_lowercase())
        });
        assert_eq!(got, sorted);
        assert_eq!(got.len(), 7);
    }

    #[test]
    fn deep_hidden_ancestor_is_detected() {
        let info = VolumeInfo {
            key: "C:".into(),
            kind: VolumeKind::Scan,
            fs: "test".into(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: 0,
        };
        let mut v = VolumeIndex::new(info, "C:", 0);
        let mut cur = v.push(0, "cache", flag::DIR | flag::HIDDEN, 0, 0, 0, 0);
        for k in 0..100 {
            cur = v.push(cur, &format!("n{k}"), flag::DIR, 0, 0, 0, 0);
        }
        v.push(cur, "profond.txt", 0, 1, 0, 0, 0);
        let mut idx = Index::new();
        idx.put_volume(v);
        assert!(names(&idx, "profond", SearchOptions::default()).is_empty());
        let opts = SearchOptions { include_hidden: true, ..Default::default() };
        assert_eq!(names(&idx, "profond", opts), vec!["profond.txt"]);
        assert_eq!(
            names(&idx, r"n98\n99\prof", SearchOptions { include_hidden: true, ..Default::default() }),
            vec!["profond.txt"]
        );
    }

    #[test]
    fn advanced_syntax() {
        let idx = sample();
        let d = SearchOptions::default;
        assert_eq!(names(&idx, "facture | film", d()), vec!["facture.pdf", "film.mkv"]);
        assert_eq!(names(&idx, "<rapport ext:pdf> | ext:mkv", d()), vec!["film.mkv", "rapport_annuel_2026.pdf"]);
        assert_eq!(names(&idx, r"regex:^rapport_\w+_\d{4}", d()), vec!["rapport_annuel_2026.pdf"]);
        assert_eq!(names(&idx, "/^ECRAN/", d()), vec!["ecran.jpg"]);
        assert_eq!(names(&idx, "casse:Rapport", d()), vec!["Rapport mensuel.docx"]);
        assert_eq!(
            names(&idx, "mot:rapport", d()),
            vec!["capture_rapport.png", "Rapport mensuel.docx", "rapport_annuel_2026.pdf"]
        );
        // `attrib:H` demande justement les éléments cachés, même sans l'option « fichiers cachés ».
        assert_eq!(names(&idx, "attrib:H", d()), vec!["AppData"]);
        assert!(!names(&idx, "attrib:!D rapport", d()).contains(&"rapports".to_string()));
        let c = Compiled::new(&parse("regex:(", Now(0)), &idx);
        assert!(c.error.is_some());
    }
}
