//! The packs `oss-pack new` starts from. Each is a complete, valid pack;
//! `new` copies it and gives it the new folder's `pack_id`.

/// A pack to start from.
pub struct Template {
    /// What `oss-pack new` is given, such as `voice-menu`.
    pub name: &'static str,
    /// One line for the help.
    pub about: &'static str,
    /// Every file, `manifest.toml` included, by pack path.
    pub files: &'static [(&'static str, &'static [u8])],
}

macro_rules! file {
    ($path:literal, $from:literal) => {
        ($path, include_bytes!($from) as &[u8])
    };
}

/// Every template, in the order the help lists them.
pub const TEMPLATES: &[Template] = &[
    Template {
        name: "blank",
        about: "a manifest and a script that binds a key and prints; nothing else",
        files: &[
            file!("manifest.toml", "../templates/blank/manifest.toml"),
            file!("scripts/main.lua", "../templates/blank/scripts/main.lua"),
        ],
    },
    Template {
        name: "voice-menu",
        about: "the example Voice Menu: a key opens a menu, a digit asks the zone to play a clip",
        files: &[
            file!(
                "manifest.toml",
                "../../../examples/voice-menu/manifest.toml"
            ),
            file!(
                "scripts/main.lua",
                "../../../examples/voice-menu/scripts/main.lua"
            ),
            file!(
                "sounds/clip1.wav",
                "../../../examples/voice-menu/sounds/clip1.wav"
            ),
            file!(
                "sounds/clip2.wav",
                "../../../examples/voice-menu/sounds/clip2.wav"
            ),
            file!(
                "sounds/clip3.wav",
                "../../../examples/voice-menu/sounds/clip3.wav"
            ),
        ],
    },
    Template {
        name: "arena-clock",
        about: "the example Arena Clock: a HUD panel with time in the arena and players in view",
        files: &[
            file!(
                "manifest.toml",
                "../../../examples/arena-clock/manifest.toml"
            ),
            file!(
                "scripts/main.lua",
                "../../../examples/arena-clock/scripts/main.lua"
            ),
        ],
    },
    Template {
        name: "chimes",
        about: "the example Chimes: tones on entering an arena, a ship change, a player in view",
        files: &[
            file!("manifest.toml", "../../../examples/chimes/manifest.toml"),
            file!(
                "scripts/main.lua",
                "../../../examples/chimes/scripts/main.lua"
            ),
            file!(
                "sounds/arena.wav",
                "../../../examples/chimes/sounds/arena.wav"
            ),
            file!(
                "sounds/ship.wav",
                "../../../examples/chimes/sounds/ship.wav"
            ),
            file!(
                "sounds/contact.wav",
                "../../../examples/chimes/sounds/contact.wav"
            ),
        ],
    },
    Template {
        name: "kill-streak",
        about: "the example Kill Streak: a banner and a tone for kills in a row (on_kill, on_chat)",
        files: &[
            file!(
                "manifest.toml",
                "../../../examples/kill-streak/manifest.toml"
            ),
            file!(
                "scripts/main.lua",
                "../../../examples/kill-streak/scripts/main.lua"
            ),
            file!(
                "sounds/streak2.wav",
                "../../../examples/kill-streak/sounds/streak2.wav"
            ),
            file!(
                "sounds/streak3.wav",
                "../../../examples/kill-streak/sounds/streak3.wav"
            ),
            file!(
                "sounds/streak4.wav",
                "../../../examples/kill-streak/sounds/streak4.wav"
            ),
        ],
    },
    Template {
        name: "zone-commands",
        about: "the example Zone Commands: the zone's commands in a panel on a key (oss.commands)",
        files: &[
            file!(
                "manifest.toml",
                "../../../examples/zone-commands/manifest.toml"
            ),
            file!(
                "scripts/main.lua",
                "../../../examples/zone-commands/scripts/main.lua"
            ),
        ],
    },
    Template {
        name: "player-card",
        about: "the example Player Card: click a ship for its pilot's card, with PM and Add friend",
        files: &[
            file!(
                "manifest.toml",
                "../../../examples/player-card/manifest.toml"
            ),
            file!(
                "scripts/main.lua",
                "../../../examples/player-card/scripts/main.lua"
            ),
            file!(
                "scripts/card.lua",
                "../../../examples/player-card/scripts/card.lua"
            ),
            file!(
                "scripts/wire.lua",
                "../../../examples/player-card/scripts/wire.lua"
            ),
        ],
    },
];

/// The template called `name`.
pub fn find(name: &str) -> Option<&'static Template> {
    TEMPLATES.iter().find(|t| t.name == name)
}
