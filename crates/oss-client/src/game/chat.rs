//! What a typed chat line means, name completion, and the chat log on screen.
//!
//! Continuum's prefixes:
//!
//! | Typed            | Sent as                                                   |
//! |------------------|-----------------------------------------------------------|
//! | `text`           | public                                                    |
//! | `'text`, `//text`| your team                                                 |
//! | `"text`          | the team of the player selected in the stat box           |
//! | `/text`          | private to the player selected in the stat box            |
//! | `:name:text`     | private (remote private through the biller if `name` isn't in the arena; `:#squad:text` reaches a squad) |
//! | `::text`         | private reply to whoever last messaged you privately      |
//! | `#text`          | your own squad, wherever its members are in the zone      |
//! | `;text`, `;N;text` | chat channel 1 or N (`?chat=a,b` picks channels)        |
//! | `=N`             | change to team N                                          |
//! | `?command`, `*command` | public text the server treats as a command          |
//!
//! [`ChatLog`] is the box those lines are typed into and the log they land in. What
//! it does that Continuum does, with nullspace (MIT, `src/null/ChatController.cpp`)
//! as the reference for the real client:
//!
//! * the sender's name sits right-aligned in a column `?namelen` wide (1-24,
//!   default 10) and is truncated to it;
//! * long lines wrap on spaces, at most 16 lines each ([`wrap`]);
//! * the log shows `view_h / 100 + 1` lines, or the whole buffer while the menu is
//!   open (nullspace `Game.cpp`: `chat.display_full = menu_open`);
//! * typing `:` on a line that already starts with `:` fills in the name of a
//!   player who messaged you privately, and cycles back through the last five;
//! * Ctrl+Backspace clears the line, and a line is 250 characters at most.
//!
//! Scrollback (Page Up/Down with the menu open) and recall of lines you typed
//! earlier (Up/Down while typing) are **ours**: Continuum's log stops at what fits
//! on screen and it has no recall, so there is no behaviour to match. They are kept
//! out of the way of anything Continuum binds.
//!
//! # Tabs and links (ours)
//!
//! [`Tab`]s filter the log: All (Continuum's log, and the default), Public, Team,
//! Private and Channel. Lines from the zone and the client itself (arena
//! messages, warnings, replies to commands) show in every tab. They are switched
//! with `[` and `]` while the menu is open, which is also when the tab strip is
//! drawn; a tab other than All keeps its strip on screen. Typing works the same in
//! every tab: a line with a classic prefix goes where the prefix says, and a line
//! with none goes where the tab says (Team adds `'`, Private `::`, Channel `;`),
//! so a player never has to learn a second way to address anyone.
//!
//! # Zone commands (ours)
//!
//! When the zone sends its command list ([command discovery]), Tab on a line
//! that starts with `?` or `*` completes the command name from it, cycling
//! on repeats, and one line above the chat line, in blue, shows the matching
//! command's arguments and summary as you type ([`command_hint`]). Nothing
//! else changes: a line is still sent only by Enter, and a zone without the
//! list behaves as before.
//!
//! [command discovery]: https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/commands.md
//!
//! `https://` addresses in the log can be clicked ([`links`]). A click never
//! opens anything by itself: it asks first, showing the whole address, and only
//! a Y (or Enter) opens it ([`open_link`]). Nothing else in a chat line, and no
//! other scheme, is ever handed to the system.

use oss_session::chat_type;
use oss_session::commands::CommandEntry;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatPlayer {
    pub pid: i16,
    pub name: String,
    pub freq: i16,
}

/// What the line refers to.
#[derive(Debug, Clone, Default)]
pub struct ChatContext<'a> {
    pub players: &'a [ChatPlayer],
    /// The stat box selection.
    pub selected: Option<i16>,
    /// Name of the last player who messaged you privately.
    pub last_private: Option<&'a str>,
    /// Your own squad, empty when you are in none.
    pub squad: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Chat {
        kind: u8,
        target: i16,
        text: String,
        /// Shown in your own chat log, which servers don't echo (None for commands).
        echo: Option<String>,
    },
    SetFreq(i16),
    /// The line can't be sent; tell the player why.
    Problem(String),
}

fn find<'a>(ctx: &ChatContext<'a>, name: &str) -> Option<&'a ChatPlayer> {
    ctx.players
        .iter()
        .find(|p| p.name.eq_ignore_ascii_case(name))
}

/// Interprets a typed line (already trimmed, not empty).
pub fn parse(line: &str, ctx: &ChatContext) -> Line {
    let chat = |kind: u8, target: i16, text: &str| Line::Chat {
        kind,
        target,
        text: text.to_string(),
        echo: Some(text.to_string()),
    };
    if let Some(freq) = line
        .strip_prefix('=')
        .and_then(|f| f.trim().parse::<i16>().ok())
    {
        return Line::SetFreq(freq);
    }
    if let Some(t) = line.strip_prefix("//").or_else(|| line.strip_prefix('\'')) {
        return chat(chat_type::FREQ, 0, t);
    }
    if let Some(t) = line.strip_prefix('"') {
        return match ctx.selected {
            Some(pid) => chat(chat_type::ENEMY_FREQ, pid, t),
            None => Line::Problem("Select a player in the stat box first (Page Up/Down).".into()),
        };
    }
    if let Some(t) = line.strip_prefix('/') {
        return match ctx.selected {
            Some(pid) => chat(chat_type::PRIVATE, pid, t),
            None => Line::Problem("Select a player in the stat box first (Page Up/Down).".into()),
        };
    }
    if let Some(t) = line.strip_prefix("::") {
        return match ctx.last_private {
            Some(name) => private_to(name, t, ctx),
            None => Line::Problem("Nobody has messaged you privately yet.".into()),
        };
    }
    if let Some(rest) = line.strip_prefix(':')
        && let Some((name, t)) = rest.split_once(':')
        && !name.is_empty()
    {
        return private_to(name, t, ctx);
    }
    // Squad chat. Continuum turns `#text` into the squad message `:#squad:text`
    // for your own squad, which the zone hands to its biller to deliver. Before
    // this the line fell through to the public case below, so a player who meant
    // to whisper to their squad told the whole arena.
    if let Some(t) = line.strip_prefix('#') {
        return if ctx.squad.is_empty() {
            Line::Problem("You are not in a squad, so # has nobody to send to.".into())
        } else {
            private_to(&format!("#{}", ctx.squad), t, ctx)
        };
    }
    if let Some(t) = line.strip_prefix(';') {
        // ASSS takes "text" (channel 1) or "N;text".
        return Line::Chat {
            kind: chat_type::CHANNEL,
            target: 0,
            text: t.to_string(),
            echo: Some(match t.split_once(';') {
                Some((n, msg)) if n.parse::<u8>().is_ok() => format!("{n}:{msg}"),
                _ => format!("1:{t}"),
            }),
        };
    }
    let command = line.starts_with('?') || line.starts_with('*');
    Line::Chat {
        kind: chat_type::PUBLIC,
        target: 0,
        text: line.to_string(),
        echo: (!command).then(|| line.to_string()),
    }
}

fn private_to(name: &str, text: &str, ctx: &ChatContext) -> Line {
    match find(ctx, name) {
        Some(p) => Line::Chat {
            kind: chat_type::PRIVATE,
            target: p.pid,
            text: text.to_string(),
            echo: Some(text.to_string()),
        },
        // Not here: the biller routes ":name:text" (and ":#squad:text").
        None => Line::Chat {
            kind: chat_type::REMOTE_PRIVATE,
            target: 0,
            text: format!(":{name}:{text}"),
            echo: Some(format!("(to {name}) {text}")),
        },
    }
}

/// Who sent a private message: the sender's name for an in-arena private, or the
/// `(name)>` prefix a remote private carries.
pub fn private_sender(kind: u8, name: Option<&str>, text: &str) -> Option<String> {
    match kind {
        chat_type::PRIVATE => name.map(str::to_string),
        chat_type::REMOTE_PRIVATE => text
            .strip_prefix('(')
            .and_then(|t| t.split_once(")>"))
            .map(|(n, _)| n.to_string()),
        _ => None,
    }
}

