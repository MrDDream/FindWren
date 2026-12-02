//! Partages réseau (`\\serveur\partage`) : identifiants enregistrés et connexion.
//!
//! Le service tourne sous le compte système, qui n'a ni les identifiants réseau de l'utilisateur
//! ni ses lecteurs mappés. Pour chaque partage qui en demande, l'utilisateur saisit un identifiant
//! et un mot de passe ; le service les conserve chiffrés et ouvre lui-même la connexion SMB avant
//! chaque analyse.
//!
//! Sous Windows, le mot de passe est chiffré avec DPAPI dans le contexte du compte qui l'enregistre :
//! pour le service, seul le compte système peut le déchiffrer. Hors Windows (développement), il
//! est seulement stocké dans un fichier lisible par son propriétaire.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Racine `\\serveur\partage` d'un chemin UNC (`None` si ce n'en est pas un).
pub fn share_root(path: &str) -> Option<String> {
    let rest = path.strip_prefix(r"\\").or_else(|| path.strip_prefix("//"))?;
    let mut parts = rest.split(['\\', '/']).filter(|s| !s.is_empty());
    let server = parts.next()?;
    let share = parts.next()?;
    // `\\?\C:\…` et `\\.\…` ne sont pas des partages.
    if server == "?" || server == "." {
        return None;
    }
    Some(format!(r"\\{server}\{share}"))
}

/// Clé de rangement d'un partage (insensible à la casse).
fn key_of(share: &str) -> String {
    share.to_lowercase()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Entry {
    /// Partage tel que saisi (`\\NAS\docker`).
    share: String,
    user: String,
    /// Mot de passe chiffré (DPAPI sous Windows).
    secret: Vec<u8>,
}

/// Identifiants des partages, enregistrés dans un fichier à part (jamais dans les paramètres).
#[derive(Debug, Default)]
pub struct Credentials {
    file: PathBuf,
    map: BTreeMap<String, Entry>,
}

impl Credentials {
    pub fn load(file: &Path) -> Credentials {
        let map = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Credentials { file: file.to_owned(), map }
    }

    fn save(&self) -> anyhow::Result<()> {
        let data = serde_json::to_vec(&self.map)?;
        crate::util::write_atomic(&self.file, &data)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.file, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    /// Enregistre (ou remplace) l'identifiant d'un partage.
    pub fn set(&mut self, share: &str, user: &str, password: &str) -> anyhow::Result<()> {
        let secret = protect(password.as_bytes())?;
        self.map.insert(key_of(share), Entry { share: share.to_owned(), user: user.to_owned(), secret });
        self.save()
    }

    /// Oublie l'identifiant d'un partage. Vrai s'il existait.
    pub fn remove(&mut self, share: &str) -> anyhow::Result<bool> {
        let had = self.map.remove(&key_of(share)).is_some();
        if had {
            self.save()?;
        }
        Ok(had)
    }

    /// Identifiant et mot de passe (déchiffré) du partage.
    pub fn get(&self, share: &str) -> Option<(String, String)> {
        let e = self.map.get(&key_of(share))?;
        match unprotect(&e.secret) {
            Ok(p) => Some((e.user.clone(), String::from_utf8_lossy(&p).into_owned())),
            Err(err) => {
                log::warn!("{} : mot de passe illisible ({err})", e.share);
                None
            }
        }
    }

    /// Partages enregistrés et leur identifiant (sans mot de passe).
    pub fn list(&self) -> Vec<(String, String)> {
        self.map.values().map(|e| (e.share.clone(), e.user.clone())).collect()
    }
}

#[cfg(windows)]
fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, windows::core::w!("FindWren"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        Ok(take_blob(out))
    }
}

#[cfg(windows)]
fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    use windows::Win32::Security::Cryptography::{CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)?;
        Ok(take_blob(out))
    }
}

/// Copie le résultat de DPAPI puis libère sa mémoire.
#[cfg(windows)]
unsafe fn take_blob(b: windows::Win32::Security::Cryptography::CRYPT_INTEGER_BLOB) -> Vec<u8> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    let v = if b.pbData.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(b.pbData, b.cbData as usize) }.to_vec()
    };
    if !b.pbData.is_null() {
        unsafe { LocalFree(Some(HLOCAL(b.pbData as *mut _))) };
    }
    v
}

