// Colonnes de la liste de résultats : affichage, ordre et largeur mémorisés dans les préférences.
import type { Row, SortKey } from './api';
import { typeStyle } from './filetypes';
import { fmtDate, fmtSize, prettyDir } from './format';

export type ColId = 'name' | 'path' | 'size' | 'mtime' | 'ctime' | 'type' | 'ext' | 'attrs';

export interface ColDef {
  label: string;
  sort: SortKey;
  right?: boolean;
  width: number;
  min: number;
}

export const COLUMNS: Record<ColId, ColDef> = {
  name: { label: 'Nom', sort: 'name', width: 0, min: 200 },
  path: { label: 'Emplacement', sort: 'path', width: 300, min: 120 },
  size: { label: 'Taille', sort: 'size', right: true, width: 90, min: 70 },
  mtime: { label: 'Modifié', sort: 'mtime', width: 140, min: 100 },
  ctime: { label: 'Créé', sort: 'ctime', width: 140, min: 100 },
  type: { label: 'Type', sort: 'type', width: 140, min: 80 },
  ext: { label: 'Extension', sort: 'ext', width: 90, min: 60 },
  attrs: { label: 'Attributs', sort: 'attrib', width: 80, min: 60 },
};

export const ALL_COLS = Object.keys(COLUMNS) as ColId[];

export interface ColState {
  id: ColId;
  width: number;
}

export const DEFAULT_COLS: ColState[] = [
  { id: 'name', width: 0 },
  { id: 'path', width: 300 },
  { id: 'size', width: 90 },
  { id: 'mtime', width: 140 },
];

/** Colonnes valides à partir des préférences enregistrées (le nom est toujours présent). */
export function normalizeCols(raw: unknown): ColState[] {
  if (!Array.isArray(raw)) return DEFAULT_COLS.map((c) => ({ ...c }));
  const seen = new Set<string>();
  const out: ColState[] = [];
  for (const c of raw as Partial<ColState>[]) {
    if (!c || typeof c.id !== 'string' || !(c.id in COLUMNS) || seen.has(c.id)) continue;
    seen.add(c.id);
    const def = COLUMNS[c.id as ColId];
    out.push({ id: c.id as ColId, width: Math.max(def.min, Number(c.width) || def.width) });
  }
  if (!seen.has('name')) out.unshift({ id: 'name', width: 0 });
  return out;
}

/** Modèle de grille CSS : le nom prend la place restante. */
export function gridTemplate(cols: ColState[]): string {
  return cols.map((c) => (c.id === 'name' ? `minmax(${COLUMNS.name.min}px, 1fr)` : `${c.width}px`)).join(' ');
}

export function minWidth(cols: ColState[]): number {
  return cols.reduce((n, c) => n + (c.id === 'name' ? COLUMNS.name.min : c.width) + 14, 32);
}

/** Texte d'une cellule (hors colonne « Nom », rendue à part). */
export function cellText(r: Row, id: ColId): string {
  switch (id) {
    case 'path':
      return prettyDir(r.dir);
    case 'size':
      return r.is_dir ? '—' : fmtSize(r.size);
    case 'mtime':
      return fmtDate(r.mtime);
    case 'ctime':
      return fmtDate(r.ctime);
    case 'type':
      return typeStyle(r).label;
    case 'ext':
      return r.ext ? `.${r.ext}` : '';
    case 'attrs':
      return [r.is_dir ? 'D' : '', r.hidden ? 'H' : '', r.system ? 'S' : ''].join('') || '—';
    default:
      return r.name;
  }
}
