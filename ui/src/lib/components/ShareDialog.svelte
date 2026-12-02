<script lang="ts">
  // Ajout ou modification d'un emplacement réseau : chemin \\serveur\partage et identifiants.
  // Le moteur vérifie l'accès avant d'enregistrer l'identifiant (mot de passe chiffré).
  import { api } from '../api';

  let {
    path: initialPath = '',
    user: initialUser = '',
    label: initialLabel = '',
    editing = false,
    onclose,
    ondone,
  }: {
    path?: string;
    user?: string;
    label?: string;
    /** Emplacement déjà indexé : le chemin ne change plus. */
    editing?: boolean;
    onclose: () => void;
    ondone: (path: string, user: string, label: string) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  let path = $state(initialPath);
  // svelte-ignore state_referenced_locally
  let user = $state(initialUser);
  // svelte-ignore state_referenced_locally
  let label = $state(initialLabel);
  let password = $state('');
  let busy = $state(false);
  let error = $state<string | null>(null);
  let dlg: HTMLDivElement;
  let first: HTMLInputElement;

  $effect(() => {
    const before = document.activeElement as HTMLElement | null;
    first?.focus();
    return () => before?.focus();
  });

  // \\serveur\partage[\dossier], ou \\serveur seul : tous ses dossiers partagés.
  const valid = $derived(/^\\\\[^\\\s]+/.test(path.trim()));
  /** Nom proposé quand le champ « Nom d'affichage » reste vide. */
  const defaultLabel = $derived(
    path
      .trim()
      .split('\\')
      .filter(Boolean)
      .join(' · '),
  );

  async function submit() {
    if (!valid || busy) return;
    busy = true;
    error = null;
    const p = path.trim().replace(/\\+$/, '');
    const name = label.trim() || defaultLabel;
    try {
      // Modification du seul nom : pas besoin de revérifier l'accès.
      if (!(editing && !password && user.trim() === initialUser)) await api.shareConnect(p, user.trim(), password);
      ondone(p, user.trim(), name);
    } catch (e) {
      error = String(e);
    } finally {
      busy = false;
    }
  }
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div class="backdrop" role="presentation" onmousedown={(e) => e.target === e.currentTarget && !busy && onclose()}>
  <div
    class="dlg card"
    bind:this={dlg}
    role="dialog"
    aria-modal="true"
    aria-labelledby="share-title"
    tabindex="-1"
    onkeydown={(e) => {
      if (e.key === 'Escape' && !busy) {
        e.stopPropagation();
        onclose();
      } else if (e.key === 'Tab') {
        const f = [...dlg.querySelectorAll<HTMLElement>('input:not([disabled]), button:not([disabled])')];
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
        submit();
      }}
    >
      <h2 id="share-title">{editing ? "Modifier l'emplacement réseau" : 'Ajouter un emplacement réseau'}</h2>
      <label class="field">
        <span>Chemin réseau</span>
        <input
          class="text-input mono"
          bind:this={first}
          bind:value={path}
          placeholder={'\\\\192.168.1.2 ou \\\\NAS\\partage'}
          spellcheck="false"
          autocomplete="off"
          disabled={editing || busy}
        />
      </label>
      <label class="field">
        <span>Nom d'affichage</span>
        <input class="text-input" bind:value={label} placeholder={defaultLabel || 'Ex. NAS du salon'} autocomplete="off" disabled={busy} />
      </label>
      <div class="pair">
        <label class="field">
          <span>Identifiant</span>
          <input class="text-input" bind:value={user} placeholder="Facultatif" spellcheck="false" autocomplete="off" disabled={busy} />
        </label>
        <label class="field">
          <span>Mot de passe</span>
          <input
            class="text-input"
            type="password"
            bind:value={password}
            autocomplete="new-password"
            placeholder={editing && initialUser ? 'Inchangé' : ''}
            disabled={busy}
          />
        </label>
      </div>
      <p class="hint">
        Un serveur seul (<code>\\192.168.1.2</code>) indexe tous ses dossiers partagés. L'indexation est faite par le service FindWren, qui n'utilise pas votre session Windows : indiquez le compte du NAS si le partage en demande un (par
        exemple <code>moi</code> ou <code>NAS\moi</code>). Le mot de passe est chiffré et ne sert qu'à l'indexation.
      </p>
      {#if error}<p class="error" role="alert">{error}</p>{/if}
      <div class="row">
        <button type="button" class="btn" onclick={onclose} disabled={busy}>Annuler</button>
        <button type="submit" class="btn primary" disabled={!valid || busy}>{busy ? 'Vérification…' : editing ? 'Enregistrer' : 'Vérifier et ajouter'}</button>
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
    padding-top: 120px;
  }
  .dlg {
    width: 520px;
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
  .field {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 6px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-2);
  }
  .pair {
    display: flex;
    gap: 12px;
  }
  .hint {
    margin: 0;
    font-size: 12px;
    line-height: 1.5;
    color: var(--text-3);
  }
  .hint code {
    font-family: var(--mono);
    font-size: 11px;
  }
  .error {
    margin: 0;
    padding: 8px 12px;
    border-radius: 8px;
    background: var(--danger-soft, rgba(220, 38, 38, 0.08));
    color: var(--danger);
    font-size: 13px;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
</style>
