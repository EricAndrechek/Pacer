//! What the operating system does for Pacer. One module for each thing, behind
//! the interface `pacer-ports` has for it; nothing else in Pacer starts a
//! process or asks for the time.

pub mod git;
