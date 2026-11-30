# FindWren (dépôt « searchfiles »)

Outil de recherche instantanée de fichiers pour Windows (façon Everything / UltraSearch).
Design de référence : Claude Design « FindWren — recherche de fichiers », page « FindWren — interface ».

## Technos

- **Moteur** `crates/findwren-core` (Rust) : index mémoire compact par volume (struct-of-arrays),
  lecture directe de la MFT NTFS + suivi du journal USN (`backend/ntfs.rs`, Windows uniquement),
  parcours parallèle pour les autres volumes (`backend/walk.rs`), parseur de requêtes (`query.rs`),
  recherche parallèle rayon (`search.rs`), doublons (`dupes.rs`), plein texte Tantivy (`content.rs`),
  orchestration (`engine.rs`).
- **Application** `src-tauri` (Tauri 2) : commandes IPC (`commands.rs`), état partagé (`state.rs`),
  vignettes via le protocole `thumb://`, zone de notification, raccourci global, lanceur.
- **Interface** `ui/` (Svelte 5 + TypeScript, Vite) : `App.svelte` (fenêtre principale),
  `Launcher.svelte` (Alt+Espace), vues dans `ui/src/lib/views`, jetons de design dans `ui/src/app.css`.

## Ce que l'agent de code doit savoir

- Le développement se fait sous Linux : le backend NTFS n'y est pas compilé ; la CI GitHub Actions
  (`.github/workflows/build.yml`) teste la lecture MFT/USN réelle et produit l'installeur Windows.
- Les versions des paquets npm `@tauri-apps/*` doivent suivre le même mineur que les crates Tauri (voir `Cargo.lock`).
- Commandes : `cargo test -p findwren-core`, `npm run check`, `npm run build`, `npm run tauri dev`.
- Textes de l'interface en français, unités binaires affichées « Ko / Mo / Go », virgule décimale.

## Règles

- Réponds et commente en français
- Ne commite jamais de secrets : ils vont dans .env
