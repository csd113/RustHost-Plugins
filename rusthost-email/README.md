# rusthost-email

Planned plugin for sending transactional email from RustHost applications through a configured SMTP server.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#7](https://github.com/csd113/RustHost-Plugins/issues/7)

## Planned scope

- Operator-configured SMTP with authenticated, verified TLS
- Transactional messages such as registration verification and password recovery
- Bounded queue with delivery status, timeouts and retries

## Boundaries

- This is not a mail server, marketing platform or mass-mailing system.
- RustHost core has no SMTP dependency and sends no email.
- The plugin connects only to the configured mail server and adds no tracking.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
