// Keyboard details shared by the windows.

export const isMac = typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.userAgent);

/** How long after a composition ends a key press still counts as part of it. */
const COMPOSITION_TAIL_MS = 100;
let compositionEndedAt = -Infinity;
if (typeof window !== 'undefined') {
  window.addEventListener('compositionend', () => (compositionEndedAt = Date.now()), true);
}

/**
 * True when a key press belongs to an input method, such as the Enter that
 * picks a Japanese or Chinese candidate. WebKit on macOS sends that Enter
 * just after `compositionend`, with `isComposing` already false.
 */
export function isImeKey(e: KeyboardEvent): boolean {
  return e.isComposing || e.keyCode === 229 || Date.now() - compositionEndedAt < COMPOSITION_TAIL_MS;
}

/** "mod+o" for ⌘O on a Mac and Ctrl+O elsewhere. */
export function combo(e: KeyboardEvent): string {
  const mod = isMac ? e.metaKey : e.ctrlKey;
  return `${mod ? 'mod+' : ''}${e.key.toLowerCase()}`;
}
