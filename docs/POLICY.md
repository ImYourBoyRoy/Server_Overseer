# Host policy: busy rules and before/after reboot tasks

This is the reference for people and for agents (a model with shell access) who edit a host's policy. The daemon on the
host keeps one policy document and follows it. The window's **Rules** tab, the `overseer` command line and any agent all edit
the same document, so none of them can silently overwrite another: every save names the revision it read.

## What the daemon does with it

| Rule | Effect |
|---|---|
| `busy.on_busy = "block"` | A reboot or service restart is **refused** while anything counts as busy, whoever asks. |
| `busy.on_busy = "warn"` | Allowed; the window shows what will be interrupted and asks for confirmation. |
| `before_reboot` tasks | Run in order, then the engine reboots. A failed task stops the reboot unless `on_failure` is `"continue"`. |
| `after_reboot` tasks | Armed just before the reboot; run once, in order, when the host is back (the boot id changed). A reboot that fails disarms them. |

Everything that can be checked in advance (a hook that is missing or unsafe) is checked **before** the reboot starts, so a
reboot is refused instead of half done.

## The document

```json
{
  "busy": {
    "watch": ["cargo", "rustc", "Runner.Worker", "bwrap"],
    "cpu_percent": 200,
    "vms": true,
    "sessions": true,
    "on_busy": "block"
  },
  "before_reboot": [
    { "id": "wait-for-builds", "title": "Wait for builds to finish",
      "action": { "kind": "wait_idle", "max_minutes": 45 } },
    { "id": "stop-ci-vms", "title": "Shut the CI VMs down",
      "note": "Guests must stop cleanly before the host reboots.",
      "action": { "kind": "shutdown_vms", "names": ["macOS", "win-guest"], "timeout_minutes": 15 } }
  ],
  "after_reboot": [
    { "id": "start-ci-vms", "title": "Bring the VMs back", "on_failure": "continue",
      "action": { "kind": "start_vms", "names": [] } }
  ]
}
```

- `busy.watch`: program names exactly as `ps` prints them (15 characters at most); a trailing `*` matches a prefix.
- `busy.cpu_percent`: any program using at least this much CPU counts as busy (100 is one core; 0 turns it off). This finds
  work the name list does not know about, such as a Gradle or Docker build.
- Each task: `id` (lowercase letters, digits, `-`; unique across both lists), `title`, optional `note` (say *why*: the next
  editor reads it), `enabled` (default true), `on_failure` (`"stop"` default or `"continue"`), optional `source` label
  (`"me"`, `"claude"`), and an `action`. `added_by` and `added_at` are set by the daemon.

## Task kinds (a closed set: there is no way to give a command)

| `action.kind` | Where | What it does |
|---|---|---|
| `wait_idle` `{max_minutes}` | before, after | Waits until nothing counts as busy; fails if still busy at the limit. |
| `shutdown_vms` `{names, timeout_minutes}` | before | Asks each VM to shut down and waits until libvirt says it is off. Empty `names` = every running VM. **Never forced**: a VM that does not stop in time fails the task. |
| `stop_containers` `{names, timeout_secs}` | before | `docker stop -t`. Empty `names` = every running container. |
| `start_vms` `{names}` | after | `virsh start`. Empty `names` = the VMs that were running when the reboot began. |
| `start_containers` `{names}` | after | `docker start`. Empty `names` = the containers that were running when the reboot began. |
| `run_hook` `{name, timeout_minutes}` | before, after | Runs `/etc/overseer/hooks/<name>` as root with no arguments and a clean environment. |

Limits: 20 tasks per list, 60 watched names, 500 characters of note.

### Hooks

A hook is a script a **person** put in `/etc/overseer/hooks/` (root-owned, mode 0755 or tighter, not a symlink). The policy
can only name it. An agent cannot create one, which is deliberate: a hook is arbitrary code as root.

```bash
sudo install -m 0755 -o root -g root flush-caches /etc/overseer/hooks/flush-caches
```

### About VM shutdown

`shutdown_vms` asks libvirt for an ACPI shutdown and waits. Server_Manager's `vm-shutdown` (rule 10) asks the guests to shut
down from *inside* (guest-native) and is still the preferred way for the macOS and Windows guests on the build host; use it
by hand first, or put it behind a hook. The task here is the safe fallback: it will wait, and it will fail rather than force.
macOS guests ignore the ACPI request entirely; the order, the two hook templates and the open risks are in
`docs/HOST_SHUTDOWN.md` (templates in `deploy/hooks/`).

## Command line

```bash
overseer policy show --json            # the document, with "revision", "hooks" (usable) and "problems"
overseer busy                          # what is running right now, under this host's rules
overseer task add --when before --kind shutdown-vms --id stop-ci-vms \
  --title "Shut the CI VMs down" --names macOS,win-guest --minutes 15 \
  --note "Guests must stop cleanly first" --source claude
overseer task add --when after --kind start-vms --id start-ci-vms --title "Bring the VMs back" --continue-on-failure
overseer task disable stop-ci-vms      # keep it, but skip it
overseer task remove start-ci-vms
overseer policy set --file policy.json # replace the whole document (or `-` for stdin)
```

Remote use goes through `ssh host overseer ...`. Every save is audited (`/var/lib/overseerd/audit.jsonl`). A save made against an
old revision is refused with "the policy changed since you read it": read it again and redo the change.

## Shutting down

`overseer shutdown --host NAME --yes` (and the window's Fleet page) power the machine off. `NAME` must be the
machine's own host name. The before-reboot tasks run first, then `systemctl poweroff`; after-reboot tasks are
not armed. It is refused while a package manager is running, while virtual machines run and no enabled
before-reboot task shuts them down (they are never forced), or while a blocking busy rule applies.
