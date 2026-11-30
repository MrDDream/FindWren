// Actions sur les fichiers, partagées par toutes les vues.
import { Channel, invoke } from '@tauri-apps/api/core';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { ask, open as openDialog } from '@tauri-apps/plugin-dialog';
import { api, type BatchReport, type DeleteCheck, type Row } from './api';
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

export async function copyText(text: string, done = 'Copié') {
  try {
    await writeText(text);
    store.toast(done);
  } catch (e) {
    fail(e);
  }
}

export async function copyPath(path: string) {
  await copyText(path, 'Chemin copié');
}

export async function copyImage(path: string) {
  try {
    await api.copyImage(path);
    store.toast('Image copiée');
  } catch (e) {
    fail(e);
  }
}

const baseName = (p: string) => p.split(/[\\/]/).pop() || p;

function describe(paths: string[], totalBytes?: number) {
  const what = paths.length === 1 ? `« ${baseName(paths[0])} »` : plural(paths.length, 'élément', 'éléments');
  return totalBytes ? `${what} (${fmtSize(totalBytes)})` : what;
}

function report(rep: BatchReport, doneLabel: (n: number) => string) {
  if (rep.failed.length) {
    const [p, why] = rep.failed[0];
    const more = rep.failed.length > 1 ? ` (et ${rep.failed.length - 1} autre(s))` : '';
    store.toast(`« ${baseName(p)} » : ${why}${more}`, 'error');
  }
  for (const [p, w] of rep.warnings ?? []) store.toast(`« ${baseName(p)} » : ${w}`, 'error');
  if (rep.done.length) store.toast(doneLabel(rep.done.length));
}

/**
 * Supprime après confirmation : corbeille quand c'est possible, sinon (lecteur réseau, clé USB,
 * ou `permanent` demandé par Maj+Suppr) suppression définitive annoncée comme telle.
 * Les éléments protégés (Windows, programmes) sont refusés. Renvoie les chemins supprimés.
 */
export async function trash(paths: string[], totalBytes?: number, opts: { permanent?: boolean } = {}): Promise<string[]> {
  if (!paths.length) return [];
  let check: DeleteCheck;
  try {
    check = await api.deleteCheck(paths);
  } catch (e) {
    fail(e);
    return [];
  }
  if (check.protected.length) {
    const [p, why] = check.protected[0];
    store.toast(`« ${baseName(p)} » : ${why}`, 'error');
  }
  const blocked = new Set(check.protected.map(([p]) => p));
  const allowed = paths.filter((p) => !blocked.has(p));
  if (!allowed.length) return [];
  const sized = allowed.length === paths.length ? totalBytes : undefined;
  const noBin = new Set(check.permanent);
  const permanent = opts.permanent ? allowed : allowed.filter((p) => noBin.has(p));
  const recyclable = opts.permanent ? [] : allowed.filter((p) => !noBin.has(p));
  const done: string[] = [];
  try {
    if (recyclable.length) {
      const ok = await ask(
        `Mettre ${describe(recyclable, permanent.length ? undefined : sized)} à la corbeille ?\nVous pourrez les restaurer depuis la corbeille de Windows.`,
        { title: 'FindWren', kind: 'warning', okLabel: 'Mettre à la corbeille', cancelLabel: 'Annuler' },
      );
      if (ok) {
        const rep = await api.trash(recyclable);
        report(rep, (n) => `${plural(n, 'élément mis', 'éléments mis')} à la corbeille`);
        done.push(...rep.done);
      }
    }
    if (permanent.length) {
      const why = opts.permanent ? '' : "\nCe lecteur n'a pas de corbeille (lecteur réseau ou clé USB).";
      const ok = await ask(
        `Supprimer définitivement ${describe(permanent, recyclable.length ? undefined : sized)} ?${why}\nCette action est irréversible.`,
        { title: 'FindWren', kind: 'warning', okLabel: 'Supprimer définitivement', cancelLabel: 'Annuler' },
      );
      if (ok) {
        const rep = await api.deletePaths(permanent);
        report(rep, (n) => `${plural(n, 'élément supprimé', 'éléments supprimés')} définitivement`);
        done.push(...rep.done);
      }
    }
  } catch (e) {
    fail(e);
  }
  return done;
}

