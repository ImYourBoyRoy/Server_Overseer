// Which copy-settings dialog is open, and what it was opened for. The dialog itself is mounted once, at the app's root, so the
// Update settings card (inside one server's page) and the fleet page can both open it without passing the fleet down.

import type { Run } from './bulkrun.ts';

export type CopyRequest =
  /** Copy one server's saved update settings to others. `source` is null when the person chooses it in the dialog. */
  | { mode: 'copy'; source: string | null; targets: string[]; sourceFixed: boolean }
  /** Undo a settings run (or a part of it). */
  | { mode: 'undo'; run: Run; hosts: string[] };

class CopyDialogStore {
  request = $state<CopyRequest | null>(null);

  copy(source: string | null, targets: string[] = [], sourceFixed = false): void {
    this.request = { mode: 'copy', source, targets: targets.filter((t) => t !== source), sourceFixed: sourceFixed && !!source };
  }

  undo(run: Run, hosts: string[] = []): void {
    this.request = { mode: 'undo', run, hosts };
  }

  close(): void {
    this.request = null;
  }
}

export const copyDialog = new CopyDialogStore();
