//! Indexation plein texte des documents (option « Indexer le contenu des documents »).
//!
//! Formats : texte brut, Markdown, CSV, journaux, HTML/XML, RTF, PDF, Word (docx), OpenDocument (odt).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use parking_lot::Mutex;
use tantivy::collector::TopDocs;
use tantivy::query::QueryParser;
use tantivy::schema::{Field, IndexRecordOption, Schema, TextFieldIndexing, TextOptions, Value, STORED, STRING};
use tantivy::tokenizer::{AsciiFoldingFilter, LowerCaser, RemoveLongFilter, SimpleTokenizer, TextAnalyzer};
use tantivy::{doc, Index as TIndex, IndexReader, IndexWriter, ReloadPolicy, TantivyDocument, Term};

use crate::categories::{extension_of, is_content_indexable};
use crate::index::to_lower_same_len;

const TOKENIZER: &str = "fr_plie";
const MAX_TEXT_BYTES: usize = 2 << 20;
const MAX_FILE_BYTES: u64 = 64 << 20;

pub struct ContentIndex {
    index: TIndex,
    reader: IndexReader,
    writer: Mutex<IndexWriter>,
    f_path: Field,
    f_body: Field,
    /// Chemin (minuscules) → date de modification indexée.
    state: Mutex<HashMap<String, i64>>,
    state_file: PathBuf,
}

fn schema() -> (Schema, Field, Field) {
    let mut sb = Schema::builder();
    let f_path = sb.add_text_field("path", STRING | STORED);
    let body = TextOptions::default().set_indexing_options(
        TextFieldIndexing::default()
            .set_tokenizer(TOKENIZER)
            .set_index_option(IndexRecordOption::WithFreqsAndPositions),
    );
    let f_body = sb.add_text_field("body", body);
    (sb.build(), f_path, f_body)
}

impl ContentIndex {
    pub fn open(dir: &Path) -> anyhow::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let (schema, f_path, f_body) = schema();
        let mmap = tantivy::directory::MmapDirectory::open(dir)?;
        let index = TIndex::open_or_create(mmap, schema)?;
        index.tokenizers().register(
            TOKENIZER,
            TextAnalyzer::builder(SimpleTokenizer::default())
                .filter(RemoveLongFilter::limit(40))
                .filter(LowerCaser)
                .filter(AsciiFoldingFilter)
                .build(),
        );
        let reader = index.reader_builder().reload_policy(ReloadPolicy::OnCommitWithDelay).try_into()?;
        let writer = index.writer(64_000_000)?;
        let state_file = dir.join("etat.json");
        let state = std::fs::read(&state_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(ContentIndex {
            index,
            reader,
            writer: Mutex::new(writer),
            f_path,
            f_body,
            state: Mutex::new(state),
            state_file,
        })
    }

    pub fn documents(&self) -> usize {
        self.state.lock().len()
    }

    /// Met l'index à jour à partir de la liste (chemin, date de modification, taille) des fichiers
    /// candidats. Les documents absents de la liste sont retirés, sauf ceux situés sous `keep`
    /// (racines en minuscules des volumes momentanément absents). Renvoie le nombre de documents (ré)indexés.
    pub fn update(
        &self,
        files: Vec<(String, i64, u64)>,
        keep: &[String],
        cancel: &AtomicBool,
        progress: &(dyn Fn(usize, usize) + Sync),
    ) -> anyhow::Result<usize> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(0);
        }
        let wanted: HashSet<String> = files.iter().map(|(p, _, _)| to_lower_same_len(p)).collect();
        let mut writer = self.writer.lock();
        // Documents disparus. Une liste vide vient d'une recherche interrompue ou d'un index pas encore
        // prêt : on ne purge rien plutôt que de tout effacer.
        if !wanted.is_empty() {
            let gone: Vec<String> = self
                .state
                .lock()
                .keys()
                .filter(|k| !wanted.contains(*k) && !keep.iter().any(|r| k.starts_with(r.as_str())))
                .cloned()
                .collect();
            for g in &gone {
                writer.delete_term(Term::from_field_text(self.f_path, g));
                self.state.lock().remove(g);
            }
        }
        let todo: Vec<&(String, i64, u64)> = files
            .iter()
            .filter(|(p, m, s)| *s <= MAX_FILE_BYTES && self.state.lock().get(&to_lower_same_len(p)) != Some(m))
            .collect();
        let total = todo.len();
        let mut n = 0;
        for (k, (path, mtime, _)) in todo.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let key = to_lower_same_len(path);
            writer.delete_term(Term::from_field_text(self.f_path, &key));
            if let Some(text) = extract_text(Path::new(path)) {
                writer.add_document(doc!(self.f_path => key.clone(), self.f_body => text))?;
                n += 1;
            }
            self.state.lock().insert(key, *mtime);
            if k % 200 == 199 {
                writer.commit()?;
                self.save_state();
                progress(k + 1, total);
            }
        }
        writer.commit()?;
        self.save_state();
        progress(total, total);
        Ok(n)
    }

    fn save_state(&self) {
        if let Ok(b) = serde_json::to_vec(&*self.state.lock()) {
            let _ = crate::util::write_atomic(&self.state_file, &b);
        }
    }

    /// Chemins (minuscules) des documents contenant le texte.
    pub fn search(&self, text: &str, limit: usize) -> anyhow::Result<HashSet<String>> {
        self.reader.reload()?;
        let searcher = self.reader.searcher();
        let mut qp = QueryParser::for_index(&self.index, vec![self.f_body]);
        qp.set_conjunction_by_default();
        let (q, _errors) = qp.parse_query_lenient(text);
        let top = searcher.search(&*q, &TopDocs::with_limit(limit))?;
        let mut out = HashSet::new();
        for (_, addr) in top {
            let d: TantivyDocument = searcher.doc(addr)?;
            if let Some(p) = d.get_first(self.f_path).and_then(|v| v.as_str()) {
                out.insert(p.to_owned());
            }
        }
        Ok(out)
    }

    /// Vide complètement l'index de contenu.
    pub fn clear(&self) -> anyhow::Result<()> {
        let mut w = self.writer.lock();
        w.delete_all_documents()?;
        w.commit()?;
        self.state.lock().clear();
        self.save_state();
        Ok(())
    }
}

