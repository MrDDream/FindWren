// Mise en forme à la française : tailles, dates, chemins.

const nf1 = new Intl.NumberFormat('fr-FR', { maximumFractionDigits: 1, minimumFractionDigits: 1 });
const nf0 = new Intl.NumberFormat('fr-FR', { maximumFractionDigits: 0 });

/** « 2,4 Mo », « 486 Ko », « 1,2 Go » (unités binaires, comme l'Explorateur). */
export function fmtSize(bytes: number): string {
  const K = 1024;
  if (bytes < K) return `${nf0.format(bytes)} o`;
  if (bytes < K * K) return `${nf0.format(Math.round(bytes / K))} Ko`;
  if (bytes < K ** 3) return `${nf1.format(bytes / K ** 2)} Mo`;
  if (bytes < K ** 4) return `${nf1.format(bytes / K ** 3)} Go`;
  return `${nf1.format(bytes / K ** 4)} To`;
}

/** Nombre avec séparateur de milliers. */
export function fmtNum(n: number): string {
  return nf0.format(n);
}

const pad = (n: number) => String(n).padStart(2, '0');

function startOfDay(d: Date): number {
  return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
}

/** « Aujourd'hui, 09:12 », « Hier, 18:40 », « 28/11/2026, 15:00 ». */
export function fmtDate(unix: number, withTime = true): string {
  if (!unix) return '—';
  const d = new Date(unix * 1000);
  const today = startOfDay(new Date());
  const day = startOfDay(d);
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  let label: string;
  if (day === today) label = "Aujourd'hui";
  else if (day === today - 86_400_000) label = 'Hier';
  else label = `${pad(d.getDate())}/${pad(d.getMonth() + 1)}/${d.getFullYear()}`;
  return withTime ? `${label}, ${time}` : label;
}

/** Date relative courte : « il y a 5 min », « aujourd'hui », « hier », « 27 nov. ». */
export function fmtRelative(unix: number): string {
  const s = Math.floor(Date.now() / 1000) - unix;
  if (s < 60) return "à l'instant";
  if (s < 3600) return `il y a ${Math.floor(s / 60)} min`;
  const d = new Date(unix * 1000);
  const today = startOfDay(new Date());
  const day = startOfDay(d);
  if (day === today) return "aujourd'hui";
  if (day === today - 86_400_000) return 'hier';
  return d.toLocaleDateString('fr-FR', { day: 'numeric', month: 'short' });
}

/** Durée écoulée : « il y a 2 s ». */
export function fmtAgo(unix: number): string {
  if (!unix) return 'jamais';
  const s = Math.max(0, Math.floor(Date.now() / 1000) - unix);
  if (s < 60) return `il y a ${s} s`;
  if (s < 3600) return `il y a ${Math.floor(s / 60)} min`;
  if (s < 86400) return `il y a ${Math.floor(s / 3600)} h`;
  return `il y a ${Math.floor(s / 86400)} j`;
}

/** Chemin découpé : « C: › Users › moi ». */
export function prettyDir(dir: string): string {
  return splitPath(dir).join(' › ');
}

export function splitPath(p: string): string[] {
  if (p.startsWith('\\\\')) {
    const parts = p.slice(2).split('\\').filter(Boolean);
    return parts.length >= 2 ? [`\\\\${parts[0]}\\${parts[1]}`, ...parts.slice(2)] : [p];
  }
  if (p.startsWith('/')) return ['/', ...p.split('/').filter(Boolean)];
  return p.split(/[\\/]/).filter(Boolean);
}

export function plural(n: number, one: string, many: string): string {
  return `${fmtNum(n)} ${n > 1 ? many : one}`;
}

/** Découpe un nom autour de la plage surlignée (indices UTF-16). */
export function splitHighlight(name: string, hl: [number, number] | null): [string, string, string] {
  if (!hl) return [name, '', ''];
  return [name.slice(0, hl[0]), name.slice(hl[0], hl[1]), name.slice(hl[1])];
}

/** Appelle `fn` au plus une fois toutes les `ms` millisecondes, après un court regroupement des
 *  appels rapprochés ; contrairement à `debounce`, un flot continu d'appels ne la repousse pas
 *  indéfiniment. */
export function throttle(fn: () => void, ms: number, group = 300): () => void {
  let t: ReturnType<typeof setTimeout> | undefined;
  let last = 0;
  return () => {
    if (t) return;
    t = setTimeout(
      () => {
        t = undefined;
        last = Date.now();
        fn();
      },
      Math.max(group, last + ms - Date.now()),
    );
  };
}

export function debounce<A extends unknown[]>(fn: (...a: A) => void, ms: number): (...a: A) => void {
  let t: ReturnType<typeof setTimeout> | undefined;
  return (...a: A) => {
    clearTimeout(t);
    t = setTimeout(() => fn(...a), ms);
  };
}
