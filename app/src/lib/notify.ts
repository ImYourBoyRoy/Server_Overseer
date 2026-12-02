// Desktop notifications for the end of a bulk run. Never required: if the system refuses, or a notification service
// is missing, the run still finishes and stays on the page.

import { getPref, setPref } from './prefs.ts';

export const notificationsOn = (): boolean => getPref('notify') !== 'off';
export const setNotificationsOn = (on: boolean): void => setPref('notify', on ? 'on' : 'off');

export async function notify(title: string, body: string): Promise<void> {
  if (!notificationsOn()) return;
  try {
    const n = await import('@tauri-apps/plugin-notification');
    let ok = await n.isPermissionGranted();
    if (!ok) ok = (await n.requestPermission()) === 'granted';
    if (ok) n.sendNotification({ title, body });
  } catch {
    /* no notification service here; the page already shows the result */
  }
}