/// Who a player's line came from, for `?ignore`: the sender of public, macro,
/// team and private lines, the `(name)>` of a remote private, or the
/// `channel:name>` of a channel line. `None` for
/// lines no player sent (arena and server lines), which nothing hides.
pub fn player_sender(kind: u8, name: Option<&str>, text: &str) -> Option<String> {
    match kind {
        chat_type::PUBLIC
        | chat_type::PUBLIC_MACRO
        | chat_type::FREQ
        | chat_type::ENEMY_FREQ
        | chat_type::PRIVATE => name.map(str::to_string),
        chat_type::REMOTE_PRIVATE => private_sender(kind, name, text),
        // A channel line reads `channel:name> text`.
        chat_type::CHANNEL => text
            .split_once(':')
            .and_then(|(_, rest)| rest.split_once("> "))
            .map(|(n, _)| n.to_string())
            .filter(|n| !n.is_empty()),
        _ => None,
    }
}

/// The client's own filters on what other players say: `?ignore` hides a
/// player's lines, and Esc+I hides macro lines (never your own).
#[derive(Debug, Clone, Default)]
pub struct Filters {
    /// Lower-cased names, in the order they were ignored.
    ignored: Vec<String>,
}

impl Filters {
    /// `?ignore name`: ignores the player, or stops; returns whether they are
    /// ignored now.
    pub fn toggle(&mut self, name: &str) -> bool {
        let key = name.to_ascii_lowercase();
        if let Some(i) = self.ignored.iter().position(|n| *n == key) {
            self.ignored.remove(i);
            false
        } else {
            self.ignored.push(key);
            true
        }
    }

    /// Who is ignored, lower-cased, oldest first.
    pub fn ignored(&self) -> &[String] {
        &self.ignored
    }

    /// Whether a line is hidden: from an ignored player, or another player's
    /// macro while `ignore_macros` is on. `from_me` spares your own.
    pub fn hides(
        &self,
        kind: u8,
        name: Option<&str>,
        text: &str,
        from_me: bool,
        ignore_macros: bool,
    ) -> bool {
        if from_me {
            return false;
        }
        if ignore_macros && kind == chat_type::PUBLIC_MACRO {
            return true;
        }
        player_sender(kind, name, text)
            .is_some_and(|n| self.ignored.contains(&n.to_ascii_lowercase()))
    }
}

/// Tab completion of the player name in `:partial` (or `::`-less `:name:` lines):
/// the `cycle`-th match, alphabetically, as a complete `:name:` prefix. `None` when
/// the line isn't a name being typed or nothing matches.
pub fn complete(line: &str, names: &[&str], cycle: usize) -> Option<String> {
    let partial = line.strip_prefix(':')?;
    if partial.contains(':') || partial.is_empty() && line.starts_with("::") {
        return None;
    }
    let lower = partial.to_ascii_lowercase();
    let mut matches: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.to_ascii_lowercase().starts_with(&lower))
        .collect();
    matches.sort_by_key(|n| n.to_ascii_lowercase());
    matches.dedup();
    let pick = matches.get(cycle % matches.len().max(1))?;
    Some(format!(":{pick}:"))
}

/// Tab completion of the command name in `?partial` or `*partial`: the
/// `cycle`-th match, alphabetically, after the same `?` or `*`. `None` once
/// the name is followed by arguments, or when nothing matches.
pub fn complete_command(line: &str, names: &[&str], cycle: usize) -> Option<String> {
    let lead = line.chars().next().filter(|c| matches!(c, '?' | '*'))?;
    let partial = &line[1..];
    if partial.contains([' ', '=']) {
        return None;
    }
    let lower = partial.to_ascii_lowercase();
    let mut matches: Vec<&str> = names
        .iter()
        .copied()
        .filter(|n| n.starts_with(&lower))
        .collect();
    matches.sort_unstable();
    matches.dedup();
    let pick = matches.get(cycle % matches.len().max(1))?;
    Some(format!("{lead}{pick}"))
}

/// The line shown above a chat line that starts a zone command: the
/// command's name, arguments and summary, for the command named so far, or
/// for the first that starts with what has been typed (saying how many more
/// Tab reaches). A bare `?` says how many commands there are. `None` for any
/// other line, and when no command matches.
pub fn command_hint(line: &str, commands: &[CommandEntry]) -> Option<String> {
    let lead = line.chars().next().filter(|c| matches!(c, '?' | '*'))?;
    let rest = &line[1..];
    let typed = rest.split([' ', '=']).next().unwrap_or("");
    if commands.is_empty() {
        return None;
    }
    if typed.is_empty() {
        return (!rest.starts_with(' ')).then(|| {
            format!(
                "{} zone commands: type a name, Tab completes it",
                commands.len()
            )
        });
    }
    let lower = typed.to_ascii_lowercase();
    let describe = |c: &CommandEntry| {
        let mut s = format!("{lead}{}", c.name);
        if !c.args.is_empty() {
            s.push(' ');
            s.push_str(&c.args);
        }
        if !c.summary.is_empty() {
            s.push_str(" - ");
            s.push_str(&c.summary);
        }
        s
    };
    if let Some(c) = commands.iter().find(|c| c.name == lower) {
        return Some(describe(c));
    }
    if typed.len() < rest.len() {
        // Arguments follow a name the zone did not list.
        return None;
    }
    let mut matches = commands.iter().filter(|c| c.name.starts_with(&lower));
    let first = matches.next()?;
    let more = matches.count();
    let mut s = describe(first);
    if more > 0 {
        s.push_str(&format!(" (+{more} more, Tab)"));
    }
    Some(s)
}

/// Longest line the chat box takes. nullspace: Continuum's own box holds 256 but
/// sends only 250, so 250 is what a line can actually carry.
pub const MAX_CHAT: usize = 250;
/// Messages kept. Continuum keeps 64; we keep more so the scrollback is worth
/// having (the extra lines are only ever reachable by scrolling).
pub const MAX_MESSAGES: usize = 200;
/// Default width of the sender column (`?namelen`).
pub const DEFAULT_NAMELEN: usize = 10;
/// Most lines one message wraps to (nullspace `WrapChat`).
const MAX_WRAP: usize = 16;
/// Lines shown with the menu open, which is when Continuum shows the whole buffer.
const FULL_LINES: usize = 64;
/// Private senders remembered for `:` cycling (nullspace `PrivateHistory`).
const PRIVATE_HISTORY: usize = 5;
/// Longest address [`open_link`] will open.
pub const MAX_LINK: usize = 2048;

/// A filter on the chat log (ours). [`Tab::All`] is Continuum's log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    All,
    Public,
    Team,
    Private,
    Channel,
}

impl Tab {
    /// In the order the strip shows them.
    pub const ALL: [Tab; 5] = [Tab::All, Tab::Public, Tab::Team, Tab::Private, Tab::Channel];

    pub fn label(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Public => "Public",
            Tab::Team => "Team",
            Tab::Private => "Private",
            Tab::Channel => "Channel",
        }
    }

    fn index(self) -> usize {
        Tab::ALL.iter().position(|&t| t == self).unwrap_or(0)
    }

    /// The next tab to the right (`step` 1) or left (`step` -1), wrapping.
    pub fn step(self, step: isize) -> Tab {
        let n = Tab::ALL.len() as isize;
        Tab::ALL[(self.index() as isize + step).rem_euclid(n) as usize]
    }

    /// The tab a line of chat type `kind` belongs to; `None` for lines that show
    /// in every tab (the zone's own messages, warnings, and the client's lines).
    pub fn of(kind: Option<u8>) -> Option<Tab> {
        match kind? {
            chat_type::PUBLIC | chat_type::PUBLIC_MACRO => Some(Tab::Public),
            chat_type::FREQ | chat_type::ENEMY_FREQ => Some(Tab::Team),
            chat_type::PRIVATE | chat_type::REMOTE_PRIVATE => Some(Tab::Private),
            chat_type::CHANNEL => Some(Tab::Channel),
            _ => None,
        }
    }

    /// The prefix a line with none of its own is sent with in this tab.
    fn prefix(self) -> &'static str {
        match self {
            Tab::All | Tab::Public => "",
            Tab::Team => "'",
            Tab::Private => "::",
            Tab::Channel => ";",
        }
    }
}

/// Whether a typed line starts with one of Continuum's prefixes (or is a
/// command), and so is sent as typed in every tab.
fn has_prefix(line: &str) -> bool {
    matches!(
        line.chars().next(),
        Some('\'' | '"' | '/' | ':' | ';' | '#' | '=' | '?' | '*')
    )
}

