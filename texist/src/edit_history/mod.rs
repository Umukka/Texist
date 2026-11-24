//! Edit-history records and linear or branching history navigation.
//!
//! Histories retain edit records and report which record should be undone or
//! redone. Applying those records to a document remains the caller's job.

pub mod branching;
pub mod linear;
pub mod record;

#[cfg(test)]
mod test;
