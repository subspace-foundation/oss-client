//! API 2 widgets (`lua-client-api` "Widgets (API 2)"): the controls a pack
//! draws on the HUD and the client runs. The pack holds every value; this
//! module holds what the client keeps beside it, and the rules both the
//! sandbox and the client follow.

use crate::graphics::Paint;

/// At most this many widgets in one hook call.
pub const MAX_WIDGETS: usize = 64;
/// Of which at most this many windows.
pub const MAX_WINDOWS: usize = 8;
/// At most this many rows in a list.
pub const MAX_ROWS: usize = 1000;
/// A window title or toggle label: at most this many characters.
pub const MAX_LABEL: usize = 128;
/// A field's text, its placeholder, or a list row: at most this many
/// characters.
pub const MAX_TEXT: usize = 256;
/// A widget `id`: 1 to this many bytes.
pub const MAX_ID: usize = 64;
/// The client remembers at most this many window places per pack.
pub const MAX_PLACES: usize = 64;
/// A widget drawn with `alpha` below this takes no clicks.
pub const CLICK_ALPHA: f64 = 0.05;
/// A pack's widgets take clicks over at most this share of the HUD.
pub const CLICK_SHARE: f64 = 0.5;

/// The test host's window title bar, in HUD units. A client's own may
/// differ; packs place things by the content box `ui.window` returns.
pub const TITLE_BAR: f64 = 16.0;
/// The test host's window frame.
pub const FRAME: f64 = 4.0;
/// The test host's toggle switch, before its label.
pub const SWITCH: f64 = 24.0;
/// The test host's toggle and slider height.
pub const ROW: f64 = 16.0;
/// The test host's text field height.
pub const FIELD: f64 = 20.0;
/// How much of a window's title bar stays on screen, across.
pub const KEEP_ON_SCREEN: f64 = 32.0;

/// One widget as the pack drew it, with what the client added: a window's
/// place, a field's focus, a slider's held value.
#[derive(Clone, Debug, PartialEq)]
pub struct Widget {
    /// The pack's name for it, unique in its hook call.
    pub id: String,
    /// What it is.
    pub kind: Kind,
    /// The accent colour, from `color`.
    pub accent: Option<Paint>,
    /// It takes clicks: drawn with `alpha` of at least [`CLICK_ALPHA`], and
    /// not past [`CLICK_SHARE`] of the HUD.
    pub clickable: bool,
}

/// The five controls.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// `ui.window`: `x, y` where it is drawn.
    Window {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        title: Option<String>,
        draggable: bool,
        closable: bool,
        collapsible: bool,
        collapsed: bool,
    },
    /// `ui.toggle`.
    Toggle {
        x: f64,
        y: f64,
        /// Its width as the host measured it: the switch and the label.
        w: f64,
        label: String,
        on: bool,
    },
    /// `ui.slider`: `value` held to the range and step.
    Slider {
        x: f64,
        y: f64,
        w: f64,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
    },
    /// `ui.input`: `text` cut to `max` characters.
    Input {
        x: f64,
        y: f64,
        w: f64,
        text: String,
        max: usize,
        placeholder: Option<String>,
        focused: bool,
    },
    /// `ui.list`.
    List {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        rows: Vec<Row>,
        selected: Option<usize>,
    },
}

/// A list row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// Its text.
    pub text: String,
    /// Its colour; white unless the pack gave one.
    pub color: Paint,
    /// One of the pack's images, drawn at the row's start.
    pub icon: Option<String>,
}

impl Kind {
    /// The name of the `ui` function, as the vectors write the effect's `op`.
    pub fn op(&self) -> &'static str {
        match self {
            Kind::Window { .. } => "window",
            Kind::Toggle { .. } => "toggle",
            Kind::Slider { .. } => "slider",
            Kind::Input { .. } => "input",
            Kind::List { .. } => "list",
        }
    }

    /// The area it takes on the HUD, toward [`CLICK_SHARE`]; `w` is a
    /// toggle's measured width.
    pub fn area(&self) -> f64 {
        let a = |w: f64, h: f64| w.max(0.0) * h.max(0.0);
        match self {
            Kind::Window { w, h, .. } | Kind::List { w, h, .. } => a(*w, *h),
            Kind::Toggle { w, .. } => a(*w, ROW),
            Kind::Slider { w, .. } => a(*w, ROW),
            Kind::Input { w, .. } => a(*w, FIELD),
        }
    }

    /// Where it is drawn.
    pub fn at(&self) -> (f64, f64) {
        match self {
            Kind::Window { x, y, .. }
            | Kind::Toggle { x, y, .. }
            | Kind::Slider { x, y, .. }
            | Kind::Input { x, y, .. }
            | Kind::List { x, y, .. } => (*x, *y),
        }
    }
}

