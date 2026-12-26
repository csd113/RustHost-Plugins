# rusthost-acme

Planned plugin for automatic issuance and renewal of publicly trusted TLS certificates.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#1](https://github.com/csd113/RustHost-Plugins/issues/1)

## Planned scope

- ACME account, certificate issuance and unattended renewal
- Private, persistent account and certificate state
- Handing validated certificates to RustHost core without interrupting service

## Boundaries

- RustHost core keeps HTTP/HTTPS serving, manual certificates and self-signed development certificates. The optional [Arti plugin](../rusthost-arti/README.md) provides Tor hosting separately.
- Manually configured certificates keep precedence over ACME.
- A certificate that is still valid must remain in service if the plugin stops.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
