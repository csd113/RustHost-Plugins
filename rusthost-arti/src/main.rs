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

use rusthost_plugin::{Error, Plugin};

const MANIFEST: &str = include_str!("../plugin.toml");
const ONION_SERVICE: &str = "rusthost-arti.onion-service";

fn main() -> ExitCode {
    install_panic_hook();
    let result = Plugin::from_manifest(MANIFEST)
        .and_then(|plugin| plugin.service(ONION_SERVICE, service::run).run());
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Setup errors can quote fields from the host's hello. Only our
            // service's sanitized diagnostics are safe to retain verbatim.
            log(match &error {
                Error::Service(failure) => &failure.message,
                Error::Manifest(_) => "The Tor plugin manifest is invalid",
                Error::Setup(_) => "Start this plugin through a compatible RustHost installation",
                Error::Io(_) => "Communication with RustHost failed",
            });
            ExitCode::FAILURE
        }
    }
}

/// The default hook writes the payload and source location before the SDK
/// catches the unwind. Keep unwinding and shutdown exactly as they are.
fn install_panic_hook() {
    std::panic::set_hook(Box::new(|_panic| {
        log("An internal error occurred in the Tor plugin");
    }));
}

/// Write to the plugin's log. Never pass addresses, paths, secrets or anything
/// about a visitor: standard output belongs to the protocol, and `RustHost`
/// keeps what is written here.
fn log(message: &str) {
    use std::io::Write as _;

    // Without a reader there is nobody to tell.
    let _ = writeln!(std::io::stderr(), "{message}");
}
