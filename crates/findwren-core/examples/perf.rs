//! Mesure des temps de recherche et de lecture des lignes sur un gros index synthétique.
//! `cargo run --release -p findwren-core --example perf -- 5000000`

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use findwren_core::index::{flag, VolumeIndex, VolumeInfo, VolumeKind};
use findwren_core::{parse, row, search, search_top, Compiled, Index, Now, SearchOptions, SortKey, FIRST_SORTED};

const WORDS: &[&str] = &[
    "rapport",
    "facture",
    "photo",
    "vacances",
    "projet",
    "budget",
    "notes",
    "capture",
    "video",
    "musique",
    "archive",
    "sauvegarde",
    "client",
    "devis",
    "contrat",
    "planning",
    "image",
    "document",
    "script",
    "config",
];
const EXTS: &[&str] = &["pdf", "docx", "jpg", "png", "mp4", "txt", "rs", "zip", "xlsx", "log"];

fn synthetic(n: usize) -> Index {
    let info = VolumeInfo {
        key: "C:".into(),
        kind: VolumeKind::Scan,
        fs: "bench".into(),
        usn_journal_id: 0,
        next_usn: 0,
        scanned_at: 0,
    };
    let mut v = VolumeIndex::with_capacity(info, "C:", 0, n);
    let mut dirs = vec![0u32];
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for i in 0..n {
        let r = rnd();
        let parent = dirs[(r as usize) % dirs.len()];
        let w1 = WORDS[(r >> 8) as usize % WORDS.len()];
        let w2 = WORDS[(r >> 16) as usize % WORDS.len()];
        if i % 12 == 0 {
            let d = v.push(parent, &format!("{w1}_{w2}_{i}"), flag::DIR, 0, 0, 0, 0);
            dirs.push(d);
        } else {
            let ext = EXTS[(r >> 24) as usize % EXTS.len()];
            v.push(parent, &format!("{w1} {w2} {i}.{ext}"), 0, r % (64 << 20), (r % 1_800_000_000) as i64, 0, 0);
        }
    }
    let mut idx = Index::new();
    idx.put_volume(v);
    idx
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(5_000_000);
    let t = Instant::now();
    let idx = synthetic(n);
    println!("index de {n} entrées construit en {:?}", t.elapsed());
    let t = Instant::now();
    let bytes: usize = idx.serialize().unwrap().iter().map(|b| b.len()).sum();
    println!("sérialisation ({} Mo) en {:?}", bytes >> 20, t.elapsed());
    let cancel = AtomicBool::new(false);
    for q in ["", "a", "r", "ra", "rap", "rapport", "pdf", "ext:pdf", "photo vac", "taille:>32mo", "C:\\photo"] {
        for sort in [SortKey::Name, SortKey::Relevance, SortKey::Size, SortKey::Mtime, SortKey::Path] {
            let t = Instant::now();
            let compiled = Compiled::new(&parse(q, Now(0)), &idx);
            let opts = SearchOptions { sort, desc: false, include_hidden: true };
            let res = search_top(&idx, &compiled, &opts, &cancel, FIRST_SORTED).unwrap();
            let t_search = t.elapsed();
            if q == "a" || q == "rap" {
                let t = Instant::now();
                let full = search(&idx, &compiled, &opts, &cancel).unwrap();
                assert_eq!(full.refs[..res.sorted], res.refs[..res.sorted], "ordre du tri partiel");
                let mut r2 = res.clone();
                r2.ensure_sorted(&idx, usize::MAX);
                assert_eq!(full.refs, r2.refs, "ordre du tri complété");
                println!("   (tri complet {:?})", t.elapsed());
            }
            let t = Instant::now();
            let rows: Vec<_> =
                res.refs.iter().take(100).filter_map(|e| row(&idx, *e, compiled.highlight.as_deref())).collect();
            println!(
                "{q:>14} {sort:?}: {:>8} résultats, recherche {:>8.1?}, 100 lignes {:>7.1?}",
                res.refs.len(),
                t_search,
                t.elapsed()
            );
            drop(rows);
        }
    }
}
