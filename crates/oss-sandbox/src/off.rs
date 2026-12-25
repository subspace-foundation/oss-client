//! A build without the Luau engine (the `lua` feature off): the same
//! [`Script`] a host holds, but loading one fails with a message saying
//! scripts are not available in this build, and every later call is
//! `disabled`. A browser build made without the WASI SDK (which Luau needs
//! there) uses this; the rest of a pack (its graphics, sounds, data) works
//! as before.

use std::collections::BTreeMap;

use crate::client::{ClientApi, GameEvent, Screen, UiEvent};
use crate::{ErrorClass, Failure, Layer, Limits, Outcome, Value};

/// What a script that was not run says, in the script log.
pub const UNAVAILABLE: &str = "scripts are not available in this build";

/// A kind of script: here only a marker, since nothing is installed.
pub trait Api: 'static {}

/// The `common` profile: the sandbox and nothing else.
#[derive(Clone, Copy, Debug, Default)]
pub struct Common;

impl Api for Common {}

impl Api for ClientApi {}

/// A script that never runs.
pub struct Script<A: Api> {
    api: A,
    disabled: Failure,
}

impl<A: Api> Script<A> {
    /// Keeps the profile and fails: there is no engine to run `source` in.
    pub fn load(
        api: A,
        _source: &[u8],
        _files: BTreeMap<String, Vec<u8>>,
        _limits: Limits,
        _now_ms: u64,
    ) -> (Self, Outcome) {
        let disabled = Failure {
            class: ErrorClass::Disabled,
            message: UNAVAILABLE.into(),
        };
        let outcome = Outcome::failed(disabled.class, UNAVAILABLE);
        (Self { api, disabled }, outcome)
    }

    /// The profile.
    pub fn api(&self) -> &A {
        &self.api
    }

    /// Never.
    pub fn is_running(&self) -> bool {
        false
    }

    /// Always: scripts are not available in this build.
    pub fn disabled(&self) -> Option<&Failure> {
        Some(&self.disabled)
    }

    /// Never.
    pub fn has_function(&self, _name: &str) -> bool {
        false
    }

    /// Never.
    pub fn takes_ui_events(&self) -> bool {
        false
    }

    fn not_run(&self) -> Outcome {
        Outcome::failed(self.disabled.class, UNAVAILABLE)
    }

    /// `disabled`.
    pub fn call(&mut self, _name: &str, _args: &[Value], _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// Never: no timers without scripts.
    pub fn timer_due(&self, _now_ms: u64) -> bool {
        false
    }

    /// None: nothing runs without scripts.
    pub fn cpu_time(&self) -> std::time::Duration {
        std::time::Duration::ZERO
    }

    /// `disabled`.
    pub fn advance_to(&mut self, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn reload(&mut self, _source: &[u8], _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// Fails with `disabled`.
    pub fn try_reload(
        &mut self,
        _source: &[u8],
        _files: Option<BTreeMap<String, Vec<u8>>>,
        _now_ms: u64,
    ) -> Result<Outcome, Outcome> {
        Err(self.not_run())
    }

    /// Nothing to stop: empty values.
    pub fn unload(&mut self, _now_ms: u64) -> Outcome {
        Outcome::values(Vec::new())
    }
}

impl Script<ClientApi> {
    /// `disabled`.
    pub fn draw(&mut self, _layer: Layer, _screen: Screen, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn ui_event(&mut self, _ev: &UiEvent, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn press(&mut self, _key: &str, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn rebind(&mut self, _id: &str, _key: Option<&str>, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn key_taken(&mut self, _key: &str, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn ext(&mut self, _payload: &[u8], _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn select(&mut self, _pid: Option<i64>, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    pub fn release_keys(&mut self, _reason: crate::Release, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn widget(&mut self, _id: &str, _action: &crate::widgets::Action, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn focus(&mut self, _id: Option<&str>, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn game(&mut self, _ev: &GameEvent, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn commands_changed(&mut self, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// The pack sees the settings from now on; `disabled`.
    pub fn settings_arrived(
        &mut self,
        settings: Option<crate::client::PackSettings>,
        _now_ms: u64,
    ) -> Outcome {
        self.api.update(|s| s.settings = settings);
        self.not_run()
    }

    /// `disabled`; the host's change is made.
    pub fn change_look(&mut self, change: impl FnOnce(), _now_ms: u64) -> Outcome {
        change();
        self.not_run()
    }

    /// `disabled`.
    pub fn configured(&mut self, _status: &str, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn hud_slot(&mut self, _name: &str, _why: Option<&str>, _now_ms: u64) -> Outcome {
        self.not_run()
    }

    /// `disabled`.
    pub fn tick(&mut self, _dt: f64, _now_ms: u64) -> Outcome {
        self.not_run()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::ClientState;

    #[test]
    fn a_script_loads_as_unavailable_and_never_runs() {
        let api = ClientApi::new(ClientState::default());
        let (mut script, load) = Script::load(
            api,
            b"function on_tick() end",
            BTreeMap::new(),
            Limits::default(),
            0,
        );
        assert_eq!(load.error(), Some(ErrorClass::Disabled));
        assert_eq!(load.result.unwrap_err().message, UNAVAILABLE);
        assert!(!script.is_running());
        assert_eq!(
            script.disabled().map(|f| f.message.as_str()),
            Some(UNAVAILABLE)
        );
        assert_eq!(script.tick(0.01, 10).error(), Some(ErrorClass::Disabled));
        assert_eq!(
            script.select(Some(1), 15).error(),
            Some(ErrorClass::Disabled)
        );
        assert!(script.unload(20).result.is_ok());
    }
}
