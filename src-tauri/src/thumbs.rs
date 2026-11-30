//! Vignettes d'images servies par le protocole `thumb://` (cache disque en JPEG).

use std::path::{Path, PathBuf};

use image::ImageReader;
use xxhash_rust::xxh3::xxh3_64;

/// Taille maximale du côté le plus long.
pub const DEFAULT_SIZE: u32 = 320;

pub struct Thumbs {
    dir: PathBuf,
    pool: rayon::ThreadPool,
}

impl Thumbs {
    pub fn new(dir: PathBuf) -> Self {
        let _ = std::fs::create_dir_all(&dir);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(4)
            .thread_name(|i| format!("findwren-vignette-{i}"))
            .build()
            .expect("pool de vignettes");
        Thumbs { dir, pool }
    }

    pub fn spawn(&self, job: impl FnOnce() + Send + 'static) {
        self.pool.spawn(job);
    }

    /// Renvoie le JPEG de la vignette (depuis le cache ou en le calculant).
    pub fn get(&self, path: &Path, size: u32) -> Option<Vec<u8>> {
        let md = std::fs::metadata(path).ok()?;
        let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
        let key = format!("{}|{}|{}|{}", path.display(), md.len(), mtime, size);
        let file = self.dir.join(format!("{:016x}.jpg", xxh3_64(key.as_bytes())));
        if let Ok(b) = std::fs::read(&file) {
            return Some(b);
        }
        let img = ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
        let thumb = img.thumbnail(size, size).to_rgb8();
        let mut out = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
        enc.encode_image(&thumb).ok()?;
        let _ = std::fs::write(&file, &out);
        Some(out)
    }

    /// Vide le cache.
    pub fn clear(&self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::create_dir_all(&self.dir);
    }
}

/// Décode le chemin d'une URL `thumb://localhost/<chemin encodé>?s=<taille>`.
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
