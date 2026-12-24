// SPDX-License-Identifier: MIT
//! `pacer-window [--tray]`: Pacer's tray icon and window.

use std::process::ExitCode;

const HELP: &str = "\
pacer-window: Pacer's tray icon and window. It shows what Pacer's engine answers; the engine
keeps counting whether it is open or not.

  pacer-window             opens the window, with the icon in the tray
  pacer-window --tray      the icon only, as at login; Open Pacer in its menu opens the window
  pacer-window --licenses  the licences of everything built into it
  pacer-window --version

This program is free software under the GNU General Public License, version 3 (it is built
with Slint under that licence); Pacer's own code in it is MIT. Its source is at
https://github.com/EricAndrechek/Pacer.
";

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let mut tray_only = false;
    for word in &words {
        match word.as_str() {
            "--tray" => tray_only = true,
            "--help" | "-h" => {
                print!("{HELP}");
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("pacer-window {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--licenses" | "--licences" => {
                print!("{}", pacer_window::LICENSES);
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("pacer-window: no option {other}\n\n{HELP}");
                return ExitCode::from(2);
            }
        }
    }
    match pacer_window::run(tray_only) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("pacer-window: {error}");
            ExitCode::FAILURE
        }
    }
}
