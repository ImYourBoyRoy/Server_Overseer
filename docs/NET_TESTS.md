# Network tests (requirements N1 to N3)

Owner's ask (2026-12-10): "speed test between servers in our utility ... so that we can check which services and
communications are actually working properly, as well as speed test between the main app and each server".

The app has a **Network tests** view (left bar, next to Fleet overview and Accounts). Three tests, one at a time:

| Test | What it answers | How it runs | Changes anything? |
|---|---|---|---|
| **N1: this device to a server** | For each address of the server: how long a connect takes (4 samples), which of its ports answer from here and, for a failure, why; whether a Tailscale address is reached directly or by relay; optionally the upload and download speed over the SSH connection the app already uses | The app itself: TCP connects, plus `head -c 32M /dev/zero` and `cat > /dev/null` over `ssh` | No. Zeros are read and thrown away; nothing is stored on either side |
| **N2: server to server grid** | From each chosen server, can it reach every address and port of every other chosen server | The app SSHes into each source and runs one fixed script (`nettest/matrix.rs`): a bash `/dev/tcp` connect per target, 12 at a time, 3 s each | No. Connect only, no payload, no firewall touched |
| **N3: server to server speed** | How fast one server can send to another | `iperf3`, only where it is **already installed on both** (never installed by Overseer). The receiver runs a one-shot listener (`iperf3 -s -1`, wrapped in `timeout 25`) on an IP address of its own and a port you choose; the sender runs the client | Briefly opens one listener on the receiver, as the ordinary SSH user, after a confirmation. Never touches a firewall |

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
- Window: `app/src/lib/NetTest{Page,App,Matrix,Iperf}.svelte`, helpers and tests in `nettest.ts` / `nettest.test.ts`, styles in `app/src/styles/views/nettest.css`.
- Manual real-host checks (read-only; the speed part moves zeros over SSH, the iperf3 one opens its one-shot listener):
  `OVERSEER_TEST_HOSTS=idA,idB cargo test --lib -- --ignored --nocapture nettest::tests::real` in `app/src-tauri`
  (`OVERSEER_TEST_SPEED=1` adds the speed test, `OVERSEER_TEST_IPERF=from,to,ip,port` runs the iperf3 one).

## Not built

- Not in the daemon, the CLI or MCP yet: the tests run from the app over SSH, so they need no daemon on the servers. A daemon operation
  (so an agent can ask "can A reach B") is a later slice; it would reuse `matrix.rs`'s target checks.
- No scheduled or repeated tests, no alerting, no all-pairs speed run (it would load every link at once).
- No UDP or MTU tests; no test from a server to the internet.
