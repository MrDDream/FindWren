// Couleurs et libellés par type de fichier (repris du design).
import type { BigCategory, Category, Row } from './api';

interface TypeStyle {
  c: string; // couleur du badge
  soft: string; // fond doux (aperçu, grille)
  label: string;
}

const S = (c: string, soft: string, label: string): TypeStyle => ({ c, soft, label });

const BY_EXT: Record<string, TypeStyle> = {
  pdf: S('#C0262D', '#FDECEC', 'Document PDF'),
  doc: S('#2B57D9', '#EAF0FF', 'Document Word'),
  docx: S('#2B57D9', '#EAF0FF', 'Document Word'),
  rtf: S('#2B57D9', '#EAF0FF', 'Document RTF'),
  odt: S('#0F766E', '#E3F5F2', 'Document OpenDocument'),
  ods: S('#0F766E', '#E3F5F2', 'Classeur OpenDocument'),
  odp: S('#0F766E', '#E3F5F2', 'Présentation OpenDocument'),
  xls: S('#17803D', '#E6F5EC', 'Classeur Excel'),
  xlsx: S('#17803D', '#E6F5EC', 'Classeur Excel'),
  csv: S('#17803D', '#E6F5EC', 'Fichier CSV'),
  ppt: S('#C2410C', '#FFF0E6', 'Présentation PowerPoint'),
  pptx: S('#C2410C', '#FFF0E6', 'Présentation PowerPoint'),
  txt: S('#4B5563', '#EFF1F4', 'Document texte'),
  md: S('#4B5563', '#EFF1F4', 'Document Markdown'),
  log: S('#4B5563', '#EFF1F4', 'Fichier journal'),
  yml: S('#4B5563', '#EFF1F4', 'Configuration YAML'),
  yaml: S('#4B5563', '#EFF1F4', 'Configuration YAML'),
  json: S('#4B5563', '#EFF1F4', 'Fichier JSON'),
  sh: S('#4B5563', '#EFF1F4', 'Script shell'),
  py: S('#7A5800', '#FBF4DA', 'Script Python'),
  js: S('#7A5800', '#FBF4DA', 'Script JavaScript'),
  ts: S('#2B57D9', '#EAF0FF', 'Script TypeScript'),
  rs: S('#B4400A', '#FFF0E6', 'Source Rust'),
  png: S('#7E22CE', '#F3EBFD', 'Image PNG'),
  jpg: S('#7E22CE', '#F3EBFD', 'Image JPEG'),
  jpeg: S('#7E22CE', '#F3EBFD', 'Image JPEG'),
  gif: S('#7E22CE', '#F3EBFD', 'Image GIF'),
  webp: S('#7E22CE', '#F3EBFD', 'Image WebP'),
  svg: S('#7E22CE', '#F3EBFD', 'Image SVG'),
  heic: S('#7E22CE', '#F3EBFD', 'Image HEIC'),
  bmp: S('#7E22CE', '#F3EBFD', 'Image BMP'),
  mp4: S('#BE185D', '#FCEAF3', 'Vidéo MP4'),
  mkv: S('#BE185D', '#FCEAF3', 'Vidéo Matroska'),
  avi: S('#BE185D', '#FCEAF3', 'Vidéo AVI'),
  mov: S('#BE185D', '#FCEAF3', 'Vidéo QuickTime'),
  mp3: S('#BE185D', '#FCEAF3', 'Audio MP3'),
  flac: S('#BE185D', '#FCEAF3', 'Audio FLAC'),
  wav: S('#BE185D', '#FCEAF3', 'Audio WAV'),
  m3u: S('#BE185D', '#FCEAF3', 'Liste de lecture'),
  zip: S('#B4400A', '#FFF0E6', 'Archive ZIP'),
  '7z': S('#B4400A', '#FFF0E6', 'Archive 7-Zip'),
  rar: S('#B4400A', '#FFF0E6', 'Archive RAR'),
  zst: S('#B4400A', '#FFF0E6', 'Archive Zstandard'),
  gz: S('#B4400A', '#FFF0E6', 'Archive GZip'),
  tar: S('#B4400A', '#FFF0E6', 'Archive TAR'),
  iso: S('#0E7490', '#E3F5F7', 'Image disque ISO'),
  vhdx: S('#2F5BEA', '#EAF0FF', 'Disque virtuel'),
  vhd: S('#2F5BEA', '#EAF0FF', 'Disque virtuel'),
  vmdk: S('#2F5BEA', '#EAF0FF', 'Disque virtuel'),
  sys: S('#5F6876', '#EFF1F4', 'Fichier système'),
  pak: S('#17803D', '#E6F5EC', 'Données de jeu'),
  exe: S('#2B57D9', '#EAF0FF', 'Application'),
  msi: S('#2B57D9', '#EAF0FF', 'Installateur Windows'),
  lnk: S('#2B57D9', '#EAF0FF', 'Raccourci'),
};

