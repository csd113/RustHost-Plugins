# rusthost-rustwave

Planned plugin connecting RustHost applications to [RustWave](https://github.com/csd113/RustWave) mesh networking over audio/AFSK and Bluetooth.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#8](https://github.com/csd113/RustHost-Plugins/issues/8)

## Planned scope

- Channels, peer status, messages and delivery events for authorized applications
- Audio/AFSK and Bluetooth transports, as RustWave's supported implementations become available
- Per-application permissions and message limits

## Boundaries

- The standalone RustWave project owns the mesh engine, protocol, encryption and identity. This plugin will reuse it, not copy or reimplement it.
- RustWave remains usable on its own, and RustHost core gains no mesh dependencies.
- The integration contract must be settled before implementation. No RustWave dependency has been added yet.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
