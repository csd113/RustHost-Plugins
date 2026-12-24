//! Tor onion-service hosting plugin for `RustHost`.
//!
//! `RustHost` starts this program and keeps it running. It publishes one onion
//! service and forwards its visitors to the public site through the private
//! `site-ingress` stream. It opens no listening port.

mod bootstrap;
mod failure;
mod forward;
mod identity;
mod onion;
mod service;
mod settings;
mod status;
mod visitors;

use std::process::ExitCode;

use rusthost_plugin::Plugin;

const MANIFEST: &str = include_str!("../plugin.toml");
const ONION_SERVICE: &str = "rusthost-arti.onion-service";

fn main() -> ExitCode {
    let result = Plugin::from_manifest(MANIFEST)
        .and_then(|plugin| plugin.service(ONION_SERVICE, service::run).run());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log(&error.to_string());
            ExitCode::FAILURE
        }
    }
}

/// Write to the plugin's log. Never pass addresses, paths, secrets or anything
/// about a visitor: standard output belongs to the protocol, and `RustHost`
/// keeps what is written here.
fn log(message: &str) {
    use std::io::Write as _;

    // Without a reader there is nobody to tell.
    let _ = writeln!(std::io::stderr(), "{message}");
}
