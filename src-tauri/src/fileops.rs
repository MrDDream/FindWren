//! Opérations sur les fichiers avec garde-fous : noms valides, dossiers système protégés,
//! déplacements sûrs d'un volume à l'autre, corbeille absente des lecteurs réseau et amovibles.

use std::path::{Path, PathBuf};

use findwren_core::categories::is_windows_managed;
use findwren_core::index::to_lower_same_len;

/// Noms réservés par Windows, quelle que soit l'extension (`CON.txt` est aussi interdit).
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Vérifie un nouveau nom de fichier ou de dossier.
pub fn validate_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.trim().is_empty() {
        return Err("Le nom ne peut pas être vide".into());
    }
    if name == "." || name == ".." {
        return Err("Nom invalide".into());
    }
    if let Some(c) = name.chars().find(|c| matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return Err(format!("Le caractère « {c} » n'est pas autorisé dans un nom"));
    }
    if name.chars().any(|c| (c as u32) < 32) {
        return Err("Le nom contient un caractère de contrôle".into());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("Un nom ne peut pas se terminer par un point ou une espace".into());
    }
    if name.encode_utf16().count() > 255 {
        return Err("Nom trop long (255 caractères au plus)".into());
    }
    let stem = name.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        return Err(format!("« {name} » est un nom réservé par Windows"));
    }
    Ok(())
}

fn norm(p: &str) -> String {
    to_lower_same_len(p).replace('/', "\\").trim_end_matches('\\').to_owned()
}

fn under(path: &str, dir: &str) -> bool {
    !dir.is_empty() && (path == dir || (path.starts_with(dir) && path[dir.len()..].starts_with('\\')))
}

/// Dossiers protégés : Windows, programmes installés, données de Microsoft.
fn protected_dirs() -> Vec<String> {
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.to_owned());
    let mut v = vec![
        env("SystemRoot", r"C:\Windows"),
        env("ProgramFiles", r"C:\Program Files"),
        env("ProgramFiles(x86)", r"C:\Program Files (x86)"),
        env("ProgramW6432", r"C:\Program Files"),
        format!(r"{}\Microsoft", env("ProgramData", r"C:\ProgramData")),
    ];
    v.iter_mut().for_each(|p| *p = norm(p));
    v
}

/// Pourquoi ce chemin est protégé contre la corbeille, le déplacement ou le renommage (`None` s'il ne l'est pas).
pub fn protection(path: &str) -> Option<String> {
    let p = norm(path);
    let name = p.rsplit('\\').next().unwrap_or("");
    // Racine d'un lecteur (`c:`) ou d'un partage (`\\nas\docker`).
    let is_root = (p.len() == 2 && p.ends_with(':'))
        || (p.starts_with("\\\\") && p.trim_start_matches('\\').split('\\').filter(|c| !c.is_empty()).count() <= 2)
        || p.is_empty()
        || path == "/";
    if is_root {
        return Some("La racine d'un lecteur ne peut pas être modifiée".into());
    }
    if is_windows_managed(name) {
        return Some(format!("« {name} » est un fichier géré par Windows"));
    }
    if matches!(name, "$recycle.bin" | "system volume information" | "users" | "utilisateurs")
        && p.matches('\\').count() == 1
    {
        return Some(format!("« {name} » est un dossier système"));
    }
    if cfg!(windows) {
        for d in protected_dirs() {
            if under(&p, &d) {
                return Some("Élément protégé de Windows ou d'un programme installé".into());
            }
        }
    }
    None
}

/// Le lecteur de ce chemin a-t-il une corbeille ? Les lecteurs réseau et les clés USB n'en ont pas :
/// y « mettre à la corbeille » supprimerait définitivement.
#[cfg(windows)]
pub fn has_recycle_bin(path: &str) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    if path.starts_with("\\\\") || path.starts_with("//") {
        return false;
    }
    let Some(root) = path.get(..2).filter(|r| r.ends_with(':')) else { return true };
    let w: Vec<u16> = format!("{root}\\").encode_utf16().chain(Some(0)).collect();
    // 2 = amovible, 4 = réseau, 5 = CD-ROM, 6 = disque RAM.
    !matches!(unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) }, 2 | 4 | 5 | 6)
}

#[cfg(not(windows))]
pub fn has_recycle_bin(_path: &str) -> bool {
    true
}

/// Supprime définitivement un fichier ou un dossier.
pub fn delete_permanently(path: &Path) -> Result<(), String> {
    let md = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if md.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }
}

