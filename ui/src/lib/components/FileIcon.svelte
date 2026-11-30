<script lang="ts">
  // Icône de fichier (feuille à coin plié + badge d'extension) ou de dossier.
  import type { Row } from '../api';
  import { badge, typeStyle } from '../filetypes';

  let { row, size = 'list' }: { row: Pick<Row, 'ext' | 'cat' | 'is_dir'>; size?: 'list' | 'grid' | 'large' } = $props();
  const st = $derived(typeStyle(row));
  const dims = $derived(
    size === 'list'
      ? { box: [30, 34], sheet: [26, 32], left: 3, top: 1, font: 8, bottom: 5, pad: '0 3px', fw: 1.2, folder: [30, 26] }
      : size === 'grid'
        ? { box: [52, 62], sheet: [46, 58], left: 4, top: 1, font: 11, bottom: 9, pad: '1px 5px', fw: 0.8, folder: [60, 52] }
        : { box: [70, 84], sheet: [62, 78], left: 6, top: 2, font: 13, bottom: 12, pad: '2px 7px', fw: 0.6, folder: [78, 68] },
  );
</script>

{#if row.is_dir}
  <svg aria-hidden="true" width={dims.folder[0]} height={dims.folder[1]} viewBox="0 0 30 26" style="flex: none">
    <path d="M2 5a2 2 0 0 1 2-2h7l3 3h12a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2z" fill="#F6C453" stroke="#D89B1C" stroke-width={dims.fw} />
    <path d="M2.6 10h24.8" stroke="#E2A93A" stroke-width={dims.fw} />
  </svg>
{:else}
  <span class="fi" aria-hidden="true" style="width: {dims.box[0]}px; height: {dims.box[1]}px">
    <svg width={dims.sheet[0]} height={dims.sheet[1]} viewBox="0 0 26 32" style="position: absolute; left: {dims.left}px; top: {dims.top}px">
      <path d="M3.5 0.75h12.25L24.25 9.25V29.5a1.75 1.75 0 0 1-1.75 1.75h-19A1.75 1.75 0 0 1 1.75 29.5v-27A1.75 1.75 0 0 1 3.5 0.75z" fill="var(--surface)" stroke="#C3C9D2" stroke-width={dims.fw} />
      <path d="M15.75 0.75V7.5a1.75 1.75 0 0 0 1.75 1.75h6.75" fill="var(--surface-3)" stroke="#C3C9D2" stroke-width={dims.fw} />
    </svg>
    <span class="badge" style="background: {st.c}; font-size: {dims.font}px; bottom: {dims.bottom}px; padding: {dims.pad}; line-height: {size === 'list' ? '12px' : 'normal'}">{badge(row)}</span>
  </span>
{/if}

<style>
  .fi {
    position: relative;
    flex: none;
    display: block;
  }
  .badge {
    position: absolute;
    left: 0;
    min-width: 22px;
    border-radius: 3px;
    color: #fff;
    font-family: var(--mono);
    font-weight: 700;
    text-align: center;
  }
</style>
