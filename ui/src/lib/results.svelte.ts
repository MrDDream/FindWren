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

  private gen = 0;
  private pages = new Map<number, Row[]>();
  private pending = new Set<number>();

  constructor(public tab: string) {}

  async run(p: SearchParams): Promise<boolean> {
    const g = ++this.gen;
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
      this.pages.clear();
      this.pending.clear();
      this.total = r.total;
      this.counts = r.counts ?? {};
      this.elapsed = r.elapsedMs;
      this.error = r.error;
      this.contentUnavailable = r.contentUnavailable;
      this.ready = true;
      this.version++;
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

  /** Toutes les lignes (jusqu'à `limit`), pour les vues qui ne virtualisent pas. */
  async all(limit = 5000): Promise<Row[]> {
    return api.rows(this.tab, 0, limit);
  }
}
