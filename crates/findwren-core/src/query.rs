//! Analyse de la syntaxe de recherche.
//!
//! Syntaxe prise en charge (mots-clés français et anglais) :
//! - `rapport final` : tous les mots doivent apparaître dans le nom (ET) ;
//! - `"rapport final"` : expression exacte ;
//! - `*.iso`, `IMG_20??.jpg` : jokers sur le nom entier ;
//! - `!brouillon` : exclut les noms contenant ce mot ;
//! - `D:\Archives\rapport` : un mot contenant un séparateur porte sur le chemin complet ;
//! - `ext:pdf;docx` : extensions ;
//! - `taille:>500mo`, `taille:1mo..5mo`, `taille:vide`, `taille:grande` : taille (o, ko, mo, go, to) ;
//! - `modif:aujourdhui|hier|semaine|mois|annee`, `modif:>2026-11-01`, `modif:2026-11` : date de modification ;
//! - `cree:` : date de création (mêmes valeurs) ;
//! - `dans:D:\Archives` : sous un dossier précis ;
//! - `chemin:Captures` : un des dossiers parents contient ce texte ;
//! - `type:doc|img|audio|video|media|code|arc|app|dir` : familles de fichiers ;
//! - `dossier:` / `fichier:` : seulement les dossiers / seulement les fichiers ;
//! - `contenu:"texte"` : recherche dans le texte des documents (si l'option est activée) ;
//! - `a | b`, `<a b> | c` : OU (prioritaire sur le ET implicite), groupes entre chevrons ;
//! - `regex:motif` ou `/motif/` : expression régulière sur le nom (sur le chemin si elle contient `\\`) ;
//! - `casse:Rapport` : respecte les majuscules ; `casse:` seul s'applique aux mots suivants ;
//! - `mot:rapport` : mot entier ; `mot:` seul s'applique aux mots suivants ;
//! - `attrib:H` (caché), `attrib:S` (système), `attrib:D` (dossier), `attrib:!H` (non caché).

use chrono::{Datelike, Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};

