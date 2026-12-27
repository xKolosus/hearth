//! Hearth on the phone: what the agents on the PC do, the build queue and what is left of each plan. Where the PC allows it, it also answers, sends messages and stops an agent.
//!
//! `link` talks to the PC on its own thread, `data` is what it said, `app` the screens. `window` puts them on a screen.
//! `watch` looks at the PCs while the app is off the screen, for the notifications that `java` hands to Android.

pub mod app;
pub mod data;
#[cfg(target_os = "android")]
mod java;
pub mod link;
mod marks;
pub mod offer;
pub mod parts;
mod prose;
pub mod watch;
mod window;
pub mod words;

pub use window::start;

#[cfg(target_os = "android")]
hyperpane::android_main!(start);
