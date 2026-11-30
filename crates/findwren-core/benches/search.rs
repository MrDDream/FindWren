//! Banc d'essai : recherche sur un index synthétique de 3 millions d'entrées.

use std::sync::atomic::AtomicBool;

use criterion::{criterion_group, criterion_main, Criterion};
use findwren_core::index::{flag, VolumeIndex, VolumeInfo, VolumeKind};
use findwren_core::{parse, search, Compiled, Index, Now, SearchOptions, SortKey};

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

fn bench(c: &mut Criterion) {
    let idx = synthetic(3_000_000);
    let cancel = AtomicBool::new(false);
    for q in ["rapport", "zzz_introuvable", "vacances ext:jpg", "taille:>32mo"] {
        let compiled = Compiled::new(&parse(q, Now(0)), &idx);
        let opts = SearchOptions { sort: SortKey::Name, desc: false, include_hidden: true };
        c.bench_function(&format!("recherche « {q} »"), |b| {
            b.iter(|| search(&idx, &compiled, &opts, &cancel).unwrap().refs.len())
        });
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default().sample_size(10);
    targets = bench
}
criterion_main!(benches);
