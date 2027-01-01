//! The editor stubs in `luals/` match the extension spec's API pages,
//! vendored in `luals/spec/`: every hook, function (with its arguments, and
//! which are optional), table field, option, colour, key name, chat kind and
//! server event the spec defines is in the stubs, and the stubs add nothing
//! the spec does not define. A spec change that is vendored without updating
//! the stubs, or a stub edit the spec does not back, fails here. What may be
//! `nil` is held too: a table field the client API page says may be absent
//! is `?` in the stub and a required one is not, and a read the page says
//! can return `nil` has a `?` return.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn read(rel: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

// --- the spec ---------------------------------------------------------------

/// A spec page, with fenced code blocks taken out (examples are not
/// definitions).
struct Spec {
    version: String,
    lines: Vec<String>,
}

impl Spec {
    fn load(name: &str) -> Spec {
        let text = read(&format!("luals/spec/{name}.md"));
        let version = text
            .lines()
            .find_map(|l| l.strip_prefix("version: "))
            .unwrap_or_else(|| panic!("{name}: no version"))
            .trim()
            .to_string();
        let mut lines = Vec::new();
        let mut fenced = false;
        for l in text.lines() {
            if l.trim_start().starts_with("```") {
                fenced = !fenced;
            } else if !fenced {
                lines.push(l.to_string());
            }
        }
        Spec { version, lines }
    }

    /// The index of the first line containing `anchor`.
    fn find(&self, anchor: &str) -> usize {
        self.lines
            .iter()
            .position(|l| l.contains(anchor))
            .unwrap_or_else(|| panic!("the spec no longer says {anchor:?}"))
    }

    /// The rows of the first table at or after `anchor`, as cells, without
    /// the header and the `|---|` line.
    fn table_after(&self, anchor: &str) -> Vec<Vec<String>> {
        let start = self.find(anchor);
        let mut rows = Vec::new();
        let mut started = false;
        for l in &self.lines[start..] {
            let t = l.trim();
            if t.starts_with('|') {
                started = true;
                let cells: Vec<String> = t
                    .trim_matches('|')
                    .split('|')
                    .map(|c| c.trim().to_string())
                    .collect();
                rows.push(cells);
            } else if started {
                break;
            }
        }
        assert!(rows.len() > 2, "no table after {anchor:?}");
        rows.drain(..2);
        rows
    }

    /// Whether the page says `phrase`, across line breaks: runs of
    /// whitespace count as one space.
    fn says(&self, phrase: &str) -> bool {
        let squash = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
        squash(&self.lines.join(" ")).contains(&squash(phrase))
    }

    /// The first inline code span starting with `{` at or after `anchor`.
    fn brace_after(&self, anchor: &str) -> BTreeSet<String> {
        let start = self.find(anchor);
        self.lines[start..]
            .iter()
            .flat_map(|l| spans(l))
            .find(|s| s.starts_with('{'))
            .map(|s| brace_fields(&s))
            .unwrap_or_else(|| panic!("no {{ ... }} after {anchor:?}"))
    }

    /// Every function call the page names in inline code, by stub name, with
    /// its arguments as written: the form in a table's first column when
    /// there is one (it carries the `?` of optional arguments), else the
    /// first one in the text. Only calls in `scopes`: the part before the
    /// `.` (`oss`, `Draw`, ...), `on` for `on(...)`, `hook` for `on_*`.
    fn calls(&self, scopes: &[&str]) -> BTreeMap<String, Vec<String>> {
        let mut from_tables = BTreeMap::new();
        let mut from_text = BTreeMap::new();
        for l in &self.lines {
            let t = l.trim();
            let first_cell = t
                .starts_with('|')
                .then(|| t.trim_start_matches('|').split('|').next().unwrap_or(""));
            for s in spans(l) {
                let Some((name, args)) = call(&s) else {
                    continue;
                };
                let scope = match name.split_once('.') {
                    Some((s, _)) => s,
                    None if name == "on" => "on",
                    None => "hook",
                };
                if !scopes.contains(&scope) {
                    continue;
                }
                if first_cell.is_some_and(|c| c.contains(&s)) {
                    from_tables.entry(name.clone()).or_insert(args.clone());
                }
                from_text.entry(name).or_insert(args);
            }
        }
        from_text.extend(from_tables);
        from_text
    }
}

/// The inline code spans of a line.
fn spans(line: &str) -> Vec<String> {
    line.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_string)
        .collect()
}

/// `{ pid, name, x = 1 }` -> pid, name, x.
fn brace_fields(span: &str) -> BTreeSet<String> {
    span.trim_matches(['{', '}', ' '])
        .split(',')
        .map(|f| f.split('=').next().unwrap().trim().to_string())
        .filter(|f| !f.is_empty())
        .collect()
}

/// A span that is a call of an API function: `oss.sound(asset, volume?)`,
/// `ui.panel(...)`, `on_kill(ev)`, `on(event, fn)`. Drawing calls (`ui.` and
/// `g.`) are the stubs' `Draw` class.
fn call(span: &str) -> Option<(String, Vec<String>)> {
    let (name, rest) = span.split_once('(')?;
    let args = rest.strip_suffix(')')?;
    if args.contains(['(', ')']) {
        return None;
    }
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase() || c == '_');
    let name = match name.split_once('.') {
        Some(("ui" | "g", f)) if ident(f) => format!("Draw.{f}"),
        Some(("oss" | "timer" | "server" | "store", f)) if ident(f) => name.to_string(),
        None if (name == "on" || name.starts_with("on_")) && ident(name) => name.to_string(),
        _ => return None,
    };
    let args = args
        .split(',')
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    Some((name, args))
}