/// Extrait le texte d'un document. `None` si le format n'est pas pris en charge ou illisible.
pub fn extract_text(path: &Path) -> Option<String> {
    let name = to_lower_same_len(&path.file_name()?.to_string_lossy());
    let ext = extension_of(&name).to_owned();
    if !is_content_indexable(&ext) {
        return None;
    }
    let mut text = match ext.as_str() {
        "pdf" => {
            let p = path.to_path_buf();
            // pdf-extract peut paniquer sur des fichiers malformés.
            std::panic::catch_unwind(move || pdf_extract::extract_text(&p).ok()).ok().flatten()?
        }
        "docx" => xml_in_zip(path, "word/document.xml", b"w:p")?,
        "odt" => xml_in_zip(path, "content.xml", b"text:p")?,
        "html" | "htm" | "xml" => strip_tags(&read_text(path)?),
        "rtf" => strip_rtf(&read_text(path)?),
        _ => read_text(path)?,
    };
    if text.len() > MAX_TEXT_BYTES {
        let mut end = MAX_TEXT_BYTES;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    Some(text)
}

fn read_text(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    f.by_ref().take(MAX_TEXT_BYTES as u64).read_to_end(&mut buf).ok()?;
    // UTF-16 avec BOM (fréquent sous Windows).
    if buf.len() >= 2 && buf[0] == 0xFF && buf[1] == 0xFE {
        let units: Vec<u16> = buf[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn xml_in_zip(path: &Path, entry: &str, para: &[u8]) -> Option<String> {
    use quick_xml::events::Event;
    let f = std::fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(f).ok()?;
    let mut xml = String::new();
    zip.by_name(entry).ok()?.take(32 << 20).read_to_string(&mut xml).ok()?;
    let mut reader = quick_xml::Reader::from_str(&xml);
    let mut out = String::new();
    loop {
        match reader.read_event() {
            Ok(Event::Text(t)) => {
                if let Ok(s) = t.unescape() {
                    out.push_str(&s);
                }
            }
            Ok(Event::End(e)) if e.name().as_ref() == para => out.push('\n'),
            Ok(Event::Empty(e)) if e.name().as_ref() == b"w:tab" || e.name().as_ref() == b"text:s" => out.push(' '),
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        if out.len() > MAX_TEXT_BYTES {
            break;
        }
    }
    Some(out)
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len() / 2);
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn strip_rtf(s: &str) -> String {
    let mut out = String::with_capacity(s.len() / 2);
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // Mot de contrôle : \motNNN suivi d'un espace facultatif.
                while chars.peek().is_some_and(|c| c.is_ascii_alphanumeric() || *c == '-') {
                    chars.next();
                }
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
            }
            '{' | '}' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_and_search_text() {
        let dir = tempfile::tempdir().unwrap();
        let docs = dir.path().join("docs");
        std::fs::create_dir_all(&docs).unwrap();
        let a = docs.join("compte-rendu.md");
        let b = docs.join("notes.txt");
        std::fs::write(&a, "# Réunion\nLe budget prévisionnel est validé.").unwrap();
        std::fs::write(&b, "Liste de courses : pain, café.").unwrap();
        let ci = ContentIndex::open(&dir.path().join("idx")).unwrap();
        let files = vec![(a.to_string_lossy().into_owned(), 1, 10), (b.to_string_lossy().into_owned(), 1, 10)];
        let cancel = AtomicBool::new(false);
        assert_eq!(ci.update(files.clone(), &[], &cancel, &|_, _| {}).unwrap(), 2);
        // Rien à refaire la seconde fois.
        assert_eq!(ci.update(files, &[], &cancel, &|_, _| {}).unwrap(), 0);
        let hits = ci.search("previsionnel", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits.iter().next().unwrap().ends_with("compte-rendu.md"));
        assert!(ci.search("\"pain café\"", 10).unwrap().len() == 1);
    }

    #[test]
    fn strips_markup() {
        assert_eq!(
            strip_tags("<p>Bonjour <b>toi</b></p>").split_whitespace().collect::<Vec<_>>(),
            vec!["Bonjour", "toi"]
        );
        assert!(strip_rtf(r"{\rtf1\ansi Bonjour \b monde\b0}").contains("Bonjour monde"));
    }
}
