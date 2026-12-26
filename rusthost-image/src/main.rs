//! Still-image processing plugin for `RustHost`. Scaffold only.

use std::process::ExitCode;

fn main() -> ExitCode {
    eprintln!(
        "rusthost-image is not implemented yet (SDK protocol {})",
        rusthost_plugin::protocol::PROTOCOL
    );
    ExitCode::FAILURE
}