use crate::categories::Category;
use crate::index::to_lower_same_len;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermKind {
    /// Sous-chaîne du nom.
    Substring,
    /// Motif à jokers appliqué au nom entier.
    Glob,
    /// Sous-chaîne du chemin complet.
    PathSubstring,
    /// Motif à jokers appliqué au chemin complet.
    PathGlob,
    /// Expression régulière sur le nom.
    Regex,
    /// Expression régulière sur le chemin complet.
    PathRegex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Term {
    /// Texte recherché, en minuscules (motif tel quel pour une expression régulière).
    pub needle: String,
    /// Texte tel que saisi (recherche respectant les majuscules).
    pub orig: String,
    pub kind: TermKind,
    pub negate: bool,
    /// Respecter les majuscules.
    pub case: bool,
    /// Mot entier seulement.
    pub word: bool,
}

impl Term {
    pub fn new(needle: &str, kind: TermKind) -> Term {
        Term { needle: needle.to_owned(), orig: needle.to_owned(), kind, negate: false, case: false, word: false }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Any,
    Files,
    Dirs,
}

/// Intervalle `[min, max]` (bornes incluses).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range<T> {
    pub min: T,
    pub max: T,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub terms: Vec<Term>,
    pub exts: Vec<String>,
    pub size: Option<Range<u64>>,
    pub mtime: Option<Range<i64>>,
    pub ctime: Option<Range<i64>>,
    /// Dossiers (chemins) sous lesquels chercher : l'un d'eux suffit.
    pub within: Vec<String>,
    /// Textes que le chemin des dossiers parents doit contenir (tous).
    pub path_contains: Vec<String>,
    pub cats: Vec<Category>,
    pub kind: Kind,
    pub content: Option<String>,
    /// Groupes « OU » : chaque groupe est satisfait si l'une de ses alternatives l'est.
    /// Les alternatives ne portent que sur l'entrée elle-même (mots, extension, taille, dates, type…).
    pub any_of: Vec<Vec<Query>>,
    /// Attributs exigés (`attrib:H`) et interdits (`attrib:!H`), en drapeaux d'index.
    pub attr_on: u8,
    pub attr_off: u8,
}

impl Query {
    pub fn is_empty(&self) -> bool {
        self.terms.is_empty()
            && self.exts.is_empty()
            && self.size.is_none()
            && self.mtime.is_none()
            && self.ctime.is_none()
            && self.within.is_empty()
            && self.path_contains.is_empty()
            && self.cats.is_empty()
            && self.kind == Kind::Any
            && self.content.is_none()
            && self.any_of.is_empty()
            && self.attr_on == 0
            && self.attr_off == 0
    }

    /// Premier mot positif portant sur le nom, utilisé pour le surlignage.
    pub fn highlight_needle(&self) -> Option<&str> {
        self.terms
            .iter()
            .find(|t| !t.negate && t.kind == TermKind::Substring && !t.needle.is_empty())
            .map(|t| t.needle.as_str())
    }
}

/// Retire les accents courants (pour les mots-clés uniquement).
pub fn fold_accents(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' | 'á' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' => 'i',
            'ô' | 'ö' | 'ó' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ç' => 'c',
            'À' | 'Â' | 'Ä' => 'a',
            'É' | 'È' | 'Ê' | 'Ë' => 'e',
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

/// Découpe la requête en jetons, en respectant les guillemets (y compris `cle:"valeur avec espaces"`).
fn tokenize(input: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut had_quote = false;
    for c in input.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                had_quote = true;
            }
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() || had_quote {
                    out.push((std::mem::take(&mut cur), had_quote));
                }
                had_quote = false;
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() || had_quote {
        out.push((cur, had_quote));
    }
    out
}

const KIB: f64 = 1024.0;

/// Analyse une taille du type `500mo`, `1,5 go`, `12k`, `300` (octets).
pub fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim().to_ascii_lowercase().replace(',', ".");
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult = match unit.trim() {
        "" | "o" | "b" | "octet" | "octets" | "bytes" => 1.0,
        "k" | "ko" | "kb" | "kio" | "kib" => KIB,
        "m" | "mo" | "mb" | "mio" | "mib" => KIB * KIB,
        "g" | "go" | "gb" | "gio" | "gib" => KIB * KIB * KIB,
        "t" | "to" | "tb" | "tio" | "tib" => KIB * KIB * KIB * KIB,
        _ => return None,
    };
    Some((n * mult).round() as u64)
}

/// Tailles prédéfinies (filtre « Taille » de l'interface et `taille:<mot>`).
pub fn size_preset(name: &str) -> Option<Range<u64>> {
    const K: u64 = 1024;
    let r = |min, max| Some(Range { min, max });
    match fold_accents(name).as_str() {
        "vide" | "empty" => r(0, 0),
        "minuscule" | "tiny" => r(0, 16 * K),
        "petite" | "petit" | "small" => r(16 * K, K * K),
        "moyenne" | "moyen" | "medium" => r(K * K, 128 * K * K),
        "grande" | "grand" | "large" => r(128 * K * K, K * K * K),
        "enorme" | "huge" => r(K * K * K, 4 * K * K * K),
        "gigantesque" | "gigantic" => r(4 * K * K * K, u64::MAX),
        _ => None,
    }
}

fn parse_size_range(v: &str) -> Option<Range<u64>> {
    let v = v.trim();
    if let Some(p) = size_preset(v) {
        return Some(p);
    }
    if let Some((a, b)) = v.split_once("..") {
        let min = if a.is_empty() { 0 } else { parse_size(a)? };
        let max = if b.is_empty() { u64::MAX } else { parse_size(b)? };
        return Some(Range { min, max });
    }
    if let Some(x) = v.strip_prefix(">=") {
        return Some(Range { min: parse_size(x)?, max: u64::MAX });
    }
    if let Some(x) = v.strip_prefix("<=") {
        return Some(Range { min: 0, max: parse_size(x)? });
    }
    if let Some(x) = v.strip_prefix('>') {
        return Some(Range { min: parse_size(x)?.saturating_add(1), max: u64::MAX });
    }
    if let Some(x) = v.strip_prefix('<') {
        return Some(Range { min: 0, max: parse_size(x)?.saturating_sub(1) });
    }
    if let Some(x) = v.strip_prefix('=') {
        let n = parse_size(x)?;
        return Some(Range { min: n, max: n });
    }
    // Valeur seule : « au moins ».
    Some(Range { min: parse_size(v)?, max: u64::MAX })
}

