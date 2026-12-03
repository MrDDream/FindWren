//! Exécution des recherches : balayage parallèle de l'index, filtres, tri et lignes à afficher.

use std::collections::HashSet;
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
    /// Nombre de références en tête de `refs` déjà dans l'ordre définitif ; les suivantes sont
    /// toutes « après » elles mais pas encore triées (voir [`SearchResult::ensure_sorted`]).
    pub sorted: usize,
    sorter: Option<Arc<Sorter>>,
}

impl SearchResult {
    /// Trie au moins les `upto` premières références (tri complété par paliers, à la demande).
    /// `index` doit être celui de la recherche (même [`Index::layout`]).
    pub fn ensure_sorted(&mut self, index: &Index, upto: usize) {
        let n = self.refs.len();
        let upto = upto.min(n);
        if upto <= self.sorted {
            return;
        }
        let Some(sorter) = self.sorter.clone() else {
            self.sorted = n;
            return;
        };
        // Par paliers croissants : défiler page après page ne retrie pas à chaque page.
        let target = upto.max(self.sorted.saturating_mul(4)).max(FIRST_SORTED).min(n);
        sorter.sort_prefix(index, &mut self.refs[self.sorted..], target - self.sorted);
        self.sorted = target;
    }
}

/// Nombre de résultats triés d'emblée par [`search_top`] : les premiers écrans.
pub const FIRST_SORTED: usize = 2_000;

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
    /// Termes de chemin (`photos\2024`) de la requête principale, évalués dossier par dossier.
    path_terms: Vec<(usize, PathTermMemo)>,
}

/// Mémos d'un terme de chemin : `has` = le chemin de l'entrée contient le motif ; `ends` = le
/// chemin du dossier, suivi d'un séparateur, se termine par la partie du motif avant son dernier
/// séparateur.
struct PathTermMemo {
    has: Memo,
    ends: Memo,
}

impl CTerm {
    /// Évalue un terme `PathSubstring` sans construire le chemin de chaque entrée : le chemin
    /// contient le motif si celui de son dossier le contient déjà, ou si une occurrence se termine
    /// dans son nom (le dernier séparateur du motif tombe alors juste avant le nom). Le chemin d'un
    /// dossier n'est construit qu'une fois, et seulement si un nom commence par la fin du motif.
    fn path_hit(&self, m: &PathTermMemo, v: &VolumeIndex, i: u32) -> bool {
        let mut chain = [NONE; 64];
        let mut n = 0;
        let mut cur = i;
        let mut val = loop {
            if cur == NONE {
                break false;
            }
            match m.has.0[cur as usize].load(Ordering::Relaxed) {
                1 => break true,
                2 => break false,
                _ => {}
            }
            if n == chain.len() {
                // Arborescence très profonde : calcul direct.
                return with_path(v, i, b'\\', |p| self.finder.find(p).is_some());
            }
            chain[n] = cur;
            n += 1;
            cur = v.parent(cur);
        };
        let sep = self.pat.iter().rposition(|&b| b == b'\\').unwrap_or(0);
        let (head, tail) = (&self.pat[..=sep], &self.pat[sep + 1..]);
        for &e in chain[..n].iter().rev() {
            if !val {
                let p = v.parent(e);
                val = if p == NONE {
                    with_path(v, e, b'\\', |b| self.finder.find(b).is_some())
                } else if v.lower_name(e).starts_with(tail) {
                    match m.ends.0[p as usize].load(Ordering::Relaxed) {
                        1 => true,
                        2 => false,
                        _ => {
                            let r = with_path(v, p, b'\\', |b| {
                                if b.last() == Some(&b'\\') {
                                    b.ends_with(head)
                                } else {
                                    b.ends_with(&head[..head.len() - 1])
                                }
                            });
                            m.ends.0[p as usize].store(if r { 1 } else { 2 }, Ordering::Relaxed);
                            r
                        }
                    }
                } else {
                    false
                };
            }
            m.has.0[e as usize].store(if val { 1 } else { 2 }, Ordering::Relaxed);
        }
        val
    }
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
    fn matches_entry(&self, v: &VolumeIndex, i: u32, f: u8, skip_path_terms: bool) -> bool {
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
            if skip_path_terms && t.kind == TermKind::PathSubstring {
                continue;
            }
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
        self.any_of.iter().all(|g| g.iter().any(|alt| alt.matches_entry(v, i, f, false)))
    }

