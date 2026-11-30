// Actions sur les fichiers, partagées par toutes les vues.
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { ask, open as openDialog } from '@tauri-apps/plugin-dialog';
import { api, type Row } from './api';
import { store } from './app.svelte';
import { fmtSize, plural } from './format';

function fail(e: unknown) {
  store.toast(typeof e === 'string' ? e : (e as Error)?.message ?? String(e), 'error');
}

export async function openFile(path: string) {
  try {
    await api.open(path);
  } catch (e) {
    fail(e);
  }
}

export async function reveal(path: string) {
  try {
    await api.reveal(path);
  } catch (e) {
    fail(e);
  }
}

export async function openWith(path: string) {
  try {
    await api.openWith(path);
  } catch (e) {
    fail(e);
  }
}

export async function copyPath(path: string) {
  try {
    await writeText(path);
    store.toast('Chemin copié');
  } catch (e) {
    fail(e);
  }
}

export async function copyImage(path: string) {
  try {
    await api.copyImage(path);
    store.toast('Image copiée');
  } catch (e) {
    fail(e);
  }
}

/** Met à la corbeille après confirmation. Renvoie les chemins supprimés. */
export async function trash(paths: string[], totalBytes?: number): Promise<string[]> {
  if (!paths.length) return [];
  const what = paths.length === 1 ? `« ${paths[0].split(/[\\/]/).pop()} »` : plural(paths.length, 'élément', 'éléments');
  const size = totalBytes ? ` (${fmtSize(totalBytes)})` : '';
  const ok = await ask(`Mettre ${what}${size} à la corbeille ?\nVous pourrez les restaurer depuis la corbeille de Windows.`, {
    title: 'FindWren',
    kind: 'warning',
    okLabel: 'Mettre à la corbeille',
    cancelLabel: 'Annuler',
  });
  if (!ok) return [];
  try {
    const rep = await api.trash(paths);
    if (rep.failed.length) store.toast(`${plural(rep.failed.length, 'élément', 'éléments')} non supprimé(s) : ${rep.failed[0][1]}`, 'error');
    if (rep.done.length) store.toast(`${plural(rep.done.length, 'élément mis', 'éléments mis')} à la corbeille`);
    return rep.done;
  } catch (e) {
    fail(e);
    return [];
  }
}

/** Déplace vers un dossier choisi. Renvoie les chemins déplacés. */
export async function moveTo(paths: string[]): Promise<string[]> {
  if (!paths.length) return [];
  const dest = await openDialog({ directory: true, title: 'Déplacer vers…' });
  if (!dest || Array.isArray(dest)) return [];
  try {
    const rep = await api.move(paths, dest);
    if (rep.failed.length) store.toast(`Déplacement impossible : ${rep.failed[0][1]}`, 'error');
    if (rep.done.length) store.toast(`${plural(rep.done.length, 'élément déplacé', 'éléments déplacés')}`);
    return rep.done;
  } catch (e) {
    fail(e);
    return [];
  }
}

export async function rename(row: Row, name: string): Promise<boolean> {
  try {
    await api.rename(row.path, name);
    store.toast('Élément renommé');
    return true;
  } catch (e) {
    fail(e);
    return false;
  }
}
