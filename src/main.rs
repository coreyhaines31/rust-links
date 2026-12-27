//! Serves the redirector until Ctrl-C or SIGTERM, then lets open requests finish.
//!
//! Exit codes: 0 after a clean stop, 1 when the server can't listen or fails, 2 for bad
//! settings.

use rust_links::app::App;
use rust_links::server::serve;
use rust_links::settings::Settings;
use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() -> ExitCode {
    let s = match Settings::from_env() {
        Ok(s) => s,
        Err(message) => {
            eprintln!("rust-links: {message}");
            return ExitCode::from(2);
        }
    };
    match run(s) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("rust-links: {message}");
            ExitCode::from(1)
        }
    }
}

fn run(s: Settings) -> Result<(), String> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        // A second signal while the first is still being handled stops at once.
        signal_hook::flag::register_conditional_shutdown(signal, 1, Arc::clone(&stop))
            .and_then(|_| signal_hook::flag::register(signal, Arc::clone(&stop)))
            .map_err(|e| format!("can't handle signals: {e}"))?;
    }
    let host = s.host();
    let listener = TcpListener::bind((host, s.port))
        .map_err(|e| format!("can't listen on {host}:{}: {e}", s.port))?;
    eprintln!(
        "rust-links: serving http://{host}:{} with data in {}",
        s.port,
        s.config.data_dir.display()
    );
    serve(listener, Arc::new(App::new(s.config)), stop).map_err(|e| e.to_string())
}
