//! Protocole entre l'interface et l'hôte du moteur (service Windows ou processus local).
//!
//! Messages JSON précédés de leur longueur (u32 petit-boutiste). Le client envoie des requêtes
//! numérotées ; le serveur répond avec le même numéro et pousse des événements à tout moment.

use std::collections::HashMap;
use std::io::{self, Read, Write};

use findwren_core::config::EngineSettings;
use findwren_core::dupes::{DupGroup, DupMode};
use findwren_core::{IndexStatus, Row, SortKey, UiFilters};
use serde::{Deserialize, Serialize};

/// Nom du canal local : tube nommé `\\.\pipe\findwren-moteur` sous Windows.
pub const SOCKET_NAME: &str = "findwren-moteur";

/// Taille maximale d'un message (garde-fou contre un flux corrompu).
const MAX_FRAME: usize = 64 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchRequest {
    pub tab: String,
    pub query: String,
    #[serde(default)]
    pub filters: UiFilters,
    #[serde(default)]
    pub sort: SortKey,
    #[serde(default)]
    pub desc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SearchResponse {
    pub total: usize,
    pub counts: HashMap<String, usize>,
    pub elapsed_ms: f64,
    pub cancelled: bool,
    /// La requête utilise `contenu:` alors que l'indexation du contenu est désactivée.
    pub content_unavailable: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupesSnapshot {
    pub running: bool,
    pub paused: bool,
    pub mode: DupMode,
    pub done: usize,
    pub total: usize,
    pub groups: Vec<DupGroup>,
    pub finished_at: i64,
    pub error: Option<String>,
}

impl Default for DupesSnapshot {
    fn default() -> Self {
        DupesSnapshot {
            running: false,
            paused: false,
            mode: DupMode::Hash,
            done: 0,
            total: 0,
            groups: Vec::new(),
            finished_at: 0,
            error: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ContentStatus {
    pub enabled: bool,
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub documents: usize,
    pub error: Option<String>,
}

/// Requêtes de l'interface.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// Premier message : version de l'interface.
    Hello {
        version: String,
    },
    Search(SearchRequest),
    Rows {
        tab: String,
        offset: usize,
        limit: usize,
    },
    CloseTab {
        tab: String,
    },
    Status,
    GetSettings,
    SetSettings(EngineSettings),
    /// Lignes des chemins donnés (fichiers récents), dans le même ordre, absents omis.
    Resolve {
        paths: Vec<String>,
    },
    /// Éléments supprimés ou déplacés par l'interface : à retirer de l'index sans attendre.
    Forget {
        paths: Vec<String>,
    },
    /// Éléments créés par l'interface (déplacement) : à ajouter sans attendre.
    Created {
        paths: Vec<String>,
    },
    /// Élément renommé par l'interface.
    Renamed {
        path: String,
        new_path: String,
    },
    Rebuild,
    DupesStart {
        mode: DupMode,
    },
    DupesCancel,
    DupesState {
        groups: bool,
    },
    ContentStatus,
    /// Connexion à un partage réseau avec ces identifiants ; enregistrés si l'accès fonctionne
    /// (identifiant vide : accès sans identifiant, l'éventuel identifiant enregistré est oublié).
    ShareConnect {
        path: String,
        user: String,
        password: Secret,
    },
    /// Oublie l'identifiant enregistré pour ce partage.
    ShareForget {
        share: String,
    },
    /// Partages ayant un identifiant enregistré.
    Shares,
}

/// Mot de passe : jamais affiché dans les journaux (`Debug`).
#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(transparent)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("\"***\"")
    }
}

/// Partage réseau et identifiant enregistré (sans le mot de passe).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShareCred {
    pub share: String,
    pub user: String,
}

impl Request {
    /// Préfixe les identifiants d'onglet : chaque client a ses propres onglets.
    pub fn scope_tabs(&mut self, prefix: &str) {
        match self {
            Request::Search(r) => r.tab = format!("{prefix}{}", r.tab),
            Request::Rows { tab, .. } | Request::CloseTab { tab } => *tab = format!("{prefix}{tab}"),
            _ => {}
        }
    }
}

/// Réponses de l'hôte.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "r", content = "v", rename_all = "snake_case")]
pub enum Response {
    Ok,
    Error(String),
    Hello {
        version: String,
        /// Aucun paramètre du moteur enregistré : l'interface peut fournir les siens (migration).
        fresh: bool,
    },
    Search(SearchResponse),
    Rows(Vec<Row>),
    Status(IndexStatus),
    Settings(EngineSettings),
    Dupes(DupesSnapshot),
    Content(ContentStatus),
    Shares(Vec<ShareCred>),
}

impl Response {
    pub fn err(e: impl std::fmt::Display) -> Self {
        Response::Error(e.to_string())
    }
}

/// Événements poussés par l'hôte.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "e", content = "v", rename_all = "snake_case")]
pub enum Event {
    Status(IndexStatus),
    /// L'index a changé : les recherches affichées peuvent être relancées.
    Changed,
    /// Avancement des doublons (sans les groupes).
    Dupes(DupesSnapshot),
    Content(ContentStatus),
    /// Paramètres du moteur modifiés par l'hôte (disque branché…).
    Settings(EngineSettings),
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ClientMsg {
    pub id: u64,
    pub req: Request,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum ServerMsg {
    Reply { id: u64, resp: Response },
    Event { ev: Event },
}

/// Flux local partagé entre un thread de lecture et des threads d'écriture : `&Stream` sait lire et
/// écrire en même temps (E/S « overlapped » sous Windows).
#[derive(Clone)]
pub struct Shared(pub std::sync::Arc<interprocess::local_socket::Stream>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

/// Écrit un message précédé de sa longueur.
pub fn write_frame<T: Serialize>(w: &mut impl Write, msg: &T) -> io::Result<()> {
    let data = serde_json::to_vec(msg).map_err(io::Error::other)?;
    if data.len() > MAX_FRAME {
        return Err(io::Error::other("message trop volumineux"));
    }
    w.write_all(&(data.len() as u32).to_le_bytes())?;
    w.write_all(&data)?;
    w.flush()
}

/// Lit un message. `Ok(None)` en fin de flux (l'autre côté a fermé).
pub fn read_frame<T: for<'de> Deserialize<'de>>(r: &mut impl Read) -> io::Result<Option<T>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let n = u32::from_le_bytes(len) as usize;
    if n > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message trop volumineux"));
    }
    let mut buf = vec![0u8; n];
    r.read_exact(&mut buf)?;
    serde_json::from_slice(&buf).map(Some).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_roundtrip() {
        let mut buf = Vec::new();
        let msg = ClientMsg {
            id: 7,
            req: Request::Search(SearchRequest {
                tab: "t1".into(),
                query: "rapport".into(),
                filters: UiFilters::default(),
                sort: SortKey::Size,
                desc: true,
            }),
        };
        write_frame(&mut buf, &msg).unwrap();
        write_frame(&mut buf, &ServerMsg::Event { ev: Event::Changed }).unwrap();
        let mut r = buf.as_slice();
        let back: ClientMsg = read_frame(&mut r).unwrap().unwrap();
        assert_eq!(back.id, 7);
        assert!(matches!(back.req, Request::Search(ref s) if s.query == "rapport" && s.desc));
        let ev: ServerMsg = read_frame(&mut r).unwrap().unwrap();
        assert!(matches!(ev, ServerMsg::Event { ev: Event::Changed }));
        assert!(read_frame::<ServerMsg>(&mut r).unwrap().is_none());
    }

    #[test]
    fn tabs_are_scoped() {
        let mut r = Request::Rows { tab: "a".into(), offset: 0, limit: 10 };
        r.scope_tabs("c3:");
        assert!(matches!(r, Request::Rows { ref tab, .. } if tab == "c3:a"));
    }
}
