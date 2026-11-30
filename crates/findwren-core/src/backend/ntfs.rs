//! Lecture directe de la MFT d'un volume NTFS et suivi du journal USN (Windows, droits administrateur).
//!
//! Le principe est celui d'Everything : au lieu de parcourir les dossiers, on lit la table
//! `$MFT` en gros blocs séquentiels et on décode chaque enregistrement FILE (nom, dossier parent,
//! taille, dates, attributs). Les changements ultérieurs arrivent par le journal USN.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FileIdType, GetFinalPathNameByHandleW, OpenFileById, ReadFile, SetFilePointerEx, FILE_BEGIN,
    FILE_FLAGS_AND_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_DESCRIPTOR, FILE_ID_DESCRIPTOR_0,
    FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    GETFINALPATHNAMEBYHANDLE_FLAGS, OPEN_EXISTING, VOLUME_NAME_DOS,
};
use windows::Win32::System::IO::DeviceIoControl;

use crate::index::{flag, VolumeIndex, VolumeInfo, VolumeKind, NONE};

const FSCTL_GET_NTFS_VOLUME_DATA: u32 = 0x0009_0064;
const FSCTL_QUERY_USN_JOURNAL: u32 = 0x0009_00F4;
const FSCTL_CREATE_USN_JOURNAL: u32 = 0x0009_00E7;
const FSCTL_READ_USN_JOURNAL: u32 = 0x0009_00BB;

const ROOT_RECORD: u64 = 5;
const FRN_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// Erreurs Windows renvoyées quand le journal ne permet plus de rattraper les changements.
pub const ERROR_JOURNAL_DELETE_IN_PROGRESS: i32 = 1178;
pub const ERROR_JOURNAL_NOT_ACTIVE: i32 = 1179;
pub const ERROR_JOURNAL_ENTRY_DELETED: i32 = 1181;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// FILETIME (centaines de nanosecondes depuis 1601) → secondes Unix.
#[inline]
pub fn filetime_to_unix(ft: i64) -> i64 {
    ft / 10_000_000 - 11_644_473_600
}

/// Poignée de volume fermée automatiquement.
pub struct Volume {
    h: HANDLE,
    pub letter: String,
}

unsafe impl Send for Volume {}
unsafe impl Sync for Volume {}