/// Contexte temporel : instant présent, pour des résultats reproductibles dans les tests.
#[derive(Debug, Clone, Copy)]
pub struct Now(pub i64);

impl Now {
    pub fn current() -> Self {
        Now(chrono::Utc::now().timestamp())
    }

    fn local_date(&self) -> NaiveDate {
        Local.timestamp_opt(self.0, 0).single().unwrap_or_else(Local::now).date_naive()
    }

    /// Minuit (heure locale) il y a `days` jours. Calculé sur le calendrier et non en retranchant
    /// des tranches de 24 h, pour rester exact autour des changements d'heure.
    fn midnight_days_ago(&self, days: u64) -> i64 {
        let d = self.local_date();
        local_ts(d.checked_sub_days(chrono::Days::new(days)).unwrap_or(d))
    }
}

fn local_ts(d: NaiveDate) -> i64 {
    let ndt = d.and_hms_opt(0, 0, 0).expect("minuit valide");
    Local.from_local_datetime(&ndt).earliest().map(|t| t.timestamp()).unwrap_or_else(|| ndt.and_utc().timestamp())
}

/// Plages de dates prédéfinies.
pub fn time_preset(name: &str, now: Now) -> Option<Range<i64>> {
    let today = now.midnight_days_ago(0);
    let ago = |n| now.midnight_days_ago(n);
    let r = |min, max| Some(Range { min, max });
    match fold_accents(name).replace(['-', '_', ' ', '\''], "").as_str() {
        "aujourdhui" | "today" => r(today, i64::MAX),
        "hier" | "yesterday" => r(ago(1), today - 1),
        "semaine" | "7j" | "week" | "lastweek" => r(ago(6), i64::MAX),
        "mois" | "30j" | "month" | "lastmonth" => r(ago(29), i64::MAX),
        "annee" | "an" | "365j" | "year" | "lastyear" => r(ago(364), i64::MAX),
        "cetteannee" | "thisyear" => {
            let y = now.local_date().year();
            r(local_ts(NaiveDate::from_ymd_opt(y, 1, 1)?), i64::MAX)
        }
        _ => None,
    }
}

/// Analyse `2026`, `2026-11`, `2026-11-05` ou `05/11/2026` en plage `[début, fin]`.
fn parse_date_span(s: &str) -> Option<Range<i64>> {
    let s = s.trim();
    let (start, end) = if let Some((d, m, y)) = {
        let p: Vec<&str> = s.split('/').collect();
        (p.len() == 3).then(|| (p[0], p[1], p[2]))
    } {
        let d = NaiveDate::from_ymd_opt(y.parse().ok()?, m.parse().ok()?, d.parse().ok()?)?;
        (d, d.succ_opt()?)
    } else {
        let p: Vec<&str> = s.split('-').collect();
        match p.len() {
            1 => {
                let y: i32 = p[0].parse().ok()?;
                if !(1970..=2200).contains(&y) {
                    return None;
                }
                (NaiveDate::from_ymd_opt(y, 1, 1)?, NaiveDate::from_ymd_opt(y + 1, 1, 1)?)
            }
            2 => {
                let y: i32 = p[0].parse().ok()?;
                let m: u32 = p[1].parse().ok()?;
                let start = NaiveDate::from_ymd_opt(y, m, 1)?;
                let end =
                    if m == 12 { NaiveDate::from_ymd_opt(y + 1, 1, 1)? } else { NaiveDate::from_ymd_opt(y, m + 1, 1)? };
                (start, end)
            }
            3 => {
                let d = NaiveDate::from_ymd_opt(p[0].parse().ok()?, p[1].parse().ok()?, p[2].parse().ok()?)?;
                (d, d.succ_opt()?)
            }
            _ => return None,
        }
    };
    Some(Range { min: local_ts(start), max: local_ts(end) - 1 })
}

