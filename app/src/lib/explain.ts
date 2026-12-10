import { reasonSentence } from './services.ts';
import type { CallFailure } from './types.ts';

/** What the person was changing when the daemon refused with `stale`: each has its own plain sentence. */
export type Subject = 'restart' | 'policy' | 'other';

/** A daemon refusal as one plain sentence. `subject` only matters for `stale`, which means "it changed since you looked". */
export function explain(f: CallFailure, subject: Subject = 'restart'): string {
  if (f.kind !== 'remote') return f.message;
  switch (f.code) {
    case 'busy':
      return 'A job is already running on this host. Wait for it, or stop it.';
    case 'held':
      return reasonSentence('queue_held');
    case 'stale':
      if (subject === 'policy') return 'The rules on the host changed after you read them, so nothing was saved. Reload to see the current rules, then make your changes again.';
      if (subject === 'other') return 'This changed on the host since you looked, so nothing was done. It has been read again; review it and try again.';
      return 'The restart advice changed since you looked. It has been refreshed; review it and try again.';
    case 'unavailable':
      if (/audit log/i.test(f.message)) return `${f.message}. Nothing was changed. Reinstall the daemon from this app: newer versions keep the audit log in the daemon's own state directory.`;
      return f.message;
    default:
      return f.message;
  }
}
