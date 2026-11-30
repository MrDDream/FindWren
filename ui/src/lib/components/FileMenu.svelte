<script lang="ts">
  // Menu d'actions d'un fichier (clic droit ou bouton « Plus d'actions »).
  import { copyFiles, copyPath, copyPaths, copyText, moveTo, openFile, openMany, openWith, reveal, shellMenu, showProperties, trash } from '../actions';
  import type { Row } from '../api';
  import { store } from '../app.svelte';
  import Icon from './Icon.svelte';

  let {
    row,
    rows,
    x,
    y,
    onclose,
    onrename,
    ontrashed,
  }: {
    row: Row;
    /** Sélection multiple (sinon, seulement `row`). */
    rows?: Row[];
    x: number;
    y: number;
    onclose: () => void;
    onrename?: (r: Row) => void;
    ontrashed?: (paths: string[]) => void;
  } = $props();

  const sel = $derived(rows && rows.length > 1 ? rows : [row]);
  const multi = $derived(sel.length > 1);
  const paths = $derived(sel.map((r) => r.path));
  const deletable = $derived(sel.filter((r) => !r.managed));
  const bytes = $derived(deletable.reduce((n, r) => n + (r.is_dir ? 0 : r.size), 0));

  let el: HTMLDivElement;
  let pos = $state({ x: 0, y: 0 });
  $effect(() => {
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    pos = { x: Math.min(x, innerWidth - w - 8), y: Math.min(y, innerHeight - h - 8) };
    const onDoc = (e: MouseEvent) => {
      if (!el.contains(e.target as Node)) onclose();
    };
    // Navigation au clavier : flèches, Début/Fin, Échap ; le premier élément reçoit le focus.
    const items = () => [...el.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')];
    const prev = document.activeElement as HTMLElement | null;
    items()[0]?.focus();
    const onKey = (e: KeyboardEvent) => {
      const list = items();
      const i = list.indexOf(document.activeElement as HTMLButtonElement);
      if (e.key === 'Escape' || e.key === 'Tab') {
        e.preventDefault();
        onclose();
        prev?.focus();
      } else if (e.key === 'ArrowDown') {
        e.preventDefault();
        list[(i + 1) % list.length]?.focus();
      } else if (e.key === 'ArrowUp') {
        e.preventDefault();
        list[(i - 1 + list.length) % list.length]?.focus();
      } else if (e.key === 'Home') {
        e.preventDefault();
        list[0]?.focus();
      } else if (e.key === 'End') {
        e.preventDefault();
        list[list.length - 1]?.focus();
      }
      e.stopPropagation();
    };
    setTimeout(() => document.addEventListener('mousedown', onDoc));
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDoc);
      document.removeEventListener('keydown', onKey);
    };
  });

  const act = (f: () => unknown) => () => {
    onclose();
    f();
  };
</script>

<div class="menu ctx" role="menu" bind:this={el} style="left: {pos.x}px; top: {pos.y}px">
  {#if multi}
    <p class="head">{sel.length} éléments sélectionnés</p>
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => openMany(paths))}>
      <Icon name="external" size={15} />Ouvrir les {sel.length} éléments<kbd style="margin-left: auto">Entrée</kbd>
    </button>
  {:else}
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => openFile(row.path))}>
      <Icon name="external" size={15} />Ouvrir<kbd style="margin-left: auto">Entrée</kbd>
    </button>
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => reveal(row.path))}>
      <Icon name="folder" size={15} />Ouvrir l'emplacement{#if store.keyLabel('reveal')}<kbd style="margin-left: auto">{store.keyLabel('reveal', ' ')}</kbd>{/if}
    </button>
    {#if !row.is_dir}
      <button type="button" class="menu-item" role="menuitem" onclick={act(() => openWith(row.path))}>
        <Icon name="open-with" size={15} />Ouvrir avec…
      </button>
    {/if}
  {/if}
  <div class="menu-sep"></div>
  <button type="button" class="menu-item" role="menuitem" onclick={act(() => copyFiles(paths))}>
    <Icon name="copy" size={15} />Copier{multi ? ` les ${sel.length} éléments` : ''}<kbd style="margin-left: auto">Ctrl C</kbd>
  </button>
  <button type="button" class="menu-item" role="menuitem" onclick={act(() => copyPaths(paths))}>
    <Icon name="copy" size={15} />{multi ? 'Copier les chemins' : 'Copier le chemin'}{#if store.keyLabel('copyPath')}<kbd style="margin-left: auto">{store.keyLabel('copyPath', ' ')}</kbd>{/if}
  </button>
  {#if !multi}
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => copyText(row.name, 'Nom copié'))}>
      <Icon name="copy" size={15} />Copier le nom
    </button>
  {/if}
  {#if onrename && !row.managed && !multi}
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => onrename(row))}>
      <Icon name="pencil" size={15} />Renommer…<kbd style="margin-left: auto">F2</kbd>
    </button>
  {/if}
  {#if deletable.length}
    <button
      type="button"
      class="menu-item"
      role="menuitem"
      onclick={act(async () => {
        const done = await moveTo(deletable.map((r) => r.path));
        if (done.length) ontrashed?.(done);
      })}
    >
      <Icon name="folder" size={15} />Déplacer vers…
    </button>
  {/if}
  <div class="menu-sep"></div>
  {#if !multi}
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => showProperties(row.path))}>
      <Icon name="info" size={15} />Propriétés<kbd style="margin-left: auto">Alt Entrée</kbd>
    </button>
  {/if}
  <button type="button" class="menu-item" role="menuitem" onclick={act(() => shellMenu(paths))}>
    <Icon name="more" size={15} />Plus d'options…<kbd style="margin-left: auto">Maj clic droit</kbd>
  </button>
  {#if deletable.length}
    <div class="menu-sep"></div>
    <button
      type="button"
      class="menu-item danger"
      role="menuitem"
      onclick={act(async () => {
        const done = await trash(
          deletable.map((r) => r.path),
          bytes || undefined,
        );
        if (done.length) ontrashed?.(done);
      })}
    >
      <Icon name="trash" size={15} />Mettre à la corbeille{multi ? ` (${deletable.length})` : ''}<kbd style="margin-left: auto">Suppr</kbd>
    </button>
  {/if}
</div>

<style>
  .ctx {
    position: fixed;
    width: 290px;
  }
  .head {
    margin: 0;
    padding: 6px 12px 4px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-3);
  }
</style>