/// The `https://` addresses in `text`, as character ranges `start..end`. An
/// address runs to the next space, less any closing punctuation it ends with
/// (`.`, `,`, `)` and the like), and needs something after `https://`. Only
/// `https` is a link: nothing else is ever offered for opening.
pub fn links(text: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = text.chars().collect();
    let scheme: Vec<char> = "https://".chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + scheme.len() <= chars.len() {
        let at_start = chars[i..i + scheme.len()]
            .iter()
            .zip(&scheme)
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        let word_start = i == 0 || !chars[i - 1].is_alphanumeric();
        if !(at_start && word_start) {
            i += 1;
            continue;
        }
        let mut end = i + scheme.len();
        while end < chars.len() && !chars[end].is_whitespace() && !chars[end].is_control() {
            end += 1;
        }
        while end > i + scheme.len()
            && matches!(
                chars[end - 1],
                '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '>' | '\'' | '"'
            )
        {
            end -= 1;
        }
        if end > i + scheme.len() {
            out.push((i, end));
        }
        i = end.max(i + 1);
    }
    out
}

/// Where each of `rows` (the result of [`wrap`] on `text`) starts in `text`, in
/// characters. Wrapping only ever drops spaces, so each row is found by skipping
/// spaces from where the previous one ended.
fn row_starts(text: &[char], rows: &[String]) -> Vec<usize> {
    let mut at = 0;
    rows.iter()
        .map(|row| {
            let row: Vec<char> = row.chars().collect();
            while at < text.len()
                && text[at] == ' '
                && text.get(at..at + row.len()) != Some(&row[..])
            {
                at += 1;
            }
            let start = at;
            at += row.len();
            start
        })
        .collect()
}

/// Whether a line of text from outside (a pack's key, a zone's error) must
/// not show `c` as it is. Such a character could break the line, garble it
/// on the terminal or in the log, or hide what it says:
///
/// - a control character (`\n` and escape among them);
/// - a line or paragraph separator (U+2028, U+2029);
/// - a character that changes the text's direction: U+061C, U+200E/U+200F,
///   U+202A–U+202E, U+2066–U+2069;
/// - a character with no width of its own: the soft hyphen (U+00AD),
///   U+180E, U+200B–U+200D, U+2060–U+2064, U+FEFF;
/// - the deprecated formatting characters U+206A–U+206F, the interlinear
///   annotation characters U+FFF9–U+FFFB, and the tag characters
///   U+E0000–U+E007F.
///
/// Each caller decides what to do with one: replace it, or drop it.
pub fn unshowable(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{ad}'
                | '\u{61c}'
                | '\u{180e}'
                | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}'
                | '\u{e0000}'..='\u{e007f}'
        )
}

/// Whether `url` may be handed to the system: an `https://` address with
/// something after the scheme, no spaces or control characters, and at most
/// [`MAX_LINK`] bytes.
pub fn safe_link(url: &str) -> bool {
    url.len() <= MAX_LINK
        && url.len() > "https://".len()
        && url
            .get(..8)
            .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// What a key does to the question a clicked link asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkAnswer {
    /// Y or Enter: open it.
    Open,
    /// N or Esc: put the question away.
    Cancel,
    /// Anything else: keep asking.
    Wait,
}

/// The answer a key gives: `ch` is the character it types, if any, `enter` and
/// `escape` say whether it is one of those keys, and `repeat` that the OS sent
/// it because a key is being held. Only a deliberate Y or Enter opens a link: a
/// held key answers nothing, so a `y` held down from before the question came up
/// cannot open it.
pub fn link_answer(ch: Option<char>, enter: bool, escape: bool, repeat: bool) -> LinkAnswer {
    if repeat {
        return LinkAnswer::Wait;
    }
    match ch {
        Some('y' | 'Y') => LinkAnswer::Open,
        Some('n' | 'N') => LinkAnswer::Cancel,
        _ if enter => LinkAnswer::Open,
        _ if escape => LinkAnswer::Cancel,
        _ => LinkAnswer::Wait,
    }
}

/// Opens `url` in the system's browser, after the player has said yes. Refuses
/// anything [`safe_link`] refuses. The address goes to the opener as one argument,
/// never through a shell.
pub fn open_link(url: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    if !safe_link(url) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not an https:// address",
        ));
    }
    let mut cmd = if cfg!(target_os = "macos") {
        let mut c = Command::new("open");
        c.arg(url);
        c
    } else if cfg!(windows) {
        // Not `cmd /c start`, which reads `&` and `^` in the address as its own.
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler").arg(url);
        c
    } else {
        let mut c = Command::new("xdg-open");
        c.arg(url);
        c
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

/// Chat colours by message type, as `(sender column, text)`; the font's colour rows
/// are the same eight in the same order as nullspace's `TextColor`, so these are
/// nullspace's `ChatController::Render` choices directly.
pub fn colors(kind: u8) -> (u32, u32) {
    use super::view::color::{BLUE, DARK_RED, FUCHSIA, GREEN, RED, WHITE, YELLOW};
    match kind {
        chat_type::PUBLIC | chat_type::PUBLIC_MACRO => (BLUE, BLUE),
        chat_type::FREQ => (YELLOW, YELLOW),
        // The only type drawn in two colours: a green name, then blue text.
        chat_type::ENEMY_FREQ => (GREEN, BLUE),
        chat_type::PRIVATE | chat_type::ARENA | chat_type::REMOTE_PRIVATE => (GREEN, GREEN),
        chat_type::WARNING | chat_type::SERVER_ERROR => (DARK_RED, DARK_RED),
        chat_type::CHANNEL => (RED, RED),
        // Type 79 is the fuchsia line some zones use; oss-proto has no name for it.
        79 => (FUCHSIA, FUCHSIA),
        _ => (WHITE, WHITE),
    }
}

/// Whether this type is drawn with a sender column. Arena messages, both red
/// warnings, channel lines and remote privates run the full width in Continuum
/// (a remote private carries its own `(name)>` inside the text).
fn has_sender(kind: u8) -> bool {
    matches!(
        kind,
        chat_type::PUBLIC
            | chat_type::PUBLIC_MACRO
            | chat_type::FREQ
            | chat_type::ENEMY_FREQ
            | chat_type::PRIVATE
    )
}

/// A line in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Who sent it, drawn in the sender column; `None` runs the full width.
    pub sender: Option<String>,
    /// The chat type it arrived as; `None` for the client's own lines.
    pub kind: Option<u8>,
    /// The sender's player id, when the zone said who it was: where chat
    /// banners look up whose banner goes before the name.
    pub pid: Option<i16>,
    pub text: String,
    pub color: u32,
    pub sender_color: u32,
}

impl Message {
    /// A line the client itself writes (no sender column).
    pub fn local(text: impl Into<String>, color: u32) -> Self {
        Self {
            sender: None,
            kind: None,
            pid: None,
            text: text.into(),
            color,
            sender_color: color,
        }
    }

    /// A line that arrived (or was echoed) as chat type `kind`.
    pub fn received(kind: u8, sender: Option<String>, text: impl Into<String>) -> Self {
        let (sender_color, color) = colors(kind);
        Self {
            sender: sender.filter(|_| has_sender(kind)),
            kind: Some(kind),
            pid: None,
            text: text.into(),
            color,
            sender_color,
        }
    }
}

impl Message {
    /// The line as from player `pid` (a negative id is the zone's, not a
    /// player's, and is dropped).
    pub fn by_player(mut self, pid: i16) -> Self {
        self.pid = (pid >= 0 && self.sender.is_some()).then_some(pid);
        self
    }
}

/// Columns the banner slot adds before the sender column while chat banners
/// show: 16 pixels, room for a 12-wide banner 2 pixels before the name.
pub const BANNER_SLOT: usize = 2;

/// One drawn row: the sender column (already padded, empty when there is none)
/// followed by the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub prefix: String,
    pub prefix_color: u32,
    /// The sender's player id, for the banner before the name.
    pub pid: Option<i16>,
    pub text: String,
    pub color: u32,
    /// The links in `text`, as character columns `start..end` and the whole
    /// address each belongs to (a wrapped address is the same one on every row
    /// it covers).
    pub links: Vec<(usize, usize, String)>,
}

