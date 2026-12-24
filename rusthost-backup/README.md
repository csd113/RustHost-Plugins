# rusthost-backup

Planned plugin for operator-approved backup, verification and restore of RustHost sites and their private data.

> **Status:** not implemented. This package is a scaffold: the binary prints a "not implemented" message and exits with an error. Everything described below is planned.

Tracking issue: [#2](https://github.com/csd113/RustHost-Plugins/issues/2)

## Planned scope

- Creating, listing, inspecting and verifying backups
- Consistent backup of site files, configuration, application databases and uploads
- Staged restore with a preview and explicit confirmation before replacing data

## Boundaries

- RustHost core keeps the minimal rollback and recovery needed for safe application updates.
- Backup operations are for operators only and are never exposed to websites.
- Automatic schedules, remote storage providers and general file management are outside the first version.

## Compatibility and releases

This plugin is built, versioned and released independently of RustHost and the other plugins. It has no releases yet. Supported platforms and plugin protocol versions will be documented here once RustHost's [plugin specification](https://github.com/csd113/RustHost/issues/62) is final and the plugin is implemented.