/// Renomme sur place. Changer seulement la casse (`a.txt` → `A.txt`) est permis.
pub fn rename(src: &Path, name: &str) -> Result<PathBuf, String> {
    validate_name(name)?;
    let dest = src.with_file_name(name);
    let old = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if old == name {
        return Ok(dest);
    }
    let case_only = to_lower_same_len(&old) == to_lower_same_len(name);
    if !case_only && std::fs::symlink_metadata(&dest).is_ok() {
        return Err("Un élément porte déjà ce nom".into());
    }
    std::fs::rename(src, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Résultat d'un déplacement.
pub struct Moved {
    pub dest: PathBuf,
    /// Copié vers un autre volume, mais l'original n'a pas pu être supprimé.
    pub warning: Option<String>,
}

fn is_cross_device(e: &std::io::Error) -> bool {
    // ERROR_NOT_SAME_DEVICE (Windows) / EXDEV (Unix).
    matches!(e.raw_os_error(), Some(17) if cfg!(windows)) || matches!(e.raw_os_error(), Some(18) if cfg!(unix))
}

fn copy_recursive(src: &Path, dest: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(src)?;
    if md.is_dir() {
        std::fs::create_dir(dest)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_recursive(&e.path(), &dest.join(e.file_name()))?;
        }
        Ok(())
    } else {
        std::fs::copy(src, dest).map(|_| ())
    }
}

/// Nom libre dans `dir` : `nom.ext`, sinon `nom (2).ext`, `nom (3).ext`…
fn free_name(dir: &Path, src: &Path) -> Result<PathBuf, String> {
    let name = src.file_name().ok_or("nom de fichier invalide")?;
    let mut dest = dir.join(name);
    if std::fs::symlink_metadata(&dest).is_err() {
        return Ok(dest);
    }
    let is_dir = src.is_dir();
    let (stem, ext) = if is_dir {
        (name.to_string_lossy().into_owned(), String::new())
    } else {
        (
            src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
            src.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default(),
        )
    };
    let mut k = 2;
    while std::fs::symlink_metadata(&dest).is_ok() {
        dest = dir.join(format!("{stem} ({k}){ext}"));
        k += 1;
    }
    Ok(dest)
}

/// Déplace un fichier ou un dossier dans `dest_dir`, y compris vers un autre volume
/// (copie puis suppression de l'original). N'écrase jamais rien.
pub fn move_into(src: &Path, dest_dir: &Path) -> Result<Moved, String> {
    if !dest_dir.is_dir() {
        return Err("Le dossier de destination n'existe pas".into());
    }
    let s = norm(&src.to_string_lossy());
    let d = norm(&dest_dir.to_string_lossy());
    if under(&d, &s) {
        return Err("Impossible de déplacer un dossier dans lui-même".into());
    }
    if src.parent().is_some_and(|p| norm(&p.to_string_lossy()) == d) {
        return Err("L'élément est déjà dans ce dossier".into());
    }
    let dest = free_name(dest_dir, src)?;
    match std::fs::rename(src, &dest) {
        Ok(()) => Ok(Moved { dest, warning: None }),
        Err(e) if is_cross_device(&e) => {
            if let Err(e) = copy_recursive(src, &dest) {
                // Copie incomplète : on la retire pour ne pas laisser de demi-dossier.
                let _ = delete_permanently(&dest);
                return Err(format!("Copie impossible : {e}"));
            }
            match delete_permanently(src) {
                Ok(()) => Ok(Moved { dest, warning: None }),
                Err(e) => Ok(Moved {
                    dest,
                    warning: Some(format!("copié, mais l'original n'a pas pu être supprimé ({e})")),
                }),
            }
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(validate_name("rapport.pdf").is_ok());
        assert!(validate_name("Été 2026").is_ok());
        for bad in ["", "  ", "a/b", "a:b", "x?", "CON", "con.txt", "Nul", "LPT1.log", "fin.", "fin ", ".."] {
            assert!(validate_name(bad).is_err(), "{bad} devrait être refusé");
        }
        assert!(validate_name("console.txt").is_ok());
    }

    #[test]
    fn protections() {
        assert!(protection(r"C:\").is_some());
        assert!(protection(r"C:").is_some());
        assert!(protection(r"\\NAS\docker").is_some());
        assert!(protection(r"C:\pagefile.sys").is_some());
        assert!(protection(r"D:\$Recycle.Bin").is_some());
        assert!(protection(r"C:\Users").is_some());
        assert!(protection(r"C:\Users\moi\Documents\rapport.pdf").is_none());
        assert!(protection(r"\\NAS\docker\film.mkv").is_none());
        if cfg!(windows) {
            assert!(protection(r"C:\Windows\System32\cmd.exe").is_some());
            assert!(protection(r"C:\Program Files\App\app.exe").is_some());
        }
    }

    #[test]
    fn rename_case_only_and_conflicts() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a.txt");
        std::fs::write(&a, b"x").unwrap();
        std::fs::write(d.path().join("b.txt"), b"y").unwrap();
        assert!(rename(&a, "b.txt").is_err());
        let up = rename(&a, "A.txt").unwrap();
        assert!(up.exists());
        assert!(rename(&up, "CON").is_err());
    }

    #[test]
    fn move_refuses_self_and_never_overwrites() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("projet");
        std::fs::create_dir_all(dir.join("sous")).unwrap();
        assert!(move_into(&dir, &dir.join("sous")).is_err());
        let dest = d.path().join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("note.txt"), b"ancien").unwrap();
        let src = d.path().join("note.txt");
        std::fs::write(&src, b"nouveau").unwrap();
        let m = move_into(&src, &dest).unwrap();
        assert_eq!(m.dest.file_name().unwrap(), "note (2).txt");
        assert_eq!(std::fs::read(dest.join("note.txt")).unwrap(), b"ancien");
        assert!(!src.exists());
        let m = move_into(&dir, &dest).unwrap();
        assert!(m.dest.join("sous").is_dir());
    }
}
