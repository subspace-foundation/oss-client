# Settings, graphics and sound

## The settings file

`oss-client.ini` lives in your settings folder — `%APPDATA%\OpenSubSpace` on Windows,
`~/.config/open-subspace` elsewhere — or wherever `--config <file>` says. It is written with
the defaults on the first run, and command-line flags override it for that run without
rewriting it.

It holds video and audio settings, your player name, every key and gamepad binding, macro
keys (`[macros]`, e.g. `Ctrl+F1 = 'help at base`), the accessibility palette and interface
scale, the directory servers for the zone browser (`[directory] servers = host:port`), and
the encryption policy (`[network] security`, `[network] identity`).

`packs.txt` (your Packs menu choices) and the `personal-packs` folder (packs you keep for
yourself: see [playing.md](playing.md#your-own-packs)) sit beside it too.

`known_servers.txt` and `identities.txt` sit beside it (see [encryption.md](encryption.md)),
Print Screen saves into a `screenshots` folder there, and maps, LVZ files and zone
news are cached per server. The key prints the file they just wrote into the chat log,
so a screenshot taken after another one shows a local path; use `--screenshot` (see
[testing.md](testing.md)) for anything you intend to publish.

## The settings window

Most of the file can be changed from inside the client. Press **F2** (or click **Options**) on
the start-up screen, or **Esc then O** in the game. The window is drawn in the game's own box:
the sections down the left — Video, Audio, Accessibility, Keys, Gamepad, Macros — and the
picked section's settings on the right.

![The settings window at the default interface size](images/settings.png)

![The same window at interface size +2, in the deuteranopia palette](images/settings-larger.png)

| Section | Holds |
|---|---|
| Video | Pixel scale (or "from display"), fullscreen, vsync, bomb trails, radar view box |
| Audio | Mute, volume, a level for each kind of sound (weapons, interface, voice, engine, pack sounds), engine pitch |
| Accessibility | Colour palette, interface size, animated banners, banners in chat, banners over ships, staff markers (the zone's staff tagged M, S or Z in the player list; `[display] staff_markers`, on by default) |
| Keys | The keys for every action: Change, Add or Clear each one, or restore Continuum's defaults |
| Gamepad | The button for every action: Change or Clear each one, or restore the default layout |
| Macros | Keys that send a line of chat: add one, type its line, or remove it |

It works fully from the keyboard and fully from the pointer:

| Key | Does | With the pointer |
|---|---|---|
| Tab / Shift+Tab | Next or previous section | Click a section |
| Up / Down (PgUp, PgDn, Home, End) | Move between lines | Click a line; the wheel, or `^` `v` beside the heading, scrolls a long list |
| Left / Right | Change a number or a choice, flip a switch, or move along a line's buttons | Click `<` or `>`, a switch, or a button |
| Enter | Change the picked line or press the picked button | Click it |
| Ctrl+S | Save to the settings file | Click `Ctrl+S = Save` |
| Esc | Close. With changes not yet saved, the first Esc says so and the second closes without saving | Click `Esc = Close` |

Change or Add on a key waits for the next key you press, with Shift or Ctrl if held; Esc
cancels the wait, and so does a click. On a macro, typing goes into the line it sends.
The line at the foot says what the picked line, or the one under the pointer, does.

Save writes the file and applies at once everything that can change while playing: keys,
buttons, macros, volume, the sound levels, mute, pixel scale, fullscreen, vsync, palette
and interface size. Vsync switches the surface's present mode between two frames: on is
`Fifo`, which waits for the display; off is `Mailbox` where the system has it, else
`Immediate`. `OSS_GFX_PRESENT`, when set, overrides both. Turning sound back on takes
effect at the next start after a start with mute set (no sound device is opened then). The window shows the palette and the interface size you are
picking as you pick them, so you see them before you save them. It is drawn at the interface
size, like the HUD, but never larger than the screen can hold. It does not have a player name: that is set on
the start-up screen.

### Effects only you see

Three settings change how the game looks and sounds to you and nothing else. They are off by
default, apply when saved, and are kept in the file's `[effects]` section.
- None of them sends anything to the zone, so players in the same arena, on any client, see
  and hear exactly what they did before.
- None of them changes how much of the map is shown, so the zone's view cap still holds.

| Setting | File key | What it does |
|---|---|---|
| Bomb trails | `trails` | Bombs, mines in flight and thors leave a short fading trail, drawn from `trail.bm2` (a row of frames per weapon level). A zone's LVZ or a pack can replace `trail.bm2` like any other graphic |
| Radar view box | `radar_view` | The radar outlines the part of the map on screen. It outlines only what is already on screen, after the view cap |
| Engine pitch | `engine_pitch` | The engine sound rises with your speed, up to 1.3 times its recorded pitch at your ship's top speed |

### Display switches

The original client's Esc-menu switches are kept in the file's `[display]` section. They are on
by default (except the help ticker) and are flipped in the game, not in the settings window: Esc, then F3, F4, F5, F6 or F8
(see [playing.md](playing.md)). The file is saved as soon as one is flipped.

| File key | Key | What turning it off does |
|---|---|---|
| `name_tags` | Esc+F3 | No name or bounty beside any ship, yours included. Packs get no `label` box from `oss.visible_players()`, since none is drawn |
| `radar` | Esc+F4 | No radar, and packs get no radar to place or click on. Alt still shows the whole map while held |
| `messages` | Esc+F5 | No message log, except while the menu is up. The line you are typing still shows |
| `engine_sounds` | Esc+F8 | No engine sound |
| `help_ticker` | Esc+F6 | This one is **off** by default: turned on, a line of tips about the keys and commands moves right to left along the row above the messages, with your own keys in it. It stops while the menu, help, news or the packs list is up |

`statbox_rows` (1-100, 20 by default) is how many rows the stat box shows. Esc then Page Up
makes it one fewer and Page Down one more, never past what fits above the message log. A number
saved on a taller screen shows as many rows as fit on a shorter one, and is kept until Page Up or
Page Down is pressed there: those count from what is shown, and save that.

### Boxed HUD

`[hud] boxed` (off by default) draws each part of the game's HUD in a box of the game's own
style: the energy gauge and number, the status lines, the timed effects, the item and weapon
icons, the radar and the message log. The player list keeps the panel it always has. Each box
holds all its part draws (the item counts beside their icons, the clock and map square over the
radar) with 4 pixels to spare, and the boxes are placed at least 4 apart: a part that would meet
another moves to the nearest clear place, and the message log wraps narrower rather than run
into the radar. The log keeps its rows and the help ticker's row in its box; with the menu up,
more of the log shows above its box, with no box, clear of its border and stopping under the
first box above it or the player list. A screen object a zone puts over the ships is drawn over
the boxes, so none hides it; one put under the ships stays under them. A part with nothing
to show (no timed effects, no status line) has no box but keeps its place, so nothing jumps when
it fills. The kill notice in the middle of the screen is not boxed. A part you pin from the HUD
menu, or a pack places, stays where it is put, and the boxes keep clear of it; pack panels the
game places keep clear of the boxes.

Flip it from the HUD menu: Esc, then H, then B. With it off the HUD is drawn exactly as before.

### The HUD menu

Esc, then H (or `?hud`) opens the HUD menu. It lists who draws each part of the HUD, and:

- P, "Let packs change my HUD" (on by default);
- S, the HUD style: the zone's styles, then your own (marked "(yours)"; see
  [playing.md](playing.md#your-own-packs)), then none;
- B, Boxed HUD (above);
- E, the layout editor, where you move, resize, turn, hide and reset the parts;
- **R, Reset to classic:** clears your layout: every place, size, turn and hide you gave the
  parts, so hidden parts show again and each part is back where the client or a pack puts it.
  Your other HUD settings stay as they are. `?hud reset` does the same, and so does the
  `hud_reset` key if you bind one.
- **C, Clear my changes:** puts every HUD setting back to its default. That means your layout,
  "Let packs change my HUD" (back on) and Boxed HUD (back off). `?hud clear` does the same. The
  HUD style is kept with your Packs menu choices, so it stays.

The same again within 10 seconds undoes it, whichever way you did it: C puts back every setting
it changed, your layout included. Change your layout in between (for C, any of these settings)
and there is nothing to undo, and only the last reset or clear can be undone.

`ignore_macros` (off by default) hides other players' macro messages; Esc then I flips it.
`kill_messages` is where "killed by" notices go: `chat` (the default), `center` (the middle of
the screen for a few seconds) or `off`; `?kill` steps through them.

### Your banner

A banner is the 12x8 picture the stat box draws after a player's name, in the Points, Point
Sort, Team Sort and Full views (F2). Yours is a file named in the `[profile]` section:

```ini
[profile]
banner = mybanner.png
```

It's a 12x8 PNG or BMP, under 64 KiB. A relative path is read from beside the settings file.
Each pixel is matched to the nearest of the game's 256 colours, and a see-through pixel becomes
colour 0. A zone only takes a banner from a spectator, so the client sends yours to each arena
while you're one: on entering if you come in as a spectator, otherwise the first time you switch
to spectator there. A zone shows your banner once you're in a ship, and may set rules on who can
have one. A banner that flashes (its brightness jumping more than 3 times a second) is never
sent, and the client says why.

Esc then B opens the banner editor, on your banner. In it you draw up to 16 frames in the game's
colours, with the previous frame showing faintly beneath (onion skin), a preview, and the hold.
Its tools are buttons along the top: pencil (P), eraser (E), fill (F), pick colour (K), undo
(Ctrl+Z), redo (Ctrl+Y), clear the frame (C), new frame (N), duplicate (D), delete frame (X),
copy and paste a frame (Ctrl+C, Ctrl+V) and onion skin (O). The pointer over a button shows its
key. The left mouse button uses the picked tool and paints as it drags; the right button erases.
The arrows and Space draw from the keyboard, Tab steps through the frames, `,` and `.` pick the
colour and `[` and `]` the hold. L sends your banner's file again
and shows it, and says in the chat whether it went. B (From pack) loads a banner from one of
your own packs (a cosmetic pack with banners in the `personal-packs` folder; see
[playing.md](playing.md#your-own-packs)), its frames and hold, in place of your drawing (over
unsaved changes it warns first, as L does, and undo takes it back); each B loads the next. The
browser has no such folder, so it shows no From pack. Ctrl+S saves what the editor shows, drawn or
from a pack, as your own banner: the editor first refuses a
banner that flashes, naming the frames at fault, and warns about one much of whose colour is the
yellow or blue of team names. The banner then goes to the zone at once, and is kept as
`oss-banner.png` beside the settings file, which `banner` and `banner_hold` then name. The editor
never replaces an `oss-banner.png` it didn't make. That file is an indexed PNG that any paint
program opens, and the client reads its colours back exactly. Any other picture, including an
indexed PNG from a paint program, is matched by colour. In a browser there is no settings
folder, so a banner saved there lasts until the game is closed.

The same editor opens on the start-up screen, from its Banner entry or F6, before you join a
zone. A save there keeps `oss-banner.png` and the settings the same way, and the banner goes to
the next zone you join, which applies its own limits (how many frames it shows, whether it
animates) then, with the same checks. With no settings folder, or if the file can't be written,
the banner is kept until the game is closed and still goes to each zone you join. Esc or Close
goes back to the start-up screen.

#### Animated banners

A strip of 12x8 pictures side by side, up to 16 of them (so 24x8 for two, 192x8 for sixteen),
is an animated banner. Each picture shows for `banner_hold` hundredths of a second, 10-255
(30, so 0.3 s, by default; 10 is the fastest a zone takes):

```ini
[profile]
banner = mybanner-strip.png
banner_hold = 25
```

The first picture is your banner everywhere; zones that show animated banners (they offer
`animated_banners`, spec page `banners`) also get the whole strip. The client sends it to such
a zone a few seconds after you enter an arena, unless the zone already holds it, since a zone
keeps your banner under your name. A zone may keep fewer pictures than you sent (its
`MaxFrames`, 8 unless it says otherwise): it then shows the first ones, and the client says so
once. It keeps your whole strip for zones that allow more. A zone may also limit how often you
change your banner (30 seconds by default), and then says so in the chat. L in the banner
editor (Esc then B) offers it again. `banner_hold` sets the hold, even for a file that keeps one
of its own, such as one the editor saved.

In such a zone, banners can show in more places than the stat box: before a player's name on
their chat lines, and after the name tag beside their ship. The zone says which places it
allows in each arena. Three switches in the `[display]` section, also under Accessibility in
the settings window, decide which you see:

| Key | Default | Off |
|---|---|---|
| `animate_banners` | `system`: on, unless your system asks for reduced motion | Every banner holds still on its first picture |
| `chat_banners` | on | No banners in chat |
| `ship_banners` | on | No banners beside ships |

A zone can also hand out ready-made banners from a banner pack. While "Show cosmetics" is off,
those show as the wearer's still banner.

### Staff markers

A zone that names its staff (it grants `staff_levels`, spec page `extension-packet`) has them
tagged M, S or Z beside their names in the player list, as the zone sends them. One switch in
the `[display]` section, "Staff markers" under Accessibility in the settings window, decides
whether you see the tags:

| Key | Default | Off |
|---|---|---|
| `staff_markers` | on | No staff tags in the player list |

### Lighting

In a zone whose pack adds lighting, the `[lighting]` section caps it: `light`, `bloom` and
`flash`, each 0-100, a share of what the zone asks for (100 by default). All three
at 0 turn it off. [lighting.md](lighting.md) says what each one scales.

## Sound levels

`[audio] volume` (0-100) scales everything. Under it, each kind of sound has its own level,
also 0-100 and 100 by default, so turning one down leaves the others alone:

| Key | Sounds |
|---|---|
| `weapons` | Guns, bombs, mines, explosions, repels and the other items |
| `ui` | Prizes, flags, goals, and switches such as cloak or X-radar |
| `voice` | The Voice Menu pack's clips (`foundation.voice-menu`, and the older `example.voice-menu`) |
| `engine` | Thrust |
| `packs` | Sounds from the zone's other packs (Pack sounds in the settings window) |

A pack's sound plays in the category of its pack: the Voice Menu pack's are voice, other
packs' are pack sounds. Where a sound sits in the stereo field, and how it fades with
distance, is the same at every level.

## Accessibility and scaling

`[accessibility] palette` picks a colour-blind or high-contrast palette; `ui_scale` draws the
interface larger than the world, so the chat, stat box and menus can be read at a size that
suits you without zooming the game. `--scale <n>` sets the integer pixel scale for the world,
`Ctrl +/-` changes it in game, and `--fullscreen` is borderless. With no scale chosen ("from
display"), the scale comes from the display's DPI, lowered where needed so that the interface
keeps at least 640x480 of its own units, the smallest Continuum mode, for which the HUD and
the windows that packs draw are laid out. So on a high-DPI display an 800x600 window is drawn
at scale 1, and the scale moves up again as the window grows. The floor is worked out before
`ui_scale`, which is added on top, so a larger `ui_scale` still makes the interface larger,
as you asked. A scale you choose is used as chosen. `--vsync` caps the frame rate to the
display refresh; `--mute` turns the sound off.

The client opens with a short title (about four seconds; any key or click skips it) and plays
its own music on the start-up screen, fading it out on the way into a zone. `--no-intro` goes
straight to the start-up screen and `--no-music` keeps the music off; `--mute` silences both.
A scripted run (`--screenshot`, `--quit-at`, `--press`, `--click`) skips the title and the
music unless `--intro` asks for them. A zone named with `--server` skips the title too: the
start-up screen then only asks for what is missing, or goes in by itself.

## View size

A larger window would otherwise show more of the map. A zone can cap how much a player sees
with `Misc:MaxViewWidth` and `Misc:MaxViewHeight` (game pixels); the client then draws the
world in a rectangle no larger than that, centred, with black bars around it, and reports that
size to the zone as its resolution. The world keeps your pixel scale; the interface still uses
the whole window. Two windows of different sizes under the same cap see the same amount of map.

With no cap from the zone, `[video] max_view_width` and `max_view_height` set one of your own,
to see what a capped zone looks like. 0 (the default) is no cap.

## Other players' movement (the jitter buffer)

Each other player's position arrives some time after they sent it, and that time varies:
one report may take 50 ms, the next 110. Shown the moment it arrives, a ship whose
reports are late by different amounts moves unevenly. So the client holds every report
back until it is a steady age (the quickest that player's reports have lately arrived,
plus a margin) and then shows it, carried forward to now along its velocity. Reports then
come in evenly and the ship moves evenly. Your own ship is never held back.

`[network] jitter_buffer` chooses the margin:

- `auto` (the default) follows the jitter. It rises at once to cover a report that came
  late and falls back by 10 ms every half second after that, between `jitter_buffer_min`
  (default 0) and `jitter_buffer_max` (default 150) milliseconds. On a steady connection
  it is 0, and nothing is held back.
- `off` shows each report as it arrives, as clients without a buffer do.
- A number holds every report that many milliseconds past the quickest, whatever the
  jitter.

The net graph (F12 three times) shows the margin as `buffer`, with the share of reports
that came later than it allowed for in that second.

## Where graphics and sounds come from

Each file is looked up, one at a time, in this order — so a folder that holds only a few
files overrides only those:

1. `--assets-dir <dir>` / `OSS_ASSETS_DIR` — your own folder
2. `--continuum-dir <dir>` / `OSS_CONTINUUM_DIR` — a Continuum install
3. `assets/classic` beside the program, and the repository's `assets/classic` for a binary
   built from a checkout (any profile, so `cargo run --release` works too)
4. a Continuum install found automatically (Steam or the standard paths)

`assets/classic` in this repository holds Continuum's own graphics and sounds, bundled so
that a fresh clone plays with no Continuum install anywhere. They are not this project's
work and are not covered by its GPL licence;
[assets/classic/README.md](../assets/classic/README.md) says what they are and whose. If you
have an install of your own, `--continuum-dir` uses it instead: `oss-assets` reads
Continuum's `.bm2` and `.wa2` containers as well as `.bmp`, `.png`, `.jpg`, `.gif` and
`.wav`.

## LVZ

Online, an arena's LVZ files — zone graphics: map and screen objects, images, animations and
the server's toggles for them — are downloaded and cached along with the map. Offline you can
point at one directly:

```sh
oss-client --sandbox path/to/map.lvl --lvz path/to/art.lvz
```

`--lvz` is repeatable and also works in a zone, on top of whatever the arena sends.
