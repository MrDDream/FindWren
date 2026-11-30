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
  let dlg: HTMLDivElement;
  $effect(() => {
    const before = document.activeElement as HTMLElement | null;
    input?.focus();
    return () => before?.focus();
  });
  $effect(() => {
    // Sélectionne le nom sans l'extension.
    const dot = value.lastIndexOf('.');
    input?.setSelectionRange(0, dot > 0 ? dot : value.length);
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="backdrop" role="presentation" onmousedown={(e) => e.target === e.currentTarget && onclose()}>
  <div
    class="dlg card"
    bind:this={dlg}
    role="dialog"
    aria-modal="true"
    aria-label={title}
    tabindex="-1"
    onkeydown={(e) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        onclose();
      } else if (e.key === 'Tab') {
        // Le focus reste dans la boîte de dialogue.
        const f = [...dlg.querySelectorAll<HTMLElement>('input, button')];
        const i = f.indexOf(document.activeElement as HTMLElement);
        const next = e.shiftKey ? (i <= 0 ? f.length - 1 : i - 1) : (i + 1) % f.length;
        e.preventDefault();
        f[next]?.focus();
      }
    }}
  >
    <form
      onsubmit={(e) => {
        e.preventDefault();
        onsubmit(text);
      }}
    >
      <h2>{title}</h2>
      <input class="text-input mono" bind:this={input} bind:value={text} aria-label={title} />
      <div class="row">
        <button type="button" class="btn" onclick={onclose}>Annuler</button>
        <button type="submit" class="btn primary">{confirm}</button>
      </div>
    </form>
  </div>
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
    box-shadow: var(--shadow-menu);
  }
  form {
    display: flex;
    flex-direction: column;
    gap: 14px;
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