/// A window's content box at its place, or `None` while collapsed. Sizes
/// below 0 are 0.
pub fn content_box(x: f64, y: f64, w: f64, h: f64, collapsed: bool) -> Option<[f64; 4]> {
    (!collapsed).then(|| {
        [
            x + FRAME,
            y + TITLE_BAR + FRAME,
            (w - 2.0 * FRAME).max(0.0),
            (h - TITLE_BAR - 2.0 * FRAME).max(0.0),
        ]
    })
}

/// A slider's value held between `min` and `max` and, with a `step`, at the
/// nearest `min + k × step`.
pub fn hold(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let v = value.clamp(min, max);
    if step > 0.0 {
        (min + ((v - min) / step).round() * step).clamp(min, max)
    } else {
        v
    }
}

/// A window place held to a HUD `width × height`, so part of its title bar
/// stays on screen: `x` between `32 − w` and `width − 32`, `y` between 0 and
/// `height − 16`.
pub fn hold_place(place: (f64, f64), w: f64, hud: (f64, f64)) -> (f64, f64) {
    let between = |v: f64, lo: f64, hi: f64| if hi < lo { lo } else { v.clamp(lo, hi) };
    (
        between(place.0, KEEP_ON_SCREEN - w, hud.0 - KEEP_ON_SCREEN),
        between(place.1, 0.0, hud.1 - TITLE_BAR),
    )
}

/// Text as a field takes it: control characters removed, cut to `max`
/// characters.
pub fn field_text(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// The window places the client remembers for one pack, by window `id`,
/// the one dropped longest ago first. The `id` is only ever a key here,
/// never part of a path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Places(Vec<(String, (f64, f64))>);

impl Places {
    /// Places as the client stored them, oldest first; past
    /// [`MAX_PLACES`] the oldest are dropped.
    pub fn new(list: Vec<(String, (f64, f64))>) -> Self {
        let mut p = Places(Vec::new());
        for (id, at) in list {
            p.remember(&id, at);
        }
        p
    }

    /// The remembered place of window `id`.
    pub fn get(&self, id: &str) -> Option<(f64, f64)> {
        self.0.iter().find(|(k, _)| k == id).map(|(_, at)| *at)
    }

    /// Window `id` was dropped at `at`: it becomes the newest, and the
    /// oldest goes past [`MAX_PLACES`].
    pub fn remember(&mut self, id: &str, at: (f64, f64)) {
        self.0.retain(|(k, _)| k != id);
        self.0.push((id.to_string(), at));
        if self.0.len() > MAX_PLACES {
            self.0.remove(0);
        }
    }

    /// Forgets window `id`'s place: the pack placed it itself.
    pub fn forget(&mut self, id: &str) -> bool {
        let n = self.0.len();
        self.0.retain(|(k, _)| k != id);
        self.0.len() != n
    }

    /// All of them, oldest first, for the client to store.
    pub fn list(&self) -> &[(String, (f64, f64))] {
        &self.0
    }
}

/// What the player did to a widget (the vectors' `widget` step, and the
/// client's mouse and keyboard).
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Flipped a toggle.
    Switch,
    /// Moved a slider to this value.
    Slide(f64),
    /// Changed a focused field's text to this.
    Type(String),
    /// Pressed Enter in a focused field.
    Enter,
    /// Clicked a list row, 1 first.
    Pick(i64),
    /// Dropped a dragged window here.
    Drop(f64, f64),
    /// Clicked a window's close box.
    Close,
    /// Clicked a window's title bar to fold or unfold it.
    Collapse,
}

