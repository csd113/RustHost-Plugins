# rusthost-arti

Publishes the public site of [RustHost](https://github.com/csd113/RustHost) as a Tor onion service. [Arti](https://arti.torproject.org), Tor's own Rust implementation, is part of the plugin, so no separate Tor installation is needed.

> **Status:** implemented and tested against RustHost's engine alpha. There is no published release yet, so for now you build the package yourself. See [#9](https://github.com/csd113/RustHost-Plugins/issues/9).

Once it is enabled, the same site that RustHost serves over HTTP is also available at a `.onion` address. RustHost works as usual without the plugin.

## Installation

You need a RustHost build with the plugin platform (plugin protocol 1). Its program is `rusthost-engine`, or `rusthost-engine.exe` on Windows. Build the package as described in [Development](#development), then:

```bash
rusthost-engine plugin install rusthost-arti-0.1.0-<target>.rhp --trust-unverified
```

RustHost shows what the plugin may do and asks before it installs anything. `--trust-unverified` is needed because a package that you built is not signed. For the same reason, RustHost asks for `--reuse-data` before another build gets the existing settings and onion identity.

```bash
rusthost-engine plugin show rusthost-arti
```

While the plugin runs, this shows what it reports: a state, a message, `phase`, `onion_address` and, while it connects, `bootstrap_percent`. RustHost marks this as said by the plugin and does not check it. `State` above it is something else: `running` only means that the program runs. `--json` prints the same values for scripts, under `data.status`.

The first connection to Tor usually takes one to two minutes. The address is shown early, but visitors can use it only once the status says that the site is published.

| Phase | Meaning |
| --- | --- |
| `opening` | Reads the identity, or creates it on the very first start |
| `bootstrapping` | Connects to the Tor network, with progress in percent |
| `publishing` | Connected; Tor's directory does not have the service yet |
| `published` | Tor's directory has the service, so visitors can find it |
| `reconnecting` | It was published, but visitors may not reach it at the moment |

`published` is what Tor's directory confirmed to the plugin. It is not a test visit, and the first visits after a start or an interruption can still fail for a minute or two. If nothing arrives from the Tor network for 45 seconds, the status changes to `reconnecting`.

The plugin leaves `bootstrapping` only when Arti reports both a usable directory and a working connection. If connecting makes no progress for five minutes, the plugin ends with the reason, and RustHost starts it again within seconds. A fresh start is needed because Arti waits longer and longer between its own attempts and cannot begin anew within a running program. This goes on until it works. During a long outage, `plugin show` therefore counts one or two restarts, which is too few for RustHost to give up.

## Settings

Change them with `rusthost-engine plugin settings rusthost-arti --set <name>=<value>`. New values take effect after `rusthost-engine plugin restart rusthost-arti`. The defaults are provisional.

| Setting | Default | Range | Effect |
| --- | --- | --- | --- |
| `max_connections` | 64 | 1–65535 | Visitor connections forwarded at the same time. More are refused |
| `max_connections_per_circuit` | 32 | 1–65535 | Connections on one Tor circuit, which is normally one visitor. Arti closes a circuit that opens more |
| `max_circuits` | 512 | 1–65535 | Visitor circuits open at the same time, idle ones included. Further visitors have to try again later |
| `first_byte_timeout_secs` | 15 | 1–86400 | Closes a connection whose visitor sends nothing for this long after connecting |
| `idle_timeout_secs` | 60 | 5–86400 | Closes a connection on which no byte moved in either direction for this long |
| `limits.worker_threads` | 2 | from 1 | Threads that run Tor and all connections. Set it with `--set limits.worker_threads=4` |

- **Enforced:** the plugin or Arti enforces every value in the table.
- **Silent visitors:** a visitor who has sent nothing yet uses one of the plugin's `max_connections`, but none of RustHost's. Only the plugin's own limits end such a connection: `first_byte_timeout_secs`, or `idle_timeout_secs` if that is shorter. The default of 15 seconds leaves time for several round trips through slow Tor circuits, and browsers send their request at once.
- **RustHost's limits also apply** once a visitor has sent something. The connection then uses one of RustHost's own `max_connections`. RustHost allows five seconds for the headers of a request and for the wait until the next one, and ends a response of which nothing was taken for `response_idle_secs` in the `[server]` section of its `settings.toml` (60 by default). A larger `idle_timeout_secs` cannot extend these times.
- **`limits.worker_threads` is not a CPU limit:** Arti starts a few more threads for file access.
- **Restart:** RustHost saves a new value at once and says that it needs a restart, but never restarts the plugin for it.
- **Not limited:** nothing limits the plugin's bandwidth, processor time or memory. RustHost's resource figures for plugins are only measurements.

## The onion identity

The `.onion` address belongs to a key that only this plugin has. It is created on the first start and kept through restarts, disabling, updates and removal. Removing the plugin keeps its data, so the same address comes back when you install it again. If the new package is not provably from the same publisher, RustHost asks for `--reuse-data` first. Only `rusthost-engine plugin delete-data rusthost-arti` deletes it.

Everything is in `rusthost-data/plugins/rusthost-arti/`:

| Path | Content |
| --- | --- |
| `settings.toml` | Your settings |
| `state/arti/` | **The private key** and Tor's state |
| `state/identity.json` | A record of the address, without secrets |
| `state/cache/` | Tor's directory. It can be downloaded again |

Back up the whole `state` folder while the plugin is disabled, and keep the copy secret: whoever has it can impersonate your site. Never run two copies at the same time.

If the key is missing, damaged or not the recorded one, the plugin stops with an explanation. It never replaces an identity on its own. It reads the key again right before the service starts, right after, and before it first reports the site as published, and stops if the key is not the recorded one.

One gap remains, because Arti offers no way to start a service only with an existing key: if another program deletes the key in the moment between the last check and Arti's start, Arti deletes the short-term keys that belonged to it and creates a new key. The plugin then stops before anything is published and leaves the files as they are. Restore the whole `state` folder from a backup in that case. Do not change files in it while the plugin runs, because a later change is noticed only at the next start.

An identity from RustHost's former built-in Tor support is not imported.

## Network and privacy

- The plugin connects to Tor relays over the internet and to nothing else. It contacts no project server and sends no telemetry.
- It opens no listening port. Visitors arrive through Tor and are passed to RustHost over a private local connection that leads only to the public site.
- Only port 80 of the onion service is open. HTTPS is not needed there, because Tor already encrypts and authenticates the connection.
- The log contains status changes and reached limits, but no addresses, visitors, circuits or paths. RustHost cannot see where a Tor visitor comes from either.
- Your internet provider can see that this computer uses Tor.
- **Your site can still reveal who you are.** If it is also reachable over ordinary HTTP, anyone can link both. For an anonymous site, let RustHost listen on `127.0.0.1` only and check the content of your pages.

## Limitations

- One onion service for the one public site.
- No bridges or pluggable transports, so it does not work where Tor is blocked.
- No client authorization and no proof-of-work defence against floods.
- Arti's onion services are younger than those of the C implementation of Tor. Arti's own documentation describes what they do not protect against yet.
- A download ends if the visitor takes nothing for a minute. It can also end for a visitor who is slow but never stops: RustHost sends the response in pieces through the plugin, and its `response_idle_secs` runs until the system has room for the next one. How slow that is depends on the operating system. Raise that setting, and `idle_timeout_secs` for longer pauses, if visitors need more time.
- A stopped plugin gives open connections two seconds to finish.
- The address does not work while the plugin is stopped. A Tor client that tried it in that time can keep failing for about two more minutes after the plugin is back, because it remembers the failure. Other visitors are not affected.

## Troubleshooting

`rusthost-engine plugin show rusthost-arti` shows the status and, if the plugin has stopped, the reason it gave. The log has the earlier messages. It is `rusthost-data/runtime/logs/plugins/rusthost-arti.log`.

| Message | What to do |
| --- | --- |
| "Not connected to Tor yet", "seems to be offline" | Check the internet connection and the firewall. The plugin keeps trying and starts over every five minutes |
| "the Tor network does not respond" | The connection was lost without an error. The plugin recovers by itself once the network is back |
| "the clock of this computer seems to be wrong" | Set the time and the time zone. Tor needs both |
| "belongs to another account or is open to other accounts" | See [Permissions](#permissions) |
| "the onion identity is missing", "is damaged", "is not the one", "was removed or replaced" | Restore `state` from a backup. For a new address instead, remove the plugin and delete its data |
| "written by an incompatible version" | Install the newer plugin version again |
| "Visitors are refused because … was reached" (log) | Raise that setting |
| "Visitors cannot reach the site because RustHost does not accept their connections" (log) | Look in RustHost's own log, `rusthost-data/runtime/logs/rusthost.log`. If it reports its connection limit, raise `max_connections` in the `[server]` section |

The log repeats the last two messages at most every ten minutes.

If the plugin fails several times in a row, RustHost stops restarting it and calls it unhealthy. The ordinary site is not affected. Correct the cause, then run `rusthost-engine plugin restart rusthost-arti`.

### Permissions

On Linux and macOS, Arti refuses to use a private key that other accounts could read or replace, and the plugin then stops without changing anything. It needs all of the following:

- `state/arti`, `state/cache` and everything in them belong to the account that runs RustHost.
- Only that account can open these two folders and the key folder `state/arti/keystore` (mode `700`).
- No other account can write to a file in them or to any folder above, up to the root folder. The folders above belong to RustHost's account or to root.

This usually breaks when RustHost ran once as another user, such as root, or when a backup was restored without its permissions. Stop RustHost and look at the owners and modes first, for example with `ls -la`. Then correct only what differs, as the owner or an administrator, and always run RustHost as the same user. Do not open the folders to more accounts to get rid of the message.

On Windows, Arti does not check this. Keep `rusthost-data` in a folder that only RustHost's account and administrators can open.

## Compatibility

| | |
| --- | --- |
| Plugin protocol | 1 |
| RustHost SDK | revision `07abd93f9533331f98aa6acf277aab507c92bbe9` of the engine alpha |
| Tested with | `rusthost-engine` from revision `4bb0d41a331cb277bb0dccf702b73c0513dc3528`, which has the same SDK |
| Arti | 0.49 |
| Prepared targets | Linux and macOS on x86-64 and ARM64, Windows on x86-64 |

The plugin offers one operation, the service `rusthost-arti.onion-service`. Apps cannot call it. The plugin has its own version and is released independently of RustHost and the other plugins.

## Development

Build the program, then the package with RustHost's `rusthost-pack`:

```bash
cargo build --locked --release -p rusthost-arti
```

```bash
rusthost-pack plugin --manifest rusthost-arti/plugin.toml --binary target/release/rusthost-arti --target <target> --out dist
```

On Windows, the programs end in `.exe`:

```powershell
rusthost-pack.exe plugin --manifest rusthost-arti/plugin.toml --binary target/release/rusthost-arti.exe --target x86_64-pc-windows-msvc --out dist
```

The tests need no network. They cover connecting, the identity, forwarding, status and the installable package:

```bash
cargo test --locked -p rusthost-arti
```

Check the dependencies for known vulnerabilities in the plugin's folder, where [.cargo/audit.toml](.cargo/audit.toml) lists two approved exceptions with their reasons:

```bash
(cd rusthost-arti && cargo audit --file ../Cargo.lock)
```

The tests do not replace a visit through Tor. Before a release, install the package in a separate RustHost instance and open its address with a Tor client that shares nothing with it, such as Tor Browser.

The repository's release workflow does not build or sign `.rhp` packages yet.