impl Drop for Volume {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NtfsData {
    pub bytes_per_sector: u32,
    pub bytes_per_cluster: u32,
    pub bytes_per_record: u32,
    pub mft_valid_len: u64,
    pub mft_start_lcn: u64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct JournalData {
    pub id: u64,
    pub first_usn: i64,
    pub next_usn: i64,
}

fn rd_u16(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}
fn rd_u32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}
fn rd_u64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
fn rd_i64(b: &[u8], o: usize) -> i64 {
    rd_u64(b, o) as i64
}

impl Volume {
    /// Ouvre `\\.\C:` en lecture. Échoue sans droits administrateur.
    pub fn open(letter: &str) -> windows::core::Result<Volume> {
        let letter = letter.trim_end_matches(['\\', '/']).to_ascii_uppercase();
        let path = wide(&format!(r"\\.\{letter}"));
        let h = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )?
        };
        Ok(Volume { h, letter })
    }

    fn ioctl(&self, code: u32, input: Option<&[u8]>, out: &mut [u8]) -> windows::core::Result<usize> {
        let mut ret = 0u32;
        unsafe {
            DeviceIoControl(
                self.h,
                code,
                input.map(|i| i.as_ptr() as *const _),
                input.map_or(0, |i| i.len() as u32),
                Some(out.as_mut_ptr() as *mut _),
                out.len() as u32,
                Some(&mut ret),
                None,
            )?;
        }
        Ok(ret as usize)
    }

    pub fn ntfs_data(&self) -> windows::core::Result<NtfsData> {
        let mut b = [0u8; 128];
        self.ioctl(FSCTL_GET_NTFS_VOLUME_DATA, None, &mut b)?;
        Ok(NtfsData {
            bytes_per_sector: rd_u32(&b, 40),
            bytes_per_cluster: rd_u32(&b, 44),
            bytes_per_record: rd_u32(&b, 48),
            mft_valid_len: rd_u64(&b, 56),
            mft_start_lcn: rd_u64(&b, 64),
        })
    }

    /// Interroge le journal USN, en le créant s'il n'est pas actif.
    pub fn journal(&self) -> windows::core::Result<JournalData> {
        let mut b = [0u8; 80];
        match self.ioctl(FSCTL_QUERY_USN_JOURNAL, None, &mut b) {
            Ok(_) => {}
            Err(e) if e.code().0 & 0xFFFF == ERROR_JOURNAL_NOT_ACTIVE => {
                // CREATE_USN_JOURNAL_DATA { MaximumSize, AllocationDelta }
                let mut inp = [0u8; 16];
                inp[..8].copy_from_slice(&(64u64 << 20).to_le_bytes());
                inp[8..].copy_from_slice(&(16u64 << 20).to_le_bytes());
                self.ioctl(FSCTL_CREATE_USN_JOURNAL, Some(&inp), &mut [])?;
                self.ioctl(FSCTL_QUERY_USN_JOURNAL, None, &mut b)?;
            }
            Err(e) => return Err(e),
        }
        Ok(JournalData { id: rd_u64(&b, 0), first_usn: rd_i64(&b, 8), next_usn: rd_i64(&b, 16) })
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> windows::core::Result<usize> {
        let mut got = 0u32;
        unsafe {
            SetFilePointerEx(self.h, offset as i64, None, FILE_BEGIN)?;
            ReadFile(self.h, Some(buf), Some(&mut got), None)?;
        }
        Ok(got as usize)
    }

    /// Chemin actuel d'un fichier désigné par son numéro MFT complet (avec numéro de séquence),
    /// sans la racine du volume : `Users\moi\Documents`. `None` s'il n'existe plus.
    pub fn path_of_id(&self, frn_raw: u64) -> Option<String> {
        let desc = FILE_ID_DESCRIPTOR {
            dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
            Type: FileIdType,
            Anonymous: FILE_ID_DESCRIPTOR_0 { FileId: frn_raw as i64 },
        };
        let h = unsafe {
            OpenFileById(
                self.h,
                &desc,
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                FILE_FLAG_BACKUP_SEMANTICS,
            )
            .ok()?
        };
        let mut buf = vec![0u16; 1024];
        let mut n = unsafe {
            GetFinalPathNameByHandleW(
                h,
                &mut buf,
                GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0),
            )
        } as usize;
        if n > buf.len() {
            buf.resize(n + 1, 0);
            n = unsafe {
                GetFinalPathNameByHandleW(
                    h,
                    &mut buf,
                    GETFINALPATHNAMEBYHANDLE_FLAGS(FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0),
                )
            } as usize;
        }
        unsafe {
            let _ = CloseHandle(h);
        }
        if n == 0 || n > buf.len() {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..n]);
        // « \\?\C:\Users\moi » → « Users\moi »
        let rest = full.strip_prefix(r"\\?\").unwrap_or(&full);
        let rest = rest.split_once('\\').map_or("", |(_, r)| r);
        Some(rest.to_owned())
    }

    /// Lit les enregistrements du journal à partir de `start`.
    /// Renvoie le prochain USN et les enregistrements décodés.
    pub fn read_journal(
        &self,
        journal_id: u64,
        start: i64,
        buf: &mut [u8],
    ) -> windows::core::Result<(i64, Vec<UsnRecord>)> {
        // READ_USN_JOURNAL_DATA_V0 : StartUsn, ReasonMask, ReturnOnlyOnClose, Timeout, BytesToWaitFor, UsnJournalID
        let mut inp = [0u8; 40];
        inp[0..8].copy_from_slice(&start.to_le_bytes());
        inp[8..12].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        inp[12..16].copy_from_slice(&0u32.to_le_bytes());
        inp[16..24].copy_from_slice(&0u64.to_le_bytes());
        inp[24..32].copy_from_slice(&0u64.to_le_bytes());
        inp[32..40].copy_from_slice(&journal_id.to_le_bytes());
        let n = self.ioctl(FSCTL_READ_USN_JOURNAL, Some(&inp), buf)?;
        if n < 8 {
            return Ok((start, Vec::new()));
        }
        let next = rd_i64(buf, 0);
        let mut out = Vec::new();
        let mut o = 8;
        while o + 60 <= n {
            let len = rd_u32(buf, o) as usize;
            if len == 0 || o + len > n {
                break;
            }
            let major = rd_u16(buf, o + 4);
            if major == 2 {
                let name_len = rd_u16(buf, o + 56) as usize;
                let name_off = rd_u16(buf, o + 58) as usize;
                if o + name_off + name_len <= n {
                    let units: Vec<u16> = buf[o + name_off..o + name_off + name_len]
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .collect();
                    out.push(UsnRecord {
                        frn: rd_u64(buf, o + 8) & FRN_MASK,
                        parent: rd_u64(buf, o + 16) & FRN_MASK,
                        parent_raw: rd_u64(buf, o + 16),
                        usn: rd_i64(buf, o + 24),
                        time: filetime_to_unix(rd_i64(buf, o + 32)),
                        reason: rd_u32(buf, o + 40),
                        attrs: rd_u32(buf, o + 52),
                        name: String::from_utf16_lossy(&units),
                    });
                }
            }
            o += len;
        }
        Ok((next, out))
    }
}

