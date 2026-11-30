//! Classement des fichiers par extension.
//!
//! Deux classements coexistent :
//! - [`Category`] : les familles du filtre « Type » et des filtres rapides
//!   (Documents, Images, Audio, Vidéos, Code et journaux, Archives, Applications, Dossiers).
//! - [`BigCategory`] : les familles de l'onglet « Gros fichiers »
//!   (archives et sauvegardes, disques virtuels, fichiers système, jeux, vidéos, images ISO).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[repr(u8)]
pub enum Category {
    Other = 0,
    Doc = 1,
    Img = 2,
    Audio = 3,
    Video = 4,
    Code = 5,
    Arc = 6,
    App = 7,
    Dir = 8,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Category::Other,
        Category::Doc,
        Category::Img,
        Category::Audio,
        Category::Video,
        Category::Code,
        Category::Arc,
        Category::App,
        Category::Dir,
    ];

    pub fn from_u8(v: u8) -> Category {
        Category::ALL.get(v as usize).copied().unwrap_or(Category::Other)
    }

    /// Nom court utilisé dans la syntaxe `type:` et côté interface.
    pub fn key(self) -> &'static str {
        match self {
            Category::Other => "other",
            Category::Doc => "doc",
            Category::Img => "img",
            Category::Audio => "audio",
            Category::Video => "video",
            Category::Code => "code",
            Category::Arc => "arc",
            Category::App => "app",
            Category::Dir => "dir",
        }
    }

    /// Analyse les mots-clés acceptés par `type:` (français et anglais).
    /// `media` / `audiovideo` renvoie deux catégories.
    pub fn parse_keyword(s: &str) -> Vec<Category> {
        match s {
            "doc" | "docs" | "document" | "documents" => vec![Category::Doc],
            "img" | "image" | "images" | "photo" | "photos" | "picture" => vec![Category::Img],
            "audio" | "musique" | "music" | "son" => vec![Category::Audio],
            "video" | "vidéo" | "videos" | "vidéos" | "film" => vec![Category::Video],
            "media" | "média" | "medias" | "médias" | "audiovideo" => {
                vec![Category::Audio, Category::Video]
            }
            "code" | "log" | "logs" | "journal" | "journaux" | "script" => vec![Category::Code],
            "arc" | "archive" | "archives" | "zip" => vec![Category::Arc],
            "app" | "apps" | "application" | "applications" | "exe" | "programme" => {
                vec![Category::App]
            }
            "dir" | "dossier" | "dossiers" | "folder" | "folders" => vec![Category::Dir],
            "other" | "autre" | "autres" => vec![Category::Other],
            _ => vec![],
        }
    }
}

/// Familles de l'onglet « Gros fichiers ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BigCategory {
    Arc,
    Vm,
    Sys,
    Game,
    Video,
    Iso,
    Other,
}

/// Renvoie l'extension (sans le point, en minuscules) d'un nom de fichier déjà en minuscules.
pub fn extension_of(lower_name: &str) -> &str {
    match lower_name.rfind('.') {
        Some(0) | None => "",
        Some(i) => &lower_name[i + 1..],
    }
}

pub fn category_of_ext(ext: &str) -> Category {
    match ext {
        // Documents
        "pdf" | "doc" | "docx" | "docm" | "dot" | "dotx" | "rtf" | "odt" | "ods" | "odp" | "odg" | "xls" | "xlsx"
        | "xlsm" | "xlsb" | "csv" | "tsv" | "ppt" | "pptx" | "pps" | "ppsx" | "txt" | "md" | "markdown" | "rst"
        | "tex" | "epub" | "mobi" | "pages" | "numbers" | "key" | "one" | "xps" | "oxps" | "djvu" | "msg" | "eml" => {
            Category::Doc
        }
        // Images
        "png" | "jpg" | "jpeg" | "jfif" | "gif" | "bmp" | "tif" | "tiff" | "webp" | "heic" | "heif" | "avif"
        | "svg" | "ico" | "psd" | "xcf" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" | "jxl"
        | "ai" | "eps" => Category::Img,
        // Audio
        "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wma" | "aiff" | "aif" | "alac" | "ape"
        | "mid" | "midi" | "m3u" | "m3u8" | "pls" => Category::Audio,
        // Vidéo
        "mp4" | "mkv" | "avi" | "mov" | "wmv" | "webm" | "m4v" | "mpg" | "mpeg" | "flv" | "3gp" | "ts" | "m2ts"
        | "mts" | "vob" | "ogv" => Category::Video,
        // Code et journaux
        "log" | "py" | "rs" | "js" | "mjs" | "cjs" | "jsx" | "tsx" | "c" | "h" | "cpp" | "hpp" | "cc" | "cs"
        | "java" | "kt" | "go" | "rb" | "php" | "swift" | "lua" | "pl" | "r" | "sql" | "sh" | "bash" | "zsh"
        | "ps1" | "psm1" | "bat" | "cmd" | "vbs" | "html" | "htm" | "css" | "scss" | "less" | "vue" | "svelte"
        | "json" | "jsonc" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "xml" | "xaml" | "csproj" | "sln"
        | "gradle" | "dockerfile" | "env" | "lock" | "ipynb" => Category::Code,
        // Archives
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "lz" | "lz4" | "lzma" | "cab" | "bak"
        | "wim" | "zipx" => Category::Arc,
        // Applications
        "exe" | "msi" | "msix" | "msixbundle" | "appx" | "appxbundle" | "lnk" | "com" | "scr" | "appref-ms" => {
            Category::App
        }
        _ => Category::Other,
    }
}