fn parse_time_range(v: &str, now: Now) -> Option<Range<i64>> {
    let v = v.trim();
    if let Some(p) = time_preset(v, now) {
        return Some(p);
    }
    if let Some((a, b)) = v.split_once("..") {
        let min = if a.is_empty() { i64::MIN } else { parse_date_span(a)?.min };
        let max = if b.is_empty() { i64::MAX } else { parse_date_span(b)?.max };
        return Some(Range { min, max });
    }
    if let Some(x) = v.strip_prefix(">=") {
        return Some(Range { min: parse_date_span(x)?.min, max: i64::MAX });
    }
    if let Some(x) = v.strip_prefix("<=") {
        return Some(Range { min: i64::MIN, max: parse_date_span(x)?.max });
    }
    if let Some(x) = v.strip_prefix('>') {
        return Some(Range { min: parse_date_span(x)?.max + 1, max: i64::MAX });
    }
    if let Some(x) = v.strip_prefix('<') {
        return Some(Range { min: i64::MIN, max: parse_date_span(x)?.min - 1 });
    }
    parse_date_span(v.trim_start_matches('='))
}

fn has_sep(s: &str) -> bool {
    s.contains('\\') || s.contains('/')
}

/// Modificateurs en cours (`casse:` ou `mot:` seuls s'appliquent aux mots suivants).
#[derive(Debug, Clone, Copy, Default)]
struct Mods {
    case: bool,
    word: bool,
}

fn term_of(text: &str, negate: bool, quoted: bool, mods: Mods) -> Option<Term> {
    if text.is_empty() {
        return None;
    }
    let needle = to_lower_same_len(text);
    let glob = !quoted && (needle.contains('*') || needle.contains('?'));
    let path = has_sep(&needle);
    let fix = |s: String| if path { s.replace('/', "\\") } else { s };
    let kind = match (glob, path) {
        (false, false) => TermKind::Substring,
        (true, false) => TermKind::Glob,
        (false, true) => TermKind::PathSubstring,
        (true, true) => TermKind::PathGlob,
    };
    Some(Term { needle: fix(needle), orig: fix(text.to_owned()), kind, negate, case: mods.case, word: mods.word })
}

fn regex_term(pat: &str, negate: bool, mods: Mods) -> Option<Term> {
    if pat.is_empty() {
        return None;
    }
    // Un séparateur échappé (`\\`) ou `/` : l'expression porte sur le chemin complet.
    let kind = if pat.contains("\\\\") || pat.contains('/') { TermKind::PathRegex } else { TermKind::Regex };
    Some(Term { needle: pat.to_owned(), orig: pat.to_owned(), kind, negate, case: mods.case, word: false })
}

/// Lettres d'attributs → drapeaux d'index.
fn attr_flags(letters: &str) -> u8 {
    use crate::index::flag;
    letters.chars().fold(0, |f, c| match c.to_ascii_uppercase() {
        'H' => f | flag::HIDDEN,
        'S' => f | flag::SYSTEM,
        'D' => f | flag::DIR,
        _ => f,
    })
}