/// Enregistrement du journal USN.
#[derive(Debug, Clone)]
pub struct UsnRecord {
    pub frn: u64,
    pub parent: u64,
    /// Numéro du dossier parent avec son numéro de séquence (pour `OpenFileById`).
    pub parent_raw: u64,
    pub usn: i64,
    pub time: i64,
    pub reason: u32,
    pub attrs: u32,
    pub name: String,
}

pub mod reason {
    pub const DATA_OVERWRITE: u32 = 0x0000_0001;
    pub const DATA_EXTEND: u32 = 0x0000_0002;
    pub const DATA_TRUNCATION: u32 = 0x0000_0004;
    pub const FILE_CREATE: u32 = 0x0000_0100;
    pub const FILE_DELETE: u32 = 0x0000_0200;
    pub const RENAME_OLD_NAME: u32 = 0x0000_1000;
    pub const RENAME_NEW_NAME: u32 = 0x0000_2000;
    pub const BASIC_INFO_CHANGE: u32 = 0x0000_8000;
    pub const HARD_LINK_CHANGE: u32 = 0x0001_0000;
    pub const CLOSE: u32 = 0x8000_0000;
}

/// Convertit les attributs Windows en drapeaux d'index.
pub fn flags_of_attrs(attrs: u32) -> u8 {
    let mut f = 0;
    if attrs & 0x10 != 0 {
        f |= flag::DIR;
    }
    if attrs & 0x2 != 0 {
        f |= flag::HIDDEN;
    }
    if attrs & 0x4 != 0 {
        f |= flag::SYSTEM;
    }
    f
}

/// Données brutes d'un enregistrement MFT.
#[derive(Default, Clone)]
struct Raw {
    in_use: bool,
    dir: bool,
    /// Liens du fichier : (dossier parent, nom, rang de l'espace de noms).
    /// Un fichier peut avoir plusieurs liens physiques (ex. System32 ↔ WinSxS) ;
    /// pour chaque parent on garde le meilleur nom (0 Win32, 1 POSIX, 2 DOS 8.3).
    links: Vec<(u64, String, u8)>,
    size: u64,
    has_data: bool,
    fn_size: u64,
    mtime: i64,
    ctime: i64,
    attrs: u32,
}

/// Applique le correctif « update sequence » d'un enregistrement. Faux si l'enregistrement est abîmé.
fn apply_fixup(rec: &mut [u8], sector: usize) -> bool {
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return false;
    }
    let usa_off = rd_u16(rec, 4) as usize;
    let usa_count = rd_u16(rec, 6) as usize;
    if usa_count == 0 || usa_off + usa_count * 2 > rec.len() {
        return false;
    }
    let usn = [rec[usa_off], rec[usa_off + 1]];
    for k in 1..usa_count {
        let end = k * sector;
        if end > rec.len() {
            break;
        }
        if rec[end - 2..end] != usn {
            return false;
        }
        rec[end - 2] = rec[usa_off + 2 * k];
        rec[end - 1] = rec[usa_off + 2 * k + 1];
    }
    true
}