    fn matches(&self, ctx: &VolCtx, i: u32) -> bool {
        let v = ctx.v;
        let f = v.flags(i);
        if f & flag::DELETED != 0 || i == 0 {
            return false;
        }
        let is_dir = f & flag::DIR != 0;
        if !self.matches_entry(v, i, f, true) {
            return false;
        }
        for (k, m) in &ctx.path_terms {
            let t = &self.terms[*k];
            if t.path_hit(m, v, i) == t.negate {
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
    search_top(index, c, opts, cancel, usize::MAX)
}

/// Comme [`search`], mais seules les `first` premières références sont triées : les suivantes le
/// seront à la demande ([`SearchResult::ensure_sorted`]). Trier des millions de résultats prend
/// plus d'une seconde, alors que l'écran n'en montre que quelques dizaines.
pub fn search_top(
    index: &Index,
    c: &Compiled,
    opts: &SearchOptions,
    cancel: &AtomicBool,
    first: usize,
) -> Option<SearchResult> {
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
            path_terms: c
                .terms
                .iter()
                .enumerate()
                .filter(|(_, t)| t.kind == TermKind::PathSubstring)
                .map(|(k, _)| (k, PathTermMemo { has: Memo::new(v.slots()), ends: Memo::new(v.slots()) }))
                .collect(),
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
    let sorter = Arc::new(Sorter::new(index, &refs, opts.sort, opts.desc, c.first_needle.clone()));
    let sorted = first.min(refs.len());
    sorter.sort_prefix(index, &mut refs, sorted);
    Some(SearchResult {
        refs,
        counts,
        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
        generation: index.generation(),
        layout: index.layout(),
        sorted,
        sorter: Some(sorter),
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

/// Clés de tri extraites une fois pour toutes : (clé principale, clé secondaire, 8 premiers octets
/// du nom, référence). Les comparaisons se font presque toujours sur des entiers, sans lire les noms.
type Keyed = (u64, u64, u64, EntryRef);

/// Ordre de tri d'une recherche, conservé avec ses résultats pour compléter le tri à la demande.
#[derive(Debug)]
struct Sorter {
    key: SortKey,
    desc: bool,
    needle: Option<Vec<u8>>,
    /// Tri par chemin : rang de chaque dossier parent dans l'ordre alphabétique des chemins,
    /// par volume puis par numéro d'entrée du dossier.
    dir_rank: Vec<Vec<u32>>,
}

impl Sorter {
    fn new(index: &Index, refs: &[EntryRef], key: SortKey, desc: bool, needle: Option<Vec<u8>>) -> Sorter {
        let mut dir_rank: Vec<Vec<u32>> = Vec::new();
        if key == SortKey::Path {
            // Les résultats partagent peu de dossiers : on classe une fois chaque dossier parent
            // distinct, puis on trie les résultats par (rang du dossier, nom), sans chaîne par résultat.
            let nvol = index.volumes().map(|(id, _)| id as usize + 1).max().unwrap_or(0);
            let marks: Vec<Vec<AtomicBool>> = (0..nvol)
                .map(|id| {
                    let n = index.volume(id as u16).map_or(0, |v| v.slots());
                    (0..n).map(|_| AtomicBool::new(false)).collect()
                })
                .collect();
            refs.par_iter().for_each(|r| {
                if let Some(v) = index.volume(r.vol()) {
                    let p = v.parent(r.idx());
                    if let Some(m) = marks.get(r.vol() as usize).and_then(|m| m.get(p as usize)) {
                        m.store(true, Ordering::Relaxed);
                    }
                }
            });
            let dirs: Vec<(u16, u32)> = marks
                .iter()
                .enumerate()
                .flat_map(|(vol, m)| {
                    m.par_iter()
                        .enumerate()
                        .filter(|(_, x)| x.load(Ordering::Relaxed))
                        .map(|(p, _)| (vol as u16, p as u32))
                        .collect::<Vec<_>>()
                })
                .collect();
            let mut keyed: Vec<(String, (u16, u32))> = dirs
                .into_par_iter()
                .filter_map(|(vol, p)| Some((to_lower_same_len(&index.volume(vol)?.path(p)), (vol, p))))
                .collect();
            keyed.par_sort_unstable();
            dir_rank = marks.iter().map(|m| vec![0u32; m.len()]).collect();
            for (k, (_, (vol, p))) in keyed.into_iter().enumerate() {
                dir_rank[vol as usize][p as usize] = k as u32;
            }
        }
        Sorter { key, desc, needle, dir_rank }
    }

    fn keyed(&self, index: &Index, refs: &[EntryRef]) -> Vec<Keyed> {
        // Entier signé → non signé en conservant l'ordre.
        let ord_i64 = |x: i64| (x as u64) ^ (1 << 63);
        let ext_key = |v: &VolumeIndex, i: u32| {
            prefix8(extension_of(std::str::from_utf8(v.lower_name(i)).unwrap_or("")).as_bytes())
        };
        refs.par_iter()
            .map(|r| {
                let Some(v) = index.volume(r.vol()) else { return (u64::MAX, u64::MAX, u64::MAX, *r) };
                let i = r.idx();
                let lower = v.lower_name(i);
                let (k1, k2) = match self.key {
                    SortKey::Name => (0, 0),
                    SortKey::Size => (v.size(i), 0),
                    SortKey::Mtime => (ord_i64(v.mtime(i)), 0),
                    SortKey::Ctime => (ord_i64(v.ctime(i)), 0),
                    SortKey::Ext => (ext_key(v, i), 0),
                    SortKey::Type => (((v.category(i) as u64) << 56) | (ext_key(v, i) >> 8), 0),
                    SortKey::Attrib => ((v.flags(i) & (flag::DIR | flag::HIDDEN | flag::SYSTEM)) as u64, 0),
                    SortKey::Path => {
                        let rank = self.dir_rank.get(r.vol() as usize).and_then(|d| d.get(v.parent(i) as usize));
                        (rank.copied().unwrap_or(0) as u64, 0)
                    }
                    // Pertinence : nom exact, puis commence par, puis contient ; à égalité, le plus récent.
                    SortKey::Relevance => {
                        let rank = match self.needle.as_deref() {
                            Some(n) if lower == n => 0,
                            Some(n) if lower.starts_with(n) => 1,
                            _ => 2,
                        };
                        (rank, !ord_i64(v.mtime(i)))
                    }
                };
                (k1, k2, prefix8(lower), *r)
            })
            .collect()
    }

    fn cmp(&self, index: &Index, a: &Keyed, b: &Keyed) -> std::cmp::Ordering {
        let o = a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)).then_with(|| {
            match (index.get(a.3), index.get(b.3)) {
                (Some((va, ia)), Some((vb, ib))) => {
                    va.lower_name(ia).cmp(vb.lower_name(ib)).then_with(|| va.name(ia).cmp(vb.name(ib)))
                }
                _ => std::cmp::Ordering::Equal,
            }
            .then(a.3.cmp(&b.3))
        });
        // L'ordre de pertinence ne s'inverse pas.
        if self.desc && self.key != SortKey::Relevance {
            o.reverse()
        } else {
            o
        }
    }

    /// Place dans l'ordre les `k` premiers éléments de `refs` ; les suivants restent en vrac,
    /// mais tous après eux.
    fn sort_prefix(&self, index: &Index, refs: &mut [EntryRef], k: usize) {
        let k = k.min(refs.len());
        if k == 0 {
            return;
        }
        let mut keyed = self.keyed(index, refs);
        let cmp = |a: &Keyed, b: &Keyed| self.cmp(index, a, b);
        if k >= keyed.len() {
            keyed.par_sort_unstable_by(cmp);
            for (dst, (_, _, _, r)) in refs.iter_mut().zip(keyed) {
                *dst = r;
            }
            return;
        }
        // Les k plus petits, en parallèle : chaque tranche garde ses k plus petits dans un tas
        // borné (presque tous les éléments sont écartés en une comparaison) ; le k-ième de
        // l'ensemble sert de pivot. L'ordre étant total (la référence départage), les k premiers
        // sont exactement ceux qui ne le dépassent pas.
        struct Item<'a>(Keyed, &'a Sorter, &'a Index);
        impl PartialEq for Item<'_> {
            fn eq(&self, o: &Self) -> bool {
                self.0 .3 == o.0 .3
            }
        }
        impl Eq for Item<'_> {}
        impl PartialOrd for Item<'_> {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Item<'_> {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                self.1.cmp(self.2, &self.0, &o.0)
            }
        }
        let chunk = keyed.len().div_ceil(rayon::current_num_threads().max(1) * 4).max(4096);
        let mut top: Vec<Keyed> = keyed
            .par_chunks(chunk)
            .flat_map_iter(|c| {
                let mut heap = std::collections::BinaryHeap::with_capacity(k + 1);
                for x in c {
                    if heap.len() < k {
                        heap.push(Item(*x, self, index));
                    } else if let Some(mut max) = heap.peek_mut() {
                        if cmp(x, &max.0) == std::cmp::Ordering::Less {
                            *max = Item(*x, self, index);
                        }
                    }
                }
                heap.into_iter().map(|i| i.0)
            })
            .collect();
        top.par_sort_unstable_by(cmp);
        top.truncate(k);
        let pivot = top[k - 1];
        let rest: Vec<EntryRef> =
            keyed.par_iter().filter(|x| cmp(x, &pivot) == std::cmp::Ordering::Greater).map(|x| x.3).collect();
        debug_assert_eq!(k + rest.len(), refs.len());
        for (dst, r) in refs.iter_mut().zip(top.into_iter().map(|x| x.3).chain(rest)) {
            *dst = r;
        }
    }
}

/// Trie des références selon une clé.
pub fn sort_refs(index: &Index, refs: &mut [EntryRef], key: SortKey, desc: bool, needle: Option<&[u8]>) {
    let sorter = Sorter::new(index, refs, key, desc, needle.map(<[u8]>::to_vec));
    sorter.sort_prefix(index, refs, refs.len());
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

    /// Arborescence pseudo-aléatoire pour comparer les chemins rapides au calcul direct.
    fn random_tree(root: &str, n: usize, seed: u64) -> Index {
        let info = VolumeInfo {
            key: "R".into(),
            kind: VolumeKind::Scan,
            fs: "test".into(),
            usn_journal_id: 0,
            next_usn: 0,
            scanned_at: 0,
        };
        let mut v = VolumeIndex::new(info, root, 0);
        let mut dirs = vec![0u32];
        let mut seed = seed;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        const W: &[&str] = &["Photos", "photo", "2024", "Docs", "a", "ab", "b.txt", "photos 2024", "x"];
        for k in 0..n {
            let r = rnd();
            let parent = dirs[r as usize % dirs.len()];
            let name =
                format!("{}{}", W[(r >> 8) as usize % W.len()], if r % 3 == 0 { String::new() } else { k.to_string() });
            let dir = (r >> 20) % 3 == 0;
            let i = v.push(parent, &name, if dir { flag::DIR } else { 0 }, k as u64, k as i64, 0, 0);
            if dir {
                dirs.push(i);
            }
        }
        let mut idx = Index::new();
        idx.put_volume(v);
        idx
    }

    #[test]
    fn path_terms_match_full_path_evaluation() {
        for root in ["C:", "C:\\", "\\\\nas\\partage"] {
            let idx = random_tree(root, 4000, 0x1234_5678_9abc_def1);
            let (_, v) = idx.volumes().next().unwrap();
            for needle in [
                "photo\\",
                "\\photo",
                "photos\\2024",
                "\\a\\",
                "c:\\photo",
                "\\",
                "docs\\ab",
                "nas\\partage\\x",
                "photo\\a",
                "2024\\b.txt",
                "ab !photo\\",
                "ab !\\photo",
            ] {
                let c = Compiled::new(&parse(needle, Now(0)), &idx);
                let opts = SearchOptions { sort: SortKey::Name, desc: false, include_hidden: true };
                let got: HashSet<EntryRef> =
                    search(&idx, &c, &opts, &AtomicBool::new(false)).unwrap().refs.into_iter().collect();
                // « ab !motif » : nom contenant « ab », chemin ne contenant pas le motif.
                let (name, neg, pat) = match needle.split_once(" !") {
                    Some((n, p)) => (n, true, p),
                    None => ("", false, needle),
                };
                let want: HashSet<EntryRef> = (1..v.slots() as u32)
                    .filter(|&i| memmem::find(v.lower_name(i), name.as_bytes()).is_some())
                    .filter(|&i| with_path(v, i, b'\\', |p| memmem::find(p, pat.as_bytes()).is_some()) != neg)
                    .map(|i| EntryRef::new(0, i))
                    .collect();
                assert_eq!(got, want, "racine {root:?}, motif {needle:?}");
            }
        }
    }

    #[test]
    fn partial_sort_matches_full_sort() {
        let idx = random_tree("C:", 20_000, 0xdead_beef_cafe_f00d);
        for key in [SortKey::Name, SortKey::Path, SortKey::Size, SortKey::Mtime, SortKey::Ext, SortKey::Relevance] {
            for desc in [false, true] {
                let c = Compiled::new(&parse("a", Now(0)), &idx);
                let opts = SearchOptions { sort: key, desc, include_hidden: true };
                let cancel = AtomicBool::new(false);
                let full = search(&idx, &c, &opts, &cancel).unwrap();
                for first in [1, 7, 500] {
                    let mut part = search_top(&idx, &c, &opts, &cancel, first).unwrap();
                    assert_eq!(part.sorted, first);
                    assert_eq!(part.refs[..first], full.refs[..first], "{key:?} {desc} {first}");
                    for upto in [first + 1, 3_000, usize::MAX] {
                        part.ensure_sorted(&idx, upto);
                        let k = upto.min(full.refs.len());
                        assert_eq!(part.refs[..k], full.refs[..k], "{key:?} {desc} {first} → {upto}");
                    }
                }
            }
        }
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