/// Analyse une suite de jetons (sans opérateurs) et l'ajoute à `q`.
fn parse_tokens(tokens: &[(String, bool)], now: Now, q: &mut Query, mods: &mut Mods) {
    for (tok, quoted) in tokens {
        let quoted = *quoted;
        let (negate, body) = match tok.strip_prefix('!') {
            Some(rest) if !rest.is_empty() || quoted => (true, rest.to_owned()),
            _ => (false, tok.clone()),
        };
        // Expression régulière entre barres obliques : `/^img_\d+\.jpg$/`.
        if !quoted && body.len() > 2 && body.starts_with('/') && body.ends_with('/') {
            if let Some(t) = regex_term(&body[1..body.len() - 1], negate, *mods) {
                q.terms.push(t);
            }
            continue;
        }
        // Mot-clé `cle:valeur` ? On ignore les lettres de lecteur (`C:\…`) et les mots inconnus.
        if let Some((k, v)) = body.split_once(':') {
            let key = fold_accents(k);
            let handled = match key.as_str() {
                "ext" | "extension" | "extensions" => {
                    q.exts.extend(
                        v.split([';', ',', '|'])
                            .map(|e| e.trim().trim_start_matches("*.").trim_start_matches('.').to_ascii_lowercase())
                            .filter(|e| !e.is_empty()),
                    );
                    true
                }
                "taille" | "size" => {
                    if let Some(r) = parse_size_range(v) {
                        q.size = Some(r);
                    }
                    true
                }
                "modif" | "modifie" | "dm" | "datemodified" | "date" => {
                    if let Some(r) = parse_time_range(v, now) {
                        q.mtime = Some(r);
                    }
                    true
                }
                "cree" | "creation" | "dc" | "datecreated" => {
                    if let Some(r) = parse_time_range(v, now) {
                        q.ctime = Some(r);
                    }
                    true
                }
                "dans" | "in" | "parent" | "sous" => {
                    if !v.trim().is_empty() {
                        q.within.push(v.trim().to_owned());
                    }
                    true
                }
                "chemin" | "path" => {
                    let n = to_lower_same_len(v.trim()).replace('/', "\\");
                    if !n.is_empty() {
                        q.path_contains.push(n);
                    }
                    true
                }
                "type" | "kind" => {
                    for part in v.split([';', ',', '|']) {
                        for c in Category::parse_keyword(&fold_accents(part.trim())) {
                            if !q.cats.contains(&c) {
                                q.cats.push(c);
                            }
                        }
                    }
                    true
                }
                "dossier" | "dossiers" | "folder" | "folders" if v.is_empty() => {
                    q.kind = Kind::Dirs;
                    true
                }
                "fichier" | "fichiers" | "file" | "files" if v.is_empty() => {
                    q.kind = Kind::Files;
                    true
                }
                "contenu" | "content" | "texte" | "text" => {
                    if !v.trim().is_empty() {
                        q.content = Some(v.trim().to_owned());
                    }
                    true
                }
                "regex" | "re" => {
                    if let Some(t) = regex_term(v, negate, *mods) {
                        q.terms.push(t);
                    }
                    true
                }
                "casse" | "case" | "majuscules" => {
                    if v.is_empty() {
                        mods.case = true;
                    } else if let Some(t) = term_of(v, negate, quoted, Mods { case: true, ..*mods }) {
                        q.terms.push(t);
                    }
                    true
                }
                "mot" | "ww" | "wholeword" | "motentier" => {
                    if v.is_empty() {
                        mods.word = true;
                    } else if let Some(t) = term_of(v, negate, quoted, Mods { word: true, ..*mods }) {
                        q.terms.push(t);
                    }
                    true
                }
                "attrib" | "attr" | "attributs" | "attributes" => {
                    match v.strip_prefix('!') {
                        Some(x) => q.attr_off |= attr_flags(x),
                        None if negate => q.attr_off |= attr_flags(v),
                        None => q.attr_on |= attr_flags(v),
                    }
                    true
                }
                _ => false,
            };
            if handled {
                continue;
            }
        }
        if let Some(t) = term_of(&body, negate, quoted, *mods) {
            q.terms.push(t);
        }
    }
}

/// Élément d'une requête avant l'analyse des opérateurs : un jeton ou un groupe `< … >`.
enum Item {
    Token((String, bool)),
    Group(Vec<(String, bool)>),
    Or,
}

