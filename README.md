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
| `facture \| devis`, `<vacances ext:jpg> \| ext:mkv` | OU (prioritaire sur le ET), groupes entre chevrons |
| `regex:^IMG_\d+`, `/\.tmp$/` | expression régulière sur le nom (sur le chemin si elle contient `\\`) |
| `casse:Rapport`, `mot:test` | respecter les majuscules, mot entier (seuls : s'appliquent aux mots suivants) |
| `attrib:H`, `attrib:!S` | attributs : H caché, S système, D dossier |

## Architecture

```
crates/findwren-core/     moteur (Rust) : index, MFT/USN, requêtes, doublons, contenu — testable sous Linux
crates/findwren-host/     hôte du moteur (onglets, doublons, contenu) et protocole client/serveur
crates/findwren-service/  service Windows qui fait tourner l'hôte avec les droits du système
src-tauri/                application Tauri 2 : fenêtres, zone de notification, raccourci global, commandes
ui/                       interface Svelte 5 + TypeScript (fenêtre principale et lanceur)
```

### Service Windows

La lecture de la MFT et du journal USN demande les droits administrateur. Comme Everything,
FindWren confie l'indexation à un **service Windows** (`FindWren`, compte système, démarrage
automatique différé) installé par l'installeur. L'interface, elle, tourne avec les droits de
l'utilisateur : pas d'invite UAC au lancement, fichiers ouverts avec vos droits, glisser-déposer
vers l'Explorateur possible.

- L'interface parle au service par le tube nommé `\\.\pipe\findwren-moteur`, ouvert en lecture/écriture
  aux seuls utilisateurs connectés à la session (et aux administrateurs).
- Le service n'ouvre ni n'exécute jamais de fichier pour le compte de l'interface ; il renvoie des
  résultats de recherche et met son index à jour.
- Comme pour Everything, l'index couvre tout le volume : sur un PC partagé, chaque utilisateur
  connecté peut voir les **noms** des fichiers des autres (pas leur contenu).
- Données du service : `%ProgramData%\FindWren` (index, paramètres du moteur, journal `service.log`).
- **Partages réseau** : le compte système n'a ni vos identifiants réseau ni vos lecteurs mappés.
  « Paramètres › Indexation › Emplacement réseau » demande un nom d'affichage, le chemin
  `\\serveur\partage` (ou `\\serveur` seul pour indexer tous ses dossiers partagés) et, si le
  NAS en exige un, un identifiant et un mot de passe. Le service vérifie l'accès, puis garde le mot
  de passe chiffré par DPAPI (déchiffrable par le seul compte système) dans
  `%ProgramData%\FindWren\identifiants.json`. Un lecteur mappé (`Z:`) choisi dans « Ajouter un
  emplacement » est converti en chemin `\\serveur\partage`. L'intervalle entre deux analyses se
  règle pour chaque emplacement (5 min à 24 h, ou au démarrage seulement).
- Sans service (développement, Linux), le moteur tourne dans l'application ; sans droits
  administrateur, les volumes sont alors analysés de façon classique.

## Développement

Prérequis : Rust stable, Node.js 22, et sous Linux les dépendances de Tauri
(`build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev`).

```sh
npm install
npm run tauri dev                 # application en développement
cargo test -p findwren-core -p findwren-host   # tests du moteur et du protocole
cargo run -p findwren-service -- console      # hôte au premier plan (FINDWREN_MODE=service pour s'y relier)
cargo bench -p findwren-core      # banc d'essai : recherche sur 3 millions d'entrées
npm run check                     # vérification des types de l'interface
```

L'installeur Windows (`.exe` NSIS, service compris) est produit par GitHub Actions à chaque push ;
pousser une étiquette `v*` publie une version.
