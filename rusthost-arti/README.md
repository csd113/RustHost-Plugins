# rusthost-arti

Publishes the public site of [RustHost](https://github.com/csd113/RustHost) as a Tor onion service. [Arti](https://arti.torproject.org), Tor's own Rust implementation, is part of the plugin, so no separate Tor installation is needed.

> **Status:** implemented and tested against RustHost's engine alpha. There is no published release yet, so for now you build the package yourself. See [#9](https://github.com/csd113/RustHost-Plugins/issues/9).

Once it is enabled, the same site that RustHost serves over HTTP is also available at a `.onion` address. RustHost works as usual without the plugin.

## Installation

You need a RustHost build with the plugin platform (plugin protocol 1). Build the package as described in [Development](#development), then:

```bash
rusthost-cli plugin install rusthost-arti-0.1.0-<target>.rhp --trust-unverified
```

RustHost shows what the plugin may do and asks before it installs anything. `--trust-unverified` is needed because a package that you built is not signed.

```bash
rusthost-cli plugin show rusthost-arti
```

This shows the status and the onion address. The first connection to Tor usually takes one to two minutes. The address is shown early, but visitors can use it only once the status says that the site is published.

| Phase | Meaning |
| --- | --- |
| `opening` | Reads the identity, or creates it on the very first start |
| `bootstrapping` | Connects to the Tor network, with progress in percent |
| `publishing` | Connected; Tor's directory does not have the service yet |
| `published` | Tor's directory has the service, so visitors can find it |
| `reconnecting` | It was published, but visitors may not reach it at the moment |

`published` is what Tor's directory confirmed to the plugin. It is not a test visit, and the first visits after a start or an interruption can still fail for a minute or two. If nothing arrives from the Tor network for 45 seconds, the status changes to `reconnecting`.

## Settings

Change them with `rusthost-cli plugin settings rusthost-arti --set <name>=<value>`. New values take effect after `rusthost-cli plugin restart rusthost-arti`. The defaults are provisional.

| Setting | Default | Range | Effect |
| --- | --- | --- | --- |
| `max_connections` | 64 | 1–65535 | Visitor connections forwarded at the same time. More are refused |
| `max_connections_per_circuit` | 32 | 1–65535 | Connections on one Tor circuit, which is normally one visitor. Arti closes a circuit that opens more |
| `max_circuits` | 512 | 1–65535 | Visitor circuits open at the same time, idle ones included. Further visitors have to try again later |
| `idle_timeout_secs` | 60 | 5–86400 | Closes a connection that moved no data in either direction for this long |
| `worker_threads` (limit) | 2 | from 1 | Threads that run Tor and all connections |

- **Enforced:** the plugin or Arti enforces every value in the table.
- **RustHost's limits also apply:** each forwarded connection uses one of RustHost's own `max_connections`, and RustHost closes an idle connection after five seconds. A larger `idle_timeout_secs` cannot extend that.
- **`worker_threads` is not a CPU limit:** Arti starts a few more threads for file access. This value needs a restart too, although RustHost does not mention it when you change it.
- **Not limited:** nothing limits the plugin's bandwidth, processor time or memory. RustHost's resource figures for plugins are only measurements.

## The onion identity

The `.onion` address belongs to a key that only this plugin has. It is created on the first start and kept through restarts, disabling, updates and removal. Removing the plugin keeps its data, so the same address comes back when you install it again. If the new package has another publisher, RustHost asks for `--reuse-data` first. Only `rusthost-cli plugin delete-data rusthost-arti` deletes it.

Everything is in `rusthost-data/plugins/rusthost-arti/`:

| Path | Content |
| --- | --- |
| `settings.toml` | Your settings |
| `state/arti/` | **The private key** and Tor's state |
| `state/identity.json` | A record of the address, without secrets |
| `state/cache/` | Tor's directory. It can be downloaded again |

Back up the whole `state` folder while the plugin is disabled, and keep the copy secret: whoever has it can impersonate your site. Never run two copies at the same time.

If the key is missing, damaged or not the recorded one, the plugin stops with an explanation. It never replaces an identity on its own. An identity from RustHost's former built-in Tor support is not imported.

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
- RustHost ends a response when a visitor accepts no data for five seconds. Slow Tor connections can hit this during large downloads, just as slow HTTP connections can.
- A stopped plugin gives open connections two seconds to finish.
- The address does not work while the plugin is stopped. A Tor client that tried it in that time can keep failing for about two more minutes after the plugin is back, because it remembers the failure. Other visitors are not affected.

## Troubleshooting

`rusthost-cli plugin show rusthost-arti` shows the status. If it only says that the plugin ended unexpectedly, add `--json` or read the log for the reason. The log is `rusthost-data/runtime/logs/plugins/rusthost-arti.log`.

| Message | What to do |
| --- | --- |
| "Not connected to Tor yet", "seems to be offline" | Check the internet connection and the firewall. The plugin keeps trying, at least every five minutes |
| "the Tor network does not respond" | The connection was lost without an error. The plugin recovers by itself once the network is back |
| "the clock of this computer seems to be wrong" | Set the time and the time zone. Tor needs both |
| "other accounts can change the plugin's state folder" | Make the folder and the ones above it writable for RustHost's account only |
| "the onion identity is missing", "is damaged" | Restore `state` from a backup. For a new address instead, remove the plugin and delete its data |
| "written by an incompatible version" | Install the newer plugin version again |
| "Visitors are refused because … was reached" (log) | Raise that setting |

If the plugin fails several times in a row, RustHost stops restarting it and calls it unhealthy. The ordinary site is not affected. Correct the cause, then run `rusthost-cli plugin restart rusthost-arti`.

## Compatibility

| | |
| --- | --- |
| Plugin protocol | 1 |
| RustHost SDK | revision `07abd93f9533331f98aa6acf277aab507c92bbe9` of the engine alpha |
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

The tests need no network. They cover the identity, forwarding, status and the installable package:

```bash
cargo test --locked -p rusthost-arti
```

Check the dependencies for known vulnerabilities in the plugin's folder, where [.cargo/audit.toml](.cargo/audit.toml) lists two approved exceptions with their reasons:

```bash
(cd rusthost-arti && cargo audit --file ../Cargo.lock)
```

The tests do not replace a visit through Tor. Before a release, install the package in a separate RustHost instance and open its address with a Tor client that shares nothing with it, such as Tor Browser.

The repository's release workflow does not build or sign `.rhp` packages yet.