/// Wraps `text` to `width` characters the way Continuum does (nullspace
/// `WrapChat`): break at the last space that fits, drop the spaces broken on, give
/// up after 16 lines. With `skip_spaces` false — the line being typed — it cuts at
/// the limit instead, so the cursor stays with the characters.
pub fn wrap(text: &str, width: usize, skip_spaces: bool) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if width == 0 {
        return vec![String::new()];
    }
    let mut start = 0;
    if skip_spaces {
        while start < chars.len() && chars[start] == ' ' {
            start += 1;
        }
    }
    let body = &chars[start..];
    let size = body.len();
    let take = |a: usize, b: usize| body[a..b].iter().collect::<String>();
    if size < width {
        return vec![take(0, size)];
    }
    let mut lines = Vec::new();
    let mut last_end = 0;
    for _ in 0..MAX_WRAP {
        let mut end = last_end + width;
        if end >= size {
            lines.push(take(last_end, size));
            break;
        }
        if skip_spaces {
            // Back up to a space: past the last one in a run, or onto the previous
            // space. Running off the front leaves the hard cut below.
            let mut e = end as isize;
            if body[end] == ' ' {
                while e >= 0 && body[e as usize] == ' ' {
                    e -= 1;
                }
                e += 1;
            } else {
                while e >= 0 && body[e as usize] != ' ' {
                    e -= 1;
                }
            }
            end = e.max(0) as usize;
        }
        if end <= last_end {
            // No space to break on: cut at the limit.
            end = last_end + width;
        }
        lines.push(take(last_end, end));
        last_end = end;
        if skip_spaces {
            while last_end < size && body[last_end] == ' ' {
                last_end += 1;
            }
        }
    }
    lines
}

/// The chat type the line being typed would be sent as (nullspace
/// `ChatController::GetInputType`): `'` and `//` team, `/` and `:name:` private,
/// `;` channel, `"` the selected player's team, anything else public.
pub fn input_kind(line: &str) -> u8 {
    let mut cs = line.chars();
    match cs.next() {
        None => chat_type::PUBLIC,
        Some('\'') => chat_type::FREQ,
        Some('/') if line.starts_with("//") => chat_type::FREQ,
        Some('/') => chat_type::PRIVATE,
        Some(':') if line[1..].contains(':') => chat_type::PRIVATE,
        Some(';') => chat_type::CHANNEL,
        Some('"') => chat_type::ENEMY_FREQ,
        _ => chat_type::PUBLIC,
    }
}

/// The colour the line being typed is drawn in. Continuum colours fewer of these
/// than it colours the log: only team, private and channel lines stand out
/// (nullspace `ChatController::Render`).
pub fn input_color(line: &str) -> u32 {
    use super::view::color::{GREEN, RED, WHITE, YELLOW};
    match input_kind(line) {
        chat_type::FREQ => YELLOW,
        chat_type::PRIVATE | chat_type::REMOTE_PRIVATE => GREEN,
        chat_type::CHANNEL => RED,
        _ => WHITE,
    }
}

/// The chat box and the log above it.
#[derive(Debug, Clone)]
pub struct ChatLog {
    entries: Vec<Message>,
    /// The line being typed. There is no "chat mode": characters always land here,
    /// as in SubSpace and Continuum, and the line is only drawn once it has
    /// something in it (nullspace `ChatController::Render`, `if (input[0] != 0)`).
    pub input: String,
    /// Rows scrolled back from the newest (ours; Continuum cannot scroll).
    scroll: usize,
    /// Names that messaged you privately, newest first.
    privates: Vec<String>,
    /// Width of the sender column (`?namelen`).
    pub namelen: usize,
    /// `?lines=x`: how many message rows to show, where a player has said. `None`
    /// takes it from the window height, which is what Continuum does by default.
    lines: Option<usize>,
    /// Tab completion in progress: the line as typed and how many Tabs so far.
    completing: Option<(String, usize)>,
    /// The tab shown (ours).
    tab: Tab,
    /// Tabs with lines the player has not had on screen, by [`Tab::ALL`] index.
    unread: [bool; 5],
}

impl Default for ChatLog {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            input: String::new(),
            scroll: 0,
            privates: Vec::new(),
            namelen: DEFAULT_NAMELEN,
            lines: None,
            completing: None,
            tab: Tab::All,
            unread: [false; 5],
        }
    }
}

impl ChatLog {
    pub fn push(&mut self, m: Message) {
        let shown = self.shows(&m);
        if let Some(t) = Tab::of(m.kind) {
            for tab in [t, Tab::All] {
                if tab != self.tab {
                    self.unread[tab.index()] = true;
                }
            }
        }
        self.entries.push(m);
        if self.entries.len() > MAX_MESSAGES {
            self.entries.remove(0);
        }
        // Keep the view where the reader put it while older lines age out.
        if self.scroll > 0 && shown {
            self.scroll += 1;
        }
    }

    /// Whether the current tab shows `m`.
    fn shows(&self, m: &Message) -> bool {
        self.tab == Tab::All || Tab::of(m.kind).is_none_or(|t| t == self.tab)
    }

    /// The tab shown.
    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Shows `tab`, at its newest line.
    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.scroll = 0;
        self.unread[tab.index()] = false;
    }

    /// Whether `tab` has lines that came in while another tab was shown.
    pub fn unread(&self, tab: Tab) -> bool {
        self.unread[tab.index()]
    }

    /// The line that `line`, typed in the current tab, is sent as: as typed when
    /// it has a classic prefix (or is a command), else with the tab's prefix in
    /// front. The All and Public tabs send it as typed.
    pub fn outgoing(&self, line: &str) -> String {
        if line.is_empty() || has_prefix(line) {
            line.to_string()
        } else {
            format!("{}{line}", self.tab.prefix())
        }
    }

    /// The colour the line being typed is drawn in, for where it will go.
    pub fn input_color(&self) -> u32 {
        input_color(&self.outgoing(&self.input))
    }

    /// Remembers a private sender for `::` and for `:` cycling.
    pub fn saw_private(&mut self, name: &str) {
        self.privates.retain(|n| !n.eq_ignore_ascii_case(name));
        self.privates.insert(0, name.to_string());
        self.privates.truncate(PRIVATE_HISTORY);
    }

    /// Whoever last messaged you privately (`::text`).
    pub fn last_private(&self) -> Option<&str> {
        self.privates.first().map(String::as_str)
    }

    /// `?namelen N`: sets the sender column width, as Continuum does (1-24).
    /// Returns the line to show in reply.
    pub fn set_namelen(&mut self, arg: &str) -> String {
        if let Ok(n) = arg.trim().parse::<usize>()
            && n > 0
        {
            self.namelen = n.min(24);
        }
        format!("Message Name Length: {}", self.namelen)
    }

    /// `?lines=x`: Continuum's own command, "Changes number of displayed
    /// message lines".
    ///
    /// Written like [`ChatLog::set_namelen`] because it is the same shape of
    /// command, and reported back the same way so a player who types it with no
    /// number is told what it is rather than nothing.
    pub fn set_lines(&mut self, arg: &str) -> String {
        if let Ok(n) = arg.trim().parse::<usize>()
            && n > 0
        {
            self.lines = Some(n.min(FULL_LINES));
        }
        match self.lines {
            Some(n) => format!("Message Lines: {n}"),
            None => "Message Lines: from the window height".to_string(),
        }
    }

    /// Rows the log shows: what `?lines` asked for, else Continuum's
    /// `view_h / 100 + 1`; or the whole buffer while the menu is open.
    pub fn visible_rows(&self, view_h: f32, menu_open: bool) -> usize {
        if menu_open {
            return FULL_LINES;
        }
        self.lines
            .unwrap_or_else(|| (view_h.max(0.0) as usize / 100) + 1)
    }

    /// The rows to draw, oldest first, for a log `width` characters wide.
    #[cfg(test)]
    pub fn lines(&self, width: usize, rows: usize) -> Vec<LogLine> {
        self.lines_with_banners(width, rows, false)
    }

    /// [`ChatLog::lines`], with a banner slot of [`BANNER_SLOT`] columns before
    /// every sender column when `banners` is set, so names still line up
    /// whether or not their player has a banner.
    pub fn lines_with_banners(&self, width: usize, rows: usize, banners: bool) -> Vec<LogLine> {
        let slot = if banners { BANNER_SLOT } else { 0 };
        let name_col = self.namelen + 2 + slot;
        let mut out: Vec<LogLine> = Vec::new();
        let wanted = rows + self.scroll;
        for m in self.entries.iter().rev().filter(|m| self.shows(m)) {
            if out.len() >= wanted {
                break;
            }
            let (prefix, text_width) = match &m.sender {
                Some(n) => {
                    let name: String = n.chars().take(self.namelen).collect();
                    (
                        format!("{:slot$}{name:>namelen$}> ", "", namelen = self.namelen),
                        width.saturating_sub(name_col).max(1),
                    )
                }
                None => (String::new(), width.max(1)),
            };
            let chars: Vec<char> = m.text.chars().collect();
            let found = links(&m.text);
            let rows = wrap(&m.text, text_width, true);
            let starts = row_starts(&chars, &rows);
            for (text, start) in rows.into_iter().zip(starts).rev() {
                let end = start + text.chars().count();
                // Each address that overlaps this row, in the row's own columns.
                let links = found
                    .iter()
                    .filter(|&&(a, b)| a < end && b > start)
                    .map(|&(a, b)| {
                        (
                            a.max(start) - start,
                            b.min(end) - start,
                            chars[a..b].iter().collect(),
                        )
                    })
                    .collect();
                out.push(LogLine {
                    prefix: prefix.clone(),
                    prefix_color: m.sender_color,
                    pid: m.pid,
                    text,
                    color: m.color,
                    links,
                });
            }
        }
        // `out` is newest-first; drop what is scrolled past and put it back in order.
        let scroll = self.scroll.min(out.len().saturating_sub(1));
        let end = (scroll + rows).min(out.len());
        let mut window: Vec<LogLine> = out[scroll..end].to_vec();
        window.reverse();
        window
    }

    /// Page Up/Down with the menu open (ours, not Continuum's).
    pub fn scroll_by(&mut self, rows: isize) {
        let shown = self.entries.iter().filter(|m| self.shows(m)).count();
        let max = shown.saturating_sub(1);
        self.scroll = (self.scroll as isize + rows).clamp(0, max as isize) as usize;
    }

    /// Rows the log is scrolled back from the newest.
    #[cfg(test)]
    pub fn scrolled(&self) -> usize {
        self.scroll
    }

    pub fn scroll_to_bottom(&mut self) {
        self.scroll = 0;
    }

    /// A typed character. `:` on a line that already starts with `:` fills in a
    /// recent private sender instead, as Continuum does.
    pub fn type_char(&mut self, c: char) {
        let line = &mut self.input;
        if c.is_control() || line.chars().count() >= MAX_CHAT {
            return;
        }
        if c == ':' && line.starts_with(':') {
            let current: String = line[1..].split(':').next().unwrap_or("").to_string();
            if let Some(name) = cycle_private(&self.privates, &current) {
                *line = format!(":{name}:");
                self.completing = None;
                return;
            }
        }
        line.push(c);
        self.completing = None;
    }

    /// Puts `text` in the line being typed, replacing it, unsent (a pack's
    /// `oss.chat_input`). Control characters are dropped and the line is cut
    /// to [`MAX_CHAT`] characters, as typing would.
    pub fn fill(&mut self, text: &str) {
        self.input = text
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_CHAT)
            .collect();
        self.completing = None;
    }

    /// Backspace; with Ctrl the whole line goes (nullspace).
    pub fn backspace(&mut self, ctrl: bool) {
        if ctrl {
            self.input.clear();
        } else {
            self.input.pop();
        }
        self.completing = None;
    }

    /// Enter: takes the line, as the current tab sends it ([`ChatLog::outgoing`]),
    /// and leaves the chat line empty again.
    pub fn submit(&mut self) -> String {
        self.completing = None;
        let line = std::mem::take(&mut self.input);
        self.outgoing(line.trim())
    }

    /// Tab: completes `:partial` to a player name, or `?partial` and
    /// `*partial` to one of the zone's `commands`, cycling on repeats.
    pub fn complete_name(&mut self, names: &[&str], commands: &[&str]) {
        let line = self.input.clone();
        let (base, n) = match self.completing.take() {
            Some((base, n)) => (base, n + 1),
            None => (line, 0),
        };
        let done = if base.starts_with(['?', '*']) {
            complete_command(&base, commands, n)
        } else {
            complete(&base, names, n)
        };
        if let Some(done) = done {
            self.input = done;
            self.completing = Some((base, n));
        }
    }
}

