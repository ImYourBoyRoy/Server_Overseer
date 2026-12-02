// What AI agents have asked for through the MCP server. The window only ever shows these, approves or denies them, and
// sets the per-host mode; the agent's own text is shown escaped and labelled untrusted.

import { approvalDecide, approvalSetMode, approvalsGet } from './api.ts';
import { notify } from './notify.ts';
import type { AgentRequest, ApprovalBook, ApprovalMode } from './types.ts';

class AgentStore {
  book = $state<ApprovalBook>({ modes: {}, requests: [] });
  problem = $state('');
  working = $state<Record<string, boolean>>({});
  private started = false;
  private seen = new Set<string>();
  private first = true;

  get pending(): AgentRequest[] {
    return this.book.requests.filter((r) => r.state === 'pending').sort((a, b) => a.requested_at - b.requested_at);
  }

  get recent(): AgentRequest[] {
    return this.book.requests.filter((r) => r.state !== 'pending').sort((a, b) => b.requested_at - a.requested_at).slice(0, 20);
  }

  modeOf(host: string, cls: 'apply' | 'restart'): ApprovalMode {
    return this.book.modes[host]?.[cls] ?? 'ask';
  }

  async refresh(): Promise<void> {
    try {
      this.book = await approvalsGet();
      this.problem = '';
      for (const r of this.pending) {
        if (!this.seen.has(r.id) && !this.first) void notify('An agent is asking for approval', `${r.host}: ${r.summary}`);
        this.seen.add(r.id);
      }
      this.first = false;
    } catch (e) {
      this.problem = String(e);
    }
  }

  /** Poll while the window is open, so a request filed by an agent shows up (and is announced) within seconds. */
  start(): void {
    if (this.started) return;
    this.started = true;
    void this.refresh();
    setInterval(() => void this.refresh(), 4000);
  }

  async decide(id: string, approve: boolean): Promise<void> {
    this.working[id] = true;
    try {
      await approvalDecide(id, approve);
    } catch (e) {
      this.problem = String(e);
    } finally {
      this.working[id] = false;
      await this.refresh();
    }
  }

  async setMode(host: string, cls: 'apply' | 'restart', mode: ApprovalMode): Promise<void> {
    try {
      this.book = await approvalSetMode(host, cls, mode);
    } catch (e) {
      this.problem = String(e);
    }
  }
}

export const agents = new AgentStore();
