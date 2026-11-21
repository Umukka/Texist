//! Editing sessions measuring anchor maintenance without a text buffer.

#[path = "editor_session/harness.rs"]
mod harness;

fn main() {
    harness::run::<true>();
}
