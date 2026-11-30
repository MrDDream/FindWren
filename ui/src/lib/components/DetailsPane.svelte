<script lang="ts">
  // Volet de détails du fichier sélectionné.
  import { copyPath, openFile, reveal } from '../actions';
  import { api, type Row } from '../api';
  import { store } from '../app.svelte';
  import { typeStyle } from '../filetypes';
  import { fmtDate, fmtSize } from '../format';
  import Icon from './Icon.svelte';
  import Thumb from './Thumb.svelte';

  let { row, onmore }: { row: Row; onmore: (e: MouseEvent) => void } = $props();
  const st = $derived(typeStyle(row));
  let dims = $state<{ width: number; height: number } | null>(null);
  $effect(() => {
    dims = null;
    if (row.cat === 'img') api.imageInfo(row.path).then((d) => (dims = d)).catch(() => {});
  });
</script>

<aside class="details card" aria-label="Détails du fichier">
  <div class="preview" style="background: {st.soft}">
    {#if row.cat === 'img'}
      <div class="img"><Thumb {row} size={480} icon="large" fit="contain" /></div>
    {:else}
      <Thumb {row} icon="large" />
    {/if}
  </div>
  <div class="body">
    <div>
      <h2 class="selectable">{row.name}</h2>
      <p class="sub">{st.label}{row.is_dir ? '' : ` · ${fmtSize(row.size)}`}{dims ? ` · ${dims.width} × ${dims.height}` : ''}</p>
    </div>
    <div class="actions">
      <button type="button" class="btn primary" style="flex: 1" onclick={() => openFile(row.path)}>Ouvrir</button>
      <button type="button" class="btn icon" aria-label="Ouvrir le dossier" title="Ouvrir l'emplacement ({store.keyLabel('reveal', '+')})" onclick={() => reveal(row.path)}>
        <Icon name="folder" />
      </button>
      <button type="button" class="btn icon" aria-label="Copier le chemin" title="Copier le chemin ({store.keyLabel('copyPath', '+')})" onclick={() => copyPath(row.path)}>
        <Icon name="copy" />
      </button>
      <button type="button" class="btn icon" aria-label="Plus d'actions" onclick={onmore}><Icon name="more" /></button>
    </div>
    <div class="sep"></div>
    <h3 class="section-title">Propriétés</h3>
    <dl>
      <dt>Modifié</dt>
      <dd>{fmtDate(row.mtime)}</dd>
      <dt>Créé</dt>
      <dd>{fmtDate(row.ctime)}</dd>
      <dt>Volume</dt>
      <dd>{row.volume}</dd>
      {#if row.hidden || row.system}
        <dt>Attributs</dt>
        <dd>{[row.hidden && 'Caché', row.system && 'Système'].filter(Boolean).join(', ')}</dd>
      {/if}
      <dt>Chemin</dt>
      <dd class="mono path selectable">{row.path}</dd>
    </dl>
  </div>
</aside>

<style>
  .details {
    flex: 0 0 300px;
    min-width: 0;
    overflow: hidden auto;
    display: flex;
    flex-direction: column;
  }
  .preview {
    flex: none;
    height: 170px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .img {
    width: 100%;
    height: 100%;
    padding: 12px;
  }
  .body {
    padding: 16px 18px 18px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  h2 {
    margin: 0;
    font-size: 16px;
    font-weight: 600;
    line-height: 1.3;
    word-break: break-word;
  }
  .sub {
    margin: 4px 0 0;
    font-size: 13px;
    color: var(--text-3);
  }
  .actions {
    display: flex;
    gap: 8px;
  }
  .sep {
    height: 1px;
    background: var(--sep);
  }
  dl {
    margin: 0;
    display: grid;
    grid-template-columns: 84px minmax(0, 1fr);
    row-gap: 9px;
    column-gap: 10px;
    font-size: 13px;
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
  }
  .path {
    font-size: 12px;
    color: var(--text-4);
    word-break: break-all;
  }
</style>