/// Repère les opérateurs `|` (aussi `OU`/`OR` en majuscules) et les groupes `< … >`.
fn items_of(tokens: Vec<(String, bool)>) -> Vec<Item> {
    let mut out = Vec::new();
    let mut group: Option<Vec<(String, bool)>> = None;
    for (tok, quoted) in tokens {
        if !quoted && (tok == "|" || tok == "OU" || tok == "OR") {
            if let Some(g) = group.take() {
                out.push(Item::Group(g));
            }
            out.push(Item::Or);
            continue;
        }
        let mut t = tok.as_str();
        let mut opens = false;
        let mut closes = false;
        // Un nom de fichier ne contient jamais `<` ni `>` : en début ou fin de jeton, ce sont des
        // chevrons de groupe (`taille:<1mo` ne commence pas par `<`).
        if !quoted && group.is_none() && t.starts_with('<') {
            opens = true;
            t = &t[1..];
        }
        if !quoted && (group.is_some() || opens) && t.ends_with('>') {
            closes = true;
            t = &t[..t.len() - 1];
        }
        let piece = (t.to_owned(), quoted);
        if opens {
            group = Some(Vec::new());
        }
        // `a|b` collé, hors mot-clé et hors expression régulière.
        let inline_or = !quoted && t.contains('|') && !t.contains(':') && !(t.starts_with('/') && t.ends_with('/'));
        match (&mut group, inline_or) {
            (Some(g), _) => {
                if !piece.0.is_empty() || quoted {
                    g.push(piece);
                }
            }
            (None, true) => {
                for (k, part) in t.split('|').enumerate() {
                    if k > 0 {
                        out.push(Item::Or);
                    }
                    if !part.is_empty() {
                        out.push(Item::Token((part.to_owned(), false)));
                    }
                }
            }
            (None, false) => out.push(Item::Token(piece)),
        }
        if closes {
            if let Some(g) = group.take() {
                out.push(Item::Group(g));
            }
        }
    }
    if let Some(g) = group {
        out.push(Item::Group(g));
    }
    out
}

/// Analyse une requête saisie par l'utilisateur.
pub fn parse(input: &str, now: Now) -> Query {
    let mut q = Query::default();
    let mut mods = Mods::default();
    let items = items_of(tokenize(input));
    // Le OU lie plus fort que le ET implicite : `a b | c` = a ET (b OU c).
    let mut k = 0;
    while k < items.len() {
        if matches!(items[k], Item::Or) {
            k += 1; // opérateur isolé
            continue;
        }
        let mut alts: Vec<&Item> = vec![&items[k]];
        k += 1;
        while k + 1 < items.len() && matches!(items[k], Item::Or) && !matches!(items[k + 1], Item::Or) {
            alts.push(&items[k + 1]);
            k += 2;
        }
        let tokens_of = |it: &Item| -> Vec<(String, bool)> {
            match it {
                Item::Token(t) => vec![t.clone()],
                Item::Group(g) => g.clone(),
                Item::Or => Vec::new(),
            }
        };
        match alts.len() {
            0 => {}
            1 => parse_tokens(&tokens_of(alts[0]), now, &mut q, &mut mods),
            _ => {
                let group: Vec<Query> = alts
                    .iter()
                    .map(|it| {
                        let mut sub = Query::default();
                        let mut m = mods;
                        parse_tokens(&tokens_of(it), now, &mut sub, &mut m);
                        sub
                    })
                    .filter(|sub| !sub.is_empty())
                    .collect();
                if !group.is_empty() {
                    q.any_of.push(group);
                }
            }
        }
    }
    q
}

/// Filtres choisis dans l'interface (pastilles Type, Taille, Modifié, Dans).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiFilters {
    pub types: Vec<Category>,
    /// Préréglage de taille (`vide`, `petite`, `grande`…).
    pub size: Option<String>,
    /// Préréglage de date (`aujourdhui`, `hier`, `semaine`, `mois`, `cetteannee`).
    pub modified: Option<String>,
    /// Dossier racine de la recherche.
    pub within: Option<String>,
    /// Restreindre aux fichiers ou aux dossiers.
    pub kind: Option<String>,
}

