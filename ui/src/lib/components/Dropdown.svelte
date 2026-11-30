<script lang="ts">
  // Pastille ouvrant un menu (fermeture au clic extérieur ou avec Échap).
  import type { Snippet } from 'svelte';
  import Icon from './Icon.svelte';

  let {
    icon,
    label,
    value,
    active = false,
    width = 250,
    align = 'left',
    children,
  }: {
    icon?: string;
    label: string;
    value: string;
    active?: boolean;
    width?: number;
    align?: 'left' | 'right';
    children: Snippet<[() => void]>;
  } = $props();

  let open = $state(false);
  let root: HTMLDivElement;
  const close = () => (open = false);

  $effect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      if (!root.contains(e.target as Node)) open = false;
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') open = false;
    };
    document.addEventListener('mousedown', onDoc);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', onDoc);
      document.removeEventListener('keydown', onKey);
    };
  });
</script>

<div class="dd" bind:this={root}>
  <button type="button" class="pill" class:active aria-expanded={open} aria-haspopup="menu" onclick={() => (open = !open)}>
    {#if icon}<Icon name={icon} size={15} />{/if}
    {label} : <strong>{value}</strong>
    <Icon name="chevron" size={14} stroke={2} />
  </button>
  {#if open}
    <div class="menu" role="menu" style="width: {width}px; top: 42px; {align === 'right' ? 'right: 0' : 'left: 0'}">
      {@render children(close)}
    </div>
  {/if}
</div>

<style>
  .dd {
    position: relative;
  }
</style>
