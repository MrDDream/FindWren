<script lang="ts">
  // Vignette d'image servie par le protocole thumb://, avec repli sur l'icône de fichier.
  import { convertFileSrc } from '@tauri-apps/api/core';
  import type { Row } from '../api';
  import FileIcon from './FileIcon.svelte';

  let { row, size = 320, icon = 'grid', fit = 'cover' }: { row: Row; size?: number; icon?: 'list' | 'grid' | 'large'; fit?: 'cover' | 'contain' } = $props();
  const thumbable = $derived(!row.is_dir && ['png', 'jpg', 'jpeg', 'jfif', 'gif', 'webp', 'bmp', 'tif', 'tiff', 'ico'].includes(row.ext));
  let failed = $state(false);
  const src = $derived(thumbable ? `${convertFileSrc(row.path, 'thumb')}?s=${size}` : '');
  $effect(() => {
    void src;
    failed = false;
  });
</script>

{#if thumbable && !failed}
  <img {src} alt="" loading="lazy" draggable="false" style="object-fit: {fit}" onerror={() => (failed = true)} />
{:else}
  <FileIcon {row} size={icon} />
{/if}

<style>
  img {
    width: 100%;
    height: 100%;
    display: block;
    border-radius: inherit;
  }
</style>
