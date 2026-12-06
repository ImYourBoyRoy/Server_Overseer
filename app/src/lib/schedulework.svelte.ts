import { defaultDraft } from './schedule.ts';

// The schedule draft a person is working on, kept per server for the life of the window so that switching to another tab
// and back does not throw the work away. Nothing here is saved to disk or sent anywhere; it is one small object per
// server (the number of servers is the bound).
export interface ScheduleWork {
  mode: 'build' | 'paste';
  draft: ReturnType<typeof defaultDraft>;
  pasted: string;
}

const work = new Map<string, ScheduleWork>();

export function scheduleWork(hostId: string): ScheduleWork {
  const have = work.get(hostId);
  if (have) return have;
  const fresh = $state<ScheduleWork>({ mode: 'build', draft: defaultDraft(), pasted: '' });
  work.set(hostId, fresh);
  return fresh;
}