/// The backticked names in a cell: "`pid`, `name`" -> pid, name; quotes
/// dropped, so "`\"white\"`" -> white.
fn cell_names(cell: &str) -> Vec<String> {
    spans(cell)
        .into_iter()
        .map(|s| s.trim_matches('"').to_string())
        .collect()
}

/// Key names in the spec's table: `"F1"` to `"F12"` and `"A"` to `"Z"` are
/// ranges.
fn key_names(cell: &str) -> BTreeSet<String> {
    let names = cell_names(cell);
    let mut out = BTreeSet::new();
    let mut i = 0;
    while i < names.len() {
        let a = &names[i];
        let ranged = cell.contains(&format!("`\"{a}\"` to `\"")) && i + 1 < names.len();
        if ranged {
            let b = &names[i + 1];
            let (pa, na) = split_tail(a);
            let (pb, nb) = split_tail(b);
            assert_eq!(pa, pb, "a key range {a} to {b}");
            if let (Ok(x), Ok(y)) = (na.parse::<u32>(), nb.parse::<u32>()) {
                out.extend((x..=y).map(|n| format!("{pa}{n}")));
            } else {
                let (x, y) = (na.chars().next().unwrap(), nb.chars().next().unwrap());
                out.extend((x..=y).map(|c| format!("{pa}{c}")));
            }
            i += 2;
        } else {
            out.insert(a.clone());
            i += 1;
        }
    }
    out
}

/// "Numpad 9" -> ("Numpad ", "9"), "F12" -> ("F", "12"), "Z" -> ("", "Z").
fn split_tail(s: &str) -> (&str, &str) {
    let digits = s.trim_end_matches(|c: char| c.is_ascii_digit());
    if digits.len() < s.len() {
        (digits, &s[digits.len()..])
    } else {
        s.split_at(s.len() - 1)
    }
}

// --- the stubs --------------------------------------------------------------

struct Stub {
    version: String,
    /// Function name -> its arguments, with `?` on those annotated optional.
    functions: BTreeMap<String, Vec<String>>,
    /// Class -> its fields.
    classes: BTreeMap<String, BTreeSet<String>>,
    /// Class -> the fields that may be `nil`: `name?`, or a type that
    /// admits `nil` (`T?`, `T|nil`).
    optional: BTreeMap<String, BTreeSet<String>>,
    /// Function name -> its `---@return` types, in order.
    returns: BTreeMap<String, Vec<String>>,
    /// Alias -> its quoted values.
    aliases: BTreeMap<String, BTreeSet<String>>,
    /// Server events: name -> the handler's arguments.
    events: BTreeMap<String, Vec<String>>,
}

