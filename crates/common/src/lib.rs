//! What our programs share: the window with its bar, the look chosen in Arke, installing.
pub mod day;
pub mod disk;
pub mod files;
pub mod install;
pub mod lang;
pub mod menu;
pub mod one;
pub mod toast;
pub mod words;
#[cfg(feature = "proba")]
pub mod proba;
mod look;
mod title;
mod window;

pub use lang::{f, t};
pub use look::apply as apply_look;
pub use window::{Hint, caption_buttons, options, show_running};
