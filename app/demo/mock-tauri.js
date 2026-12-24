const host = (id, name, role, local, user, addr) => ({ id, name, role, tags: [], user, local, source: local ? 'local' : 'inventory', removable: false, port: 22, monitor: true, refresh_minutes: 0, key_path: '', overridden: false, login_account: '', addresses: addr ? [{ addr, label: 'primary', enabled: true }] : [] });
const hosts = [host('builder', 'builder', 'primary-builder', false, 'alice', '192.0.2.21'), host('spare', 'spare', 'spare-compute', false, 'alice', '192.0.2.33'), host('files', 'files', 'file-server', false, 'alice', '192.0.2.40'), host('lab', 'lab', 'gpu-lab', false, 'alice', '192.0.2.50'), host('laptop', 'laptop', 'this device', true, '', null)];
const disk = (device, fstype, mount, size, pct) => ({ device, fstype, mount, size_bytes: size, used_bytes: Math.round(size * pct / 100), avail_bytes: Math.round(size * (100 - pct) / 100), percent: pct });
const upd = (n, sec) => Array.from({ length: n }, (_, i) => ({ package: `pkg${i}`, old: '1.0', new: '1.1', repo: i < sec ? 'Ubuntu:26.04/resolute-security' : 'Ubuntu:26.04/resolute-updates' }));
const state = {
  updates: { builder: 7, spare: 3, files: 12, lab: 0 },
  boot: { builder: 'B0', spare: 'B0', files: 'B0', lab: 'B0' },
  down: {}, // id -> remaining probe polls that fail
  applied: {}, // id -> polls seen
  excluded: [], limits: {}, history: [],
  book: { modes: {}, requests: [{ id: 'abc123', host: 'builder', class: 'restart', op: {}, summary: 'reboot (verdict v1)', reason: 'Kernel and openssh security updates are pending; the nightly window has passed.', requested_at: Math.round(Date.now() / 1000) - 90, expires_at: Math.round(Date.now() / 1000) + 1700, state: 'pending', decided_at: null, decided_by: null, job_id: null, result: '' }] },
};
const status = (id) => {
  const dead = (state.down[id] ?? 0) > 0;
  if (dead) { state.down[id] -= 1; return { id, ok: false, error: 'no route', error_kind: 'unreachable', via: null, tests: [], facts: null, updates: [], services: [], timers: [], ports: [], containers: [], vms: [], own_addresses: [], disks: [], procs: [], busy_cpu: [], sessions: [], restart: null, plan: null, checked_at: Math.round(Date.now() / 1000) }; }
  return {
    id, ok: true, error: null, error_kind: null, via: '192.0.2.21', tests: [],
    facts: { hostname: id, os: 'Ubuntu 26.04.1 LTS', kernel: '7.0.0-43-generic', newest_kernel: id === 'files' ? '7.0.0-44-generic' : '7.0.0-43-generic', uptime_since: state.boot[id] ?? 'B0', load: '0.4 0.5 0.6', reboot_required: id === 'files', reboot_pkgs: [], upgradable: state.updates[id] ?? 0, root_used: '26%', mem_total_mb: 64000, mem_avail_mb: 40000, update_clean: 'update-clean 3.0.0a1', cores: 32 },
    updates: upd(state.updates[id] ?? 0, id === 'files' ? 4 : 1), services: id === 'builder' ? [['ssh.service','active','running','enabled','OpenBSD Secure Shell server'],['docker.service','active','running','enabled','Docker Application Container Engine'],['libvirtd.service','active','running','enabled','libvirt daemon'],['unattended-upgrades.service','active','running','enabled','Unattended Upgrades Shutdown'],['cron.service','active','running','enabled','Regular background program processing'],['apport.service','failed','failed','enabled','automatic crash report generation'],['snapd.service','active','running','enabled','Snap Daemon'],['fstrim.service','inactive','dead','static','Discard unused blocks']].map(([unit,active,sub,enabled,description])=>({unit,active,sub,enabled,description})) : id === 'lab' ? [{ unit: 'gpu.service', active: 'failed', sub: 'failed', enabled: 'enabled', description: 'GPU job' }] : [], timers: [], ports: id === 'builder' ? [{proto:'tcp',address:'0.0.0.0',port:22,process:'sshd',pid:1042},{proto:'tcp',address:'0.0.0.0',port:8080,process:'grafana',pid:2200},{proto:'tcp',address:'127.0.0.1',port:6333,process:'qdrant',pid:3100},{proto:'udp',address:'0.0.0.0',port:5353,process:'avahi-daemon',pid:900}] : [], containers: id === 'builder' ? [{name:'qdrant-cpu',image:'qdrant/qdrant:latest',status:'Up 9 days (healthy)',ports:'127.0.0.1:6333->6333/tcp'},{name:'monitor',image:'monitor:1',status:'Up 7 days (healthy)',ports:''}] : [],
    vms: id === 'builder' ? [{ name: 'mac-guest', state: 'running' }] : [], own_addresses: [],
    disks: id === 'builder' ? [disk('/dev/sda2', 'ext4', '/', 480e9, 26), disk('/dev/sdb1', 'ext4', '/srv/vmstore', 1e12, 93)] : id === 'files' ? [disk('/dev/sda2', 'ext4', '/', 480e9, 41), disk('/dev/sdb1', 'xfs', '/mnt/archive', 12e12, 78)] : [disk('/dev/sda2', 'ext4', '/', 1e12, id === 'laptop' ? 86 : 30)],
    procs: [], busy_cpu: [], sessions: [], restart: null, plan: null, checked_at: Math.round(Date.now() / 1000),
  };
};
const PKGS = ['openssh-server', 'libssl3t64', 'linux-image-generic', 'systemd', 'curl', 'tzdata', 'python3-minimal', 'sudo', 'libc6', 'nginx', 'docker-ce', 'ca-certificates'];