/// Catégorie d'une entrée de l'index à partir de son nom en minuscules.
pub fn category_of(lower_name: &str, is_dir: bool) -> Category {
    if is_dir {
        Category::Dir
    } else {
        category_of_ext(extension_of(lower_name))
    }
}

/// Famille « Gros fichiers » d'un fichier.
pub fn big_category_of(lower_name: &str) -> BigCategory {
    match lower_name {
        "pagefile.sys" | "hiberfil.sys" | "swapfile.sys" | "memory.dmp" => return BigCategory::Sys,
        _ => {}
    }
    match extension_of(lower_name) {
        "sys" | "dmp" | "etl" | "evtx" | "edb" => BigCategory::Sys,
        "vhd" | "vhdx" | "avhdx" | "vmdk" | "vdi" | "qcow2" | "qcow" | "hdd" | "img.raw" => BigCategory::Vm,
        "iso" | "img" | "dmg" | "udf" => BigCategory::Iso,
        "pak" | "ucas" | "utoc" | "vpk" | "bsa" | "ba2" | "forge" | "bundle" | "assets" | "resource" | "wad"
        | "pck" | "big" | "gcf" | "esm" => BigCategory::Game,
        ext => match category_of_ext(ext) {
            Category::Arc => BigCategory::Arc,
            Category::Video => BigCategory::Video,
            _ => BigCategory::Other,
        },
    }
}

/// Fichiers système gérés par Windows : jamais proposés à la corbeille.
pub fn is_windows_managed(lower_name: &str) -> bool {
    matches!(lower_name, "pagefile.sys" | "hiberfil.sys" | "swapfile.sys" | "dumpstack.log.tmp")
}

/// Extensions dont le contenu texte peut être indexé.
pub fn is_content_indexable(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "rst"
            | "csv"
            | "tsv"
            | "log"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "ini"
            | "xml"
            | "html"
            | "htm"
            | "pdf"
            | "docx"
            | "odt"
            | "rtf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions() {
        assert_eq!(extension_of("rapport.pdf"), "pdf");
        assert_eq!(extension_of(".gitignore"), "");
        assert_eq!(extension_of("archive.tar.zst"), "zst");
        assert_eq!(extension_of("sans_extension"), "");
    }

    #[test]
    fn categories() {
        assert_eq!(category_of("rapport_annuel_2026.pdf", false), Category::Doc);
        assert_eq!(category_of("img_2041.jpg", false), Category::Img);
        assert_eq!(category_of("rapports", true), Category::Dir);
        assert_eq!(category_of("docker-compose.yml", false), Category::Code);
        assert_eq!(category_of("setup.exe", false), Category::App);
        assert_eq!(Category::parse_keyword("media"), vec![Category::Audio, Category::Video]);
    }

    #[test]
    fn big_categories() {
        assert_eq!(big_category_of("pagefile.sys"), BigCategory::Sys);
        assert_eq!(big_category_of("win11-dev.vhdx"), BigCategory::Vm);
        assert_eq!(big_category_of("sauvegarde_nas_2026-11.tar.zst"), BigCategory::Arc);
        assert_eq!(big_category_of("pal-windows.pak"), BigCategory::Game);
        assert_eq!(big_category_of("vacances.mkv"), BigCategory::Video);
        assert_eq!(big_category_of("windows11_24h2_x64.iso"), BigCategory::Iso);
    }
}
