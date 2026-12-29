//! Starts the desktop app; everything is in the library, which Android loads by itself.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    awan_drive_lib::run();
}