/// A widget event for `on_ui_event`.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// `change`, with the new value.
    Change(String, Value),
    /// `submit`, with the field's text.
    Submit(String, String),
    /// `pick`, with the row's index.
    Pick(String, i64),
    /// `move`, with the window's new place.
    Move(String, f64, f64),
    /// `close`.
    Close(String),
    /// `collapse`, with the new `collapsed`.
    Collapse(String, bool),
    /// `focus`: the field gained (`true`) or lost it.
    Focus(String, bool),
}

/// A `change` event's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// A toggle's.
    Bool(bool),
    /// A slider's.
    Number(f64),
    /// A field's.
    Text(String),
}

/// What `action` on `w` sends, if anything. `focused` is whether `w`, a
/// field, has focus. A drop's place is held to `hud` by the caller first.
pub fn event(w: &Widget, action: &Action, focused: bool) -> Option<Event> {
    let id = w.id.clone();
    match (&w.kind, action) {
        (Kind::Toggle { on, .. }, Action::Switch) => Some(Event::Change(id, Value::Bool(!on))),
        (
            Kind::Slider {
                value,
                min,
                max,
                step,
                ..
            },
            Action::Slide(v),
        ) => {
            let v = hold(*v, *min, *max, *step);
            (v != *value).then_some(Event::Change(id, Value::Number(v)))
        }
        (Kind::Input { text, max, .. }, Action::Type(t)) if focused => {
            let t = field_text(t, *max);
            (t != *text).then_some(Event::Change(id, Value::Text(t)))
        }
        (Kind::Input { text, .. }, Action::Enter) if focused => {
            Some(Event::Submit(id, text.clone()))
        }
        (Kind::List { rows, .. }, Action::Pick(i)) => {
            (*i >= 1 && *i as usize <= rows.len()).then_some(Event::Pick(id, *i))
        }
        (
            Kind::Window {
                draggable: true, ..
            },
            Action::Drop(x, y),
        ) => Some(Event::Move(id, *x, *y)),
        (Kind::Window { closable: true, .. }, Action::Close) => Some(Event::Close(id)),
        (
            Kind::Window {
                collapsible: true,
                collapsed,
                ..
            },
            Action::Collapse,
        ) => Some(Event::Collapse(id, !collapsed)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slider_is_held_to_its_range_and_step() {
        assert_eq!(hold(5.0, 0.0, 1.0, 0.0), 1.0);
        assert_eq!(hold(0.6, 0.0, 1.0, 0.25), 0.5);
        assert_eq!(hold(27.4, 10.0, 30.0, 5.0), 25.0);
        assert_eq!(hold(99.0, 10.0, 30.0, 5.0), 30.0);
        assert_eq!(
            hold(1.0, 0.0, 1.0, 0.4),
            1.0,
            "a step past max is held back"
        );
    }

    #[test]
    fn a_place_keeps_its_title_bar_on_screen() {
        assert_eq!(
            hold_place((5000.0, -50.0), 100.0, (1280.0, 800.0)),
            (1248.0, 0.0)
        );
        assert_eq!(
            hold_place((-500.0, 900.0), 100.0, (1280.0, 800.0)),
            (-68.0, 784.0)
        );
        assert_eq!(
            hold_place((300.0, 40.0), 100.0, (1280.0, 800.0)),
            (300.0, 40.0)
        );
    }

    #[test]
    fn places_keep_the_newest_64() {
        let mut p = Places::default();
        for i in 0..70 {
            p.remember(&format!("w{i}"), (i as f64, 0.0));
        }
        assert_eq!(p.list().len(), MAX_PLACES);
        assert_eq!(p.get("w5"), None, "the oldest are dropped");
        assert_eq!(p.get("w69"), Some((69.0, 0.0)));
        p.remember("w6", (1.0, 1.0));
        assert_eq!(
            p.list().last().unwrap().0,
            "w6",
            "a drop makes it the newest"
        );
        assert_eq!(p.list().len(), MAX_PLACES);
    }

    #[test]
    fn a_field_drops_control_characters_and_is_cut() {
        assert_eq!(field_text("a\tb\u{7}c", 256), "abc");
        assert_eq!(field_text("hello", 3), "hel");
    }
}