impl Stub {
    fn load(name: &str) -> Stub {
        let text = read(&format!("luals/{name}.lua"));
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "---@meta", "{name}: a stub starts with ---@meta");
        let version = lines[1]
            .strip_prefix("-- ")
            .and_then(|l| l.split_once(' '))
            .map(|(_, v)| v.to_string())
            .unwrap_or_else(|| panic!("{name}: the second line names the spec page and version"));
        let mut stub = Stub {
            version,
            functions: BTreeMap::new(),
            classes: BTreeMap::new(),
            optional: BTreeMap::new(),
            returns: BTreeMap::new(),
            aliases: BTreeMap::new(),
            events: BTreeMap::new(),
        };
        let mut parents: BTreeMap<String, String> = BTreeMap::new();
        let mut i = 0;
        while i < lines.len() {
            let l = lines[i];
            if let Some(rest) = l.strip_prefix("function ") {
                let (fname, args) = rest.split_once('(').unwrap();
                let args = args.split_once(')').unwrap().0;
                let optional: BTreeSet<&str> = lines[..i]
                    .iter()
                    .rev()
                    .take_while(|p| p.starts_with("---"))
                    .filter_map(|p| p.strip_prefix("---@param "))
                    .filter_map(|p| p.split_whitespace().next()?.strip_suffix('?'))
                    .collect();
                let args = args
                    .split(',')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(|a| {
                        if optional.contains(a) {
                            format!("{a}?")
                        } else {
                            a.to_string()
                        }
                    })
                    .collect();
                assert!(
                    stub.functions.insert(fname.to_string(), args).is_none(),
                    "{name}: {fname} twice"
                );
                let mut returns: Vec<String> = lines[..i]
                    .iter()
                    .rev()
                    .take_while(|p| p.starts_with("---"))
                    .filter_map(|p| p.strip_prefix("---@return "))
                    .map(type_of)
                    .collect();
                returns.reverse();
                stub.returns.insert(fname.to_string(), returns);
            } else if let Some(class) = l.strip_prefix("---@class ") {
                let declared: Vec<(String, bool)> = lines[i + 1..]
                    .iter()
                    .map_while(|f| f.strip_prefix("---@field "))
                    .map(|f| {
                        let (field, rest) = f.split_once(' ').unwrap_or((f, ""));
                        let ty = type_of(rest.trim_start());
                        let bare = field.trim_end_matches('?');
                        (bare.to_string(), bare != field || nullable(&ty))
                    })
                    .collect();
                let fields = declared.iter().map(|(f, _)| f.clone()).collect();
                let optional = declared
                    .iter()
                    .filter(|(_, o)| *o)
                    .map(|(f, _)| f.clone())
                    .collect();
                // `---@class Name: Parent` inherits Parent's fields.
                let (name, parent) = match class.split_once(':') {
                    Some((n, p)) => (n.trim(), Some(p.trim().to_string())),
                    None => (class.trim(), None),
                };
                stub.classes.insert(name.to_string(), fields);
                stub.optional.insert(name.to_string(), optional);
                if let Some(p) = parent {
                    parents.insert(name.to_string(), p);
                }
            } else if let Some(alias) = l.strip_prefix("---@alias ") {
                let values = lines[i + 1..]
                    .iter()
                    .map_while(|v| v.strip_prefix("---|"))
                    .flat_map(|v| {
                        let v = v.split('#').next().unwrap();
                        v.split('"')
                            .skip(1)
                            .step_by(2)
                            .map(str::to_string)
                            .collect::<Vec<_>>()
                    })
                    .collect();
                stub.aliases.insert(alias.trim().to_string(), values);
            }
            // Server events: `---@param event "x"` with `---@param fn
            // fun(...)`, and one `---@overload fun(event: "y", fn: fun(...))`
            // per other event.
            if let Some(ev) = l.strip_prefix("---@param event \"") {
                let ev = ev.split('"').next().unwrap();
                let f = lines[i + 1]
                    .strip_prefix("---@param fn ")
                    .expect("---@param fn follows ---@param event");
                stub.events.insert(ev.to_string(), handler_args(f));
            }
            if let Some(o) = l.strip_prefix("---@overload fun(event: \"") {
                let (ev, rest) = o.split_once('"').unwrap();
                let f = rest.split_once("fn: ").unwrap().1;
                stub.events.insert(ev.to_string(), handler_args(f));
            }
            i += 1;
        }
        // Each class's fields, and those that may be `nil`, include its
        // ancestors'.
        for map in [&mut stub.classes, &mut stub.optional] {
            let own = map.clone();
            for (name, fields) in map.iter_mut() {
                let mut at = parents.get(name);
                while let Some(p) = at {
                    fields.extend(
                        own.get(p)
                            .unwrap_or_else(|| panic!("no ---@class {p}"))
                            .iter()
                            .cloned(),
                    );
                    at = parents.get(p);
                }
            }
        }
        stub
    }

    /// The fields of `class` that may be `nil`.
    fn optional(&self, class: &str) -> &BTreeSet<String> {
        self.optional
            .get(class)
            .unwrap_or_else(|| panic!("no ---@class {class}"))
    }

    fn fields(&self, class: &str) -> &BTreeSet<String> {
        self.classes
            .get(class)
            .unwrap_or_else(|| panic!("no ---@class {class}"))
    }

    fn values(&self, alias: &str) -> &BTreeSet<String> {
        self.aliases
            .get(alias)
            .unwrap_or_else(|| panic!("no ---@alias {alias}"))
    }
}

/// A LuaLS type that admits `nil`: `T?`, `A?|B`, `A|B?`, `A|nil`.
fn nullable(ty: &str) -> bool {
    ty.split('|').any(|t| t.ends_with('?') || t == "nil")
}

/// The type at the start of a `---@field` line's text after the name, or of
/// a `---@return` line's: `table<string, string>? reason` ->
/// `table<string, string>?`. A type with `<...>`, `(...)` or `{...}` may
/// hold spaces, and so may `fun(): T` after its `:`.
fn type_of(r: &str) -> String {
    let mut depth = 0i32;
    let mut prev = ' ';
    let end = r
        .char_indices()
        .find(|&(_, c)| {
            match c {
                '<' | '(' | '{' => depth += 1,
                '>' | ')' | '}' => depth -= 1,
                _ => {}
            }
            let ends = c == ' ' && depth == 0 && prev != ':';
            prev = c;
            ends
        })
        .map_or(r.len(), |(i, _)| i);
    r[..end].to_string()
}

/// `fun(killer: T, killed: T): boolean?)` -> killer, killed.
fn handler_args(f: &str) -> Vec<String> {
    let inner = f.strip_prefix("fun(").unwrap();
    let inner = inner.split_once(')').unwrap().0;
    inner
        .split(',')
        .filter_map(|a| a.split_once(':'))
        .map(|(n, _)| n.trim().to_string())
        .collect()
}

fn set<I: IntoIterator<Item = S>, S: Into<String>>(i: I) -> BTreeSet<String> {
    i.into_iter().map(Into::into).collect()
}

/// The stub's functions equal the spec's calls, argument for argument.
fn same_functions(page: &str, scopes: &[&str], spec: &Spec, stub: &Stub) {
    let calls = spec.calls(scopes);
    for (name, args) in &calls {
        let got = stub
            .functions
            .get(name)
            .unwrap_or_else(|| panic!("{page} defines {name}, the stub does not"));
        assert_eq!(got, args, "{page}: arguments of {name}");
    }
    for name in stub.functions.keys() {
        assert!(
            calls.contains_key(name),
            "the stub defines {name}, {page} does not"
        );
    }
}

// --- the checks -------------------------------------------------------------