impl UiFilters {
    /// Ajoute les filtres de l'interface à une requête analysée.
    pub fn apply(&self, q: &mut Query, now: Now) {
        for c in &self.types {
            if !q.cats.contains(c) {
                q.cats.push(*c);
            }
        }
        if let Some(r) = self.size.as_deref().and_then(size_preset) {
            q.size = Some(r);
        }
        if let Some(r) = self.modified.as_deref().and_then(|m| time_preset(m, now)) {
            q.mtime = Some(r);
        }
        if let Some(w) = self.within.as_deref().filter(|w| !w.trim().is_empty()) {
            q.within.push(w.trim().to_owned());
        }
        match self.kind.as_deref() {
            Some("files") => q.kind = Kind::Files,
            Some("dirs") => q.kind = Kind::Dirs,
            _ => {}
        }
    }
}

/// Correspondance d'un motif à jokers (`*`, `?`) sur des octets déjà en minuscules.
pub fn glob_match(pat: &[u8], s: &[u8]) -> bool {
    let (mut p, mut i) = (0usize, 0usize);
    let (mut star, mut mark) = (usize::MAX, 0usize);
    while i < s.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == s[i]) {
            if pat[p] == b'?' {
                // `?` avale un caractère UTF-8 complet.
                i += utf8_len(s[i]);
            } else {
                i += 1;
            }
            p += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = p;
            mark = i;
            p += 1;
        } else if star != usize::MAX {
            p = star + 1;
            mark += utf8_len(s[mark]);
            i = mark;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
}

