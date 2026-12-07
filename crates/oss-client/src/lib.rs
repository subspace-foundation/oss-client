//! Open SubSpace game client: the graphical client as a library, so a binary
//! outside this repository can start it.
//!
//! The binary in this crate is the whole of this library's own use of it:
//!
//! ```no_run
//! oss_client::init_logging();
//! let Some(options) = oss_client::options(std::env::args().skip(1))? else {
//!     println!("{}", oss_client::usage(&oss_client::Supplied::default().mechanisms));
//!     return Ok(());
//! };
//! oss_client::run(options)?;
//! # Ok::<(), String>(())
//! ```
//!
//! # Adding mechanisms and a client this repository does not have
//!
//! [`Supplied`] is the seam. Its mechanisms start as the built-in ones; a build
//! registers its own beside them, one line each, and hands the result to
//! [`options_with`] **before the arguments are read**, so that `--security`, the
//! settings file, [`usage`] and the start-up lines all know them:
//!
//! ```no_run
//! use std::sync::Arc;
//! use oss_client::Supplied;
//! use oss_session::security::Mechanism;
//! use oss_session::{ClientProfile, LoginForm, SecurityAnswer, SecurityChallenge};
//!
//! # fn my_mechanism() -> Mechanism { unimplemented!() }
//! #[derive(Debug)]
//! struct MyClient;
//!
//! impl ClientProfile for MyClient {
//!     fn login(&self) -> LoginForm {
//!         # unimplemented!()
//!     }
//!     fn security(&self, challenge: SecurityChallenge) -> SecurityAnswer {
//!         # let _ = challenge;
//!         # unimplemented!()
//!     }
//! }
//!
//! let mut supplied = Supplied {
//!     client: Some(Arc::new(MyClient)),
//!     ..Supplied::default()
//! };
//! supplied.mechanisms.register(my_mechanism()).map_err(|e| e.to_string())?;
//! let Some(options) = oss_client::options_with(std::env::args().skip(1), supplied)? else {
//!     return Ok(());
//! };
//! oss_client::run(options)?;
//! # Ok::<(), String>(())
//! ```
//!
//! **A mechanism is added, never swapped in.** The built-ins stay, the automatic
//! order is read from the registry by strength, and a mechanism named with
//! `--security` (or in the settings file) is that mechanism alone. A mechanism
//! declares its era, and the session checks the login form the client sends
//! against it: a zone picks which form it expects from the encryption rather than
//! from the packet's own type byte, and drops a mismatch with nothing on the wire
//! to say why. [`oss_session::client`] has that in full.
//!
//! Nothing in this repository implements a mechanism or a client that is not
//! here, and nothing here knows what one would do: a mechanism's handshake is an
//! `oss_net::Handshake` like any other. [`oss_session::security`] reads the
//! registry and [`oss_session::ClientProfile`] is the matching seam for the login
//! packets.

pub mod app;
pub mod cli;

mod ambience;
mod audio;
mod config;
mod game;
mod gfx;
mod music;
#[cfg(target_arch = "wasm32")]
mod web;
/// Lua in the browser: Rust allocates from the same heap as Luau's C++ (the
/// crate's global allocator), and Luau's C++ start-up code runs once, as the
/// page loads the game, before anything else.
#[cfg(all(target_arch = "wasm32", feature = "scripts"))]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
fn start_c_runtime() {
    oss_wasm_libc::run_constructors();
}

pub use app::{Mode, Options, run, startup_lines};
pub use cli::{asks_for_version, init_logging, options, options_with, usage, version_line};
pub use game::input::{Binding, Bindings, PadBindings};
pub use game::online::{ServerOptions, Supplied};
pub use game::palette::PaletteKind;
/// The jitter buffer for other players' positions, for measuring tools
/// (`examples/playout_replay.rs`); not a stable interface.
#[doc(hidden)]
pub use game::playout;
/// The browser's offline pack preview: its queue, events and stats, here
/// so they can be driven natively too; not a stable interface.
#[doc(hidden)]
pub use game::preview;
pub use oss_session::security::{Mechanism, MechanismRegistry, SecurityMode};
pub use oss_session::{ClientProfile, Profile};
