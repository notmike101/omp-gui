#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[path = "../desktop/mod.rs"]
mod desktop;

fn main() -> eframe::Result {
    desktop::run()
}
