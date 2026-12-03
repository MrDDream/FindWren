//! Moteur de FindWren : index des fichiers, recherche instantanée, doublons et contenu.
//!
//! Le moteur ne dépend pas de l'interface : il est testable sous Linux grâce au parcours
//! de dossiers classique, la lecture NTFS directe n'étant compilée que sous Windows.

pub mod backend;
pub mod categories;
pub mod config;
#[cfg(feature = "content")]
pub mod content;
pub mod dupes;
pub mod engine;
pub mod exclusions;
pub mod index;
pub mod netshare;
pub mod platform;
pub mod query;
pub mod search;
pub mod util;
pub mod volumes;

pub use categories::{BigCategory, Category};
pub use config::{EngineSettings, Paths, Settings};
pub use engine::{Engine, EngineEvent, IndexStatus};
pub use index::{EntryRef, Index};
pub use query::{parse, Now, Query, UiFilters};
pub use search::{row, search, search_top, Compiled, Row, SearchOptions, SearchResult, SortKey, FIRST_SORTED};
