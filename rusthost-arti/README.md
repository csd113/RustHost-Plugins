# rusthost-arti

Planned plugin for Tor onion-service hosting with Arti, updated independently of RustHost core.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#9](https://github.com/csd113/RustHost-Plugins/issues/9) implements independent Tor hosting in this plugin. [csd113/RustHost#68](https://github.com/csd113/RustHost/issues/68) handles extracting Tor/Arti from core and the first-run setup integration.

## Planned scope

- Arti bootstrap, reconnection and graceful shutdown, with accurate status reporting
- A private, persistent keystore and onion identity that stays stable across restarts, upgrades and migration
- Forwarding onion-service traffic to the host's approved public site
- Packaged with Arti, so no separate system Tor installation is needed

## Boundaries

- RustHost core still contains its built-in Tor/Arti support until [csd113/RustHost#68](https://github.com/csd113/RustHost/issues/68) is done.
- The administration listener and API are never forwarded.
- Plugin installation, supervision and the shared protocol belong to RustHost core and are not duplicated here.
- No Arti dependency has been added yet.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