/// The private sender before `current` in the history, newest first and wrapping;
/// with no `current` (the line is just `:`) the newest one. nullspace
/// `PrivateHistory::GetPrevious`.
fn cycle_private(privates: &[String], current: &str) -> Option<String> {
    if privates.is_empty() {
        return None;
    }
    if current.is_empty() {
        return privates.first().cloned();
    }
    let at = privates
        .iter()
        .position(|n| n.eq_ignore_ascii_case(current))?;
    privates.get((at + 1) % privates.len()).cloned()
}

#[cfg(test)]
mod tests {
    /// #590: every range `unshowable` names is caught at both ends, and
    /// ordinary text, spaces and the symbols chat shows are not.
    #[test]
    fn unshowable_catches_each_range_and_nothing_ordinary() {
        let hidden = [
            '\n',
            '\t',
            '\u{0}',
            '\u{1b}',
            '\u{7f}',
            '\u{9f}',   // control
            '\u{ad}',   // soft hyphen
            '\u{61c}',  // Arabic letter mark
            '\u{180e}', // Mongolian vowel separator
            '\u{200b}',
            '\u{200c}',
            '\u{200d}',
            '\u{200e}',
            '\u{200f}',
            '\u{2028}',
            '\u{2029}', // line and paragraph separators
            '\u{202a}',
            '\u{202e}', // embeddings and overrides
            '\u{2060}',
            '\u{2064}', // word joiner .. invisible plus
            '\u{2066}',
            '\u{2067}',
            '\u{2068}',
            '\u{2069}', // isolates
            '\u{206a}',
            '\u{206f}', // deprecated formatting
            '\u{feff}', // zero-width no-break space
            '\u{fff9}',
            '\u{fffb}', // interlinear annotation
            '\u{e0000}',
            '\u{e0001}',
            '\u{e0020}',
            '\u{e007f}', // tags
        ];
        for c in hidden {
            assert!(super::unshowable(c), "U+{:04X} is unshowable", c as u32);
        }
        let shown = [
            'a',
            'Z',
            '0',
            ' ',
            '?',
            '.',
            '×',
            'é',
            'ß',
            'Ж',
            '中',
            '\u{a0}',   // no-break space: it has a width
            '\u{2027}', // hyphenation point, just below the separators
            '\u{202f}', // narrow no-break space, just past the overrides
            '\u{2070}', // superscript zero, just past the formatting block
            '\u{fff8}',
            '\u{fffc}', // either side of the annotation characters
            '\u{dffff}',
            '\u{e0080}', // either side of the tags
        ];
        for c in shown {
            assert!(!super::unshowable(c), "U+{:04X} is showable", c as u32);
        }
    }

    /// A pack's `oss.chat_input` replaces the line, unsent, without control
    /// characters and no longer than typing allows.
    #[test]
    fn a_pack_fills_the_line_without_sending_it() {
        let mut log = super::ChatLog::default();
        log.type_char('x');
        log.fill(":Pilot Seven:");
        assert_eq!(log.input, ":Pilot Seven:");
        log.fill("a\u{7}b");
        assert_eq!(log.input, "ab");
        log.fill(&"y".repeat(300));
        assert_eq!(log.input.chars().count(), super::MAX_CHAT);
    }

    use super::*;

    /// `?ignore` hides a player's public, macro, team and private lines, by
    /// name in any case, and a remote private by its `(name)>`; arena lines,
    /// which no player sent, never.
    #[test]
    fn ignoring_hides_that_player_only() {
        let mut f = Filters::default();
        assert!(f.toggle("Bob"));
        for kind in [
            chat_type::PUBLIC,
            chat_type::PUBLIC_MACRO,
            chat_type::FREQ,
            chat_type::ENEMY_FREQ,
            chat_type::PRIVATE,
        ] {
            assert!(f.hides(kind, Some("bob"), "hi", false, false), "{kind}");
            assert!(!f.hides(kind, Some("ann"), "hi", false, false), "{kind}");
        }
        assert!(f.hides(chat_type::REMOTE_PRIVATE, None, "(BOB)>hi", false, false));
        assert!(f.hides(chat_type::CHANNEL, None, "1:Bob> hi", false, false));
        assert!(!f.hides(chat_type::CHANNEL, None, "1:Ann> hi", false, false));
        assert!(!f.hides(chat_type::CHANNEL, None, "1:chan", false, false));
        assert!(!f.hides(chat_type::ARENA, Some("bob"), "bob did it", false, false));
        assert_eq!(f.ignored(), ["bob"]);
        assert!(!f.toggle("BOB"), "a second ?ignore shows them again");
        assert!(!f.hides(chat_type::PUBLIC, Some("bob"), "hi", false, false));
    }

    /// Esc+I hides other players' macros but never your own, and no other
    /// kind of line.
    #[test]
    fn ignoring_macros_spares_your_own() {
        let f = Filters::default();
        assert!(f.hides(chat_type::PUBLIC_MACRO, Some("ann"), "go", false, true));
        assert!(!f.hides(chat_type::PUBLIC_MACRO, Some("me"), "go", true, true));
        assert!(!f.hides(chat_type::PUBLIC, Some("ann"), "go", false, true));
        assert!(!f.hides(chat_type::PUBLIC_MACRO, Some("ann"), "go", false, false));
    }

