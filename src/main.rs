#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod reminders;
mod startup;
mod windows_state;
mod worker;

fn main() {
    pulse_ui::run("Tomorrow", app::Tomorrow::new);
}
