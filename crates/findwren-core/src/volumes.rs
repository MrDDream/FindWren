//! Découverte des lecteurs et espace disque.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Other,
}

#[derive(Debug, Clone, Serialize)]
pub struct DriveInfo {
    /// Clé de configuration : `C:` sous Windows, chemin ailleurs.
    pub key: String,
    /// Racine à analyser : `C:\`.
    pub root: String,
    pub label: String,
    pub fs: String,
    pub kind: DriveKind,
    pub total: u64,
    pub free: u64,
}

/// Espace total et libre (octets) du volume contenant `path`.
#[cfg(windows)]
pub fn space(path: &str) -> Option<(u64, u64)> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut p = path.to_owned();
    if !p.ends_with('\\') {
        p.push('\\');
    }
    let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)).ok()? };
    Some((total, free))
}

#[cfg(unix)]
pub fn space(path: &str) -> Option<(u64, u64)> {
    use std::ffi::CString;
    let c = CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let bs = st.f_frsize as u64;
    Some((st.f_blocks as u64 * bs, st.f_bavail as u64 * bs))
}

#[cfg(not(any(windows, unix)))]
pub fn space(_path: &str) -> Option<(u64, u64)> {
    None
}

/// Lecteurs présents sur la machine.
#[cfg(windows)]
pub fn list_drives() -> Vec<DriveInfo> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{letter}:\\");
        let w: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
        let kind = match unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } {
            3 => DriveKind::Fixed,
            2 => DriveKind::Removable,
            4 => DriveKind::Network,
            _ => DriveKind::Other,
        };
        if kind == DriveKind::Other {
            continue; // lecteurs optiques, disques RAM…
        }
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        let ok = unsafe {
            GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, Some(&mut fs)).is_ok()
        };
        if !ok {
            continue; // lecteur vide
        }
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        let (total, free) = space(&root).unwrap_or((0, 0));
        out.push(DriveInfo { key: format!("{letter}:"), root, label: s(&label), fs: s(&fs), kind, total, free });
    }
    out
}

#[cfg(not(windows))]
pub fn list_drives() -> Vec<DriveInfo> {
    // Hors Windows (développement), on propose le dossier personnel.
    let home = dirs::home_dir().unwrap_or_else(|| "/".into());
    let root = home.to_string_lossy().into_owned();
    let (total, free) = space(&root).unwrap_or((0, 0));
    vec![DriveInfo {
        key: root.clone(),
        root,
        label: "Dossier personnel".into(),
        fs: "local".into(),
        kind: DriveKind::Fixed,
        total,
        free,
    }]
}
