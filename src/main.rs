#![cfg_attr(all(not(debug_assertions), not(test)), windows_subsystem = "windows")]

mod app;
mod config;
mod core;
mod theme;
mod widgets;

fn main() {
    app::run();
}