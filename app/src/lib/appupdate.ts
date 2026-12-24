// What the window says about an update of this app. Pure functions over the state the backend publishes; the backend
// decides everything (what can update itself, what is offered), this file only words it.

import type { AppUpdateState } from './types.ts';

/** The top-bar chip: only when something needs a person's attention. */
export function updateChip(s: AppUpdateState | null): { text: string; tone: 'info' | 'ok' | 'warn' } | null {
  if (!s || !s.configured || !s.release) return null;
  const v = s.release.version;
  switch (s.phase.kind) {
    case 'available':
      return s.skipped ? null : { text: `Update ${v} available`, tone: 'info' };
    case 'downloading':
      return { text: `Downloading ${v}${s.phase.percent != null ? ` ${s.phase.percent}%` : '…'}`, tone: 'info' };
    case 'ready':
      return { text: `Restart to update to ${v}`, tone: 'ok' };
    case 'installing':
      return { text: `Installing ${v}…`, tone: 'info' };
    case 'failed':
      return { text: `Update ${v} failed`, tone: 'warn' };
    default:
      return null;
  }
}

/** One plain sentence about where things stand, for the top of the dialog. */
export function headline(s: AppUpdateState): string {
  if (!s.configured) return 'Updates are not set up in this build.';
  const v = s.release?.version;
  switch (s.phase.kind) {
    case 'checking':
      return 'Looking for a newer version…';
    case 'up_to_date':
      return `You are on the latest version (${s.current_version}).`;
    case 'available':
      return s.skipped ? `Version ${v} is available (you skipped it).` : `Version ${v} is available. You are on ${s.current_version}.`;
    case 'downloading':
      return `Downloading version ${v}…`;
    case 'ready':
      return `Version ${v} is downloaded and its signature checked. Restart to use it.`;
    case 'installing':
      return `Installing version ${v}…`;
    case 'failed':
      return s.phase.message;
    default:
      return `You are on version ${s.current_version}.`;
  }
}

/** Which buttons make sense right now. The backend refuses anything else too. */
export function actions(s: AppUpdateState): { check: boolean; download: boolean; install: boolean; skip: boolean; open: boolean } {
  const k = s.phase.kind;
  const busy = k === 'checking' || k === 'downloading' || k === 'installing';
  const offered = s.release != null && (k === 'available' || k === 'failed');
  return {
    check: s.configured && !busy && k !== 'ready',
    download: s.configured && offered && s.install.self_update,
    install: s.configured && k === 'ready',
    skip: s.configured && s.release != null && k === 'available' && !s.skipped,
    // A copy that cannot replace itself (a .deb, a disk image) is sent to the release page instead.
    open: s.configured && s.release != null && !s.install.self_update && (k === 'available' || k === 'failed'),
  };
}

/** "3.4 MB of 12 MB" while downloading; empty when nothing is downloading. */
export function progressText(s: AppUpdateState, fmt: (n: number) => string): string {
  if (s.phase.kind !== 'downloading') return '';
  const { received, total } = s.phase;
  return total ? `${fmt(received)} of ${fmt(total)}` : fmt(received);
}

/** A desktop notification is worth sending once per version, never for a skipped one. */
export function shouldAnnounce(s: AppUpdateState, announced: string | null): boolean {
  return s.configured && s.phase.kind === 'available' && !s.skipped && s.release != null && s.release.version !== announced;
}
