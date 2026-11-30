// Raccourcis clavier : capture, correspondance et affichage, quelle que soit la disposition du clavier.
//
// - Raccourcis de l'application : comparés au caractère de la touche (Ctrl+W = la touche marquée W,
//   en AZERTY comme en QWERTY), avec repli sur la position pour les chiffres (en AZERTY, la touche
//   « 1 » produit « & » sans Maj).
// - Raccourcis globaux : Windows (et Tauri) les identifient par la position physique de la touche.
//   On enregistre donc la position (`KeyQ`, `Digit1`…), et l'affichage la traduit en caractère
//   grâce à la carte du clavier (API Keyboard Map de WebView2).
import type { Shortcut } from './api';

let layout: Map<string, string> | null = null;

/** Charge la carte du clavier (code physique → caractère). Sans effet si l'API est absente. */
export async function loadKeyboardLayout(): Promise<void> {
  try {
    const kb = (navigator as unknown as { keyboard?: { getLayoutMap(): Promise<Map<string, string>> } }).keyboard;
    if (kb) layout = new Map(await kb.getLayoutMap());
  } catch {
    layout = null;
  }
}

const NAMES: Record<string, string> = {
  shift: 'Maj',
  space: 'Espace',
  enter: 'Entrée',
  cmdorctrl: 'Ctrl',
  control: 'Ctrl',
  escape: 'Échap',
  delete: 'Suppr',
  backspace: 'Retour arrière',
  arrowup: '↑',
  arrowdown: '↓',
  arrowleft: '←',
  arrowright: '→',
  pageup: 'Page préc.',
  pagedown: 'Page suiv.',
  super: 'Win',
  meta: 'Win',
};

/** Code physique d'un jeton enregistré : `Q` → `KeyQ`, `1` → `Digit1`, `Backquote` → `Backquote`. */
function codeOf(token: string): string {
  if (/^[A-Za-z]$/.test(token)) return `Key${token.toUpperCase()}`;
  if (/^[0-9]$/.test(token)) return `Digit${token}`;
  return token;
}

/** Affichage français d'une combinaison : `["Ctrl", "Maj", "C"]`. */
export function prettyKeys(keys: string, global = false): string[] {
  return keys
    .split('+')
    .map((k) => k.trim())
    .filter(Boolean)
    .map((k) => {
      const named = NAMES[k.toLowerCase()];
      if (named) return named;
      if (global && layout) {
        const ch = layout.get(codeOf(k));
        if (ch && ch.trim()) return ch.toUpperCase();
      }
      return k.length === 1 ? k.toUpperCase() : k;
    });
}

/** Libellé d'un raccourci des paramètres : « Ctrl + Maj + C ». */
export function shortcutLabel(s: Shortcut | undefined, sep = ' + '): string {
  return s?.keys ? prettyKeys(s.keys, s.global).join(sep) : '';
}

/** L'événement correspond-il au raccourci (format « Ctrl+Shift+C ») ? */
export function matchKeys(e: KeyboardEvent, keys: string): boolean {
  if (!keys) return false;
  const parts = keys.split('+').map((p) => p.trim().toLowerCase());
  const key = parts.pop() ?? '';
  const want = {
    ctrl: parts.includes('ctrl') || parts.includes('cmdorctrl') || parts.includes('control'),
    shift: parts.includes('shift') || parts.includes('maj'),
    alt: parts.includes('alt'),
  };
  if (e.ctrlKey !== want.ctrl || e.shiftKey !== want.shift || e.altKey !== want.alt) return false;
  const alias: Record<string, string> = { entrée: 'enter', space: ' ', espace: ' ', suppr: 'delete' };
  const k = e.key.toLowerCase();
  if (k === (alias[key] ?? key)) return true;
  // Chiffres : la position compte (AZERTY), et les lettres hors alphabet latin (clavier cyrillique…).
  if (/^[0-9]$/.test(key)) return e.code === `Digit${key}` || e.code === `Numpad${key}`;
  if (/^[a-z]$/.test(key) && !/^[a-z]$/.test(k)) return e.code === `Key${key.toUpperCase()}`;
  return false;
}

const MODIFIERS = ['Control', 'Shift', 'Alt', 'Meta', 'AltGraph', 'OS'];

export type Captured = { keys: string } | { error: string } | null;

/**
 * Transforme une frappe en combinaison à enregistrer. `null` tant que seule une touche de
 * modification est enfoncée.
 */
export function captureKeys(e: KeyboardEvent, global: boolean): Captured {
  if (MODIFIERS.includes(e.key)) return null;
  const parts: string[] = [];
  if (e.ctrlKey) parts.push('Ctrl');
  if (e.altKey) parts.push('Alt');
  if (e.shiftKey) parts.push('Shift');
  let key: string;
  if (e.code === 'Space') key = 'Space';
  else if (/^F([1-9]|1[0-9]|2[0-4])$/.test(e.code)) key = e.code;
  else if (global) {
    // Position physique : ce que Windows enregistre.
    key = e.code.replace(/^Key/, '').replace(/^Digit/, '');
  } else if (/^Digit[0-9]$/.test(e.code)) key = e.code.slice(5);
  else if (e.key.length === 1 && /\p{L}/u.test(e.key)) key = e.key.toUpperCase();
  else if (/^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else key = e.key.length === 1 ? e.key : e.code;
  if (!key) return null;
  parts.push(key);
  const isF = /^F\d+$/.test(key);
  if (global && !e.ctrlKey && !e.altKey && !isF) {
    return { error: 'Un raccourci global doit comporter Ctrl ou Alt (Maj seule bloquerait les majuscules).' };
  }
  if (!global && !e.ctrlKey && !e.altKey && !isF) {
    return { error: 'Ajoutez Ctrl ou Alt : une touche seule gênerait la saisie.' };
  }
  return { keys: parts.join('+') };
}

/** Raccourcis par défaut (identiques à ceux du moteur). */
export const DEFAULT_SHORTCUTS: Shortcut[] = [
  { action: 'launcher', label: 'Ouvrir la recherche rapide', keys: 'Alt+Space', global: true },
  { action: 'newTab', label: 'Nouvel onglet', keys: 'Ctrl+T', global: false },
  { action: 'closeTab', label: "Fermer l'onglet", keys: 'Ctrl+W', global: false },
  { action: 'focusSearch', label: 'Aller au champ de recherche', keys: 'Ctrl+F', global: false },
  { action: 'reveal', label: "Ouvrir l'emplacement du fichier", keys: 'Ctrl+Enter', global: false },
  { action: 'copyPath', label: 'Copier le chemin complet', keys: 'Ctrl+Shift+C', global: false },
  { action: 'toggleDetails', label: 'Afficher ou masquer les détails', keys: 'Ctrl+D', global: false },
];

/** Combinaisons réservées par FindWren lui-même. */
export const BUILTIN_KEYS: { keys: string; label: string }[] = [
  { keys: 'Ctrl+Tab', label: "Onglet suivant" },
  { keys: 'Ctrl+Shift+Tab', label: 'Onglet précédent' },
  { keys: 'Ctrl+Shift+T', label: "Rouvrir l'onglet fermé" },
  { keys: 'Ctrl+,', label: 'Paramètres' },
  { keys: 'Ctrl+A', label: 'Tout sélectionner' },
  { keys: 'Ctrl+C', label: 'Copier les fichiers' },
  ...Array.from({ length: 9 }, (_, k) => ({ keys: `Ctrl+${k + 1}`, label: `Onglet ${k + 1}` })),
];
