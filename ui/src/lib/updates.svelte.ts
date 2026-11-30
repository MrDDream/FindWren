// Mises à jour automatiques : vérification au démarrage puis toutes les 24 h, installation à la demande.
// Les versions sont publiées sur GitHub (« Releases ») et signées : FindWren n'installe que ce qui
// porte sa signature.
import { relaunch } from '@tauri-apps/plugin-process';
import { check, type Update } from '@tauri-apps/plugin-updater';

class Updates {
  /** Version disponible (null : à jour ou pas encore vérifié). */
  available = $state<{ version: string; notes: string } | null>(null);
  checking = $state(false);
  /** Téléchargement en cours : octets reçus / total (0 si inconnu). */
  progress = $state<{ done: number; total: number } | null>(null);
  error = $state<string | null>(null);
  lastCheck = $state(0);
  private update: Update | null = null;
  private timer: ReturnType<typeof setInterval> | undefined;

  /** Vérifie s'il existe une nouvelle version. Renvoie vrai si oui. */
  async check(): Promise<boolean> {
    if (this.checking) return !!this.available;
    this.checking = true;
    this.error = null;
    try {
      const u = await check();
      this.update = u;
      this.available = u ? { version: u.version, notes: u.body ?? '' } : null;
      this.lastCheck = Date.now();
      return !!u;
    } catch (e) {
      this.error = e instanceof Error ? e.message : String(e);
      return false;
    } finally {
      this.checking = false;
    }
  }

  /** Télécharge et installe la mise à jour, puis relance FindWren. */
  async install(): Promise<void> {
    if (!this.update) return;
    this.error = null;
    this.progress = { done: 0, total: 0 };
    try {
      await this.update.downloadAndInstall((ev) => {
        if (!this.progress) return;
        if (ev.event === 'Started') this.progress = { done: 0, total: ev.data.contentLength ?? 0 };
        else if (ev.event === 'Progress') this.progress = { ...this.progress, done: this.progress.done + ev.data.chunkLength };
      });
      await relaunch();
    } catch (e) {
      this.error = e instanceof Error ? e.message : String(e);
      this.progress = null;
    }
  }

  /** Vérification en arrière-plan : peu après le démarrage, puis toutes les 24 h. */
  start(onFound: (version: string) => void) {
    const run = async () => {
      if (await this.check()) onFound(this.available!.version);
    };
    setTimeout(run, 15_000);
    clearInterval(this.timer);
    this.timer = setInterval(run, 24 * 3600 * 1000);
  }
}

export const updates = new Updates();
