//! Shared Win32 paint primitives for Zylunara applications.
//!
//! Phase 4 extracts the DIB-canvas pattern proven by the shell into a
//! small crate so the file manager (and later built-in apps) paint the
//! same way: software-rasterized shapes from core theme tokens, GDI
//! text, one back buffer, no flicker. The shell still has its own
//! layered-window canvas; migrating it onto this crate is a
//! behavior-neutral follow-up, and the GPU renderer will replace the
//! insides of this crate without changing callers.
//!
//! On non-Windows this crate is intentionally empty so the workspace
//! checks everywhere.

#[cfg(target_os = "windows")]
mod canvas;

#[cfg(target_os = "windows")]
pub use canvas::{destroy_icon, measure_text, wide, Align, Canvas};
