//! The `webauthn` plugin as a program. Everything is in the library.

fn main() -> std::io::Result<()> {
    drt_plugin_webauthn::run()
}
