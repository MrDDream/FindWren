//! Paramètres de l'utilisateur, enregistrés en JSON.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::exclusions::Exclusion;
use crate::query::UiFilters;
use crate::volumes::{list_drives, DriveKind};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VolumeConfig {
    /// `C:`, `\\NAS\docker`, `/home/moi`…
    pub key: String,
    pub label: String,
    pub enabled: bool,
    /// `fixed`, `removable`, `network`.
    pub kind: DriveKind,
    /// Système de fichiers vu à la découverte.
    pub fs: String,
    /// Intervalle de réanalyse (minutes) pour les volumes sans journal USN ; 0 = jamais.
    pub rescan_minutes: u32,
}

impl Default for VolumeConfig {
    fn default() -> Self {
        VolumeConfig {
            key: String::new(),
            label: String::new(),
            enabled: true,
            kind: DriveKind::Fixed,
            fs: String::new(),
            rescan_minutes: 15,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Options {
    pub start_with_windows: bool,
    pub include_hidden: bool,
    pub index_content: bool,
    pub compute_hashes: bool,
    /// Fermer la fenêtre la range dans la zone de notification.
    pub close_to_tray: bool,
    /// Indexer d'office les disques branchés après coup (clés USB, disques externes).
    pub index_new_drives: bool,
    /// Autoriser corbeille, déplacement et renommage dans les dossiers de Windows et des programmes.
    pub allow_system_changes: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            start_with_windows: true,
            include_hidden: false,
            index_content: false,
            compute_hashes: true,
            close_to_tray: true,
            index_new_drives: true,
            allow_system_changes: false,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Shortcut {
    pub action: String,
    pub label: String,
    /// Combinaison au format Tauri : `Alt+Space`, `CmdOrCtrl+T`…
    pub keys: String,
    pub global: bool,
}

pub fn default_shortcuts() -> Vec<Shortcut> {
    let s = |action: &str, label: &str, keys: &str, global: bool| Shortcut {
        action: action.into(),
        label: label.into(),
        keys: keys.into(),
        global,
    };
    vec![
        s("launcher", "Ouvrir la recherche rapide", "Alt+Space", true),
        s("newTab", "Nouvel onglet", "Ctrl+T", false),
        s("closeTab", "Fermer l'onglet", "Ctrl+W", false),
        s("focusSearch", "Aller au champ de recherche", "Ctrl+F", false),
        s("reveal", "Ouvrir l'emplacement du fichier", "Ctrl+Enter", false),
        s("copyPath", "Copier le chemin complet", "Ctrl+Shift+C", false),
        s("toggleDetails", "Afficher ou masquer les détails", "Ctrl+D", false),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Appearance {
    /// `light`, `dark` ou `system`.
    pub theme: String,
    /// Indice de la couleur d'accent (0 Bleu, 1 Sarcelle, 2 Vert, 3 Orange, 4 Violet).
    pub accent: u8,
    /// `comfy` ou `compact`.
    pub density: String,
}

impl Default for Appearance {
    fn default() -> Self {
        Appearance { theme: "light".into(), accent: 0, density: "comfy".into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SavedSearch {
    pub id: String,
    pub label: String,
    pub query: String,
    /// Vue dédiée : `search`, `captures`, `big`, `dupes`.
    pub view: String,
    /// Filtres enregistrés avec la requête (dossier cible « Dans », type, taille, date).
    pub filters: UiFilters,
}

impl Default for SavedSearch {
    fn default() -> Self {
        SavedSearch {
            id: String::new(),
            label: String::new(),
            query: String::new(),
            view: "search".into(),
            filters: UiFilters::default(),
        }
    }
}

pub fn default_saved() -> Vec<SavedSearch> {
    vec![
        SavedSearch {
            id: "captures".into(),
            label: "Captures d'écran".into(),
            query: "chemin:Captures ext:png;jpg;jpeg;webp;gif;bmp".into(),
            view: "captures".into(),
            ..Default::default()
        },
        SavedSearch {
            id: "gros".into(),
            label: "Gros fichiers (> 1 Go)".into(),
            query: "taille:>1go".into(),
            view: "big".into(),
            ..Default::default()
        },
        SavedSearch {
            id: "doublons".into(),
            label: "Doublons probables".into(),
            query: String::new(),
            view: "dupes".into(),
            ..Default::default()
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecentQuery {
    pub query: String,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RecentFile {
    pub path: String,
    pub at: i64,
}

/// Partie des paramètres qui concerne le moteur d'indexation. En mode service, c'est le service
/// qui la conserve (`%ProgramData%\FindWren\moteur.json`) ; le reste appartient à l'interface.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct EngineSettings {
    pub volumes: Vec<VolumeConfig>,
    pub exclusions: Vec<Exclusion>,
    pub include_hidden: bool,
    pub index_content: bool,
    pub compute_hashes: bool,
    pub index_new_drives: bool,
}

impl Default for EngineSettings {
    fn default() -> Self {
        Settings::default().engine_part()
    }
}

impl EngineSettings {
    /// Paramètres complets équivalents (valeurs par défaut pour la partie interface), pour le moteur.
    pub fn to_settings(&self) -> Settings {
        let mut s = Settings::default();
        s.set_engine_part(self.clone());
        s
    }

    /// Ajoute les lecteurs découverts qui ne sont pas encore configurés ; renvoie leurs clés.
    pub fn discover_volumes(&mut self) -> Vec<String> {
        let mut s = self.to_settings();
        let added = s.discover_volumes();
        *self = s.engine_part();
        added
    }

    pub fn load(path: &Path) -> Option<EngineSettings> {
        let b = std::fs::read(path).ok()?;
        match serde_json::from_slice::<EngineSettings>(&b) {
            Ok(mut s) => {
                s.discover_volumes();
                Some(s)
            }
            Err(e) => {
                log::warn!("paramètres du moteur illisibles ({e})");
                None
            }
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::util::write_atomic(path, &serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)
    }
}

/// Version du format des paramètres (migrations dans [`Settings::load`]).
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// Absent des anciens fichiers : vaut alors 0, ce qui déclenche les migrations.
    #[serde(default)]
    pub version: u32,
    pub volumes: Vec<VolumeConfig>,
    pub options: Options,
    pub exclusions: Vec<Exclusion>,
    pub shortcuts: Vec<Shortcut>,
    pub appearance: Appearance,
    pub saved: Vec<SavedSearch>,
    /// Onglets ouverts (état opaque géré par l'interface).
    pub tabs: serde_json::Value,
    /// Préférences d'affichage propres à l'interface (colonnes…), opaques pour le moteur.
    pub ui: serde_json::Value,
    pub recent_queries: Vec<RecentQuery>,
    pub recent_files: Vec<RecentFile>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SETTINGS_VERSION,
            volumes: Vec::new(),
            options: Options::default(),
            exclusions: vec![
                Exclusion::guess(r"C:\Windows\WinSxS"),
                Exclusion::guess(r"**\$Recycle.Bin"),
                Exclusion::guess(r"**\node_modules"),
                Exclusion::guess(r"**\.git"),
                Exclusion::guess("*.tmp"),
            ],
            shortcuts: default_shortcuts(),
            appearance: Appearance::default(),
            saved: default_saved(),
            tabs: serde_json::Value::Null,
            ui: serde_json::Value::Null,
            recent_queries: Vec::new(),
            recent_files: Vec::new(),
        }
    }
}

const MAX_RECENT: usize = 30;

impl Settings {
    /// Ajoute les lecteurs découverts qui ne sont pas encore configurés ; renvoie leurs clés.
    pub fn discover_volumes(&mut self) -> Vec<String> {
        let mut added = Vec::new();
        let first_run = self.volumes.is_empty();
        // Hors Windows (développement), le dossier personnel n'est proposé qu'au premier lancement.
        if cfg!(not(windows)) && !first_run {
            return added;
        }
        for d in list_drives() {
            if self.volumes.iter().any(|v| v.key.eq_ignore_ascii_case(&d.key)) {
                continue;
            }
            let label = if d.label.is_empty() {
                match d.kind {
                    DriveKind::Removable => format!("Amovible ({})", d.key),
                    DriveKind::Network => format!("Réseau ({})", d.key),
                    _ => format!("Disque local ({})", d.key),
                }
            } else if cfg!(windows) {
                format!("{} ({})", d.label, d.key)
            } else {
                d.label.clone()
            };
            // Au premier lancement, seuls les disques fixes sont indexés d'office ; ensuite, les disques
            // branchés après coup le sont aussi si l'option est active. Les lecteurs réseau, sur demande.
            let enabled = match d.kind {
                DriveKind::Fixed => true,
                DriveKind::Removable => !first_run && self.options.index_new_drives,
                _ => false,
            };
            added.push(d.key.clone());
            self.volumes.push(VolumeConfig { key: d.key, label, enabled, kind: d.kind, fs: d.fs, rescan_minutes: 15 });
        }
        added
    }

    pub fn engine_part(&self) -> EngineSettings {
        EngineSettings {
            volumes: self.volumes.clone(),
            exclusions: self.exclusions.clone(),
            include_hidden: self.options.include_hidden,
            index_content: self.options.index_content,
            compute_hashes: self.options.compute_hashes,
            index_new_drives: self.options.index_new_drives,
        }
    }

    pub fn set_engine_part(&mut self, e: EngineSettings) {
        self.volumes = e.volumes;
        self.exclusions = e.exclusions;
        self.options.include_hidden = e.include_hidden;
        self.options.index_content = e.index_content;
        self.options.compute_hashes = e.compute_hashes;
        self.options.index_new_drives = e.index_new_drives;
    }

    /// Met à niveau des paramètres enregistrés par une version précédente.
    fn migrate(&mut self) {
        if self.version < 2 {
            // La corbeille existe sur chaque disque, pas seulement sur C:.
            for e in &mut self.exclusions {
                if e.value.eq_ignore_ascii_case(r"C:\$Recycle.Bin") {
                    *e = Exclusion::guess(r"**\$Recycle.Bin");
                }
            }
        }
        self.version = SETTINGS_VERSION;
    }

    pub fn push_recent_query(&mut self, q: &str, at: i64) {
        let q = q.trim();
        if q.is_empty() {
            return;
        }
        self.recent_queries.retain(|r| r.query != q);
        self.recent_queries.insert(0, RecentQuery { query: q.to_owned(), at });
        self.recent_queries.truncate(MAX_RECENT);
    }

    pub fn push_recent_file(&mut self, path: &str, at: i64) {
        self.recent_files.retain(|r| !r.path.eq_ignore_ascii_case(path));
        self.recent_files.insert(0, RecentFile { path: path.to_owned(), at });
        self.recent_files.truncate(MAX_RECENT);
    }

    pub fn load(path: &Path) -> Settings {
        let mut s = match std::fs::read(path) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                log::warn!("paramètres illisibles ({e}), valeurs par défaut utilisées");
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        s.migrate();
        // Ajoute les raccourcis apparus dans une nouvelle version.
        for d in default_shortcuts() {
            if !s.shortcuts.iter().any(|x| x.action == d.action) {
                s.shortcuts.push(d);
            }
        }
        s.discover_volumes();
        s
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::util::write_atomic(path, &serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)
    }
}

/// Dossiers de l'application.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `%APPDATA%\FindWren` : paramètres.
    pub config: PathBuf,
    /// `%LOCALAPPDATA%\FindWren` : index, vignettes, empreintes.
    pub data: PathBuf,
}

impl Paths {
    /// Dossier commun du service (`%ProgramData%\FindWren`) : paramètres du moteur et index.
    pub fn service_paths() -> Paths {
        let base =
            std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("FindWren");
        Paths { config: base.clone(), data: base }
    }

    pub fn default_paths() -> Paths {
        let config = dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("FindWren");
        let data = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("FindWren");
        Paths { config, data }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config.join("config.json")
    }
    /// Paramètres du moteur conservés par le service.
    pub fn engine_file(&self) -> PathBuf {
        self.config.join("moteur.json")
    }
    pub fn index_dir(&self) -> PathBuf {
        self.data.join("index")
    }
    pub fn thumbs_dir(&self) -> PathBuf {
        self.data.join("thumbs")
    }
    pub fn hashes_file(&self) -> PathBuf {
        self.data.join("empreintes.json")
    }
    pub fn content_dir(&self) -> PathBuf {
        self.data.join("contenu")
    }
    /// Identifiants des partages réseau (mots de passe chiffrés).
    pub fn credentials_file(&self) -> PathBuf {
        self.data.join("identifiants.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_search_keeps_its_target_folder() {
        // Recherche enregistrée par une version précédente : pas de filtres.
        let old: SavedSearch =
            serde_json::from_str(r#"{"id":"s1","label":"Rapports","query":"rapport","view":"search"}"#).unwrap();
        assert_eq!(old.filters, UiFilters::default());
        let mut s = old.clone();
        s.filters.within = Some(r"D:\Travail".into());
        let back: SavedSearch = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.filters.within.as_deref(), Some(r"D:\Travail"));
    }

    #[test]
    fn defaults_match_design() {
        let s = Settings::default();
        assert!(s.options.start_with_windows && !s.options.include_hidden);
        assert!(!s.options.index_content && s.options.compute_hashes);
        assert_eq!(s.exclusions.len(), 5);
        assert_eq!(s.shortcuts[0].keys, "Alt+Space");
        assert_eq!(s.saved.len(), 3);
    }

    #[test]
    fn recents_are_deduplicated() {
        let mut s = Settings::default();
        s.push_recent_query("rapport", 1);
        s.push_recent_query("taille:>1go", 2);
        s.push_recent_query("rapport", 3);
        assert_eq!(s.recent_queries.len(), 2);
        assert_eq!(s.recent_queries[0].query, "rapport");
    }

    #[test]
    fn migrates_recycle_bin_exclusion() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        std::fs::write(&p, r#"{"exclusions":[{"kind":"folder","value":"C:\\$Recycle.Bin"}]}"#).unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.version, SETTINGS_VERSION);
        assert_eq!(s.exclusions[0].value, r"**\$Recycle.Bin");
        let ex = crate::exclusions::Exclusions::new(&s.exclusions);
        assert!(ex.covers(r"D:\$Recycle.Bin\S-1-5\$R1.txt"));
    }

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.json");
        let mut s = Settings::default();
        s.appearance.theme = "dark".into();
        s.save(&p).unwrap();
        let t = Settings::load(&p);
        assert_eq!(t.appearance.theme, "dark");
    }
}