#[inline]
fn utf8_len(b: u8) -> usize {
    match b {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Now = Now(1_796_032_770); // fin novembre 2026

    #[test]
    fn words_and_phrases() {
        let q = parse(r#"rapport "final v2" !brouillon"#, NOW);
        assert_eq!(q.terms.len(), 3);
        assert_eq!(q.terms[0], Term::new("rapport", TermKind::Substring));
        assert_eq!(q.terms[1].needle, "final v2");
        assert!(q.terms[2].negate);
        assert_eq!(q.highlight_needle(), Some("rapport"));
    }

    #[test]
    fn globs_and_paths() {
        let q = parse(r"*.ISO D:\Archives\rap", NOW);
        assert_eq!(q.terms[0].kind, TermKind::Glob);
        assert_eq!(q.terms[0].needle, "*.iso");
        assert_eq!(q.terms[1].kind, TermKind::PathSubstring);
        assert_eq!(q.terms[1].needle, r"d:\archives\rap");
    }

    #[test]
    fn keywords() {
        let q = parse(r#"ext:pdf;.DOCX taille:>500mo dans:"D:\Mes Archives" chemin:Captures type:media dossier:"#, NOW);
        assert_eq!(q.exts, vec!["pdf", "docx"]);
        assert_eq!(q.size, Some(Range { min: 500 * 1024 * 1024 + 1, max: u64::MAX }));
        assert_eq!(q.within, vec![r"D:\Mes Archives"]);
        assert_eq!(q.path_contains, vec!["captures"]);
        assert_eq!(q.cats, vec![Category::Audio, Category::Video]);
        assert_eq!(q.kind, Kind::Dirs);
        assert!(q.terms.is_empty());
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1go"), Some(1 << 30));
        assert_eq!(parse_size("1,5 Mo"), Some(1_572_864));
        assert_eq!(parse_size("12k"), Some(12_288));
        assert_eq!(parse_size("300"), Some(300));
        assert_eq!(parse_size("abc"), None);
        assert_eq!(parse_size_range("1mo..5mo"), Some(Range { min: 1 << 20, max: 5 << 20 }));
        assert_eq!(parse_size_range("vide"), Some(Range { min: 0, max: 0 }));
    }

    #[test]
    fn dates() {
        let today = NOW.midnight_days_ago(0);
        let q = parse("modif:aujourdhui", NOW);
        assert_eq!(q.mtime, Some(Range { min: today, max: i64::MAX }));
        let q = parse("modif:semaine", NOW);
        assert_eq!(q.mtime.unwrap().min, today - 6 * 86_400);
        let r = parse_time_range("2026-11", NOW).unwrap();
        assert_eq!(r.max - r.min + 1, 30 * 86_400);
        let r = parse_time_range(">2026-11-01", NOW).unwrap();
        assert_eq!(r.min, parse_date_span("2026-11-01").unwrap().max + 1);
        assert!(parse_time_range("05/11/2026", NOW).is_some());
    }

    #[test]
    fn unknown_keys_are_terms() {
        let q = parse(r"C:\Users 12:30", NOW);
        assert_eq!(q.terms.len(), 2);
        assert_eq!(q.terms[0].kind, TermKind::PathSubstring);
        assert_eq!(q.terms[1].needle, "12:30");
    }

    #[test]
    fn globbing() {
        assert!(glob_match(b"*.iso", b"ubuntu.iso"));
        assert!(!glob_match(b"*.iso", b"ubuntu.iso.part"));
        assert!(glob_match(b"img_20??.jpg", b"img_2041.jpg"));
        assert!(glob_match("*été*".as_bytes(), "photos été 2026".as_bytes()));
        assert!(glob_match(b"a?c", "aéc".as_bytes()));
        assert!(glob_match(b"*", b""));
    }

    #[test]
    fn ui_filters() {
        let mut q = parse("rapport", NOW);
        UiFilters {
            types: vec![Category::Doc],
            size: Some("grande".into()),
            modified: Some("hier".into()),
            within: Some("C:\\Users".into()),
            kind: None,
        }
        .apply(&mut q, NOW);
        assert_eq!(q.cats, vec![Category::Doc]);
        assert!(q.size.is_some() && q.mtime.is_some());
        assert_eq!(q.within.len(), 1);
    }

    #[test]
    fn or_groups() {
        let q = parse("rapport ext:pdf | ext:docx", NOW);
        assert_eq!(q.terms.len(), 1);
        assert_eq!(q.any_of.len(), 1);
        assert_eq!(q.any_of[0].len(), 2);
        assert_eq!(q.any_of[0][1].exts, vec!["docx"]);
        let q = parse("facture|devis", NOW);
        assert_eq!(q.any_of[0].iter().map(|s| s.terms[0].needle.as_str()).collect::<Vec<_>>(), ["facture", "devis"]);
        let q = parse("<vacances ext:jpg> OU <film ext:mkv>", NOW);
        assert_eq!(q.any_of[0].len(), 2);
        assert_eq!(q.any_of[0][0].terms[0].needle, "vacances");
        assert_eq!(q.any_of[0][1].exts, vec!["mkv"]);
        // `taille:<1mo` n'est pas un groupe.
        let q = parse("taille:<1mo", NOW);
        assert!(q.any_of.is_empty() && q.size.is_some());
    }

    #[test]
    fn modifiers() {
        let q = parse(r"casse:Rapport mot:test regex:^img_\d+ /\.tmp$/ attrib:H attrib:!S", NOW);
        assert!(q.terms[0].case && q.terms[0].orig == "Rapport");
        assert!(q.terms[1].word);
        assert_eq!(q.terms[2].kind, TermKind::Regex);
        assert_eq!(q.terms[2].needle, r"^img_\d+");
        assert_eq!(q.terms[3].kind, TermKind::Regex);
        assert_eq!(q.attr_on, crate::index::flag::HIDDEN);
        assert_eq!(q.attr_off, crate::index::flag::SYSTEM);
        let q = parse(r"regex:Users\\\\moi", NOW);
        assert_eq!(q.terms[0].kind, TermKind::PathRegex);
        // `casse:` seul s'applique aux mots suivants.
        let q = parse("casse: A b", NOW);
        assert!(q.terms.iter().all(|t| t.case));
    }
}