/// Décode les attributs d'un enregistrement (déjà corrigé) dans `raw`.
fn parse_record(rec: &[u8], raw: &mut Raw, is_base: bool) {
    let flags = rd_u16(rec, 22);
    if is_base {
        raw.in_use = flags & 0x1 != 0;
        raw.dir = flags & 0x2 != 0;
    }
    let mut o = rd_u16(rec, 20) as usize;
    let used = (rd_u32(rec, 24) as usize).min(rec.len());
    while o + 16 <= used {
        let ty = rd_u32(rec, o);
        if ty == 0xFFFF_FFFF {
            break;
        }
        let len = rd_u32(rec, o + 4) as usize;
        if len < 16 || o + len > used {
            break;
        }
        let non_res = rec[o + 8] != 0;
        let name_len = rec[o + 9];
        match ty {
            0x10 if !non_res => {
                let vo = o + rd_u16(rec, o + 20) as usize;
                if vo + 36 <= o + len {
                    raw.ctime = filetime_to_unix(rd_i64(rec, vo));
                    raw.mtime = filetime_to_unix(rd_i64(rec, vo + 8));
                    raw.attrs = rd_u32(rec, vo + 32);
                }
            }
            0x30 if !non_res => {
                let vo = o + rd_u16(rec, o + 20) as usize;
                if vo + 66 <= o + len {
                    let n = rec[vo + 64] as usize;
                    let ns = rec[vo + 65];
                    let rank = match ns {
                        1 | 3 => 0,
                        0 => 1,
                        _ => 2,
                    };
                    let parent = rd_u64(rec, vo) & FRN_MASK;
                    let existing = raw.links.iter().position(|l| l.0 == parent);
                    let better = existing.is_none_or(|k| rank < raw.links[k].2);
                    if vo + 66 + n * 2 <= o + len && better {
                        let units: Vec<u16> = rec[vo + 66..vo + 66 + n * 2]
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .collect();
                        let link = (parent, String::from_utf16_lossy(&units), rank);
                        match existing {
                            Some(k) => raw.links[k] = link,
                            None => raw.links.push(link),
                        }
                        raw.fn_size = rd_u64(rec, vo + 48);
                        if raw.mtime == 0 {
                            raw.mtime = filetime_to_unix(rd_i64(rec, vo + 16));
                            raw.ctime = filetime_to_unix(rd_i64(rec, vo + 8));
                        }
                    }
                }
            }
            0x80 if name_len == 0 => {
                if non_res {
                    if len >= 56 && rd_u64(rec, o + 16) == 0 {
                        raw.size = rd_u64(rec, o + 48);
                        raw.has_data = true;
                    }
                } else {
                    raw.size = rd_u32(rec, o + 16) as u64;
                    raw.has_data = true;
                }
            }
            _ => {}
        }
        o += len;
    }
}

/// Décode la liste de « data runs » d'un attribut non résident : (LCN, nombre de clusters).
fn parse_runs(rec: &[u8], attr_off: usize) -> Vec<(u64, u64)> {
    let mut runs = Vec::new();
    let mut o = attr_off + rd_u16(rec, attr_off + 32) as usize;
    let end = attr_off + rd_u32(rec, attr_off + 4) as usize;
    let mut lcn: i64 = 0;
    while o < end.min(rec.len()) {
        let head = rec[o];
        if head == 0 {
            break;
        }
        let len_size = (head & 0x0F) as usize;
        let off_size = (head >> 4) as usize;
        o += 1;
        if o + len_size + off_size > rec.len() || len_size == 0 || len_size > 8 || off_size > 8 {
            break;
        }
        let mut count: u64 = 0;
        for k in 0..len_size {
            count |= (rec[o + k] as u64) << (8 * k);
        }
        o += len_size;
        if off_size == 0 {
            // Run creux (fichier épars) : pas de clusters sur le disque.
            o += off_size;
            continue;
        }
        let mut delta: i64 = 0;
        for k in 0..off_size {
            delta |= (rec[o + k] as i64) << (8 * k);
        }
        // Extension de signe.
        let shift = 64 - 8 * off_size as u32;
        delta = (delta << shift) >> shift;
        o += off_size;
        lcn += delta;
        runs.push((lcn as u64, count));
    }
    runs
}

