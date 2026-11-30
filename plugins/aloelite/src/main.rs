//! `drt-plugin-aloelite`: aloelite's Mount API as a program `drt` starts.
//!
//! Everything is in the library, so a test can be this program too.

fn main() -> std::process::ExitCode {
    match drt_plugin_aloelite::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("drt-plugin-aloelite: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
