//! Game-side code: art loading, input mapping, drawing and the offline sandbox.

pub mod account;
pub mod arena_settings;
pub mod art;
pub mod balls;
pub mod banner;
pub mod banner_editor;
pub mod banner_front;
pub mod banner_profile;
pub mod banner_seq;
pub mod chat;
pub mod connect_screen;
pub mod default_map;
pub mod flags;
pub mod hud;
pub mod input;
pub mod intro;
pub mod lighting;
pub mod lobby;
pub mod login;
pub mod look_page;
pub mod lvz;
pub mod netgraph;
pub mod online;
pub mod pack_console;
pub mod pack_fx;
pub mod pack_list;
pub mod pack_ui;
pub mod packs;
// The browser's storage rules: used by `web`, and tested natively.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub mod page_store;
pub mod palette;
pub mod playout;
pub mod preview;
pub mod remember;
pub mod roll;
pub mod sandbox;
pub mod settings_ui;
pub mod start_spots;
pub mod statbox;
pub mod view;
pub mod wordmark;
pub mod zones;
