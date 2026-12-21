// @file touchdeck_cli.rs
// @brief Console entrypoint for the native touchdeck-cli binary.

fn main() {
    std::process::exit(touchdeck_lib::cli::run_from_env());
}
