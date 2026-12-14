// Which service-run dialog is open, and what it was opened for. Mounted once at the app's root (like the settings copy's), so the
// Services tab's drawer and the fleet page can both open it without passing the fleet down.

import type { Run } from './bulkrun.ts';
import type { ServiceAction } from './types.ts';

export type ServiceRequest =
  /** Do one action to one unit on several servers. `source` is the server the person was looking at (left out of the list). */
  | { mode: 'run'; unit: string; action: ServiceAction; targets: string[]; source: string | null }
  /** Put back what a service run changed (or a part of it). */
  | { mode: 'undo'; run: Run; hosts: string[] };

class ServiceDialogStore {
  request = $state<ServiceRequest | null>(null);

  /** From the Services tab (`source` and `unit` known) or the fleet page (the chosen `targets`, no unit yet). */
  open(opts: { unit?: string; action?: ServiceAction; targets?: string[]; source?: string | null } = {}): void {
    const source = opts.source ?? null;
    this.request = { mode: 'run', unit: opts.unit ?? '', action: opts.action ?? 'restart', targets: (opts.targets ?? []).filter((t) => t !== source), source };
  }

  /** Ask again for the servers a run did not get through: the same unit and action, read afresh. */
  retry(run: Run, hosts: string[]): void {
    this.request = { mode: 'run', unit: run.service?.unit ?? '', action: run.service?.action ?? 'restart', targets: hosts, source: null };
  }

  undo(run: Run, hosts: string[] = []): void {
    this.request = { mode: 'undo', run, hosts };
  }

  close(): void {
    this.request = null;
  }
}

export const serviceDialog = new ServiceDialogStore();
