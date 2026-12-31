#[path = r"..\..\..\src"]
mod classic {
    pub mod project;
    pub mod reminders;
    pub mod windows_state;
}

pub use classic::{project, reminders, windows_state};