const BY_CAT: Record<Category, TypeStyle> = {
  doc: S('#2B57D9', '#EAF0FF', 'Document'),
  img: S('#7E22CE', '#F3EBFD', 'Image'),
  audio: S('#BE185D', '#FCEAF3', 'Audio'),
  video: S('#BE185D', '#FCEAF3', 'Vidéo'),
  code: S('#4B5563', '#EFF1F4', 'Code'),
  arc: S('#B4400A', '#FFF0E6', 'Archive'),
  app: S('#2B57D9', '#EAF0FF', 'Application'),
  dir: S('#B7791F', '#FDF4E1', 'Dossier'),
  other: S('#5F6876', '#EFF1F4', 'Fichier'),
};

export function typeStyle(r: Pick<Row, 'ext' | 'cat' | 'is_dir'>): TypeStyle {
  if (r.is_dir) return BY_CAT.dir;
  const s = BY_EXT[r.ext];
  if (s) return s;
  const base = BY_CAT[r.cat] ?? BY_CAT.other;
  return r.ext ? { ...base, label: `Fichier ${r.ext.toUpperCase()}` } : base;
}

/** Texte du badge : extension en majuscules, 4 caractères au plus. */
export function badge(r: Pick<Row, 'ext' | 'is_dir'>): string {
  if (r.is_dir) return 'DIR';
  return (r.ext || 'FIC').slice(0, 4).toUpperCase();
}

/** Familles du menu « Type » (Audio et vidéo regroupés comme dans le design). */
export const TYPE_GROUPS: { id: string; label: string; cats: Category[] }[] = [
  { id: 'doc', label: 'Documents', cats: ['doc'] },
  { id: 'img', label: 'Images', cats: ['img'] },
  { id: 'media', label: 'Audio et vidéo', cats: ['audio', 'video'] },
  { id: 'code', label: 'Code et journaux', cats: ['code'] },
  { id: 'arc', label: 'Archives', cats: ['arc'] },
  { id: 'app', label: 'Applications', cats: ['app'] },
  { id: 'dir', label: 'Dossiers', cats: ['dir'] },
];

/** Familles de l'onglet « Gros fichiers ». */
export const BIG_CATS: { id: BigCategory; label: string; color: string }[] = [
  { id: 'arc', label: 'Archives et sauvegardes', color: '#B4400A' },
  { id: 'vm', label: 'Disques virtuels', color: '#2F5BEA' },
  { id: 'sys', label: 'Fichiers système', color: '#5F6876' },
  { id: 'game', label: 'Jeux', color: '#17803D' },
  { id: 'video', label: 'Vidéos', color: '#BE185D' },
  { id: 'iso', label: 'Images ISO', color: '#0E7490' },
  { id: 'other', label: 'Autres', color: '#9AA2AE' },
];

export const ACCENTS = [
  { name: 'Bleu', light: '#2F5BEA', dark: '#7C9CFF' },
  { name: 'Sarcelle', light: '#0E7490', dark: '#3CC4DC' },
  { name: 'Vert', light: '#17803D', dark: '#4ADE80' },
  { name: 'Orange', light: '#C2410C', dark: '#FB923C' },
  { name: 'Violet', light: '#7E22CE', dark: '#C084FC' },
];
