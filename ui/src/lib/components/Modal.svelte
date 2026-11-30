<script lang="ts">
  // Petite boîte de dialogue de saisie (renommer…).
  let {
    title,
    value,
    confirm = 'Valider',
    onclose,
    onsubmit,
  }: { title: string; value: string; confirm?: string; onclose: () => void; onsubmit: (v: string) => void } = $props();

  // svelte-ignore state_referenced_locally
  let text = $state(value);
  let input: HTMLInputElement;
  $effect(() => {
    input?.focus();
    // Sélectionne le nom sans l'extension.
    const dot = value.lastIndexOf('.');
    input?.setSelectionRange(0, dot > 0 ? dot : value.length);
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="backdrop" role="presentation" onmousedown={(e) => e.target === e.currentTarget && onclose()}>
  <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
  <form
    class="dlg card"
    onsubmit={(e) => {
      e.preventDefault();
      onsubmit(text);
    }}
    onkeydown={(e) => e.key === 'Escape' && onclose()}
  >
    <h2>{title}</h2>
    <input class="text-input mono" bind:this={input} bind:value={text} aria-label={title} />
    <div class="row">
      <button type="button" class="btn" onclick={onclose}>Annuler</button>
      <button type="submit" class="btn primary">{confirm}</button>
    </div>
  </form>
</div>

<style>
  .backdrop {
    position: fixed;
    inset: 0;
    z-index: 90;
    background: rgba(18, 21, 26, 0.3);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: 160px;
  }
  .dlg {
    width: 460px;
    padding: 20px;
    display: flex;
    flex-direction: column;
    gap: 14px;
    box-shadow: var(--shadow-menu);
  }
  h2 {
    margin: 0;
    font-size: 16px;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