const unit = (name, desc, over = {}) => ({ name, kind: name.split('.').pop(), load: 'loaded', active: 'active', sub: 'running', enablement: 'enabled', description: desc, since: Math.floor(Date.now() / 1000) - 86400 * 9, main_pid: 1000 + name.length * 37, memory_bytes: 40e6 + name.length * 3e6, cpu_secs: 12, fragment: '/usr/lib/systemd/system/' + name, has_override: false, other_dropins: false, failed: false, result: '', needs_restart: null, template: false, transient: false, protection: null, allowed: ['stop', 'restart'], ...over });
const UNITS = [
  unit('apport.service', 'automatic crash report generation', { active: 'failed', sub: 'failed', failed: true, result: 'exit-code', main_pid: 0, memory_bytes: null, allowed: ['start', 'reset_failed'] }),
  unit('docker.service', 'Docker Application Container Engine', { needs_restart: true }),
  unit('libvirtd.service', 'libvirt daemon'),
  unit('nginx.service', 'A high performance web server', { has_override: true }),
  unit('ssh.service', 'OpenBSD Secure Shell server', { protection: { level: 'guarded', reason: 'guarded_restart' }, allowed: ['restart', 'reload'] }),
  unit('cron.service', 'Regular background program processing daemon'),
  unit('unattended-upgrades.service', 'Unattended Upgrades Shutdown'),
  unit('apt-daily.timer', 'Daily apt download activities', { active: 'active', sub: 'waiting', main_pid: 0 }),
  unit('overseerd.service', 'Server Overseer daemon', { protection: { level: 'blocked', reason: 'self' }, allowed: [] }),
];
const pol = { busy: { watch: ['apt', 'dpkg'], cpu_percent: 200, vms: true, sessions: true, on_busy: 'warn' }, before_reboot: [], after_reboot: [] };
const jobs = {}; // id -> {host, polls, kind}
let jobSeq = 0;
const jobRec = (id, j) => ({ id, summary: j.kind === 'apply' ? 'Install updates' : 'Restart', state: j.polls < 3 ? 'running' : (j.kind === 'reboot' ? 'interrupted' : (j.fail ? 'failed' : 'ok')), started: 0, ended: null, exit: null, requested_by: 'mock', note: j.fail ? 'dpkg returned an error' : null });
window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
window.__TAURI_INTERNALS__ = {
  transformCallback: () => 1,
  metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main', windowLabel: 'main' } },
  invoke: async (cmd, args) => {
    switch (cmd) {
      case 'list_hosts': return { inventory_path: '~/overseer/inventory.yaml', warning: null, hosts };
      case 'probe_host': { await new Promise((r) => setTimeout(r, 250 + Math.random() * 300)); const st = status(args.id); if (st.ok && args.id === 'builder') { st.ports = [{proto:'tcp',address:'0.0.0.0',port:22,process:'sshd',pid:1042},{proto:'tcp',address:'0.0.0.0',port:8080,process:'grafana',pid:2200},{proto:'tcp',address:'127.0.0.1',port:6333,process:'qdrant',pid:3100},{proto:'udp',address:'0.0.0.0',port:5353,process:'avahi-daemon',pid:900}]; st.containers = [{name:'qdrant-cpu',image:'qdrant/qdrant:latest',status:'Up 9 days (healthy)',ports:'127.0.0.1:6333->6333/tcp'},{name:'monitor',image:'monitor:1',status:'Up 7 days (healthy)',ports:''}]; } return st; }
      case 'nettest_history': {
        const n = Math.floor(Date.now() / 1000);
        const addr = (a, label, avg, ports, extra = {}) => ({ addr: a, label, latency: { sent: 10, received: 10, min_ms: avg * 0.8, avg_ms: avg, max_ms: avg * 1.4 }, ports, path: null, throughput: null, ...extra });
        const app = (host, ip, avg, mbps) => ({ kind: 'app', key: host, at: n - 600, data: { host, ssh_port: 22, ran_at: n - 600, addresses: [addr(ip, 'LAN', avg, [{ port: 22, state: 'open', ms: avg, hint: null }, { port: 8080, state: 'open', ms: avg, hint: null }, { port: 445, state: 'open', ms: avg, hint: null }], { throughput: { down_mbps: mbps, up_mbps: mbps * 0.94, down_bytes: 40e6, up_bytes: 38e6, down_cut: false, up_cut: false, error: null } })] } });
        const hostsT = ['builder', 'spare', 'files', 'lab'];
        const IP = { builder: '192.0.2.21', spare: '192.0.2.33', files: '192.0.2.40', lab: '192.0.2.50' };
        const cell = (t, ms, state = 'open') => ({ target: t, addr: IP[t], port: 22, state, ms, hint: null });
        return [
          app('builder', '192.0.2.21', 0.6, 941), app('spare', '192.0.2.33', 0.8, 938), app('files', '192.0.2.40', 0.7, 934), app('lab', '192.0.2.50', 1.1, 911),
          { kind: 'matrix', key: 'grid', at: n - 500, data: { ran_at: n - 500, rows: hostsT.map((src, i) => ({ source: src, via: null, error: null, cells: hostsT.filter((t) => t !== src).map((t, j) => (src === 'lab' && t === 'files' ? cell(t, null, 'dropped') : cell(t, 0.4 + ((i + j) % 3) * 0.3))) })) } },
        ];
      }
      case 'rules_all': return {};
      case 'local_user': return 'alice';
      case 'service_protection': return {};
      case 'bundle_info': return { version: '0.2.0' };
      case 'app_update_state': case 'app_update_dismiss': case 'app_update_auto': case 'app_update_check': case 'app_update_download': case 'app_update_skip': {
        // `?update` in the address plays an offered update (the screenshots use it); without it the app is simply up to date.
        const offered = new URLSearchParams(location.search).has('update');
        if (cmd === 'app_update_auto') state.updAuto = args.on;
        if (cmd === 'app_update_skip') state.updSkipped = true;
        if (cmd === 'app_update_download') state.updReady = true;
        const phase = !offered ? { kind: 'up_to_date' } : state.updReady ? { kind: 'ready' } : { kind: 'available' };
        return { configured: true, current_version: '0.2.0', install: { kind: 'app_image', self_update: true, detail: 'Updates replace this AppImage file in place.' }, phase, release: offered ? { version: '0.3.0', notes: 'Added\n- Services: restart several units across servers in one run.\n- Network tests: a server-to-server grid.\n\nFixed\n- The Services tab no longer re-reads protection data in a loop on an older daemon.', published: Math.round(Date.now() / 1000) - 86400, url: 'https://github.com/ImYourBoyRoy/Server_Overseer/releases/tag/v0.3.0' } : null, last_checked: Math.round(Date.now() / 1000) - 120, skipped: !!state.updSkipped, auto_check: state.updAuto ?? true, just_updated: null, releases_url: 'https://github.com/ImYourBoyRoy/Server_Overseer/releases' };
      }
      case 'history_load': return state.history;
      case 'history_save': { const i = state.history.findIndex((r) => r.id === args.run.id); if (i >= 0) state.history[i] = args.run; else state.history.unshift(args.run); return null; }
      case 'history_clear': state.history = []; return null;
      case 'bulk_prefs': return { excluded: state.excluded, limits: state.limits };
      case 'bulk_set_excluded': state.excluded = state.excluded.filter((x) => x !== args.id); if (args.excluded) state.excluded.push(args.id); return { excluded: state.excluded, limits: state.limits };
      case 'bulk_set_limits': state.limits[args.kind] = args.limits; return { excluded: state.excluded, limits: state.limits };
      case 'approvals_get': return state.book;
      case 'approval_decide': { const r = state.book.requests.find((x) => x.id === args.id); r.state = args.approve ? 'executed' : 'denied'; r.decided_by = 'app'; if (args.approve) r.job_id = 'j-000009'; return r; }
      case 'approval_set_mode': { const m = state.book.modes[args.host] ?? { apply: 'ask', restart: 'ask' }; m[args.class] = args.mode; state.book.modes[args.host] = m; return state.book; }
      case 'mcp_write_hosts': return { hosts_file: '~/.config/overseer/mcp.json', hosts: 4, command: '/opt/overseer/overseer' };
      case 'settings_backup': return '~/.config/overseer/backups/backup-1';
      case 'accounts_book': return { accounts: [{ id: 'a1', label: 'Lab admin', username: 'alice', note: '', has_password: true }], assign: Object.fromEntries(['builder', 'spare', 'files', 'lab'].map((h) => [h, { ssh: 'a1', sudo: 'a1' }])), vault_ok: true, vault_message: '' };
      case 'store_info': return { path: '~/.config/overseer/overseer.db', bytes: 1843200, runs: state.history.length, nettests: 12, samples: 864, versions: 9, hosts: ['builder', 'files', 'old-box'] };
      case 'store_clear': case 'store_forget_host': return { path: '~/.config/overseer/overseer.db', bytes: 1200000, runs: 0, nettests: 0, samples: 0, versions: 0, hosts: [] };
      case 'trend_samples': { const n = Math.floor(Date.now() / 1000); return Array.from({ length: 40 }, (_, i) => ({ t: n - (40 - i) * 3600, disk: 80 + i * 0.3, mem: 35 + (i % 7), load: 2 + (i % 5) })); }
      case 'trend_import': return 0;
      case 'uninstall_daemon_saved': case 'install_daemon_saved': await new Promise((r) => setTimeout(r, 400)); throw 'sudo said the password was wrong (mock).';
      case 'config_versions': case 'fleet_changes': {
        const n = Math.floor(Date.now() / 1000);
        const sys0 = { os: 'Ubuntu 26.04.1 LTS', kernel: '7.0.0-43-generic', cores: 32, mem_total_mb: 64000, units: [{ unit: 'ssh.service', enabled: 'enabled' }, { unit: 'smbd.service', enabled: 'enabled' }], ports: [{ proto: 'tcp', address: '0.0.0.0', port: 22, process: 'sshd' }], containers: [{ name: 'qdrant-cpu', image: 'qdrant/qdrant:1.14' }], vms: ['mac-guest'], disks: [{ mount: '/', size_bytes: 480e9 }] };
        const sys1 = { ...sys0, kernel: '7.0.0-48-generic', units: [{ unit: 'ssh.service', enabled: 'enabled' }, { unit: 'smbd.service', enabled: 'disabled' }], ports: [...sys0.ports, { proto: 'tcp', address: '0.0.0.0', port: 8080, process: 'python3' }], containers: [{ name: 'qdrant-cpu', image: 'qdrant/qdrant:1.15' }] };
        const p0 = { policy: JSON.parse(JSON.stringify(pol)), hooks: [] };
        const p1 = { policy: { ...JSON.parse(JSON.stringify(pol)), before_reboot: [{ id: 't1', title: 'Stop the backup job', enabled: true }] }, hooks: [] };
        const s0 = { exists: true, managed: { upgrade_mode: 'full', cache_clean: 'all', skip: [], locks: [{ package: 'nvidia-driver-580' }] } };
        const s1 = { exists: true, managed: { upgrade_mode: 'full', cache_clean: 'all', skip: [], locks: [] } };
        const h = args.id ?? 'builder';
        const list = [
          { id: 9, host: h, kind: 'system', first_seen: n - 3600, last_seen: n - 60, revision: null, body: sys1, previous: sys0 },
          { id: 8, host: 'files', kind: 'settings', first_seen: n - 7200, last_seen: n - 60, revision: 'r2', body: s1, previous: s0 },
          { id: 7, host: h, kind: 'policy', first_seen: n - 86400, last_seen: n - 60, revision: '3', body: p1, previous: p0 },
          { id: 6, host: h, kind: 'daemon', first_seen: n - 2 * 86400, last_seen: n - 60, revision: null, body: { version: '0.2.0', protocol: 3, features: ['services/3'] }, previous: { version: '0.1.0', protocol: 3, features: ['services/2'] } },
          { id: 3, host: h, kind: 'policy', first_seen: n - 5 * 86400, last_seen: n - 86400, revision: '2', body: p0, previous: null },
          { id: 2, host: h, kind: 'system', first_seen: n - 5 * 86400, last_seen: n - 3600, revision: null, body: sys0, previous: null },
        ];
        return cmd === 'fleet_changes' ? list.filter((v) => v.previous !== null) : list.filter((v) => v.host === h && (!args.kind || v.kind === args.kind));
      }
      case 'daemon_call': {
        const op = args.op.op; const id = args.id;
        if (id === 'laptop') throw { kind: 'not_installed', message: 'no daemon' };
        if ((state.down[id] ?? 0) > 0 && op !== 'x') throw { kind: 'unreachable', message: 'down' };
        if (op === 'status') return { kind: 'status', status: { daemon_version: id === 'lab' ? '0.1.0' : '0.2.0', protocol: 3, host: id, engine: 'overseer-engine 0.2.0', held: false, running: null, features: ['services/3', 'schedule-preview/1'] } };
        if (op === 'get_policy') return { kind: 'policy', revision: 3, policy: JSON.parse(JSON.stringify(pol)), hooks: [], problems: [] };
        if (op === 'get_update_settings') return { kind: 'update_settings', info: { revision: 'r2', path: '/etc/overseer/fleet.policy', exists: true, managed: { upgrade_mode: 'full', cache_clean: 'all', skip: [], locks: [{ package: 'docker-ce', version: '5:29.1.0', since: '2026-12-01' }] }, file: { hold: [], skip: [] }, locks_applied: ['docker-ce'], writable: true, note: '' } };
        if (op === 'list_units') return { kind: 'units', units: UNITS, total: UNITS.length, truncated: false, taken_at: Math.floor(Date.now() / 1000) };
        if (op === 'busy') return { kind: 'busy', items: [], blocking: false, on_busy: 'warn' };
        if (op === 'list_jobs') { const list = Object.entries(jobs).filter(([, j]) => j.host === id).map(([k, j]) => { j.polls += 1; return jobRec(k, j); }); return { kind: 'jobs', jobs: list }; }
        if (op === 'plan' || op === 'verdict') {
          if (op === 'plan') return { kind: 'plan', doc: { pending: false, notes: [], violations: [], apt: { upgrade: Array.from({ length: state.updates[id] ?? 0 }, (_, i) => ({ kind: 'upgrade', package: PKGS[i % PKGS.length], old: '1.' + i + '.0-1', new: '1.' + i + '.1-1' })), autoremove: [], fix_broken: [], rc_purge: { eligible: [], protected: [] }, index_age_hours: 2 }, snap: { available: true, refresh: [], prune: [], error: null }, system: { dkms_problems: [], required_services_down: [], firmware: { updates: [] } } }, exit: 0 };
          return { kind: 'verdict', verdict_id: 'v-' + id, doc: { restart: { action: id === 'files' ? 'reboot' : 'none', headline: '', reasons: [], services: [], blockers: [] } } };
        }
        if (op === 'apply' || op === 'reboot' || op === 'shutdown') {
          const k = 'j' + (++jobSeq); jobs[k] = { host: id, polls: 0, kind: op === 'apply' ? 'apply' : op, fail: id === 'spare' && op === 'apply' };
          if (op === 'apply' && !jobs[k].fail) setTimeout(() => (state.updates[id] = 0), 6000);
          if (op === 'reboot') { setTimeout(() => { state.down[id] = 3; state.boot[id] = 'B1'; }, 5000); }
          return { kind: 'accepted', job_id: k };
        }
        throw { kind: 'remote', code: 'invalid', message: 'mock' };
      }
      default: console.log('UNMOCKED ' + cmd); return null;
    }
  },
};
