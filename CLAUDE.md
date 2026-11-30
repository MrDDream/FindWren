# FindWren (dépôt « searchfiles »)

Outil de recherche instantanée de fichiers pour Windows (façon Everything / UltraSearch).
Design de référence : Claude Design « FindWren — recherche de fichiers », page « FindWren — interface ».

## Technos

- **Moteur** `crates/findwren-core` (Rust) : index mémoire compact par volume (struct-of-arrays),
  lecture directe de la MFT NTFS + suivi du journal USN (`backend/ntfs.rs`, Windows uniquement),
  parcours parallèle pour les autres volumes (`backend/walk.rs`), parseur de requêtes (`query.rs`),
  recherche parallèle rayon (`search.rs`), doublons (`dupes.rs`), plein texte Tantivy (`content.rs`),
  orchestration (`engine.rs`).
- **Hôte** `crates/findwren-host` : moteur + onglets de recherche, doublons, contenu (`host.rs`),
  protocole JSON préfixé par la longueur (`proto.rs`), serveur et client sur tube nommé / socket Unix.
- **Service** `crates/findwren-service` : service Windows (compte système) qui fait tourner l'hôte ;
  `console` pour l'exécuter au premier plan.
- **Application** `src-tauri` (Tauri 2, sans droits administrateur) : `backend.rs` relie l'interface au
  service (ou à un hôte local à défaut), commandes IPC (`commands.rs`), opérations sur les fichiers
  protégées (`fileops.rs`), vignettes `thumb://`, zone de notification, raccourci global, lanceur.
- **Interface** `ui/` (Svelte 5 + TypeScript, Vite) : `App.svelte` (fenêtre principale),
  `Launcher.svelte` (Alt+Espace), vues dans `ui/src/lib/views`, jetons de design dans `ui/src/app.css`.

## Ce que Claude doit savoir

- Le développement se fait sous Linux : le backend NTFS n'y est pas compilé ; la CI GitHub Actions
  (`.github/workflows/build.yml`) teste la lecture MFT/USN réelle et produit l'installeur Windows.
- Les versions des paquets npm `@tauri-apps/*` doivent suivre le même mineur que les crates Tauri (voir `Cargo.lock`).
- Commandes : `cargo test -p findwren-core -p findwren-host`, `npm run check`, `npm run build`, `npm run tauri dev`.
- Textes de l'interface en français, unités binaires affichées « Ko / Mo / Go », virgule décimale.

## Règles

- Réponds et commente en français
- Ne commite jamais de secrets : ils vont dans .env
