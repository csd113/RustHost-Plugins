# rusthost-dashboard

Planned plugin providing an optional native desktop dashboard for RustHost.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#3](https://github.com/csd113/RustHost-Plugins/issues/3)

## Planned scope

- Local view of uptime, health, bind addresses, HTTPS, certificate and Tor status
- Warning filters, copyable addresses and redacted diagnostics
- Rerunning RustHost's local diagnostics

## Boundaries

- RustHost core keeps its terminal UI and browser dashboard. Headless servers do not need this plugin.
- The interface will be native Rust, with no embedded webview, Electron or Node.js.
- Configuration editing and service start/stop are outside the first version.
- The dashboard is never exposed over public HTTP, HTTPS or Tor.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
