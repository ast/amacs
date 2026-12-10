//! The Wayland frontend for amacs.
//!
//! [`render`] turns draw operations into pixels and knows nothing about
//! Wayland, so it can be tested without a compositor. [`keys`] translates
//! keyboard symbols. [`transfer`] moves bytes through pipes in an event
//! loop. The window itself is in the binary.

pub mod dnd;
pub mod keys;
pub mod mime;
pub mod render;
pub mod transfer;