/// Lit toute la MFT d'un volume et construit la table correspondante.
pub fn read_mft(
    vol: &Volume,
    key: &str,
    cancel: &AtomicBool,
    progress: Option<&(dyn Fn(usize) + Sync)>,
) -> anyhow::Result<VolumeIndex> {
    let nd = vol.ntfs_data()?;
    let journal = vol.journal()?;
    let rec_size = nd.bytes_per_record as usize;
    let cluster = nd.bytes_per_cluster as u64;
    let sector = 512usize;
    anyhow::ensure!(rec_size >= 512 && cluster >= 512, "géométrie NTFS inattendue");

    // Enregistrement 0 : $MFT lui-même, dont l'attribut $DATA décrit l'emplacement de la table.
    let mut rec0 = vec![0u8; rec_size.max(cluster as usize)];
    vol.read_at(nd.mft_start_lcn * cluster, &mut rec0)?;
    let rec0 = &mut rec0[..rec_size];
    anyhow::ensure!(apply_fixup(rec0, sector), "enregistrement $MFT illisible");
    let mut runs = Vec::new();
    {
        let mut o = rd_u16(rec0, 20) as usize;
        while o + 16 <= rec_size {
            let ty = rd_u32(rec0, o);
            let len = rd_u32(rec0, o + 4) as usize;
            if ty == 0xFFFF_FFFF || len < 16 {
                break;
            }
            if ty == 0x80 && rec0[o + 8] != 0 && rec0[o + 9] == 0 {
                runs = parse_runs(rec0, o);
                break;
            }
            o += len;
        }
    }
    anyhow::ensure!(!runs.is_empty(), "emplacement de la MFT introuvable");

    let total_records = (nd.mft_valid_len / rec_size as u64) as usize;
    let mut raws: Vec<Raw> = vec![Raw::default(); total_records];
    let chunk_bytes: u64 = 8 << 20;
    let mut buf = vec![0u8; chunk_bytes as usize];
    let mut rec_no: usize = 0;
    'outer: for (lcn, count) in runs {
        let mut off = lcn * cluster;
        let mut left = count * cluster;
        while left > 0 {
            if cancel.load(Ordering::Relaxed) {
                anyhow::bail!("lecture annulée");
            }
            let n = left.min(chunk_bytes) as usize;
            let got = vol.read_at(off, &mut buf[..n])?;
            if got == 0 {
                break;
            }
            for rec in buf[..got].chunks_exact_mut(rec_size) {
                if rec_no >= total_records {
                    break 'outer;
                }
                if apply_fixup(rec, sector) {
                    let base = rd_u64(rec, 32) & FRN_MASK;
                    if base == 0 {
                        parse_record(rec, &mut raws[rec_no], true);
                    } else if (base as usize) < total_records {
                        // Enregistrement d'extension : ses attributs complètent l'enregistrement de base.
                        let mut tmp = std::mem::take(&mut raws[base as usize]);
                        parse_record(rec, &mut tmp, false);
                        raws[base as usize] = tmp;
                    }
                }
                rec_no += 1;
            }
            if let Some(p) = progress {
                p(rec_no);
            }
            off += got as u64;
            left -= got as u64;
        }
    }

    // Construction de la table : d'abord les entrées, puis les liens de parenté.
    let info = VolumeInfo {
        key: key.to_owned(),
        kind: VolumeKind::Ntfs,
        fs: "NTFS".into(),
        usn_journal_id: journal.id,
        next_usn: journal.next_usn,
        scanned_at: chrono::Utc::now().timestamp(),
    };
    let live = raws.iter().filter(|r| r.in_use).map(|r| r.links.len()).sum();
    let mut v = VolumeIndex::with_capacity(info, &vol.letter, ROOT_RECORD, live);
    let mut pending: Vec<(u32, u64)> = Vec::with_capacity(live);
    for (no, r) in raws.iter_mut().enumerate() {
        let no = no as u64;
        // Les enregistrements 0 à 15 sont des métafichiers ($MFT, $LogFile…), sauf la racine (5).
        if !r.in_use || no < 16 || no == ROOT_RECORD {
            continue;
        }
        if r.links.is_empty() {
            continue;
        }
        let mut fl = flags_of_attrs(r.attrs);
        if r.dir {
            fl |= flag::DIR;
        }
        let size = if r.dir {
            0
        } else if r.has_data {
            r.size
        } else {
            r.fn_size
        };
        // Chaque lien physique est une entrée ; toutes portent le numéro MFT du fichier,
        // ce qui permet au journal USN de les retrouver toutes.
        for (parent, name, _) in std::mem::take(&mut r.links) {
            let idx = v.push(NONE, &name, fl, size, r.mtime, r.ctime, no);
            pending.push((idx, parent));
        }
    }
    drop(raws);
    for (idx, parent) in pending {
        let p = v.idx_of_frn(parent).unwrap_or(NONE);
        v.set_parent(idx, p);
    }
    v.prune_orphans();
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_decoding() {
        // Attribut factice : en-tête de 64 octets, runs à l'offset 64.
        let mut rec = vec![0u8; 128];
        rec[4..8].copy_from_slice(&128u32.to_le_bytes());
        rec[32..34].copy_from_slice(&64u16.to_le_bytes());
        // Run 1 : 0x21 → longueur sur 1 octet (0x18), offset sur 2 octets (0x5634).
        // Run 2 : 0x11 → longueur 0x10, offset relatif -2 (0xFE).
        rec[64..72].copy_from_slice(&[0x21, 0x18, 0x34, 0x56, 0x11, 0x10, 0xFE, 0x00]);
        let runs = parse_runs(&rec, 0);
        assert_eq!(runs, vec![(0x5634, 0x18), (0x5632, 0x10)]);
    }

    /// Lecture réelle de la MFT et du journal USN de C: (droits administrateur requis).
    /// Lancé en CI Windows : `cargo test -p findwren-core -- --ignored`.
    #[test]
    #[ignore]
    fn reads_system_volume_and_journal() {
        let vol = Volume::open("C:").expect("ouverture de C: (administrateur ?)");
        let cancel = AtomicBool::new(false);
        let t0 = std::time::Instant::now();
        let v = read_mft(&vol, "C:", &cancel, None).expect("lecture de la MFT");
        eprintln!("MFT de C: : {} entrées en {:?}", v.live(), t0.elapsed());
        assert!(v.live() > 10_000);
        let sys32 = v.resolve_components(&["Windows", "System32"]).expect("C:\\Windows\\System32");
        assert!(v.is_dir(sys32));
        // cmd.exe est un lien physique vers WinSxS : il doit apparaître sous System32.
        let cmd = v.resolve_components(&["Windows", "System32", "cmd.exe"]).expect("cmd.exe");
        assert!(v.size(cmd) > 10_000, "taille lue : {}", v.size(cmd));
        assert!(v.mtime(cmd) > 1_000_000_000);
        // Ses liens physiques (WinSxS…) portent le même numéro MFT et sont tous retrouvés.
        let links = v.links_of_frn(v.frn(cmd));
        eprintln!("cmd.exe : {} liens physiques", links.len());
        assert!(links.contains(&cmd));
        assert!(links.iter().all(|&l| v.size(l) == v.size(cmd)));

        // Le journal voit la création d'un fichier.
        let j = vol.journal().unwrap();
        let dir = std::env::temp_dir();
        let name = format!("findwren-usn-{}.txt", std::process::id());
        std::fs::write(dir.join(&name), b"bonjour").unwrap();
        let mut buf = vec![0u8; 256 * 1024];
        let mut start = j.next_usn;
        let mut seen = false;
        for _ in 0..20 {
            let (next, recs) = vol.read_journal(j.id, start, &mut buf).unwrap();
            if let Some(r) = recs.iter().find(|r| r.name == name && r.reason & reason::FILE_CREATE != 0) {
                seen = true;
                // Le dossier parent se retrouve à partir de son numéro MFT complet
                // (rattachement des créations dont le dossier est inconnu de l'index).
                let got = vol.path_of_id(r.parent_raw).expect("chemin du dossier temporaire");
                let want = std::fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
                let want = want.trim_start_matches(r"\\?\").split_once('\\').map_or("", |(_, r)| r).to_owned();
                assert!(got.eq_ignore_ascii_case(&want), "{got} ≠ {want}");
                break;
            }
            start = next;
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = std::fs::remove_file(dir.join(&name));
        assert!(seen, "création non vue dans le journal USN");
    }

    #[test]
    fn filetime() {
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), 0);
    }
}
