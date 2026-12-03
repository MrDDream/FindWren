// Résultats d'une recherche, chargés page par page pour une liste virtualisée.
import { api, type Category, type Filters, type Row, type SortKey } from './api';

const PAGE = 100;

export interface SearchParams {
  query: string;
  filters: Filters;
  sort: SortKey;
  desc: boolean;
}

export class ResultSet {
  total = $state(0);
  counts = $state<Partial<Record<Category, number>>>({});
  elapsed = $state(0);
  loading = $state(false);
  ready = $state(false);
  error = $state<string | null>(null);
  contentUnavailable = $state(false);
  /** Incrémenté à chaque page reçue : sert de dépendance aux rendus. */
  version = $state(0);

  /** Durée de la dernière recherche complète (avec le chargement des lignes), en ms. */
  lastMs = 0;
  private lastAt = 0;
  private lastKey = '';
  private gen = 0;
  private pages = new Map<number, Row[]>();
  private pending = new Set<number>();
  /** Dernières pages consultées (les plus récentes en tête) : celles qui sont à l'écran. */
  private recent: number[] = [];

  constructor(public tab: string) {}

  /** Délai avant de lancer la recherche `p` : `base` pour une nouvelle requête ; si seul l'index a
   *  changé, les relances sont espacées selon leur coût (au moins 2 s, et 10 fois la dernière
   *  durée) pour ne pas occuper la machine en continu sur un très gros index. */
  delay(p: SearchParams, base: number): number {
    const key = JSON.stringify(p);
    const same = this.ready && key === this.lastKey;
    this.lastKey = key;
    if (!same) return base;
    return Math.max(base, this.lastAt + Math.max(2000, this.lastMs * 10) - Date.now());
  }

  async run(p: SearchParams): Promise<boolean> {
    const g = ++this.gen;
    const t0 = performance.now();
    this.loading = true;
    try {
      const r = await api.search({
        tab: this.tab,
        query: p.query,
        filters: $state.snapshot(p.filters) as Filters,
        sort: p.sort,
        desc: p.desc,
      });
      if (g !== this.gen || r.cancelled) return false;
      // Les pages affichées sont relues AVANT de remplacer les anciennes : sinon la liste se vide
      // un instant à chaque relance (frappe, ou index qui change en continu) et clignote.
      const want = [...new Set([0, ...this.recent])].filter((p) => p * PAGE < r.total);
      const fresh = await Promise.all(want.map((p) => api.rows(this.tab, p * PAGE, PAGE).catch(() => null)));
      if (g !== this.gen) return false;
      this.pages.clear();
      this.pending.clear();
      want.forEach((p, k) => {
        const rows = fresh[k];
        if (rows) this.pages.set(p, rows);
      });
      this.total = r.total;
      this.counts = r.counts ?? {};
      this.elapsed = r.elapsedMs;
      this.error = r.error;
      this.contentUnavailable = r.contentUnavailable;
      this.ready = true;
      this.version++;
      this.lastMs = performance.now() - t0;
      this.lastAt = Date.now();
      return true;
    } catch (e) {
      if (g === this.gen) this.error = String(e);
      return false;
    } finally {
      if (g === this.gen) this.loading = false;
    }
  }

  /** Ligne `i` si elle est chargée ; sinon déclenche son chargement. */
  row(i: number): Row | undefined {
    if (i < 0 || i >= this.total) return undefined;
    const p = Math.floor(i / PAGE);
    if (this.recent[0] !== p) this.recent = [p, ...this.recent.filter((x) => x !== p)].slice(0, 3);
    const page = this.pages.get(p);
    if (!page) {
      this.load(p);
      return undefined;
    }
    return page[i % PAGE];
  }

  private async load(p: number) {
    if (this.pending.has(p)) return;
    this.pending.add(p);
    const g = this.gen;
    try {
      const rows = await api.rows(this.tab, p * PAGE, PAGE);
      if (g !== this.gen) return;
      this.pages.set(p, rows);
      this.version++;
    } finally {
      this.pending.delete(p);
    }
  }

  /** Lignes des indices demandés (déjà chargées ou lues par tranches contiguës). */
  async collect(indices: number[]): Promise<Row[]> {
    const sorted = [...new Set(indices)].filter((i) => i >= 0 && i < this.total).sort((a, b) => a - b);
    const out = new Map<number, Row>();
    const missing: number[] = [];
    for (const i of sorted) {
      const page = this.pages.get(Math.floor(i / PAGE));
      const r = page?.[i % PAGE];
      if (r) out.set(i, r);
      else missing.push(i);
    }
    // Plages contiguës, lues par 10 000 au plus.
    let k = 0;
    while (k < missing.length) {
      let end = k;
      while (end + 1 < missing.length && missing[end + 1] === missing[end] + 1 && end - k < 9_999) end++;
      const start = missing[k];
      const rows = await api.rows(this.tab, start, end - k + 1);
      rows.forEach((r, j) => out.set(start + j, r));
      k = end + 1;
    }
    return sorted.map((i) => out.get(i)).filter((r): r is Row => !!r);
  }

  /** Toutes les lignes (jusqu'à `limit`), pour les vues qui ne virtualisent pas. */
  async all(limit = 5000): Promise<Row[]> {
    return api.rows(this.tab, 0, limit);
  }
}
