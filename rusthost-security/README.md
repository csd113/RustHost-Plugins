# rusthost-security

Planned plugin for local CAPTCHA challenges and optional advanced authentication.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#5](https://github.com/csd113/RustHost-Plugins/issues/5)

## Planned scope

- Locally generated, accessible CAPTCHA that needs no third-party service
- Passkeys/WebAuthn, OAuth/OIDC and multi-factor authentication
- Each capability enabled separately

## Boundaries

- RustHost core keeps password hashing, sessions, authorization and permission enforcement.
- Account policies and user interfaces belong to the application.
- External identity providers are used only when explicitly configured.
- If a site requires a capability and the plugin is unavailable, the request must fail rather than fall back to weaker security.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
