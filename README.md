# FindWren

Recherche instantanée de fichiers pour Windows, dans l'esprit d'Everything et d'UltraSearch.

FindWren lit directement la table **MFT** des volumes NTFS pour construire son index en quelques
secondes, puis le tient à jour en temps réel grâce au **journal USN**. Les clés USB (exFAT, FAT32)
et les partages réseau sont analysés à intervalle régulier.

## Fonctions

- **Recherche** instantanée pendant la frappe, à onglets, avec filtres (type, taille, date, dossier),
  tri par colonne, vue liste ou grille et volet de détails.
- **Captures d'écran** : galerie groupée par jour, vignettes réglables, copie de l'image.
- **Gros fichiers** : répartition par famille (archives, disques virtuels, fichiers système, jeux…).
- **Doublons** : comparaison par empreinte du contenu (BLAKE3) ou par nom et taille, sélection automatique.
- **Lanceur rapide** `Alt + Espace` depuis n'importe quelle application.
- **Recherche dans le contenu** des documents (PDF, Word, OpenDocument, Markdown, texte), en option.
- Thème clair, sombre ou selon Windows, 5 couleurs d'accent, densité compacte.

## Syntaxe de recherche

| Exemple | Effet |
|---|---|
| `rapport final` | les deux mots dans le nom |
| `"rapport final"` | expression exacte |
| `*.iso`, `IMG_20??.jpg` | jokers sur le nom entier |
| `!brouillon` | exclut ce mot |
| `ext:pdf;docx` | extensions |
| `taille:>500mo`, `taille:1mo..5mo`, `taille:vide` | taille (o, ko, mo, go, to) |
| `modif:aujourdhui`, `modif:semaine`, `modif:2026-11`, `modif:>2026-01-01` | date de modification |
| `dans:D:\Archives` | sous un dossier |
| `chemin:Captures` | un dossier parent contient ce texte |
| `type:doc`, `type:media`, `dossier:`, `fichier:` | familles de fichiers |
| `contenu:"budget prévisionnel"` | dans le texte des documents |

## Architecture

```
crates/findwren-core/   moteur (Rust) : index, MFT/USN, requêtes, doublons, contenu — testable sous Linux
src-tauri/              application Tauri 2 : fenêtres, zone de notification, raccourci global, commandes
ui/                     interface Svelte 5 + TypeScript (fenêtre principale et lanceur)
```

L'application demande les droits administrateur (nécessaires pour lire la MFT et le journal USN).
Sans eux, elle se rabat sur une analyse classique des dossiers.

## Développement

Prérequis : Rust stable, Node.js 22, et sous Linux les dépendances de Tauri
(`build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev`).

```sh
npm install
npm run tauri dev                 # application en développement
cargo test -p findwren-core       # tests du moteur
cargo bench -p findwren-core      # banc d'essai : recherche sur 3 millions d'entrées
npm run check                     # vérification des types de l'interface
```

L'installeur Windows (`.exe` NSIS et `.msi`) est produit par GitHub Actions à chaque push ;
pousser une étiquette `v*` publie une version.
