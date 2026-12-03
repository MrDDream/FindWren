<script lang="ts">
  // Pastille « Dans » : limite une recherche à un disque, à un emplacement réseau ou à un dossier.
  import { open as openDialog } from '@tauri-apps/plugin-dialog';
  import { store } from '../app.svelte';
  import Dropdown from './Dropdown.svelte';
  import Icon from './Icon.svelte';

  let { value, onchange }: { value: string | null | undefined; onchange: (v: string | null) => void } = $props();

  const label = $derived.by(() => {
    if (!value) return 'Partout';
    const vol = store.volumes.find((v) => v.key === value);
    if (vol) return vol.label;
    // Dossier : son nom suffit (le chemin complet est trop long pour la pastille).
    const parts = value.split(/[\\/]/).filter(Boolean);
    return parts[parts.length - 1] ?? value;
  });

  async function pickFolder(close: () => void) {
    close();
    const dir = await openDialog({ directory: true, title: 'Chercher dans…' });
    if (dir && !Array.isArray(dir)) onchange(dir);
  }
</script>

<Dropdown icon="folder" label="Dans" value={label} active={!!value} width={260}>
  {#snippet children(close)}
    <button
      type="button"
      class="menu-item"
      onclick={() => {
        onchange(null);
        close();
      }}><span class="radio" class:on={!value}></span>Partout</button
    >
    {#each store.volumes as v (v.key)}
      <button
        type="button"
        class="menu-item"
        onclick={() => {
          onchange(v.key);
          close();
        }}><span class="radio" class:on={value === v.key}></span><span class="ellipsis">{v.label}</span></button
      >
    {/each}
    {#if value && !store.volumes.some((v) => v.key === value)}
      <button type="button" class="menu-item" title={value} onclick={close}
        ><span class="radio on"></span><span class="ellipsis">{value}</span></button
      >
    {/if}
    <div class="menu-sep"></div>
    <button type="button" class="menu-item" onclick={() => pickFolder(close)}><Icon name="folder" size={15} />Choisir un dossier…</button>
  {/snippet}
</Dropdown>
