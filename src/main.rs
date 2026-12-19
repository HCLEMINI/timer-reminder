#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod theme;

fn main() {
    std::process::exit(app::run());
}
