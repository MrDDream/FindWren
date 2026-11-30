<script lang="ts">
  // Vignette servie par le protocole thumb://, avec repli sur l'icône de type de fichier.
  import { convertFileSrc } from '@tauri-apps/api/core';
  import type { Row } from '../api';
  import FileIcon from './FileIcon.svelte';

  let { row, size = 320, icon = 'grid', fit = 'cover' }: { row: Row; size?: number; icon?: 'list' | 'grid' | 'large'; fit?: 'cover' | 'contain' } = $props();
  // Toute sorte de fichier : sous Windows, le Shell fournit les vignettes des vidéos, PDF,
  // documents Office… et les icônes des programmes ; sinon on garde l'icône de type.
  const thumbable = $derived(!row.is_dir);
  let failed = $state(false);
  // La date de modification dans l'URL : une vignette périmée n'est jamais resservie par le cache.
  const src = $derived(thumbable ? `${convertFileSrc(row.path, 'thumb')}?s=${size}&m=${row.mtime}` : '');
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
