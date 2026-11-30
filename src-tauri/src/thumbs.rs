//! Vignettes servies par le protocole `thumb://`, avec cache disque.
//!
//! - Sous Windows, elles viennent du Shell (`IShellItemImageFactory`) : photos, vidéos, PDF,
//!   documents Office, HEIC/RAW selon les extensions installées, icônes des programmes.
//! - Ailleurs (et en repli), la crate `image` décode les images courantes, orientation EXIF comprise.
//! - Les demandes les plus récentes sont servies d'abord : en faisant défiler une grille, les
//!   vignettes visibles passent avant celles qui viennent de disparaître de l'écran.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use parking_lot::{Condvar, Mutex};
use xxhash_rust::xxh3::xxh3_64;

/// Taille maximale du côté le plus long.
pub const DEFAULT_SIZE: u32 = 320;
/// Au-delà, les plus anciennes vignettes du cache sont supprimées.
const CACHE_MAX: u64 = 500 << 20;
const CACHE_TARGET: u64 = 400 << 20;
/// Demandes en attente au-delà desquelles les plus anciennes sont abandonnées.
const QUEUE_MAX: usize = 300;

/// Vignette encodée.
pub struct Thumb {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

/// Travail en file : appelé avec `true` s'il est abandonné (file saturée).
type Job = Box<dyn FnOnce(bool) + Send>;

struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
}

pub struct Thumbs {
    dir: PathBuf,
    queue: Arc<Queue>,
}

impl Thumbs {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let queue = Arc::new(Queue { jobs: Mutex::new(VecDeque::new()), ready: Condvar::new() });
        for i in 0..3 {
            let q = queue.clone();
            let _ = std::thread::Builder::new().name(format!("findwren-vignette-{i}")).spawn(move || {
                #[cfg(windows)]
                shell::init_thread();
                loop {
                    let job = {
                        let mut jobs = q.jobs.lock();
                        while jobs.is_empty() {
                            q.ready.wait(&mut jobs);
                        }
                        // La plus récente d'abord.
                        jobs.pop_back()
                    };
                    if let Some(job) = job {
                        job(false);
                    }
                }
            });
        }
        let d = dir.clone();
        let _ = std::thread::Builder::new().name("findwren-vignettes-purge".into()).spawn(move || purge(&d));
        Thumbs { dir, queue }
    }

    /// Met un travail en file (servi en priorité sur les plus anciens).
    pub fn spawn(&self, job: impl FnOnce(bool) + Send + 'static) {
        let dropped = {
            let mut jobs = self.queue.jobs.lock();
            jobs.push_back(Box::new(job));
            if jobs.len() > QUEUE_MAX {
                jobs.pop_front()
            } else {
                None
            }
        };
        self.queue.ready.notify_one();
        if let Some(old) = dropped {
            old(true);
        }
    }

    /// Vignette d'un fichier (depuis le cache ou en la calculant).
    pub fn get(&self, path: &Path, size: u32) -> Option<Thumb> {
        let md = std::fs::metadata(path).ok()?;
        let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        let key = format!("{}|{}|{}|{}", path.display(), md.len(), mtime, size);
        let base = self.dir.join(format!("{:016x}", xxh3_64(key.as_bytes())));
        for (ext, mime) in [("jpg", "image/jpeg"), ("png", "image/png")] {
            if let Ok(bytes) = std::fs::read(base.with_extension(ext)) {
                return Some(Thumb { bytes, mime });
            }
        }
        if md.is_dir() {
            return None;
        }
        let img = make(path, size)?;
        let thumb = encode(img)?;
        let ext = if thumb.mime == "image/png" { "png" } else { "jpg" };
        let _ = std::fs::write(base.with_extension(ext), &thumb.bytes);
        Some(thumb)
    }

    /// Vide le cache.
    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::create_dir_all(&self.dir);
    }
}

