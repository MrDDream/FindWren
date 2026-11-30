<script lang="ts">
  // Menu d'actions d'un fichier (clic droit ou bouton « Plus d'actions »).
  import { copyPath, copyText, openFile, openWith, reveal, trash } from '../actions';
  import type { Row } from '../api';
  import { store } from '../app.svelte';
  import Icon from './Icon.svelte';

  let {
    row,
    x,
    y,
    onclose,
    onrename,
    ontrashed,
  }: { row: Row; x: number; y: number; onclose: () => void; onrename?: (r: Row) => void; ontrashed?: (paths: string[]) => void } = $props();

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
  <div class="menu-sep"></div>
  <button type="button" class="menu-item" role="menuitem" onclick={act(() => copyPath(row.path))}>
    <Icon name="copy" size={15} />Copier le chemin{#if store.keyLabel('copyPath')}<kbd style="margin-left: auto">{store.keyLabel('copyPath', ' ')}</kbd>{/if}
  </button>
  <button type="button" class="menu-item" role="menuitem" onclick={act(() => copyText(row.name, 'Nom copié'))}>
    <Icon name="copy" size={15} />Copier le nom
  </button>
  {#if onrename && !row.managed}
    <button type="button" class="menu-item" role="menuitem" onclick={act(() => onrename(row))}>
      <Icon name="pencil" size={15} />Renommer…<kbd style="margin-left: auto">F2</kbd>
    </button>
  {/if}
  {#if !row.managed}
    <div class="menu-sep"></div>
    <button
      type="button"
      class="menu-item danger"
      role="menuitem"
      onclick={act(async () => {
        const done = await trash([row.path], row.is_dir ? undefined : row.size);
        if (done.length) ontrashed?.(done);
      })}
    >
      <Icon name="trash" size={15} />Mettre à la corbeille<kbd style="margin-left: auto">Suppr</kbd>
    </button>
  {/if}
</div>

<style>
  .ctx {
    position: fixed;
    width: 270px;
  }
</style>
