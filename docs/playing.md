# Playing

Everything the client does at the keyboard, for someone who knows SubSpace and for someone
who does not. The defaults are Continuum's, so a veteran should not have to read this.

**The keys below are those defaults.** Change one on the settings window and this page
cannot know: **F1 in the game is the one place that shows the keys you actually have**,
because it reads them out of the table rather than having them written down beside it.
That is how Continuum's own help works, and it is why this page says "the defaults"
rather than "the keys".

## The first time

**Start the client and press Enter.** On a new install the start-up screen says so at its
foot, and Enter puts you in a ship in the offline sandbox (below): the built-in map, stock
settings, no account and no server. Fly about, press **F1** for the keys, and **Esc** then
**Q** brings you back to the start-up screen.

To play a zone, type a name on that screen first. With a name, Enter plays the zone named
on the form, and **F3** lists the zones online to pick from; once you pick a zone (or type
one in), Enter asks for a name for it rather than going to the sandbox. The first zone you play is
remembered (in `login.ini` beside the settings), and from then on the start-up screen is
the ordinary one: Enter with no name asks for a name, and **F5** is still the sandbox.

Nothing of this applies when the command line names a zone, or when the settings already
give a name: then Enter plays as it always did.

## Flying

| Key | Does |
|---|---|
| Arrows | Turn and thrust |
| Shift | Afterburner |
| Ctrl | Guns |
| Tab | Bombs |
| Shift+Tab | Mines |
| Delete | Multifire |
| Esc | Menu — 1-8 change ship, S spectate, A arena list (in a zone), N zone news, B the banner editor, where you draw your banner (the picture after your name in the stat box, animated where the zone allows it) and send it; see [settings.md](settings.md), I hide or show other players' macro messages, O options, F frame rate, Q quit the game. Under those, a row for each running pack that opens a menu (E = Bots, V = Voice Menu, and so on): its letter opens that pack's menu, as the pack's own key does in flight. A pack whose key the menu already uses (the Bots pack's B is the banner), or whose key isn't a letter, is given a free letter here, from E on. The letters stay the same for the same packs, whatever order they load in and whether or not you are in a zone or have news. Past the last free letter a pack's row has no letter, but a click on it still opens the pack's menu. F2 and F12 work with it open, and so do the flying keys. With it open, F3 turns the name tags beside the ships (yours too, as in the original) on or off, F4 the radar (Alt still shows the whole map), F5 the message log (it still shows while the menu is up; the line you type stays), F6 the help ticker (a line of tips moving across the row above the messages; off by default) and F8 the engine sound, as in the original client; the menu shows each one's state, stays up, and fires no rocket, brick, decoy or thor. All five are kept in the settings file's `[display]` section |
| Enter | Send what you have typed |
| F1 | Help pages (F1 or Page Down turns the page, Page Up goes back, Esc closes). A zone that sends its own help pages, as some do inside their LVZ files, has them shown first, and this client's own page follows |
| F2 | Cycle the stat box views |
| Page Up / Page Down | Select a player in the stat box. With the menu open, one row fewer or one more in the stat box, as in the original client (kept in settings, and never more than the view fits) |
| Shift+Page Up / Page Down | Move the stat box selection a box at a time |
| [ / ] | With the menu open: change the chat tab, leaving the menu up (see [Tabs and links](#tabs-and-links)) |
| F3 | Zone browser (on the login screen) |
| F4 | Switch the start-up screen's sound between the music (Night Shift) and the shipyard ambience; clicking the credit at the bottom left does the same |
| F5 | Offline sandbox (on the login screen) |
| F6 | The banner editor (on the login screen; also its Banner entry): the same editor as Esc then B in game, saving your banner for the next zone you join; see [settings.md](settings.md) |
| F11 | Spectator mode on and off, as in Continuum (off goes back to the ship you last flew). While spectating, the flying keys move the view and the gun key follows the player ticked in the stat box |
| Print Screen | Save a screenshot (a `screenshots` folder beside the settings file) |
| F12 | Frame rate and ping; press again for the technical detail (pixel scale, how frames reach the screen, tick count), again for the net graph (ping, jitter, loss, traffic in and out, and the packets carrying positions split by encoding: original, batched or `POS_EXT`, each of which carries one or many positions; then the positions you sent per second and how often, marked "fast rate" when the zone lets you send faster than its usual rate; with the last minute as bars), and again to hide it |
| Ctrl +/- | Pixel scale |

Gamepads: left stick or D-pad steers, RT/LT thrust and reverse, bumpers afterburner, A guns,
B bombs, X mines, Y multifire. Every key and button is rebindable on the settings window
(Esc then O in the game, or F2 on the start-up screen; see [settings.md](settings.md)) or in
the settings file.

While the menu is open the whole chat log is on screen, and Ctrl+Page Up/Down or the mouse wheel over the log scroll it (this client's own; the original cannot scroll). Closing the menu goes back to the newest line.

Esc then A, or typing `?arena`, shows the zone's arenas in a box at the top of the screen,
yours first and marked `>`, each with how many are playing in it. Page Up and Page Down
choose one, Enter goes there, and a click on a row goes there too. Esc puts the list away.
The game carries on underneath, so you can still fly and type while it is up.

## Chat

There is no chat box to open. Type, and the characters go to the chat line; Enter sends it.
That is how SubSpace and Continuum work, and the original client's own help says so: "To
send a public message simply type it, then hit Enter."

One key is both a character and a game key — the backquote, which is repel. It repels while
the chat line is empty and types a backquote once there is something on the line, which is
the rule the originals use for any such key, macro keys included. Everything else that flies
the ship types nothing, so you keep flying, shooting and laying mines while you talk.
Ctrl+Backspace clears the line.

The prefixes are Continuum's:

| Type | Sends |
|---|---|
| `text` | Public |
| `'text` or `//text` | Your team |
| `"text` | The selected player's team |
| `:name:text` | Private to *name* (Tab completes it) |
| `::text` | Reply to the last private message |
| `/text` | Private to the player selected in the stat box |
| `#text` | Your squad, wherever its members are in the zone (refused, not sent, if you are in none) |
| `;text` or `;N;text` | Chat channel (the current one, or channel *N*) |
| `=N` | Change team |
| `?command` | To the server (Tab completes it, when the zone lists its commands) |

Remote players and `:#squad:name` go through the biller. Typing `::` on an empty line fills
in the last person who messaged you, and `::` again walks back through the five before them.

A zone that supports command discovery tells the client which commands you may use. Then
Tab completes a `?` or `*` command name, cycling on repeats, and a line above the chat line
shows the command's arguments and what it does as you type. Nothing is sent until you press
Enter, and a zone without the list works as before. The client keeps each zone's list
between visits, so it is there before the zone answers. A pack can show the whole list:
the example Zone Commands pack does.

### Tabs and links

These are ours; Continuum has neither.

With the menu open, `[` and `]` change the chat tab (the menu stays up; the arrows still fly): **All** (the whole log, as
Continuum shows it, and the default), **Public**, **Team**, **Private** and **Channel**. The
tab strip sits above the log while the menu is open, and stays there while any tab other
than All is chosen; a `*` marks a tab with lines you have not seen. The zone's own messages
and the client's replies show in every tab.

Every prefix above works in every tab and means the same thing. A line typed with no prefix
goes where the tab says: Team sends it as `'text`, Private as `::text` (a reply to the last
private message), Channel as `;text`. In All and Public it goes out public, as always.

`https://` addresses in the chat log are underlined and can be clicked. A click never opens
anything by itself: it asks first, with the whole address on screen, and only Y (or Enter)
opens it in your browser. N or Esc cancels. No other kind of address is ever opened.

### Commands the client answers itself

As Continuum does, a few `?commands` never reach the server:

| Command | Does |
|---|---|
| `?go [arena]` | Change arena (no argument: the public arena) |
| `?namelen N` | Width of the sender column in chat (`?namelen=N` works too: nullspace takes the space, SubSpace's own help documents the `=`) |
| `?status` | How far your ship is upgraded |
| `?ignore [name]` | Hide that player's chat (public, macro, team and private), or show it again. With no name, the player ticked in the stat box; with nobody ticked, it lists who is hidden. For this session only. Arena and zone messages are never hidden, and packs still see every line |
| `?kill` | Move kill notices from the chat to the middle of the screen (for three seconds), then to nowhere, then back. Kept in settings |
| `?news` | Open the zone news (also N in the menu). This one is ours: Continuum opens the news in a window of its own, which this client has no equivalent of |
| `?quit` | Leave the game for the login screen, the same as Q in the menu. Ours — neither the original client nor ASSS has a `?quit` |

### Leaving

Q in the menu leaves the **game**, not the program: it disconnects and puts you back on
the login screen, with the zone and name you were playing under still filled in. That is
what SubSpace and Continuum do — their Quit returns you to the front end, and only the
front end's own Quit (here, Esc on the login screen) ends the program.

Like both originals, it waits until you have half your energy back before it takes
effect, so a fight cannot be quit out of; it says `Exiting game...` while it waits, which
is the original's own wording. Spectators and a dead ship leave at once, and offline
there is nobody to dodge.

### Substitutions

Continuum's `%` substitutions work in anything you send: `%selfname`, `%tickname`, `%squad`,
`%freq`, `%bounty`, `%flags`, `%energy`, `%killed`, `%killer`, `%coord`, `%redname`,
`%redbounty`, `%redflags`.

### Macros

`[macros]` in the settings file binds a key to a line of chat:

```ini
[macros]
Ctrl+F1 = 'help at base
```

## Packs

A zone can offer packs: sounds, graphics and small scripts that add to the game, such as the
Voice Menu. The client fetches them when you connect, checks them, and keeps them in a
cache, so a pack is downloaded once and not again on the next visit or from another zone
that serves the same one.

Esc, then P, opens the **Packs** menu. It lists every pack the zone offers, and any
`--pack` you loaded, each with its name, version, authors, size and where it came from
(the cache, a download this time, or a local folder), and what it is doing:

| State | Meaning |
|---|---|
| fetching | Asked for; the zone has not sent it yet |
| on | Loaded, and its script running |
| off | You turned it off |
| stopped | Its script stopped by itself, with why (it used too much time or memory, or failed) |
| failed | It never loaded, with why: the zone could not send it, or it failed a check |

| Key | Does |
|---|---|
| Up / Down | Picks a pack |
| Enter or Space | Turns an optional pack off, or back on |
| M | Mutes the pack's sounds, or plays them again |
| L | Opens the pack's Look page (below) |
| O | Opens the Console page (below) |
| C, then C again | Empties the pack cache |
| Esc | Closes the menu |

A **required** pack cannot be turned off: the zone keeps players without it out of the
arenas that need it. Muting is yours for any pack. Both choices are kept by pack id in
`packs.txt` beside the settings file, so a pack you turned off stays off on the next
connection, and on another zone, until you turn it back on.

Emptying the cache removes the downloaded packs from disk. Packs in use keep running; the
next connection downloads what its zone offers again.

### Your own packs

Packs you keep for yourself go in the `personal-packs` folder beside the settings file: a
pack's folder, or its `.zip`. The game makes the folder if it is missing, reads it when the
game starts and again each time you open the Packs menu, and lists what it finds under
**Your packs**, last in the menu, in the order of their file names. A pack you put in
starts there and then, one you take out stops, and one you change starts again as it is
now. The group's heading names the folder and how far this zone lets your packs run. Other
files there are left alone, and a name that starts or ends with a space is refused (rename
it). Emptying the cache never touches this folder, and no zone can add to it or take from
it.

Offline, each of your packs runs. On a zone, they run only if the zone allows personal
packs, and then never under the id of one of the zone's own packs; until the zone says,
they stay off. A redirect to another zone stops them until that zone says too. Each of
your packs keeps its saved data and Look choices per zone, as the zone's packs do. One
that doesn't run here shows **off here** and why:

| Why | Meaning |
|---|---|
| this zone keeps personal packs off | The zone doesn't allow personal packs |
| this zone allows personal HUD styles only | The zone allows only HUD styles, and this pack isn't one |
| a pack of the zone's (or a `--pack`) with this id runs | That pack runs instead |
| an earlier pack in your folder has the same id | Two of your packs share an id: the first by file name runs |

A pack newly put in the folder starts on. Enter turns one off, or back on, everywhere; the
choice is kept by its file name in `packs.txt`, as `personal_off = <name>`. M (mute) and D
(clear saved data) work on one of your packs while it runs: its sounds and saved data go by
its pack id, which a zone's pack can share. Your packs
never talk to the zone: what their scripts send goes nowhere. "Show cosmetics" and "Zone
scripts" are about the zone's packs, and leave yours alone. A pack of yours that is a HUD
style runs only as your HUD style: the HUD menu's S offers it after the zone's styles, marked
"(yours)", and it runs where your packs may (a zone that allows HUD styles only runs it too).
An arena can keep your own styles off: there it stops, and it starts again where they are
allowed. Your pick is kept for each zone by the pack's file name. A pack of yours that
replaces the game's standard images (its stock sheets: ships, bombs and the like) shows them
only on your screen, and only where your packs run: offline, or in a zone that allows all
personal packs (a zone that allows HUD styles only runs it only if it is your HUD style). Of a
HUD style's stock sheets, only those that draw the HUD are used, as the style's own, ahead of
every other pack. Otherwise your pack's images come ahead of the zone's packs and the zone's own graphics;
nobody else sees them. A pack of yours with lighting lights the game for you in the same
way, ahead of the zone's packs. A cosmetic pack of yours with banners offers them to the banner
editor's From pack (B), running or not and in any zone: the one you save becomes your own
banner, which everyone sees, as if you had drawn it ([settings.md](settings.md)). Your packs'
ship visuals and ready-made banners are never shown.
The browser has no personal-packs folder.

### Look page

L on a pack opens its **Look** page: the settings of the pack's look that the pack lets you
change for yourself, to make it easier to read. These are colours, switches, sizes and volume;
everything else stays as the zone set it. Each line shows the value in effect, and `*` marks
your own. Your changes are kept on your machine for each zone (in the browser, in the page's
storage) and never sent; the pack sees them at once.

| Key | Does |
|---|---|
| Up / Down | Picks a setting |
| Left / Right | Changes it: a switch on or off, a size by 5%, volume by 10%, a colour to the next |
| 1 to 4 | On team colours: the Deuteranopia, Protanopia, Tritanopia or High contrast palette |
| Del or Backspace | Puts the setting back to the zone's |
| R, then R again | Puts every setting back to the zone's look |
| Esc | Back to the list |

![A pack's Look page, team colours set to the Deuteranopia palette](images/look-page.png)

![The same page in the browser, 640 pixels wide](images/look-page-640.png)

A pack with more settings than fit above the keys scrolls them with the pick, as the
Packs list does: `^` and `v` at the right say there are more above or below.

![A Look page with 32 settings at 640x480, scrolled to the 30th](images/look-page-scroll.png)

### Console page

O in the Packs menu opens the **Console**: what packs printed and the errors they raised, the
last 500 lines, newest at the bottom, each with the pack's name. A line too long for the screen
goes on over indented rows. It is for pack authors; a
pack's prints never appear over the game unless the client runs with `--pack-watch`.

| Key | Does |
|---|---|
| Up / Down | Scrolls a row |
| Page Up / Page Down | Scrolls a page |
| Home / End | The oldest line, the newest |
| E | Errors only, or everything again |
| Esc | Back to the list |

![The Console page at 640x480 in the browser preview: a pack that failed its checks, its long error wrapped onto a second row](images/pack-console.png)

## The zone browser

F3 on the login screen lists zones from the directory servers, with population and ping, and
the selected zone's own description underneath. **Four are configured by default** — the
game's own: `sscentral.trenchwars.org`, `sscentral.sscuservers.net`, `directory.poid.be` and
`subspace.gamespec.org`. The client asks all four at once when the login screen opens, and
again each time you press F3, and merges the zones they list. They do not all list the same
zones, and some come and go, so one that does not answer is noted under the list and the
others still fill it.

Set your own with `[directory] servers = host:port` in the settings file, or
`--directory host:port` on the command line (repeatable). **The flag adds to the file's list
rather than replacing it**, so pointing the client at a local test directory does not stop the
built-in ones being asked as well, and it is never written into the settings file.

**`[directory] servers = none` turns the zone browser off** and the client then contacts no
directory at all. An empty value brings the built-in list back.

For a local test directory, see [testing.md](testing.md).

## Replays

```sh
oss-client --server zone:5000 --name YourName --record visit.ossr
oss-client --replay visit.ossr
```

`--record` writes everything the server sent and everything the client sent, plus the map and
the LVZ files, into one `.ossr` file. `--replay` plays it back with no server at all,
spectating and following the player who recorded it. A recording that was cut short still
plays — the format is described in
[oss-core's docs/formats/replay.md](https://github.com/osubspace/oss-core/blob/main/docs/formats/replay.md).

## The offline sandbox

F5 on the login screen, Enter there on a new install with no name typed, or:

```sh
oss-client --sandbox
oss-client --sandbox path/to/map.lvl --lvz path/to/art.lvz
```

Stock settings, no server, any `.lvl` map. Useful for looking at a map, checking an LVZ file,
or trying the controls without logging in anywhere.
