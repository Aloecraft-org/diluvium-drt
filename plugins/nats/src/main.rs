//! `drt-plugin-nats`: the nats family as a program `drt` starts.
//!
//! Everything is in the library, so a test can be this program too.

fn main() -> std::process::ExitCode {
    match drt_plugin_nats::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt-plugin-nats: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
