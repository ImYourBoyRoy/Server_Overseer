// Small per-person conveniences (the last tab, the last host). Never required for the app to work: storage
// can be missing or blocked, so every access is guarded and falls back silently.
export function getPref(key: string): string | null {
  try {
    return localStorage.getItem(`overseer.${key}`);
  } catch {
    return null;
  }
}

export function setPref(key: string, value: string): void {
  try {
    localStorage.setItem(`overseer.${key}`, value);
  } catch {
    // ignore: the preference is simply not remembered
  }
}