/// Supprime les vignettes les plus anciennes quand le cache dépasse sa taille maximale.
fn purge(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= CACHE_MAX {
        return;
    }
    files.sort_by_key(|f| f.0);
    for (_, len, p) in files {
        if total <= CACHE_TARGET {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
    log::info!("cache des vignettes réduit à {} Mo", total >> 20);
}

/// Image réduite à `size` (côté le plus long), en RGBA.
fn make(path: &Path, size: u32) -> Option<RgbaImage> {
    #[cfg(windows)]
    if let Some(img) = shell::thumbnail(path, size) {
        return Some(img);
    }
    let mut dec = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let orientation = dec.orientation().ok();
    let mut img = DynamicImage::from_decoder(dec).ok()?;
    // Photos de téléphone : pivotées d'après leurs métadonnées EXIF.
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some(img.thumbnail(size, size).to_rgba8())
}

/// JPEG pour les images opaques, PNG quand il y a de la transparence (icônes, PNG détourés).
fn encode(img: RgbaImage) -> Option<Thumb> {
    let mut out = Vec::new();
    if img.pixels().any(|p| p[3] < 255) {
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
        return Some(Thumb { bytes: out, mime: "image/png" });
    }
    let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    enc.encode_image(&rgb).ok()?;
    Some(Thumb { bytes: out, mime: "image/jpeg" })
}

/// Décode le chemin d'une URL `thumb://localhost/<chemin encodé>?s=<taille>&m=<date>`.
/// (`m` ne sert qu'à changer l'URL quand le fichier change, pour contourner le cache du navigateur.)
pub fn parse_uri(uri: &tauri::http::Uri) -> Option<(PathBuf, u32)> {
    let raw = uri.path().trim_start_matches('/');
    let path = percent_encoding::percent_decode_str(raw).decode_utf8().ok()?.into_owned();
    let size = uri
        .query()
        .and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("s=")))
        .and_then(|s| s.parse().ok())
        .unwrap_or(DEFAULT_SIZE)
        .clamp(32, 1024);
    Some((PathBuf::from(path), size))
}

#[cfg(windows)]
mod shell {
    //! Vignettes du Shell Windows.

    use std::path::Path;

    use image::RgbaImage;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::SIZE;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DIB_RGB_COLORS, HBITMAP, RGBQUAD,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
        SIIGBF_THUMBNAILONLY,
    };

    /// Chaque thread de vignettes a son appartement COM.
    pub fn init_thread() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
    }

    /// Types dont l'icône est la meilleure image (programmes, raccourcis, icônes).
    fn icon_type(path: &Path) -> bool {
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        matches!(ext.as_str(), "exe" | "lnk" | "ico" | "msi" | "appx" | "msix" | "url" | "cpl" | "scr")
    }

    pub fn thumbnail(path: &Path, size: u32) -> Option<RgbaImage> {
        let wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain(Some(0)).collect();
        let factory: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()? };
        let sz = SIZE { cx: size as i32, cy: size as i32 };
        // Vraie vignette d'abord ; l'icône seulement pour les programmes (sinon l'interface
        // garde ses propres icônes de type de fichier).
        let flags =
            if icon_type(path) { SIIGBF_ICONONLY } else { SIIGBF(SIIGBF_THUMBNAILONLY.0 | SIIGBF_BIGGERSIZEOK.0) };
        let hbm = unsafe { factory.GetImage(sz, flags).ok()? };
        let img = to_rgba(hbm);
        unsafe {
            let _ = DeleteObject(hbm.into());
        }
        let img = img?;
        // Le Shell peut renvoyer plus grand que demandé (BIGGERSIZEOK) : on réduit.
        if img.width() > size || img.height() > size {
            Some(image::DynamicImage::ImageRgba8(img).thumbnail(size, size).to_rgba8())
        } else {
            Some(img)
        }
    }

    /// Bitmap GDI 32 bits → RGBA (alpha prémultiplié par le Shell, ramené en alpha direct).
    fn to_rgba(hbm: HBITMAP) -> Option<RgbaImage> {
        let mut bm: BITMAP = unsafe { std::mem::zeroed() };
        let got =
            unsafe { GetObjectW(hbm.into(), std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _)) };
        if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth as u32, bm.bmHeight as u32);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // lignes de haut en bas
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            bmiColors: [RGBQUAD::default(); 1],
        };
        let mut px = vec![0u8; (w * h * 4) as usize];
        let lines = unsafe {
            let dc = CreateCompatibleDC(None);
            let n = GetDIBits(dc, hbm, 0, h, Some(px.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
            let _ = DeleteDC(dc);
            n
        };
        if lines == 0 {
            return None;
        }
        // Image sans canal alpha (alpha partout à 0) : opaque.
        let has_alpha = px.chunks_exact(4).any(|p| p[3] != 0);
        for p in px.chunks_exact_mut(4) {
            let (b, g, r, a) = (p[0], p[1], p[2], p[3]);
            if !has_alpha {
                p.copy_from_slice(&[r, g, b, 255]);
            } else if a == 0 {
                p.copy_from_slice(&[0, 0, 0, 0]);
            } else {
                let un = |c: u8| ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8;
                p.copy_from_slice(&[un(r), un(g), un(b), a]);
            }
        }
        RgbaImage::from_raw(w, h, px)
    }
}
