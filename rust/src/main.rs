#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;

use overboard::app;
use overboard::distribution::single_instance::SingleInstance;

fn main() -> ExitCode {
    let file = std::env::args_os().skip(1).map(PathBuf::from).find(|p| p.is_file());
    let file = file.map(|f| std::path::absolute(&f).unwrap_or(f));
    let Some(instance) = SingleInstance::acquire() else {
        // Already running: hand it the file to open, or ask it to show the board.
        SingleInstance::forward(file);
        return ExitCode::SUCCESS;
    };
    if let Err(error) = app::run(instance, file) {
        eprintln!("Overboard : {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
