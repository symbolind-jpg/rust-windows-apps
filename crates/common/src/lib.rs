//! What our programs share: the window with its bar, the look chosen in Arke, installing.
pub mod day;
pub mod disk;
pub mod install;
pub mod one;
pub mod toast;
#[cfg(feature = "proba")]
pub mod proba;
mod look;
mod window;

pub use look::apply as apply_look;
pub use window::{Hint, caption_buttons, options, show_running};
