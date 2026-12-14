# Network tests (requirements N1 to N3 and N5)

Owner's ask (2026-12-10): "speed test between servers in our utility ... so that we can check which services and
communications are actually working properly, as well as speed test between the main app and each server".

The app has a **Network tests** view (left bar, next to Fleet overview and Accounts). Three tests, one at a time:

| Test | What it answers | How it runs | Changes anything? |
|---|---|---|---|
| **N1: this device to a server** | For each address of the server: how long a connect takes (4 samples), which of its ports answer from here and, for a failure, why; whether a Tailscale address is reached directly or by relay; optionally the upload and download speed over the SSH connection the app already uses | The app itself: TCP connects, plus `head -c 32M /dev/zero` and `cat > /dev/null` over `ssh` | No. Zeros are read and thrown away; nothing is stored on either side |
| **N2: server to server grid** | From each chosen server, can it reach every address and port of every other chosen server | The app SSHes into each source and runs one fixed script (`nettest/matrix.rs`): a bash `/dev/tcp` connect per target, 12 at a time, 3 s each | No. Connect only, no payload, no firewall touched |
| **N3: server to server speed** | How fast one server can send to another | `iperf3`, only where it is **already installed on both** (never installed by Overseer). The receiver runs a one-shot listener (`iperf3 -s -1`, wrapped in `timeout 25`) on an IP address of its own and a port you choose; the sender runs the client | Briefly opens one listener on the receiver, as the ordinary SSH user, after a confirmation. Never touches a firewall |

## Check the fleet (one click, N5)

Owner's ask (2026-12-14): "manage my servers, validate performances between them ... far more simply", so one click
checks the whole fleet and the answer reads at a glance. The **Check the fleet** panel at the top of the Network tests
view, and the **Check the network** strip at the top of the fleet page, run this, one step at a time:

1. N1 (connection, plus speed unless "Include speed" is off) for **every** server. It runs even for a server the app
   cannot sign in to, because the connection check is what explains that ("dropped" versus "refused" and which address works).
2. The N2 grid across the servers that can be signed in to and are not busy (at most 8; a server left out is named).
3. The speed part is skipped for a server that cannot be signed in to or has a job running or on hold.

The N3 `iperf3` test is **not** part of it: it opens a listener, so it stays in the detailed tests below, with its confirmation.
Progress shows per server; **Stop** ends the run after the step that is running (a step already sent to a server cannot be recalled).
All the existing rules apply unchanged: one test at a time (the backend refuses a second), the SSH-port spacing,
the bounds, targets only from the host list. A step that fails is shown as failed and the run goes on.

**The answer** is read from the kept results (`nettest_history`), not from the run, so it is also there after a restart:
a headline ("Everything works", or "2 connections need a look; 3 are slower than usual"), what changed since the last check,
a server table, the who-reaches-whom grid, and only for the lines that are not fine a plain reason and a hint. Good results are quiet.

**"Slower" is judged against that server's or pair's own history, not fixed limits** (`summarizeFleet` in `nettest.ts`):

- With fewer than 3 earlier results nothing is called slow.
- The usual value is the median of that reading's last 20 earlier results.
- A time is slower when it is at least twice the usual and at least 3 ms more ("12 ms, usually 3 ms"); a speed is slower under 60% of the usual.
- A server is "works" (every address and port answers), "partly works" (an address or port does not), "not reachable" (nothing
  answers) or "slower than usual"; a pair is judged the same way from its connections, per direction.
- "Changed" compares reachability with the previous kept result of the same server or pair (worse or better), not speed.
- Each pair and server keeps its trend: the small line is the connect time (pair) or best delay (server) of each kept check.
  The history keeps the newest 200 results, so a check of N servers leaves N+1 of them (about 40 checks at five servers).

The old per-test pages are one click away ("Detailed tests"), unchanged.

Limits: the grid cannot include a server the app cannot sign in to (it needs SSH to that server to run its half); that
server's connection check still shows why. Speed over SSH moves a few megabytes of zeros per server, so the speed part
takes a few seconds per server.

## What a failure means

The two failures that look alike are told apart, because they point to different fixes:

- **refused**: the host answered and said no. Nothing listens on that port at that address, or a firewall rule rejects it.
- **dropped**: nothing came back before the time limit. That is what a firewall that silently discards the traffic looks like.
- **no route**: the network has no path to that address from here.