#[cfg(not(windows))]
fn protect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
fn unprotect(data: &[u8]) -> anyhow::Result<Vec<u8>> {
    Ok(data.to_vec())
}

/// Message lisible pour un code d'erreur réseau Windows.
pub fn error_message(code: u32) -> String {
    match code {
        5 => "Accès refusé : cet identifiant n'a pas le droit de lire ce partage".into(),
        53 | 67 | 1203 | 1222 => "Serveur ou partage introuvable (vérifiez le nom et que le NAS est allumé)".into(),
        86 | 1326 => "Identifiant ou mot de passe incorrect".into(),
        1219 => "Une autre connexion à ce serveur utilise déjà d'autres identifiants".into(),
        1244 => "Ce partage demande un identifiant et un mot de passe".into(),
        1311 => "Aucun serveur d'authentification disponible".into(),
        1327 | 1331 | 1907 | 1909 => "Compte désactivé, verrouillé ou mot de passe expiré".into(),
        _ => format!("Connexion impossible (erreur Windows {code})"),
    }
}

/// Ouvre la connexion au partage avec ces identifiants (identifiant vide : sans identifiant,
/// avec les droits du compte qui exécute FindWren).
#[cfg(windows)]
pub fn connect(share: &str, user: &str, password: &str) -> Result<(), String> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::NO_ERROR;
    use windows::Win32::NetworkManagement::WNet::{
        WNetAddConnection2W, WNetCancelConnection2W, CONNECT_TEMPORARY, NETRESOURCEW, NET_CONNECT_FLAGS,
        RESOURCETYPE_DISK,
    };
    if user.is_empty() {
        return Ok(());
    }
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let mut remote = wide(share);
    let (pw, us) = (wide(password), wide(user));
    let res =
        NETRESOURCEW { dwType: RESOURCETYPE_DISK, lpRemoteName: PWSTR(remote.as_mut_ptr()), ..Default::default() };
    let add = || unsafe { WNetAddConnection2W(&res, PCWSTR(pw.as_ptr()), PCWSTR(us.as_ptr()), CONNECT_TEMPORARY) };
    let mut rc = add();
    if rc.0 == 1219 {
        // Connexion déjà ouverte avec d'autres identifiants (changement de mot de passe…) : on la
        // referme et on recommence.
        unsafe {
            let _ = WNetCancelConnection2W(PCWSTR(remote.as_ptr()), NET_CONNECT_FLAGS(0), true);
        }
        rc = add();
    }
    if rc == NO_ERROR {
        Ok(())
    } else {
        Err(error_message(rc.0))
    }
}

#[cfg(not(windows))]
pub fn connect(_share: &str, _user: &str, _password: &str) -> Result<(), String> {
    Ok(())
}

/// Chemin réseau d'un emplacement : inchangé s'il est déjà UNC ; un lecteur mappé (`Z:\Photos`)
/// est converti en `\\serveur\partage\Photos` (le service, qui ne voit pas les lecteurs mappés de
/// l'utilisateur, a besoin du chemin complet). `None` pour un emplacement local.
/// À appeler dans la session de l'utilisateur (là où le lecteur est mappé).
pub fn network_path(path: &str) -> Option<String> {
    if share_root(path).is_some() {
        return Some(path.trim_end_matches(['\\', '/']).to_owned());
    }
    mapped_to_unc(path)
}

#[cfg(windows)]
fn mapped_to_unc(path: &str) -> Option<String> {
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    let b = path.as_bytes();
    if b.len() < 2 || b[1] != b':' || !b[0].is_ascii_alphabetic() {
        return None;
    }
    let drive: Vec<u16> = path[..2].encode_utf16().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let rc = unsafe { WNetGetConnectionW(PCWSTR(drive.as_ptr()), Some(PWSTR(buf.as_mut_ptr())), &mut len) };
    if rc.0 != 0 {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let remote = String::from_utf16_lossy(&buf[..end]);
    let rest = path[2..].trim_matches(['\\', '/']);
    Some(if rest.is_empty() { remote } else { format!(r"{remote}\{rest}") })
}

#[cfg(not(windows))]
fn mapped_to_unc(_path: &str) -> Option<String> {
    None
}

/// Le dossier est-il lisible ? Erreur explicite sinon. `timeout` : un serveur éteint peut faire
/// attendre Windows plusieurs dizaines de secondes.
pub fn check_access(path: &str, timeout: std::time::Duration) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let p = path.to_owned();
    std::thread::Builder::new()
        .name("findwren-acces".into())
        .spawn(move || {
            let r = std::fs::read_dir(&p).map(|_| ());
            let _ = tx.send(r);
        })
        .map_err(|e| e.to_string())?;
    match rx.recv_timeout(timeout) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(match e.raw_os_error() {
            Some(code) if cfg!(windows) && code != 2 && code != 3 => error_message(code as u32),
            _ if e.kind() == std::io::ErrorKind::NotFound => "Dossier introuvable".into(),
            _ if e.kind() == std::io::ErrorKind::PermissionDenied => error_message(5),
            _ => e.to_string(),
        }),
        Err(_) => Err("Le serveur ne répond pas".into()),
    }
}