    fn players() -> Vec<ChatPlayer> {
        [(1, "Alpha", 0), (2, "alfred", 1), (3, "Bravo", 1)]
            .into_iter()
            .map(|(pid, name, freq)| ChatPlayer {
                pid,
                name: name.into(),
                freq,
            })
            .collect()
    }

    fn sent(line: &str, ctx: &ChatContext) -> (u8, i16, String) {
        match parse(line, ctx) {
            Line::Chat {
                kind, target, text, ..
            } => (kind, target, text),
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn every_prefix() {
        let ps = players();
        let ctx = ChatContext {
            players: &ps,
            selected: Some(3),
            last_private: Some("alfred"),
            squad: "",
        };
        assert_eq!(sent("hello", &ctx), (chat_type::PUBLIC, 0, "hello".into()));
        assert_eq!(sent("'go", &ctx), (chat_type::FREQ, 0, "go".into()));
        assert_eq!(sent("//go", &ctx), (chat_type::FREQ, 0, "go".into()));
        assert_eq!(sent("\"hi", &ctx), (chat_type::ENEMY_FREQ, 3, "hi".into()));
        assert_eq!(sent("/psst", &ctx), (chat_type::PRIVATE, 3, "psst".into()));
        assert_eq!(
            sent(":ALPHA:yo", &ctx),
            (chat_type::PRIVATE, 1, "yo".into())
        );
        assert_eq!(sent("::back", &ctx), (chat_type::PRIVATE, 2, "back".into()));
        assert_eq!(
            sent(":Zed:far", &ctx),
            (chat_type::REMOTE_PRIVATE, 0, ":Zed:far".into())
        );
        assert_eq!(
            sent(":#squad:all", &ctx),
            (chat_type::REMOTE_PRIVATE, 0, ":#squad:all".into())
        );
        // Squad chat is never public: with a squad it is the squad message,
        // and without one it is refused rather than sent to the arena.
        let squadded = ChatContext {
            squad: "Pilots",
            ..ctx.clone()
        };
        assert_eq!(
            sent("#meet at base", &squadded),
            (chat_type::REMOTE_PRIVATE, 0, ":#Pilots:meet at base".into())
        );
        assert!(matches!(parse("#meet at base", &ctx), Line::Problem(_)));
        assert_eq!(sent(";hi", &ctx), (chat_type::CHANNEL, 0, "hi".into()));
        assert_eq!(sent(";2;hi", &ctx), (chat_type::CHANNEL, 0, "2;hi".into()));
        assert_eq!(parse("=3", &ctx), Line::SetFreq(3));
        assert!(matches!(
            parse("?help", &ctx),
            Line::Chat {
                kind: chat_type::PUBLIC,
                echo: None,
                ..
            }
        ));
        let nobody = ChatContext {
            players: &ps,
            ..Default::default()
        };
        assert!(matches!(parse("/x", &nobody), Line::Problem(_)));
        assert!(matches!(parse("::x", &nobody), Line::Problem(_)));
    }

    #[test]
    fn senders_and_completion() {
        assert_eq!(
            private_sender(chat_type::PRIVATE, Some("Bravo"), "hi"),
            Some("Bravo".into())
        );
        assert_eq!(
            private_sender(chat_type::REMOTE_PRIVATE, None, "(Far Away)> hi"),
            Some("Far Away".into())
        );
        assert_eq!(private_sender(chat_type::PUBLIC, Some("x"), "hi"), None);

        let names = ["Alpha", "alfred", "Bravo"];
        assert_eq!(complete(":al", &names, 0).as_deref(), Some(":alfred:"));
        assert_eq!(complete(":al", &names, 1).as_deref(), Some(":Alpha:"));
        assert_eq!(complete(":al", &names, 2).as_deref(), Some(":alfred:"));
        assert_eq!(complete(":", &names, 2).as_deref(), Some(":Bravo:"));
        assert_eq!(complete(":zz", &names, 0), None);
        assert_eq!(complete(":Alpha:hi", &names, 0), None);
        assert_eq!(complete("hello", &names, 0), None);
    }

    #[test]
    fn wrapping_follows_continuum() {
        // Short lines are left alone, and a line exactly the width still fits.
        assert_eq!(wrap("hello", 10, true), vec!["hello"]);
        assert_eq!(wrap("0123456789", 10, true), vec!["0123456789"]);
        assert_eq!(wrap("01234567890", 10, true), vec!["0123456789", "0"]);
        // Breaks on the last space that fits, and the space itself goes.
        assert_eq!(
            wrap("the quick brown fox jumps", 10, true),
            vec!["the quick", "brown fox", "jumps"]
        );
        // A word longer than the line is cut at the limit rather than lost.
        assert_eq!(
            wrap("aaaaaaaaaaaaaaaaaa", 8, true),
            vec!["aaaaaaaa", "aaaaaaaa", "aa"]
        );
        // The line being typed cuts at the edge instead of at a space.
        assert_eq!(
            wrap("the quick brown", 8, false),
            vec!["the quic", "k brown"]
        );
        // Leading spaces are trimmed for a message, kept for the typed line.
        assert_eq!(wrap("   hi", 4, true), vec!["hi"]);
    }

    /// While chat banners are on, every player line has the banner slot
    /// before its name, banner or not, so names line up; a line with no
    /// sender gets none. Each line keeps its player for the banner.
    #[test]
    fn chat_banners_give_every_player_line_the_slot() {
        let mut log = ChatLog::default();
        log.push(Message::received(chat_type::PUBLIC, Some("Bob".into()), "hi").by_player(4));
        log.push(Message::received(chat_type::PUBLIC, Some("Ann".into()), "yo").by_player(9));
        log.push(Message::received(chat_type::ARENA, None, "Welcome"));
        let off = log.lines_with_banners(40, 4, false);
        let on = log.lines_with_banners(40, 4, true);
        assert_eq!(off[0].prefix, "       Bob> ");
        assert_eq!(
            on[0].prefix,
            format!("{}       Bob> ", " ".repeat(BANNER_SLOT))
        );
        assert_eq!(
            on[1].prefix,
            format!("{}       Ann> ", " ".repeat(BANNER_SLOT))
        );
        assert_eq!(on[2].prefix, "");
        assert_eq!(
            on.iter().map(|l| l.pid).collect::<Vec<_>>(),
            [Some(4), Some(9), None]
        );
        // The slot comes out of the text's width, not the name column's.
        assert_eq!(on[0].prefix.len(), off[0].prefix.len() + BANNER_SLOT);
    }

    #[test]
    fn sender_column_and_colours() {
        let mut log = ChatLog::default();
        log.push(Message::received(
            chat_type::PUBLIC,
            Some("Bob".into()),
            "hello there",
        ));
        let lines = log.lines(40, 4);
        assert_eq!(lines.len(), 1);
        // Right-aligned in a 10-wide column, as Continuum draws it.
        assert_eq!(lines[0].prefix, "       Bob> ");
        assert_eq!(lines[0].color, super::super::view::color::BLUE);
        // A long name is cut to the column.
        log.push(Message::received(
            chat_type::PRIVATE,
            Some("AVeryLongPlayerName".into()),
            "psst",
        ));
        let lines = log.lines(40, 4);
        assert_eq!(lines[1].prefix, "AVeryLongP> ");
        // Arena, channel and remote-private lines run the full width.
        log.push(Message::received(
            chat_type::CHANNEL,
            Some("Bob".into()),
            "1:hi",
        ));
        let lines = log.lines(40, 4);
        assert_eq!(lines[2].prefix, "");
        assert_eq!(lines[2].color, super::super::view::color::RED);
        // ?namelen changes the column; out-of-range values are clamped.
        assert_eq!(log.set_namelen("3"), "Message Name Length: 3");
        assert_eq!(log.set_namelen("99"), "Message Name Length: 24");
        assert_eq!(log.set_namelen("x"), "Message Name Length: 24");
    }

    #[test]
    fn log_window_and_scrollback() {
        let mut log = ChatLog::default();
        for i in 0..20 {
            log.push(Message::local(format!("line {i}"), 0));
        }
        // Continuum's count: one row per 100 pixels of height, plus one.
        assert_eq!(log.visible_rows(480.0, false), 5);
        assert_eq!(log.visible_rows(1080.0, false), 11);
        assert_eq!(log.visible_rows(480.0, true), 64);
        // `?lines=x` is Continuum's own ("Changes number of displayed message
        // lines"), and once set it is the count, whatever the window is.
        assert_eq!(log.set_lines("7"), "Message Lines: 7");
        assert_eq!(log.visible_rows(480.0, false), 7);
        assert_eq!(
            log.visible_rows(1080.0, false),
            7,
            "the window stops deciding"
        );
        assert_eq!(
            log.visible_rows(480.0, true),
            64,
            "the menu still shows all"
        );
        assert_eq!(
            log.set_lines("999"),
            "Message Lines: 64",
            "capped at the buffer"
        );
        assert_eq!(
            log.set_lines("0"),
            "Message Lines: 64",
            "nonsense leaves it alone and reports what it is"
        );
        assert_eq!(log.set_lines("nine"), "Message Lines: 64");
        let shown = log.lines(40, 3);
        assert_eq!(shown.len(), 3);
        assert_eq!(shown[2].text, "line 19");
        // Scrolling back moves the window, and a new line keeps it put.
        log.scroll_by(2);
        let shown = log.lines(40, 3);
        assert_eq!(shown[2].text, "line 17");
        log.push(Message::local("line 20", 0));
        let shown = log.lines(40, 3);
        assert_eq!(shown[2].text, "line 17");
        log.scroll_to_bottom();
        assert_eq!(log.lines(40, 3)[2].text, "line 20");
    }

    #[test]
    fn typing_and_private_cycling() {
        let mut log = ChatLog::default();
        // No box to open: a fresh log is already taking characters.
        assert_eq!(log.input, "");
        for c in "hello".chars() {
            log.type_char(c);
        }
        log.backspace(false);
        assert_eq!(log.input, "hell");
        // Ctrl+Backspace clears the line (nullspace).
        log.backspace(true);
        assert_eq!(log.input, "");
        for c in "first".chars() {
            log.type_char(c);
        }
        // Enter sends and leaves the line empty, ready for the next one.
        assert_eq!(log.submit(), "first");
        assert_eq!(log.input, "");
        assert_eq!(log.submit(), "");

        // Continuum: ':' on a line that starts with ':' fills in a recent private
        // sender, and cycles back through the last five.
        log.saw_private("Alpha");
        log.saw_private("Bravo");
        assert_eq!(log.last_private(), Some("Bravo"));
        log.type_char(':');
        assert_eq!(log.input, ":");
        log.type_char(':');
        assert_eq!(log.input, ":Bravo:");
        log.type_char(':');
        assert_eq!(log.input, ":Alpha:");
        log.type_char(':');
        assert_eq!(log.input, ":Bravo:");
    }

    #[test]
    fn typed_line_kinds() {
        assert_eq!(input_kind(""), chat_type::PUBLIC);
        assert_eq!(input_kind("'go"), chat_type::FREQ);
        assert_eq!(input_kind("//go"), chat_type::FREQ);
        assert_eq!(input_kind("/psst"), chat_type::PRIVATE);
        assert_eq!(input_kind(":Bob:hi"), chat_type::PRIVATE);
        // A name still being typed is not a private line yet.
        assert_eq!(input_kind(":Bo"), chat_type::PUBLIC);
        assert_eq!(input_kind(";5;hi"), chat_type::CHANNEL);
        assert_eq!(input_kind("\"hi"), chat_type::ENEMY_FREQ);
        assert_eq!(input_kind("?help"), chat_type::PUBLIC);
    }

    fn texts(log: &ChatLog) -> Vec<String> {
        log.lines(60, 20).into_iter().map(|l| l.text).collect()
    }

    /// Each tab shows its own kind of line, plus the lines that belong to no
    /// tab (the zone's and the client's own), which show everywhere. All is
    /// the whole log, as Continuum's is.
    #[test]
    fn tabs_filter_the_log() {
        let mut log = ChatLog::default();
        log.push(Message::received(
            chat_type::PUBLIC,
            Some("A".into()),
            "pub",
        ));
        log.push(Message::received(chat_type::FREQ, Some("B".into()), "team"));
        log.push(Message::received(
            chat_type::ENEMY_FREQ,
            Some("C".into()),
            "theirs",
        ));
        log.push(Message::received(
            chat_type::PRIVATE,
            Some("D".into()),
            "priv",
        ));
        log.push(Message::received(
            chat_type::REMOTE_PRIVATE,
            None,
            "(E)> remote",
        ));
        log.push(Message::received(chat_type::CHANNEL, None, "1:chan"));
        log.push(Message::received(chat_type::ARENA, None, "arena"));
        log.push(Message::local("mine", 0));
        assert_eq!(log.tab(), Tab::All, "All is the default");
        assert_eq!(texts(&log).len(), 8);
        let shown = |log: &mut ChatLog, tab| {
            log.set_tab(tab);
            texts(log)
        };
        assert_eq!(shown(&mut log, Tab::Public), ["pub", "arena", "mine"]);
        assert_eq!(
            shown(&mut log, Tab::Team),
            ["team", "theirs", "arena", "mine"]
        );
        assert_eq!(
            shown(&mut log, Tab::Private),
            ["priv", "(E)> remote", "arena", "mine"]
        );
        assert_eq!(shown(&mut log, Tab::Channel), ["1:chan", "arena", "mine"]);
        assert_eq!(shown(&mut log, Tab::All).len(), 8);
    }

    /// Lines for a tab that isn't shown mark it (and All) unread; showing a tab
    /// clears its mark. Lines that show everywhere mark nothing.
    #[test]
    fn unread_tabs_are_marked() {
        let mut log = ChatLog::default();
        log.set_tab(Tab::Team);
        log.push(Message::received(
            chat_type::PRIVATE,
            Some("D".into()),
            "hi",
        ));
        log.push(Message::received(chat_type::ARENA, None, "arena"));
        assert!(log.unread(Tab::Private));
        assert!(log.unread(Tab::All));
        assert!(!log.unread(Tab::Team) && !log.unread(Tab::Public));
        log.set_tab(Tab::Private);
        assert!(!log.unread(Tab::Private));
        assert!(log.unread(Tab::All));
        log.set_tab(Tab::All);
        assert!(!log.unread(Tab::All));
        log.push(Message::received(chat_type::PUBLIC, Some("A".into()), "x"));
        assert!(log.unread(Tab::Public) && !log.unread(Tab::All));
        assert_eq!(Tab::All.step(-1), Tab::Channel);
        assert_eq!(Tab::Channel.step(1), Tab::All);
        assert_eq!(Tab::All.step(1), Tab::Public);
    }

    /// Every classic prefix works in every tab, and means what it always
    /// means; a line without one goes where the tab says. In All (and Public)
    /// nothing is added, so the all-tab is Continuum.
    #[test]
    fn prefixes_work_in_every_tab() {
        let players = players();
        let ctx = ChatContext {
            players: &players,
            selected: Some(2),
            last_private: Some("Bravo"),
            squad: "sq",
        };
        let prefixed = [
            "'team",
            "//team",
            "\"enemy",
            "/sel",
            ":Alpha:hi",
            "::reply",
            "#squad",
            ";chan",
            ";2;chan",
            "=1",
            "?help",
            "*arena",
        ];
        let mut log = ChatLog::default();
        for tab in Tab::ALL {
            log.set_tab(tab);
            for line in prefixed {
                assert_eq!(
                    parse(&log.outgoing(line), &ctx),
                    parse(line, &ctx),
                    "{line} in {tab:?}"
                );
            }
        }
        let plain = |log: &mut ChatLog, tab| {
            log.set_tab(tab);
            log.input = "  hello  ".into();
            let sent = log.submit();
            assert!(log.input.is_empty());
            match parse(&sent, &ctx) {
                Line::Chat { kind, target, .. } => (sent, kind, target),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            plain(&mut log, Tab::All),
            ("hello".into(), chat_type::PUBLIC, 0)
        );
        assert_eq!(
            plain(&mut log, Tab::Public),
            ("hello".into(), chat_type::PUBLIC, 0)
        );
        assert_eq!(
            plain(&mut log, Tab::Team),
            ("'hello".into(), chat_type::FREQ, 0)
        );
        // Bravo is pid 3, in the arena: a private reply.
        assert_eq!(
            plain(&mut log, Tab::Private),
            ("::hello".into(), chat_type::PRIVATE, 3)
        );
        assert_eq!(
            plain(&mut log, Tab::Channel),
            (";hello".into(), chat_type::CHANNEL, 0)
        );
        // The line being typed is coloured for where it will go.
        log.set_tab(Tab::Team);
        log.input = "hello".into();
        assert_eq!(log.input_color(), input_color("'hello"));
        log.input.clear();
        assert_eq!(log.submit(), "", "an empty line stays empty");
    }

    /// Scrollback counts the shown tab's lines, and lines for other tabs
    /// don't move a window the reader scrolled back.
    #[test]
    fn scrollback_in_a_tab() {
        let mut log = ChatLog::default();
        for i in 0..10 {
            log.push(Message::received(
                chat_type::FREQ,
                Some("B".into()),
                format!("t{i}"),
            ));
            log.push(Message::received(
                chat_type::PUBLIC,
                Some("A".into()),
                format!("p{i}"),
            ));
        }
        log.set_tab(Tab::Team);
        assert_eq!(log.lines(40, 2)[1].text, "t9");
        log.scroll_by(3);
        assert_eq!(log.lines(40, 2)[1].text, "t6");
        log.push(Message::received(
            chat_type::PUBLIC,
            Some("A".into()),
            "p10",
        ));
        assert_eq!(log.lines(40, 2)[1].text, "t6", "another tab's line");
        log.push(Message::received(chat_type::FREQ, Some("B".into()), "t10"));
        assert_eq!(log.lines(40, 2)[1].text, "t6", "this tab's line");
        log.scroll_by(100);
        assert_eq!(log.lines(40, 2)[0].text, "t0", "stops at this tab's oldest");
        log.set_tab(Tab::All);
        assert_eq!(
            log.lines(40, 1)[0].text,
            "t10",
            "a new tab starts at the newest"
        );
    }

    #[test]
    fn links_are_https_addresses() {
        let spans = |t: &str| -> Vec<String> {
            links(t)
                .into_iter()
                .map(|(a, b)| t.chars().skip(a).take(b - a).collect())
                .collect()
        };
        assert_eq!(
            spans("see https://example.org/a?b=1&c=2. and (https://example.net/x)"),
            ["https://example.org/a?b=1&c=2", "https://example.net/x"]
        );
        assert_eq!(spans("HTTPS://Example.ORG/"), ["HTTPS://Example.ORG/"]);
        assert!(spans("http://example.org plain").is_empty(), "not https");
        assert!(spans("javascript:alert(1) file:///etc").is_empty());
        assert!(
            spans("https:// alone").is_empty(),
            "nothing after the scheme"
        );
        assert!(spans("xhttps://example.org").is_empty(), "not mid-word");
        assert_eq!(
            spans("é https://ex.org/ü"),
            ["https://ex.org/ü"],
            "counts characters"
        );
    }

    /// A link is found on every row it is wrapped across, each time as the
    /// whole address, at the right columns, beside a sender column too.
    #[test]
    fn wrapped_links_keep_their_address() {
        let url = "https://example.org/a-rather-long-path/that/wraps";
        let mut log = ChatLog::default();
        log.push(Message::received(
            chat_type::PUBLIC,
            Some("A".into()),
            format!("look   {url} ok"),
        ));
        // 10-wide names + "> " leaves 20 columns.
        let rows = log.lines(32, 10);
        let with: Vec<_> = rows.iter().filter(|r| !r.links.is_empty()).collect();
        assert!(with.len() >= 3, "{rows:?}");
        let mut rebuilt = String::new();
        for r in &with {
            assert_eq!(r.links.len(), 1);
            let (a, b, ref u) = r.links[0];
            assert_eq!(u, url);
            rebuilt.extend(r.text.chars().skip(a).take(b - a));
        }
        assert_eq!(rebuilt, url, "the pieces make up the address");
        assert!(
            rows.iter()
                .any(|r| r.text.trim_end() == "look" && r.links.is_empty())
        );
    }

    /// Only Y or Enter opens; N or Esc cancels; every other key keeps asking.
    /// And only a safe https address is ever handed to the system.
    #[test]
    fn links_never_open_silently() {
        assert_eq!(
            link_answer(Some('y'), false, false, false),
            LinkAnswer::Open
        );
        assert_eq!(
            link_answer(Some('Y'), false, false, false),
            LinkAnswer::Open
        );
        assert_eq!(link_answer(None, true, false, false), LinkAnswer::Open);
        assert_eq!(
            link_answer(Some('n'), false, false, false),
            LinkAnswer::Cancel
        );
        assert_eq!(link_answer(None, false, true, false), LinkAnswer::Cancel);
        for ch in ['a', ' ', '1', 'h', '\'', ':'] {
            assert_eq!(
                link_answer(Some(ch), false, false, false),
                LinkAnswer::Wait,
                "{ch:?}"
            );
        }
        assert_eq!(link_answer(None, false, false, false), LinkAnswer::Wait);
        // A held key answers nothing, Y and Enter included.
        assert_eq!(link_answer(Some('y'), false, false, true), LinkAnswer::Wait);
        assert_eq!(link_answer(Some('\r'), true, false, true), LinkAnswer::Wait);

        assert!(safe_link("https://example.org/x?y=1&z=2"));
        assert!(!safe_link("http://example.org"));
        assert!(!safe_link("https://"));
        assert!(!safe_link("https://example.org/a b"));
        assert!(!safe_link("https://example.org/\u{7}"));
        assert!(!safe_link("file:///etc/passwd"));
        assert!(!safe_link(&format!("https://{}", "a".repeat(MAX_LINK))));
        // Refused before anything is started.
        assert!(open_link("javascript:alert(1)").is_err());
        assert!(open_link("https://example.org/a b").is_err());
    }

    fn zone_commands() -> Vec<CommandEntry> {
        [
            ("find", "<name>", "Where a player is."),
            ("next", "[queue]", "Join the next match."),
            ("nextq", "", "Show the queue."),
        ]
        .into_iter()
        .map(|(name, args, summary)| CommandEntry {
            name: name.into(),
            targets: 1,
            args: args.into(),
            summary: summary.into(),
            ..Default::default()
        })
        .collect()
    }

    /// oss-client#110: Tab completes `?` and `*` commands from the zone's
    /// list, keeping the lead character, and stops once arguments start.
    #[test]
    fn tab_completes_zone_commands() {
        let names = ["next", "find", "nextq"];
        assert_eq!(complete_command("?ne", &names, 0).as_deref(), Some("?next"));
        assert_eq!(
            complete_command("?ne", &names, 1).as_deref(),
            Some("?nextq")
        );
        assert_eq!(complete_command("?ne", &names, 2).as_deref(), Some("?next"));
        assert_eq!(complete_command("*F", &names, 0).as_deref(), Some("*find"));
        assert_eq!(complete_command("?", &names, 0).as_deref(), Some("?find"));
        assert_eq!(complete_command("?next 2", &names, 0), None);
        assert_eq!(complete_command("?zz", &names, 0), None);
        assert_eq!(complete_command("next", &names, 0), None);

        let mut log = ChatLog::default();
        for c in "?ne".chars() {
            log.type_char(c);
        }
        log.complete_name(&["Nemo"], &names);
        assert_eq!(log.input, "?next");
        log.complete_name(&["Nemo"], &names);
        assert_eq!(log.input, "?nextq", "repeats cycle");
        log.backspace(true);
        for c in ":ne".chars() {
            log.type_char(c);
        }
        log.complete_name(&["Nemo"], &names);
        assert_eq!(log.input, ":Nemo:", "names still complete as before");
    }

    /// The line above the chat line: the command named, else the first that
    /// matches and how many more, else nothing.
    #[test]
    fn a_command_being_typed_shows_its_summary() {
        let list = zone_commands();
        let hint = |line: &str| command_hint(line, &list);
        assert_eq!(
            hint("?next").as_deref(),
            Some("?next [queue] - Join the next match.")
        );
        assert_eq!(
            hint("?next blue").as_deref(),
            Some("?next [queue] - Join the next match."),
            "still shown while typing the arguments"
        );
        assert_eq!(
            hint("*NE").as_deref(),
            Some("*next [queue] - Join the next match. (+1 more, Tab)")
        );
        assert_eq!(hint("?nextq").as_deref(), Some("?nextq - Show the queue."));
        assert_eq!(
            hint("?").as_deref(),
            Some("3 zone commands: type a name, Tab completes it")
        );
        assert_eq!(hint("?zz"), None, "not a zone command");
        assert_eq!(hint("?zz next"), None);
        assert_eq!(
            hint("hello ?next"),
            None,
            "only a line that starts a command"
        );
        assert_eq!(command_hint("?next", &[]), None, "no list: nothing new");
    }
}