When one address of a server accepts a port and another does not, the hint names the one that works ("the host is up and
the difference is this path"). Example from the day this was asked for: a laptop on the Wi-Fi router could reach a
server's fan API on 9105 and its Tailscale address, but its port 22 on the LAN address was dropped: a firewall rule, not a dead host.

## Safety rules (all enforced in code and pinned by tests)

- **Targets are never typed in.** The window sends server ids and port numbers; the backend takes every address from the
  app's own host list (inventory plus the servers added in the app), checks it (`valid_address`: letters, digits, `.`, `-`, `:`),
  and writes it into the fixed script as data. A hostile address (`x'; rm -rf /; '`, `-oProxyCommand=...`) is dropped.
  Output from a server is untrusted: only results for a target that was asked about are kept, once each.
- **Bounded.** At most 8 servers, 24 ports per server, 3 addresses per target in the grid, 96 connects per source,
  12 in parallel, 3 s each. The speed test moves at most 32 MiB down and 16 MiB up and stops at 10 s once data flows.
  The iperf3 test lasts 3 to 10 s, its listener at most 25 s.
- **One at a time.** A second test is refused while one runs (it would measure the first), and the window turns the
  speed, grid and iperf3 tests off for a server that has a job running or is on hold.
- **No firewall, no install, no root.** The iperf3 port must be 1024 or higher and not one of the fleet's own
  (9105, 9106, 9110, 9292); the receiver address must be an IP of that server. A blocked port is reported, never opened.
- **Results kept, not trusted.** The last 200 results are kept in `~/.config/overseer/nettests.json` (mode 0600)
  for the "since last time" trend. Nothing decides anything from them.

## Why only a few spaced connects to the SSH port

A connect that closes without logging in counts as a pre-authentication disconnect to OpenSSH. From OpenSSH 9.8 on
(`PerSourcePenalties`), each adds a second of penalty for that source address and a source above 15 seconds is
**refused**. The first version of the N1 test made 10 quick connects per address; on a real server with two addresses reached from
the same (NATed) source that tripped the penalty, and the app's own SSH logins to that server were reset for a minute or two.
Now the SSH port gets 4 connects at least 1.1 s apart (so the penalty drains as fast as it builds), the SSH port's
state is taken from those samples instead of a separate connect, and a server's addresses are tested one after another, not in parallel.

## Reading the numbers

- Delay is the TCP connect time from this device (N1) or measured by bash on the source (N2), so it includes no SSH set-up.
- Speed is measured **over SSH**, so it is what the app gets, cipher cost included, not the raw line rate. SSH holds about
  2 MB in flight, so a short test on a very fast link reads a little low; a direction that hits its time limit is marked "(cut)" and the rate is still real.
  Wi-Fi and Tailscale vary minute to minute.
- iperf3 shows the receiver's rate and the sender's retransmits. It tests one direction; run it again with the servers swapped for the other.

## Where things are

- Backend: `app/src-tauri/src/nettest/` (`tcp.rs`, `speed.rs`, `matrix.rs`, `iperf.rs`, `store.rs`, `mod.rs`); commands
  `nettest_app`, `nettest_matrix`, `nettest_iperf`, `nettest_history` in `lib.rs`.
- Window: `app/src/lib/NetTest{Page,App,Matrix,Iperf}.svelte` (the detailed tests) and `NetFleet{Panel,Summary,Bar}.svelte` (the one-click check, its summary and the fleet-page strip); the runner is `fleetcheck.svelte.ts`; the judging logic (usual values, verdicts, summary, plan) is pure functions in `nettest.ts`, tested in `nettest.test.ts`; styles in `app/src/styles/views/nettest.css`.
- Manual real-host checks (read-only; the speed part moves zeros over SSH, the iperf3 one opens its one-shot listener):
  `OVERSEER_TEST_HOSTS=idA,idB cargo test --lib -- --ignored --nocapture nettest::tests::real` in `app/src-tauri`
  (`OVERSEER_TEST_SPEED=1` adds the speed test, `OVERSEER_TEST_IPERF=from,to,ip,port` runs the iperf3 one).

## Not built

- Not in the daemon, the CLI or MCP yet: the tests run from the app over SSH, so they need no daemon on the servers. A daemon operation
  (so an agent can ask "can A reach B") is a later slice; it would reuse `matrix.rs`'s target checks.
- No scheduled or repeated fleet checks (a check runs when you click),  no alerting, no all-pairs speed run (it would load every link at once).
- No UDP or MTU tests; no test from a server to the internet.
