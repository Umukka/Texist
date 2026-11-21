//! Editing sessions with mutable rope-backed text.

#[path = "editor_session/harness.rs"]
mod harness;

fn main() {
    harness::run::<false>();
}
