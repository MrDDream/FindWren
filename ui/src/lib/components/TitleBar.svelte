<script lang="ts">
  // Barre de titre : logo, onglets façon navigateur, boutons de fenêtre Windows.
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { store } from '../app.svelte';
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';

  const win = getCurrentWindow();
  let maximized = $state(false);

  $effect(() => {
    win.isMaximized().then((m) => (maximized = m));
    const un = win.onResized(async () => (maximized = await win.isMaximized()));
    return () => {
      un.then((f) => f());
    };
  });

  // Réorganisation des onglets par glisser-déposer.
  let dragId = $state<string | null>(null);
  let dropAt = $state<number | null>(null);

  function onDragOver(e: DragEvent, i: number) {
    if (!dragId) return;
    e.preventDefault();
    const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
    dropAt = e.clientX < r.left + r.width / 2 ? i : i + 1;
  }

  function onDrop(e: DragEvent) {
    e.preventDefault();
    if (dragId && dropAt !== null) {
      const from = store.tabs.findIndex((t) => t.id === dragId);
      store.moveTab(dragId, dropAt > from ? dropAt - 1 : dropAt);
    }
    dragId = null;
    dropAt = null;
  }

  function onAux(e: MouseEvent, id: string) {
    if (e.button === 1) {
      e.preventDefault();
      store.close(id);
    }
  }
</script>

<header class="titlebar" data-tauri-drag-region>
  <div class="brand" data-tauri-drag-region>
    <Logo size={20} />
    <span data-tauri-drag-region>FindWren</span>
  </div>
  <div aria-label="Onglets" class="tabs" role="tablist">
    {#each store.tabs as t, i (t.id)}
      {@const on = t.id === store.active?.id}
      <div
        class="tab"
        class:on
        class:drop-before={dropAt === i && dragId !== t.id}
        class:drop-after={dropAt === i + 1 && i === store.tabs.length - 1}
        role="presentation"
        draggable="true"
        ondragstart={(e) => {
          dragId = t.id;
          e.dataTransfer?.setData('text/plain', t.id);
          if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
        }}
        ondragover={(e) => onDragOver(e, i)}
        ondrop={onDrop}
        ondragend={() => {
          dragId = null;
          dropAt = null;
        }}
        onauxclick={(e) => onAux(e, t.id)}
      >
        <button type="button" class="tab-main" role="tab" aria-selected={on} onclick={() => store.activate(t.id)} title={store.title(t)}>
          <Icon name={t.kind === 'settings' ? 'sliders' : t.kind === 'dupes' ? 'copy' : t.kind === 'captures' ? 'image' : 'search'} size={14} stroke={2} />
          <span class="ellipsis">{store.title(t)}</span>
        </button>
        <button type="button" class="tab-close" aria-label="Fermer l'onglet {store.title(t)}" onclick={() => store.close(t.id)}>
          <Icon name="close" size={14} stroke={2} color="var(--text-3)" />
        </button>
      </div>
    {/each}
    <button type="button" class="new-tab" aria-label="Nouvel onglet" title="Nouvel onglet ({store.keyLabel('newTab', '+')})" onclick={() => store.open('home')}>
      <Icon name="plus" size={16} stroke={2} />
    </button>
  </div>
  <span class="drag" data-tauri-drag-region></span>
  <div class="win">
    <button type="button" aria-label="Réduire" onclick={() => win.minimize()}><Icon name="minimize" size={14} stroke={1.6} /></button>
    <button type="button" aria-label={maximized ? 'Restaurer' : 'Agrandir'} onclick={() => win.toggleMaximize()}>
      <Icon name={maximized ? 'restore' : 'maximize'} size={12} stroke={1.8} />
    </button>
    <button type="button" class="close" aria-label="Fermer" onclick={() => win.close()}><Icon name="close" size={14} stroke={1.6} /></button>
  </div>
</header>

<style>
  .tab.drop-before {
    box-shadow: inset 2px 0 0 var(--accent);
  }
  .tab.drop-after {
    box-shadow: inset -2px 0 0 var(--accent);
  }
  .titlebar {
    flex: none;
    display: flex;
    align-items: flex-end;
    gap: 4px;
    height: 48px;
    padding-left: 12px;
    background: var(--chrome);
  }
  .brand {
    flex: none;
    display: flex;
    align-items: center;
    gap: 8px;
    height: 40px;
    padding: 0 12px 0 4px;
    align-self: flex-start;
    margin-top: 4px;
    font-weight: 600;
    font-size: 13px;
  }
  .tabs {
    flex: 0 1 auto;
    min-width: 0;
    display: flex;
    align-items: flex-end;
    gap: 2px;
    overflow: hidden;
  }
  .tab {
    flex: 0 1 196px;
    min-width: 72px;
    height: 34px;
    margin-bottom: 3px;
    border-radius: 8px;
    display: flex;
    align-items: center;
    color: var(--text-2);
    font-size: 13px;
    font-weight: 500;
  }
  .tab:hover {
    background: var(--tab-hover);
    color: var(--text);
  }
  .tab.on {
    height: 40px;
    margin-bottom: 0;
    border-radius: 10px 10px 0 0;
    background: var(--bg);
    color: var(--text);
    font-weight: 600;
  }
  .tab-main {
    flex: 1;
    min-width: 0;
    height: 100%;
    padding: 0 4px 0 12px;
    border: 0;
    background: transparent;
    display: flex;
    align-items: center;
    gap: 8px;
    font-weight: inherit;
    color: inherit;
    cursor: pointer;
    text-align: left;
  }
  .tab-close {
    flex: none;
    width: 24px;
    height: 24px;
    margin-right: 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
    opacity: 0;
  }
  .tab.on .tab-close,
  .tab:hover .tab-close {
    opacity: 1;
  }
  .tab-close:hover {
    background: var(--hover);
  }
  .new-tab {
    flex: none;
    width: 34px;
    height: 34px;
    margin-bottom: 3px;
    border: 0;
    border-radius: 8px;
    background: transparent;
    color: var(--text-2);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .new-tab:hover {
    background: var(--tab-hover);
  }
  .drag {
    flex: 1;
    align-self: stretch;
  }
  .win {
    flex: none;
    display: flex;
    align-self: flex-start;
    align-items: center;
    height: 36px;
  }
  .win button {
    width: 46px;
    height: 32px;
    border: 0;
    background: transparent;
    color: var(--icon-win);
    display: flex;
    align-items: center;
    justify-content: center;
    cursor: pointer;
  }
  .win button:hover {
    background: var(--tab-hover);
  }
  .win button.close:hover {
    background: #c42b1c;
    color: #fff;
  }
</style>