/// Le dossier est-il refusé pour une question de droits (et non absent ou injoignable) ?
pub fn is_denied(msg: &str) -> bool {
    [error_message(5), error_message(1326), error_message(1244), error_message(1327)].iter().any(|m| m == msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots() {
        assert_eq!(share_root(r"\\NAS\docker\scripts").as_deref(), Some(r"\\NAS\docker"));
        assert_eq!(share_root(r"\\NAS\docker").as_deref(), Some(r"\\NAS\docker"));
        assert_eq!(share_root(r"\\NAS\docker\").as_deref(), Some(r"\\NAS\docker"));
        assert_eq!(share_root(r"\\NAS"), None);
        assert_eq!(share_root(r"C:\Users"), None);
        assert_eq!(share_root(r"\\?\C:\Users"), None);
        assert_eq!(network_path(r"\\NAS\docker\").as_deref(), Some(r"\\NAS\docker"));
        assert_eq!(network_path(r"/home/moi"), None);
    }

    #[test]
    fn credentials_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("identifiants.json");
        let mut c = Credentials::load(&f);
        c.set(r"\\NAS\docker", "moi", "s3cret").unwrap();
        let c = Credentials::load(&f);
        assert_eq!(c.get(r"\\nas\DOCKER"), Some(("moi".to_owned(), "s3cret".to_owned())));
        assert_eq!(c.list(), vec![(r"\\NAS\docker".to_owned(), "moi".to_owned())]);
        let mut c = c;
        assert!(c.remove(r"\\NAS\docker").unwrap());
        assert_eq!(Credentials::load(&f).get(r"\\NAS\docker"), None);
    }

    /// Sous Windows, le mot de passe n'apparaît pas en clair dans le fichier.
    #[cfg(windows)]
    #[test]
    fn password_is_encrypted() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("identifiants.json");
        Credentials::load(&f).set(r"\\NAS\docker", "moi", "MotDePasseVisible").unwrap();
        let raw = std::fs::read(&f).unwrap();
        assert!(!raw.windows(17).any(|w| w == b"MotDePasseVisible"));
        assert_eq!(Credentials::load(&f).get(r"\\NAS\docker").unwrap().1, "MotDePasseVisible");
    }

    #[test]
    fn access_errors() {
        let dir = tempfile::tempdir().unwrap();
        assert!(check_access(dir.path().to_str().unwrap(), std::time::Duration::from_secs(5)).is_ok());
        let missing = dir.path().join("absent");
        assert_eq!(
            check_access(missing.to_str().unwrap(), std::time::Duration::from_secs(5)),
            Err("Dossier introuvable".into())
        );
    }

    /// Test réel (CI Windows) : partage local et compte créés par le workflow.
    /// `FINDWREN_TEST_SHARE`, `FINDWREN_TEST_USER`, `FINDWREN_TEST_PASSWORD`.
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_share() {
        let share = std::env::var("FINDWREN_TEST_SHARE").unwrap();
        let user = std::env::var("FINDWREN_TEST_USER").unwrap();
        let pw = std::env::var("FINDWREN_TEST_PASSWORD").unwrap();
        assert_eq!(connect(&share, &user, "mauvais-mot-de-passe"), Err(error_message(1326)));
        connect(&share, &user, &pw).unwrap();
        check_access(&share, std::time::Duration::from_secs(20)).unwrap();
        // Reconnexion avec les mêmes identifiants : sans erreur.
        connect(&share, &user, &pw).unwrap();
    }
}