/** Déplace vers un dossier choisi. Renvoie les chemins déplacés. */
export async function moveTo(paths: string[]): Promise<string[]> {
  if (!paths.length) return [];
  const dest = await openDialog({ directory: true, title: 'Déplacer vers…' });
  if (!dest || Array.isArray(dest)) return [];
  try {
    const rep = await api.move(paths, dest);
    report(rep, (n) => plural(n, 'élément déplacé', 'éléments déplacés'));
    return [...rep.done, ...(rep.warnings ?? []).map(([p]) => p)];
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

/** Ouvre plusieurs fichiers (confirmation au-delà de 10). */
export async function openMany(paths: string[]) {
  if (paths.length > 10) {
    const ok = await ask(`Ouvrir ${paths.length} éléments ?`, { title: 'FindWren', kind: 'warning', okLabel: 'Ouvrir', cancelLabel: 'Annuler' });
    if (!ok) return;
  }
  for (const p of paths) await openFile(p);
}

/** Copie (ou coupe) des fichiers : ils se collent ensuite dans l'Explorateur, un mail… */
export async function copyFiles(paths: string[], cut = false) {
  if (!paths.length) return;
  try {
    await api.copyFiles(paths, cut);
    const what = paths.length === 1 ? `« ${baseName(paths[0])} »` : plural(paths.length, 'élément', 'éléments');
    store.toast(`${what} ${cut ? 'coupé' : 'copié'}${paths.length > 1 ? 's' : ''} : collez-les où vous voulez`);
  } catch (e) {
    fail(e);
  }
}

export async function copyPaths(paths: string[]) {
  if (paths.length === 1) return copyPath(paths[0]);
  await copyText(paths.join('\r\n'), `${paths.length} chemins copiés`);
}

export async function showProperties(path: string) {
  try {
    await api.showProperties(path);
  } catch (e) {
    fail(e);
  }
}

/** Menu contextuel de l'Explorateur (« Plus d'options »). */
export async function shellMenu(paths: string[]) {
  if (!paths.length) return;
  try {
    await api.shellMenu(paths);
  } catch (e) {
    fail(e);
  }
}

/** Petite image qui accompagne le pointeur pendant un glisser-déposer. */
function dragImage(count: number): string {
  const c = document.createElement('canvas');
  c.width = c.height = 64;
  const g = c.getContext('2d')!;
  const accent = getComputedStyle(document.documentElement).getPropertyValue('--accent').trim() || '#2F5BEA';
  g.fillStyle = '#ffffff';
  g.strokeStyle = accent;
  g.lineWidth = 3;
  g.beginPath();
  g.roundRect(14, 6, 36, 48, 6);
  g.fill();
  g.stroke();
  if (count > 1) {
    g.fillStyle = accent;
    g.beginPath();
    g.arc(46, 46, 14, 0, Math.PI * 2);
    g.fill();
    g.fillStyle = '#ffffff';
    g.font = 'bold 14px Inter, sans-serif';
    g.textAlign = 'center';
    g.textBaseline = 'middle';
    g.fillText(count > 99 ? '99+' : String(count), 46, 47);
  }
  return c.toDataURL('image/png');
}

/** Fait glisser des fichiers hors de FindWren (vers l'Explorateur, un mail, un autre programme). */
export async function startDrag(paths: string[]) {
  if (!paths.length) return;
  try {
    await invoke('plugin:drag|start_drag', {
      item: paths,
      image: dragImage(paths.length),
      options: { mode: 'copy' },
      onEvent: new Channel(),
    });
  } catch (e) {
    fail(e);
  }
}
