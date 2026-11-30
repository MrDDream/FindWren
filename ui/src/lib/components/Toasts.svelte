<script lang="ts">
  import { store } from '../app.svelte';
</script>

<div class="toasts" aria-live="polite">
  {#each store.toasts as t (t.id)}
    <div class="toast" class:error={t.kind === 'error'}>{t.text}</div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    left: 50%;
    bottom: 44px;
    transform: translateX(-50%);
    z-index: 100;
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    pointer-events: none;
  }
  .toast {
    max-width: 640px;
    padding: 10px 16px;
    border-radius: 10px;
    background: var(--dark-bar);
    color: #fff;
    font-size: 13px;
    box-shadow: 0 12px 30px rgba(18, 21, 26, 0.25);
  }
  .toast.error {
    background: var(--danger);
  }
</style>
