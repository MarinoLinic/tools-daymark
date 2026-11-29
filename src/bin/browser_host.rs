#![cfg_attr(windows, windows_subsystem = "windows")]
#![allow(dead_code)]

#[path = "../youtube.rs"]
mod youtube;

fn main() {
    if std::env::args().nth(1).as_deref() != Some(youtube::ORIGIN) {
        std::process::exit(1);
    }
    if youtube::host(std::io::stdin().lock(), std::io::stdout().lock()).is_err() {
        std::process::exit(2);
    }
}
