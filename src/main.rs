// release builds open no console window; start-up errors and crashes are shown in a message box
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;

fn main() {
    app::run();
}
