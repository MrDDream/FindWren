<script lang="ts">
  // Fenêtre principale : barre de titre à onglets, barre latérale et vue de l'onglet actif.
  import { matchKeys, store } from './lib/app.svelte';
  import Footer from './lib/components/Footer.svelte';
  import Sidebar from './lib/components/Sidebar.svelte';
  import TitleBar from './lib/components/TitleBar.svelte';
  import Toasts from './lib/components/Toasts.svelte';
  import BigFilesView from './lib/views/BigFilesView.svelte';
  import CapturesView from './lib/views/CapturesView.svelte';
  import DupesView from './lib/views/DupesView.svelte';
  import HomeView from './lib/views/HomeView.svelte';
  import SearchView from './lib/views/SearchView.svelte';
  import SettingsView from './lib/views/SettingsView.svelte';

  store.init();

  const tab = $derived(store.active);

  function keys(action: string) {
    return store.settings?.shortcuts.find((s) => s.action === action)?.keys ?? '';
  }

  function onKey(e: KeyboardEvent) {
    if (store.capturingKeys) return;
    if (e.ctrlKey && e.shiftKey && !e.altKey && e.code === 'KeyT') {
      e.preventDefault();
      store.reopen();
    } else if (e.ctrlKey && !e.shiftKey && !e.altKey && /^Digit[1-9]$/.test(e.code)) {
      e.preventDefault();
      store.goto(Number(e.code.slice(5)));
    } else if (matchKeys(e, keys('newTab'))) {
      e.preventDefault();
      store.open('home');
    } else if (matchKeys(e, keys('closeTab'))) {
      e.preventDefault();
      if (tab) store.close(tab.id);
    } else if (matchKeys(e, keys('focusSearch'))) {
      e.preventDefault();
      window.dispatchEvent(new Event('findwren:focus-search'));
    } else if (e.ctrlKey && e.key === 'Tab') {
      e.preventDefault();
      store.cycle(e.shiftKey ? -1 : 1);
    } else if (e.ctrlKey && e.key === ',') {
      e.preventDefault();
      store.open('settings');
    } else if (e.key === 'F5' || (e.ctrlKey && e.key.toLowerCase() === 'r')) {
      // Pas de rechargement de la page : on relance seulement la recherche.
      e.preventDefault();
      store.indexVersion++;
    }
  }
</script>

<svelte:window onkeydown={onKey} oncontextmenu={(e) => e.preventDefault()} />

<div class="app">
  <TitleBar />
  {#if store.service?.mode === 'service' && !store.service.connected && store.service.connecting}
    <div class="svc info" role="status">
      <span>Connexion au service FindWren…</span>
    </div>
  {:else if store.service?.mode === 'service' && !store.service.connected}
    <div class="svc" role="alert">
      <span>Le service FindWren est arrêté : la recherche est indisponible.</span>
      <button type="button" class="btn small" onclick={() => store.startService()}>Démarrer le service</button>
    </div>
  {/if}
  <div class="workspace">
    {#if tab}
      {#if tab.kind === 'settings'}
        {#key tab.id}<SettingsView {tab} />{/key}
      {:else}
        <Sidebar />
        {#key tab.id + tab.kind}
          {#if tab.kind === 'home'}
            <HomeView {tab} />
          {:else if tab.kind === 'search'}
            <SearchView {tab} />
          {:else if tab.kind === 'captures'}
            <CapturesView {tab} />
          {:else if tab.kind === 'big'}
            <BigFilesView {tab} />
          {:else if tab.kind === 'dupes'}
            <DupesView {tab} />
          {/if}
        {/key}
      {/if}
    {/if}
  </div>
  <Footer />
  <Toasts />
</div>

<style>
  .svc {
    flex: none;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 12px;
    padding: 8px 16px;
    background: var(--danger-soft);
    color: var(--danger-text);
    font-size: 13px;
  }
  .svc.info {
    background: var(--accent-soft);
    color: var(--text-2);
  }
  .app {
    height: 100vh;
    display: flex;
    flex-direction: column;
    background: var(--bg);
  }
  .workspace {
    flex: 1;
    min-height: 0;
    display: flex;
  }
</style>