#[test]
fn the_sandbox_stub_matches_the_spec() {
    let spec = Spec::load("lua-sandbox");
    let stub = Stub::load("sandbox");
    assert_eq!(stub.version, spec.version, "lua-sandbox version");
    same_functions("lua-sandbox", &["timer"], &spec, &stub);
    let globals = spec.table_after("| Global | Contents |");
    let timer = globals
        .iter()
        .find(|r| r[0] == "`timer`")
        .expect("the timer row");
    let listed: BTreeSet<String> = cell_names(&timer[1])
        .into_iter()
        .map(|f| format!("timer.{f}"))
        .collect();
    assert_eq!(listed, set(stub.functions.keys().cloned()));
}

#[test]
fn the_client_stub_matches_the_spec() {
    let spec = Spec::load("lua-client-api");
    let stub = Stub::load("client");
    assert_eq!(stub.version, spec.version, "lua-client-api version");
    same_functions("lua-client-api", &["oss", "Draw", "hook"], &spec, &stub);

    // Every hook in the hooks table, and the oss table, by name.
    for row in spec.table_after("| Hook | When | Arguments |") {
        let (name, _) = call(&spans(&row[0])[0]).unwrap();
        assert!(stub.functions.contains_key(&name), "hook {name}");
    }

    let firsts = |anchor: &str| -> BTreeSet<String> {
        spec.table_after(anchor)
            .iter()
            .flat_map(|r| cell_names(&r[0]))
            .collect()
    };
    assert_eq!(
        stub.fields("oss.Me"),
        &firsts("`oss.me()` returns the player's own state")
    );
    assert_eq!(stub.fields("oss.Command"), &firsts("### Commands"));
    assert_eq!(stub.fields("oss.KillEvent"), &firsts("**Kill.**"));
    // API 1's fields, and the ones API 2 adds.
    let mut visible = spec.brace_after("`oss.visible_players()` returns").clone();
    visible.extend(firsts("**`visible_players()`** keeps its API 1 entries"));
    assert_eq!(stub.fields("oss.VisiblePlayer"), &visible);
    // API 2's game state.
    assert_eq!(
        stub.fields("oss.ListedPlayer"),
        &spec.brace_after("**`oss.players()`** returns")
    );
    assert_eq!(
        stub.fields("oss.Flag"),
        &spec.brace_after("**`oss.flags()`** returns")
    );
    assert_eq!(
        stub.fields("oss.Ball"),
        &spec.brace_after("**`oss.balls()`** returns")
    );
    assert_eq!(stub.fields("oss.Box"), &spec.brace_after("| `label` |"));
    // The game clock (since 0.24.0).
    assert_eq!(
        stub.fields("oss.GameClock"),
        &spec.brace_after("**`oss.game_clock()`** returns")
    );
    assert_eq!(
        stub.fields("oss.ArenaTimer"),
        &spec.brace_after("**`oss.arena_timers()`** returns a list of")
    );
    assert_eq!(
        stub.fields("oss.GoalEvent"),
        &spec.brace_after("- `on_goal(ev)`")
    );
    assert_eq!(
        stub.fields("oss.FlagVictoryEvent"),
        &spec.brace_after("- `on_flag_victory(ev)`")
    );
    assert_eq!(
        stub.fields("oss.Player"),
        &spec.brace_after("The players in it are")
    );
    assert_eq!(stub.fields("oss.ChatEvent"), &spec.brace_after("`ev` is"));

    // HUD slots (since 0.18.0): what `oss.hud_take`, `oss.hud_panel` and
    // `ui.slot` take and give, and `on_hud_slot`'s event.
    assert_eq!(
        stub.fields("oss.HudTake"),
        &firsts("asks for a slot in the table. `how` is a")
    );
    assert_eq!(
        stub.fields("oss.HudPanel"),
        &firsts("goes when the pack stops. `spec` is a table:")
    );
    let mut size = stub.fields("oss.HudSize").clone();
    size.insert("row".into());
    let column: BTreeSet<String> = spec
        .table_after("| Slot | Bit | What the client draws there |")
        .iter()
        .flat_map(|r| cell_names(&r[5]))
        .collect();
    assert_eq!(size, column, "the slot table's Size column");
    let mut slot = spec.brace_after("**`ui.slot(name)`**, on the HUD context, returns");
    slot.insert("frame".into());
    assert_eq!(stub.fields("oss.HudSlot"), &slot, "and a panel's frame");
    assert_eq!(stub.values("oss.HudBy"), &firsts("| `by` | The slot is |"));
    assert_eq!(
        stub.fields("oss.HudSlotEvent"),
        &spec.brace_after("`{ kind = \"lost\", why }`")
    );
    assert_eq!(
        stub.values("oss.HudWhy"),
        &firsts("| `why` | The slot went to |")
    );

    // Input events: the fields of every shape, API 2's widget events among
    // them.
    let start = spec.find("`on_ui_event(ev)` receives:");
    let end = spec.find("A pack asks for a key");
    let widget_events = spec.table_after("| Event | When |");
    let ui_event: BTreeSet<String> = spec.lines[start..end]
        .iter()
        .flat_map(|l| spans(l))
        .chain(widget_events.iter().flat_map(|r| spans(&r[0])))
        .filter(|s| s.starts_with('{'))
        .flat_map(|s| brace_fields(&s))
        .collect();
    assert_eq!(stub.fields("oss.UiEvent"), &ui_event);
    assert_eq!(
        stub.fields("oss.ListRow"),
        &spec.brace_after("`items` is a list of rows")
    );

    // The drawing context's fields: `ui.width` and the like, but not the
    // functions.
    let draw_fields: BTreeSet<String> = spec
        .lines
        .iter()
        .flat_map(|l| spans(l))
        .filter_map(|s| s.strip_prefix("ui.").map(str::to_string))
        .filter(|f| f.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
        .filter(|f| !stub.functions.contains_key(&format!("Draw.{f}")))
        .collect();
    assert_eq!(stub.fields("oss.Draw"), &draw_fields);

    // Drawing options: one class per function, `oss.<Function>Options`,
    // `text_width` as `oss.TextWidthOptions`.
    let class_of = |f: &str| {
        let camel: String = f
            .split('_')
            .map(|w| w[..1].to_uppercase() + &w[1..])
            .collect();
        format!("oss.{camel}Options")
    };
    let mut options: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for row in spec.table_after("| Function | Option | Values |") {
        let f = cell_names(&row[0]).remove(0);
        options
            .entry(class_of(&f))
            .or_default()
            .extend(cell_names(&row[1]));
    }
    // API 2's options: each on the functions it names, or on every drawing
    // function for `all`.
    for row in spec.table_after("| Option | On | Values |") {
        let option = cell_names(&row[0]).remove(0);
        // "all", or "all, in ..." for an option some contexts refuse
        // (`follow`: world and under only).
        let on = if row[1].trim() == "all" || row[1].trim().starts_with("all,") {
            ["panel", "text", "button", "image", "rect", "line"]
                .map(String::from)
                .to_vec()
        } else {
            cell_names(&row[1])
        };
        for f in on {
            options
                .entry(class_of(&f))
                .or_default()
                .insert(option.clone());
        }
    }
    // Widgets: the controls table's options (the names in it that are not
    // the call's own arguments or values), and the widget style options.
    let at = spec.find("### Widget style");
    let style_text = spec.lines[at..].join(" ");
    let style_text = &style_text[..style_text
        .find("Every other option")
        .expect("the widget style paragraph ends with what is ignored")];
    let widget_style = cell_names(style_text);
    let draw_calls = spec.calls(&["Draw"]);
    for row in spec.table_after("| Call | Options |") {
        let f = cell_names(&row[0]).remove(0);
        let args = &draw_calls[&format!("Draw.{f}")];
        let set = options.entry(class_of(&f)).or_default();
        set.extend(
            cell_names(&row[1])
                .into_iter()
                .filter(|n| !args.contains(n) && !["true", "false", "nil"].contains(&n.as_str())),
        );
        set.extend(widget_style.iter().cloned());
    }
    // Item rows (0.20.0): the options of `ui.item_row`, in the table under
    // its heading.
    let set = options.entry(class_of("item_row")).or_default();
    for row in spec.table_after("### Item rows") {
        set.extend(cell_names(&row[0]));
    }
    // Sound and music (API 2): the options of `oss.sound` and `oss.music`.
    for (heading, class) in [
        ("### Sound options", "oss.SoundOptions"),
        ("### Music", "oss.MusicOptions"),
    ] {
        let set = options.entry(class.to_string()).or_default();
        for row in spec.table_after(heading) {
            set.extend(cell_names(&row[0]));
        }
    }
    let stub_options: BTreeMap<String, BTreeSet<String>> = stub
        .classes
        .iter()
        .filter(|(c, _)| c.ends_with("Options"))
        .map(|(c, f)| (c.clone(), f.clone()))
        .collect();
    assert_eq!(stub_options, options);
    // and every drawing function that takes options names its class
    for (name, args) in &stub.functions {
        if let Some(f) = name.strip_prefix("Draw.")
            && args.last().is_some_and(|a| a == "opts?")
        {
            let class = class_of(f);
            assert!(options.contains_key(&class), "{name} has no {class}");
        }
    }

    assert_eq!(stub.values("oss.Color"), &firsts("### Colours"));
    assert_eq!(stub.values("oss.ChatKind"), &firsts("**Chat.**"));
    let keys: BTreeSet<String> = spec
        .table_after("| Keys | Names |")
        .iter()
        .flat_map(|r| key_names(&r[1]))
        .collect();
    assert_eq!(keys.len(), 12 + 6 + 4 + 26 + 10 + 15 + 8, "key names");
    assert_eq!(stub.values("oss.Key"), &keys);
}

/// The fields of the client stub's classes that may be `nil`, each with
/// what the client API page says that makes it so: every such field, and no
/// other, is `?` in the stub (or has a type that admits `nil`). The classes
/// listed are the ones the page defines field by field; the classes of
/// [`ALL_OPTIONAL`] are optional as a whole, `oss.UiEvent`, `oss.HudSize` and
/// the options classes are checked from the page's own shapes, and every
/// other class is in [`NOT_HELD`].
const OPTIONAL_FIELDS: &[(&str, &[&str], &str)] = &[
    // Taken literally this covers every field of `oss.me()`; the stub
    // reads `pid` to `y` as always known once `oss.me()` is not `nil`, and
    // the rest as what a spectator lacks.
    (
        "oss.Me",
        &["vx", "vy", "rotation", "energy", "bounty", "alive"],
        "A field is `nil` when the client does not know it (a spectator has no `vx` or `energy`, for example)",
    ),
    (
        "oss.Me",
        &["flags"],
        "In an API 1 pack none of it exists: the functions are `nil`, the hooks are never called, and the added fields are absent",
    ),
    (
        "oss.VisiblePlayer",
        &["ship"],
        "`nil` for a radar dot, since the radar does not show the ship type",
    ),
    (
        "oss.VisiblePlayer",
        &["on_screen"],
        "In an API 1 pack none of it exists: the functions are `nil`, the hooks are never called, and the added fields are absent",
    ),
    (
        "oss.VisiblePlayer",
        &["rotation"],
        "Only when `on_screen`: a radar dot has no facing",
    ),
    (
        "oss.VisiblePlayer",
        &["label"],
        "Only when `on_screen` and the client draws a label",
    ),
    ("oss.Box", &[], "`label` | `{ x, y, w, h }`"),
    (
        "oss.Draw",
        &[],
        "`ui.width` and `ui.height` are the HUD's size",
    ),
    (
        "oss.ListedPlayer",
        &["kills", "deaths", "points"],
        "`kills`, `deaths` and `points` each only when that view draws it, else `nil`",
    ),
    (
        "oss.Flag",
        &["freq"],
        "`freq` being the owner's frequency or `nil` for a neutral flag",
    ),
    ("oss.Ball", &["carrier"], "A free ball has `carrier` `nil`"),
    (
        "oss.Scores",
        &["timer"],
        "the arena timer's remaining seconds when the client shows a timer, else `nil`",
    ),
    (
        "oss.GameClock",
        &[],
        "| `running` | Whether the clock is moving. |",
    ),
    (
        "oss.ArenaTimer",
        &["freq"],
        "The team it is for, or `nil` for everyone",
    ),
    (
        "oss.Player",
        &[],
        "The players in it are `{ pid, name, ship, freq }`",
    ),
    (
        "oss.Command",
        &[],
        "`category` | A label to group it by, or `\"\"`",
    ),
    ("oss.KillEvent", &[], "**Kill.**"),
    (
        "oss.GoalEvent",
        &["pid"],
        "the scorer's `pid` when the announcement names one, else `nil`",
    ),
    (
        "oss.FlagVictoryEvent",
        &[],
        "`{ freq, points }`, as announced",
    ),
    (
        "oss.ChatEvent",
        &["from"],
        "`from` is the sender, or `nil` for an `\"arena\"` message",
    ),
    ("oss.HudTake", &["draw"], "`draw` | `\"classic\"` (default)"),
    (
        "oss.HudTake",
        &["place"],
        "`place` | Optional: a look anchor",
    ),
    (
        "oss.HudTake",
        &["size"],
        "`size` | Optional: a table of the slot's size fields",
    ),
    (
        "oss.HudTake",
        &["row"],
        "`row` | Optional, `items` and `weapons` only",
    ),
    (
        "oss.HudPlace",
        &["dx", "dy"],
        "`dx` and `dy` whole numbers from −1000 to 1000, each default 0",
    ),
    (
        "oss.HudPanel",
        &["min_w", "min_h", "max_w", "max_h"],
        "`min_w`, `min_h`, `max_w`, `max_h` | Optional",
    ),
    ("oss.HudPanel", &["frame"], "`frame` | `\"none\"` (default)"),
    (
        "oss.HudSlot",
        &["frame"],
        "A panel's table also has `frame`",
    ),
    (
        "oss.HudSlotEvent",
        &["why"],
        "`ev` is `{ kind = \"got\" }` or `{ kind = \"lost\", why }`",
    ),
    (
        "oss.ListRow",
        &["color", "icon"],
        "`text` is required. `color` is a [colour](#more-options), default `\"white\"`. `icon` is a pack path of an image, drawn at the row's start, or `nil`",
    ),
    // What the drawing and input functions take.
    (
        "oss.BurstSpec",
        &[],
        "| `x`, `y` | Where, in the layer's units ([HUD units](#units) or world pixels). Required. | |",
    ),
    (
        "oss.BurstSpec",
        &[
            "layer", "image", "count", "speed", "angle", "life", "scale", "alpha", "color",
            "blend", "drag", "gravity",
        ],
        "| Member | Values | Default |",
    ),
    (
        "oss.ActionSpec",
        &["group"],
        "`label`, 1 to 40 characters, required, the name the key map shows; `group`, 1 to 24 characters, optional",
    ),
    (
        "oss.ActionSpec",
        &["key"],
        "and `key`, optional, a key name from the [key table](#input)",
    ),
    (
        "oss.Pulse",
        &["alpha", "scale"],
        "`rate` is 0.05 to 20 cycles a second and is required, with `alpha` or `scale` or both",
    ),
];

/// The client stub's classes whose fields are all optional, each with what
/// the client API page says that makes it so (the options classes are
/// checked the same way below, without a quote each).
const ALL_OPTIONAL: &[(&str, &str)] = &[
    (
        "oss.Style",
        "In API 2, these options are added to the [drawing](#drawing) functions. All are optional.",
    ),
    (
        "oss.Transform",
        "In API 2, these options are added to the [drawing](#drawing) functions. All are optional.",
    ),
    (
        "oss.Motion",
        "A table of some of `x`, `y`, `alpha`, `scale` and `rotate`",
    ),
];

/// The client stub's classes whose fields are not checked for what may be
/// `nil`: only `oss`, the API table itself, which has none.
const NOT_HELD: &[&str] = &["oss"];

/// The client stub's function returns that may be `nil`, by position among
/// the function's `---@return`s (0 the first), each with what the client API
/// page says that makes it so: every such return, and no other, has a `?`
/// (or `|nil`) type.
const NULLABLE_RETURNS: &[(&str, &[usize], &str)] = &[
    (
        "oss.me",
        &[0],
        "`oss.me()` returns the player's own state, or `nil`",
    ),
    (
        "oss.game_clock",
        &[0],
        "**`oss.game_clock()`** returns `{ seconds, up, running }` for the clock of the latest `HUD_STATE`, or `nil`",
    ),
    (
        "oss.arena_name",
        &[0],
        "`oss.arena_name()` returns the arena name, or `nil` outside an arena",
    ),
    (
        "oss.selected",
        &[0],
        "`oss.selected()` returns the selected player's `pid`, or `nil`",
    ),
    (
        "oss.action_key",
        &[0],
        "or `nil` when it is unbound, removed or never declared",
    ),
    (
        "oss.read",
        &[0],
        "a file the pack does not contain, it returns `nil`",
    ),
    (
        "oss.variant_path",
        &[0],
        "when the pack has that file; otherwise `nil`",
    ),
    ("oss.settings", &[0], "`nil` means the client holds none"),
    (
        "oss.is_wall",
        &[0],
        "It returns `nil` before the client has the arena's map",
    ),
    (
        "oss.load",
        &[0],
        "`oss.load(key)` returns what was saved, with its type, or `nil`",
    ),
    (
        "oss.configure",
        &[1],
        "| `oss.configure(changes)` | `true` if the change was sent, or `false` and a reason. |",
    ),
    (
        "oss.hud_take",
        &[1],
        "`true` if the pack [has the HUD slot](#reading-and-taking-a-slot) now, or `false` and a reason",
    ),
    (
        "oss.hud_panel",
        &[1],
        "`true` if the pack's [panel](#pack-panels) was added or changed, or `false` and a reason",
    ),
    (
        "Draw.ref",
        &[2],
        "For `\"energy_below\"` it returns a third value, `half_width`",
    ),
    (
        "Draw.image_size",
        &[0, 1],
        "returns the width and height of one of the pack's images in pixels, or `nil` for a path that is not one",
    ),
    ("Draw.slot", &[0], "and `nil` for any other name"),
    (
        "Draw.item_row",
        &[0, 1, 2, 3],
        "returns the row's rect, `x, y, w, h` in [HUD units](#units), or `nil` when no row is drawn",
    ),
    (
        "Draw.window",
        &[0, 1, 2, 3],
        "The content box `x, y, w, h`, or `nil` while collapsed",
    ),
];

#[test]
fn the_client_stub_marks_what_may_be_nil() {
    let spec = Spec::load("lua-client-api");
    let stub = Stub::load("client");

    // Fields, class by class.
    let mut want: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
    for (class, fields, says) in OPTIONAL_FIELDS {
        assert!(spec.says(says), "the page no longer says {says:?}");
        let known = stub.fields(class);
        for f in *fields {
            assert!(known.contains(*f), "{class} has no field {f}");
        }
        want.entry(class)
            .or_default()
            .extend(fields.iter().map(|f| f.to_string()));
    }
    for (class, fields) in &want {
        assert_eq!(
            stub.optional(class),
            fields,
            "the fields of {class} that may be nil"
        );
    }

    // `oss.UiEvent`: a field the page leaves out of some event's shape may
    // be absent; `kind` is in all of them.
    let start = spec.find("`on_ui_event(ev)` receives:");
    let end = spec.find("A pack asks for a key");
    let shapes: Vec<BTreeSet<String>> = spec.lines[start..end]
        .iter()
        .flat_map(|l| spans(l))
        .chain(
            spec.table_after("| Event | When |")
                .iter()
                .flat_map(|r| spans(&r[0])),
        )
        .filter(|s| s.starts_with('{'))
        .map(|s| brace_fields(&s))
        .collect();
    let every = shapes.iter().skip(1).fold(shapes[0].clone(), |a, b| &a & b);
    let some = shapes.iter().fold(BTreeSet::new(), |a, b| &a | b);
    assert_eq!(every, set(["kind"]));
    assert_eq!(stub.optional("oss.UiEvent"), &(&some - &every));

    // `oss.HudSize`: each slot has only the size fields of its row in the
    // slot table, so no field is in every one.
    let sizes: Vec<BTreeSet<String>> = spec
        .table_after("| Slot | Bit | What the client draws there |")
        .iter()
        .map(|r| cell_names(&r[5]).into_iter().collect::<BTreeSet<_>>())
        .filter(|s| !s.is_empty())
        .collect();
    let every = sizes.iter().skip(1).fold(sizes[0].clone(), |a, b| &a & b);
    assert!(every.is_empty(), "a size field every slot has: {every:?}");
    assert_eq!(
        stub.optional("oss.HudSize"),
        stub.fields("oss.HudSize"),
        "every size field of oss.HudSize may be nil"
    );

    // Classes the page makes optional as a whole.
    for (class, says) in ALL_OPTIONAL {
        assert!(spec.says(says), "{class}: the page no longer says {says:?}");
        assert_eq!(
            stub.optional(class),
            stub.fields(class),
            "{class}: every field may be left out"
        );
    }

    // Every class is held, one way or another, or named as not held.
    let held: BTreeSet<String> = want
        .keys()
        .map(|c| c.to_string())
        .chain(ALL_OPTIONAL.iter().map(|(c, _)| c.to_string()))
        .chain(["oss.UiEvent".to_string(), "oss.HudSize".to_string()])
        .chain(
            stub.classes
                .keys()
                .filter(|c| c.ends_with("Options"))
                .cloned(),
        )
        .collect();
    let all: BTreeSet<String> = stub.classes.keys().cloned().collect();
    assert_eq!(
        &all - &held,
        set(NOT_HELD.iter().copied()),
        "a class neither checked for what may be nil nor named in NOT_HELD"
    );

    // Options are all optional.
    for (class, fields) in stub.classes.iter().filter(|(c, _)| c.ends_with("Options")) {
        assert_eq!(
            stub.optional(class),
            fields,
            "{class}: every option may be left out"
        );
    }

    // Returns, every position.
    let mut listed: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for (name, at, says) in NULLABLE_RETURNS {
        assert!(spec.says(says), "{name}: the page no longer says {says:?}");
        let returns = stub
            .returns
            .get(*name)
            .unwrap_or_else(|| panic!("the stub defines no {name}"));
        for &i in *at {
            assert!(i < returns.len(), "{name} has no return {i}");
        }
        listed
            .entry(name.to_string())
            .or_default()
            .extend(at.iter().copied());
    }
    let nullable_returns: BTreeMap<String, BTreeSet<usize>> = stub
        .returns
        .iter()
        .map(|(n, r)| {
            let at: BTreeSet<usize> = (0..r.len()).filter(|&i| nullable(&r[i])).collect();
            (n.clone(), at)
        })
        .filter(|(_, at)| !at.is_empty())
        .collect();
    assert_eq!(
        nullable_returns, listed,
        "the returns that may be nil, by function and position"
    );
}

#[test]
fn the_server_stub_matches_the_spec() {
    let spec = Spec::load("lua-server-api");
    let stub = Stub::load("server");
    assert_eq!(stub.version, spec.version, "lua-server-api version");
    same_functions("lua-server-api", &["on", "server", "store"], &spec, &stub);

    // The globals table: `server` and `store` hold exactly these functions.
    for row in spec.table_after("| Global | Contents |") {
        let global = cell_names(&row[0]).remove(0);
        if let Some(table) = global.strip_suffix("(event, fn)") {
            assert_eq!(table, "on");
            continue;
        }
        let listed: BTreeSet<String> = cell_names(&row[1])
            .into_iter()
            .map(|f| format!("{global}.{f}"))
            .collect();
        let stubbed: BTreeSet<String> = stub
            .functions
            .keys()
            .filter(|f| f.starts_with(&format!("{global}.")))
            .cloned()
            .collect();
        assert_eq!(stubbed, listed, "the {global} table");
    }

    // Events, with their handlers' arguments.
    let events: BTreeMap<String, Vec<String>> = spec
        .table_after("| Event | Arguments | Kind |")
        .iter()
        .map(|r| {
            let args = r[1]
                .split(',')
                .map(|a| a.split('(').next().unwrap().trim().to_string())
                .filter(|a| !a.is_empty())
                .collect();
            (cell_names(&r[0]).remove(0), args)
        })
        .collect();
    assert_eq!(stub.events, events);

    assert_eq!(
        stub.fields("server.Player"),
        &spec.brace_after("A player is the table")
    );
    assert_eq!(
        stub.values("server.ChatKind"),
        &set(spec
            .table_after("`chat.message` runs for")
            .iter()
            .flat_map(|r| cell_names(&r[0])))
    );
}

/// The vendored pages are the versions the stubs say, so a refresh that
/// forgets the stubs is caught by the checks above rather than passing on
/// stale pages.
#[test]
fn the_vendored_pages_are_named_in_the_readme() {
    let readme = read("luals/README.md");
    for (page, stub) in [
        ("lua-sandbox", "sandbox"),
        ("lua-client-api", "client"),
        ("lua-server-api", "server"),
    ] {
        let v = Spec::load(page).version;
        assert!(
            readme.contains(&format!("`{page}` {v}")),
            "luals/README.md names {page} {v}"
        );
        assert_eq!(Stub::load(stub).version, v);
    }
}

/// `write` puts the stubs and settings in a folder, swaps the client API for
/// the server's and back, and keeps a `.luarc.json` the author already has.
#[test]
fn write_lays_out_the_stubs_and_switches_the_api() {
    use oss_pack::luals::{self, Kind};
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let text = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
    let written = luals::write(dir, Kind::Client).unwrap();
    assert_eq!(written.len(), 3);
    assert_eq!(text(".luals/sandbox.lua"), luals::SANDBOX);
    assert_eq!(text(".luals/client.lua"), luals::CLIENT);
    assert_eq!(text(".luarc.json"), luals::LUARC);
    assert!(luals::LUARC.contains("\"workspace.library\": [\".luals\"]"));

    std::fs::write(dir.join(".luarc.json"), "{}").unwrap();
    let written = luals::write(dir, Kind::Server).unwrap();
    assert_eq!(written.len(), 2, "an existing .luarc.json is kept");
    assert!(!dir.join(".luals/client.lua").exists());
    assert_eq!(text(".luals/server.lua"), luals::SERVER);
    assert_eq!(text(".luarc.json"), "{}");

    luals::write(dir, Kind::Client).unwrap();
    assert!(!dir.join(".luals/server.lua").exists());
    assert!(luals::write(&dir.join("missing"), Kind::Client).is_err());
}
