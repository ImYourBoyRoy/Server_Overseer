// The app-update state, kept in step with the backend. The backend publishes every change as an `app-update` event, so
// this only mirrors it and relays the person's button presses.

import { appUpdateAuto, appUpdateCheck, appUpdateDismiss, appUpdateDownload, appUpdateInstall, appUpdateSkip, appUpdateState, insideApp, onAppUpdate } from './api.ts';
import { shouldAnnounce } from './appupdate.ts';
import { notify } from './notify.ts';
import { getPref, setPref } from './prefs.ts';
import type { AppUpdateState } from './types.ts';

class AppUpdateStore {
  state = $state<AppUpdateState | null>(null);
  private started = false;

  /** Adopts a published state, announcing a newly found version once (a person can mute it with the notifications switch). */
  private adopt(s: AppUpdateState): void {
    this.state = s;
    if (shouldAnnounce(s, getPref('update.announced')) && s.release) {
      setPref('update.announced', s.release.version);
      void notify('Server Overseer update available', `Version ${s.release.version} is ready to download. Open the update notice at the top to install it.`);
    }
  }

  async start(): Promise<void> {
    if (this.started || !insideApp()) return;
    this.started = true;
    try {
      await onAppUpdate((s) => this.adopt(s));
      this.adopt(await appUpdateState());
    } catch {
      // No backend (a plain browser): there is simply nothing to show.
    }
  }

  /** Runs one backend call and adopts the state it returns; a failure is shown through the published state. */
  private async run(call: () => Promise<AppUpdateState | void>): Promise<void> {
    try {
      const s = await call();
      if (s) this.adopt(s);
    } catch {
      // The backend already published the failure as a state; nothing more to do here.
    }
  }

  check = () => this.run(appUpdateCheck);
  download = () => this.run(appUpdateDownload);
  install = () => this.run(appUpdateInstall);
  dismiss = () => this.run(appUpdateDismiss);
  skip = (version: string) => this.run(() => appUpdateSkip(version));
  setAuto = (on: boolean) => this.run(() => appUpdateAuto(on));
}

export const appUpdate = new AppUpdateStore();
