//! `oss-pack`: make, check, zip and try out Open SubSpace client packs. See
//! `--help`, and `docs/packs.md` for a walk through.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use oss_pack::{Problem, Script, templates};
use oss_sandbox::client::Player;

const HELP: &str = "\
Make, check, zip and try out Open SubSpace client packs.

Usage:
  oss-pack new <template> <dir> [--id <pack_id>]
  oss-pack validate <dir|zip>
  oss-pack pack <dir> [-o <file.zip>]
  oss-pack pack sign <pack.zip> (--key <file> | --key-env <VAR>) [-o <file.pack.sig>]
  oss-pack pack verify <pack.zip> [--sig <file>] --trust <key> [--trust <key>]...
  oss-pack pack verify <bundle.feature.zip> --trust <key> [--trust <key>]...
  oss-pack stubs <dir> [--server]
  oss-pack run <dir|zip> [--key <secs>:<key>]... [--ext <secs>:<hex>]... [--me <x,y,ship,freq>]
                [--player <name,x,y,ship,freq>]... [--arena <name>] [--duration <secs>]
  oss-pack run <dir|zip> --server <host:port> [--key <secs>:<key>]... [--duration <secs>]
                         [--name <name>] [-- <oss-bot options>]
  oss-pack feature build <dir> [--pack <dir|zip> [--pack-sig <file>]] [-o <out>] [--key <file> | --key-env <VAR>]
  oss-pack feature check <bundle> [--sig <file>] [--trust <key>]...
  oss-pack feature sign <bundle> (--key <file> | --key-env <VAR>) [-o <file.sig>]
  oss-pack feature keygen <file>
  oss-pack help [<command>]

Commands:
  new        Make a new pack folder from a template
  validate   Check a pack folder or zip exactly as the client checks it
  pack       Fill in [files] in manifest.toml and write the pack's zip
  stubs      Write the API stubs an editor completes from (new does this too)
  run        Run the pack's script: offline, or in a bot connected to a zone
  feature    Build, check and sign feature bundles: a server module and its pack

Templates:
{templates}

A first pack, start to finish:
  oss-pack new blank my-pack          make my-pack/ with manifest.toml and scripts/main.lua
  oss-pack validate my-pack           check it (again after every edit)
  oss-pack run my-pack --key 1:F8     try the script: press F8 one second in
  oss-pack pack my-pack               write my-pack-0.1.0.zip, ready for a zone

`oss-pack help <command>` says more about each one.";

const HELP_NEW: &str = "\
Usage: oss-pack new <template> <dir> [--id <pack_id>]

Makes the folder <dir> (it must not exist yet, or be empty) and copies the
template into it: manifest.toml, scripts/main.lua, and the template's sounds
or images. The new pack is valid as it is; change it from there.

The pack's id (pack_id in manifest.toml) is the folder's name in lower case,
with anything other than letters, digits, '.', '_' and '-' turned into '-'.
Give --id to choose another. Edit name, description and authors in
manifest.toml before you share the pack.

The new manifest.toml has no [files] table: a folder you are working on does
not need one. `oss-pack pack` fills it in when it writes the zip.

It also writes .luarc.json and .luals/, so an editor with the Lua language
server (in VS Code, the \"Lua\" extension, sumneko.lua) completes and explains
the pack API: hooks, oss.*, drawing, events. They are hidden files, so
`pack` leaves them out of the zip. `oss-pack stubs` refreshes them.

Templates:
{templates}";

const HELP_VALIDATE: &str = "\
Usage: oss-pack validate <dir|zip>

Checks a pack with the client's own checks: the ones a downloaded pack goes
through, which follow the pack-format page of the extension spec and pass its
conformance vectors. A zip is checked as a download; a folder as the client
checks `--pack <dir>`, where [files] may be left out but must be right when
it is there.

A pack that passes is one the client loads. Otherwise it prints the first
problem found, as one line: the file it is in, then what is wrong with it
(naming the field, for a problem in manifest.toml), for example

  my-pack/manifest.toml: version \"1.0\" is not a version like \"1.0.0\" (each part at most 65535).

Exit status: 0 valid, 1 not.";

const HELP_PACK: &str = "\
Usage: oss-pack pack <dir> [-o <file.zip>]
  oss-pack pack sign <pack.zip> (--key <file> | --key-env <VAR>) [-o <file.pack.sig>]
  oss-pack pack verify <pack.zip> [--sig <file>] --trust <key> [--trust <key>]...
  oss-pack pack verify <bundle.feature.zip> --trust <key> [--trust <key>]...

sign writes <pack_id>-<version>.pack.sig beside the zip using a feature
signing key. verify checks that file (or --sig) against the --trust public
keys (64 hex digits each). Given a feature bundle (a .feature.zip),
verify checks the pack signature the bundle carries,
pack/<pack_id>-<version>.pack.sig, against the pack in it. To pack a folder
named sign or verify, write it as ./sign or ./verify.

Packing a folder writes the pack's zip, ready to put in a zone's packs/ folder:

  1. lists every file with its SHA-256 in the [files] table of
     <dir>/manifest.toml (and saves that manifest.toml, if it changed);
  2. writes the zip, by default <pack_id>-<version>.zip in the current
     folder, the name a zone's packs/ folder uses;
  3. checks the zip exactly as the client checks a download, and writes
     nothing if it fails.

Hidden files and folders (names starting with '.', such as .DS_Store or
.git) are left out. The same files always make the same zip, byte for byte,
so the pack's identity (the zip's SHA-256, printed at the end) only changes
when a file does.

Options:
  -o, --output <file.zip>   Where to write the zip

Exit status: 0 written, 1 not.";

const HELP_STUBS: &str = "\
Usage: oss-pack stubs <dir> [--server]

Writes the API stubs the Lua language server completes from into <dir>/.luals/
(replacing older ones, so a pack made before an API change gets the new one),
and <dir>/.luarc.json, which points the language server at them, unless the
folder already has one. `oss-pack new` does this for every new pack.

Open the folder in an editor with the Lua language server (in VS Code, the
\"Lua\" extension, sumneko.lua) and it completes and documents the hooks, the
oss table, drawing, input and events, and flags a misspelt name.

  --server   The server module API (on, server, store) instead of the client
             pack API, for a zone's Lua module folder.

Exit status: 0 written, 1 not.";

const HELP_RUN: &str = "\
Usage: oss-pack run <dir|zip> [options]

Runs the pack's entry script in the client's sandbox, headless, after
checking the pack as `validate` does. Everything the script does is printed
as a line: what it prints, the DATA it sends the zone, the sounds it plays
and the errors it hits. Its draw hooks run 10 times a second on a 1024x768
screen. Offline, what each draws is printed when it changes; nothing is
shown either way: use the client (oss-client --pack <dir>) to see the pack.

Without --server it runs offline for a few seconds. Keys are pressed at the
times given, and --ext hands the script DATA as if the zone had sent it:

  oss-pack run my-menu --key 1:F3 --key 1.5:2 --ext 2:02020700

Offline there is no game unless you give one: --me is the player
(oss.me(), pid 0, named by --name), each --player another player in view
(pids 1, 2, ...), and --arena the arena it starts in (on_arena_enter):

  oss-pack run my-hud --me 8192,8192,1,0 --player Rival,8300,8150,3,1 --arena 0

With --server it starts oss-bot, which logs in to the zone, enters an arena
and runs the pack there; its DATA reaches the zone when the zone offers a
pack with the same pack_id (any version), on that pack's index. A pack the
zone does not offer still runs, but its DATA goes nowhere. The pack sees the
bot as oss.me() and, in view, every player in a ship whose position the bot
knows, except cloaked players and the dead. The bot does not print what the
pack draws: give it --draw-log <file> after -- to have each changed drawing
written to that file as a JSON line. The bot runs until --duration or Ctrl+C:

  oss-pack run my-menu --server 127.0.0.1:5000 --key 3:F3 --key 3.5:2
  oss-pack run my-hud --server 127.0.0.1:5000 -- --draw-log /tmp/hud.jsonl

Options:
  --key <secs>:<key>   Press a key that many seconds in, e.g. 1.5:F3 (repeatable).
                       Digits reach every pack; other keys only a pack that
                       bound them with oss.bind_key.
  --ext <secs>:<hex>   Offline only: DATA from the zone at that time, in hex,
                       e.g. 2:02020700 (repeatable)
  --me <x,y,ship,freq> Offline only: the player, in world pixels, ship 0-7
                       (8 spectates) and frequency
  --player <name,x,y,ship,freq>
                       Offline only: another player in view (repeatable)
  --arena <name>       Offline only: start in this arena
  --duration <secs>    How long to run (offline default: 2 seconds after the
                       last --key or --ext, at least 3)
  --server <host:port> Connect to this zone (a local oss-server, say) in a bot
  --name <name>        The bot's login name (default oss-pack); it creates
                       the name if the zone does not know it. Offline, the
                       name --me has
  -- <options>         Everything after -- goes to oss-bot as it is, e.g.
                       -- --arena 2. Give the bot's password in
                       $OSS_BOT_PASSWORD rather than -- --password, which
                       other users can see in the process list (the
                       \"Starting\" line shows it as ***)

oss-bot is looked for in $OSS_BOT, then beside oss-pack, then on the PATH;
`cargo build -p oss-bot` puts it beside oss-pack.

Exit status: 0 the script ran without errors, 1 it did not, or the pack is
not valid.";

const HELP_FEATURE: &str = "\
Usage:
  oss-pack feature build <dir> [--pack <dir|zip> [--pack-sig <file>]] [-o <out>] [--key <file> | --key-env <VAR>]
  oss-pack feature check <bundle> [--sig <file>] [--trust <key>]...
  oss-pack feature sign <bundle> (--key <file> | --key-env <VAR>) [-o <file.sig>]
  oss-pack feature keygen <file>

A feature bundle is what a zone owner installs as one thing: a server module
(Lua) that runs the rules, the client pack that shows them, or both, with
one version, what the feature needs from the zone and what it may do there.
It follows the feature-bundle page of the extension spec, and these checks
pass its conformance vectors: the same checks a catalogue and a zone run.

build   Makes <id>-<version>.feature.zip from a feature folder:

          feature.toml            the bundle's manifest (id, version, name,
                                  summary, license, [requires], [uses], ...)
          module.toml, main.lua   the module, if it has one
          scripts/                the module's other scripts
          npcs/, loot/, quests/, places.toml, rewards.toml, spawners.toml
                                  an NPC pack's files (kind = \"npcs\")
          arena/                  a mode's map (.lvl) and level files (.lvz)
          graphics/               graphics slots' stock pictures (.png, .bmp)
          README.md, CHANGELOG.md, media/   shown by a catalogue

        --pack gives the pack, as a folder (packed as `oss-pack pack` packs
        it) or a zip (used unchanged). build writes the pack's id, version
        and SHA-256 into feature.toml's pack table, and saves feature.toml if
        that changed it. The bundle is checked as `check` checks it, and
        nothing is written if it fails. The same files always make the same
        bundle, byte for byte. -o is the file to write, or a folder to write
        it in (default: the current folder). With a key, it signs the bundle
        as `sign` does.

        --pack-sig puts the pack's own signature into the bundle, unchanged,
        as pack/<pack_id>-<version>.pack.sig, so that it travels with the
        bundle to the zones that install it. It must be this pack's
        signature by the key it names (as `pack sign` writes it), or nothing
        is written: [bad_signature_file] or [bad_signature]. Which keys to
        trust stays the client's choice.

check   Runs the spec's checks on a bundle, in the spec's order, and reports
        the first problem with the spec's code in brackets: the archive, the
        layout, feature.toml, server/module.toml against the module manifest
        rules, the embedded pack against the pack format, an NPC pack's files
        against the NPC page, and arena/ files as the zone link checks them.
        Then it compiles every script in server/ (code [syntax]). With --sig,
        or --trust (which reads <bundle>.sig beside a .feature.zip), it checks
        the signature too: against the --trust keys (64 hex digits, any
        case), or, with none, only that it is a valid signature by the key it
        names. A bundle carrying its pack's signature shows it, and whether it
        verifies, as a zone would check it; it never makes a bundle invalid
        (`oss-pack pack verify <bundle> --trust <key>` checks it against keys
        you trust).

sign    Writes the detached signature <id>-<version>.feature.sig beside the
        bundle (or at -o): an Ed25519 signature of the bundle's SHA-256, so
        signing never changes the bundle. Zones install only bundles signed
        by a key in their [Features] Keys. A bundle with a pack also gets
        the pack's own signature, <pack_id>-<version>.pack.sig, beside the
        bundle's (the same key, over the pack archive's SHA-256). A bundle
        that carries its pack's signature gets that file beside it instead,
        byte for byte, never one by this key (none if it does not verify).

keygen  Makes a new secret key in <file>, readable only by you (it never
        replaces a file), and prints its public key: the one zones trust.

The secret key is never given on the command line. --key reads a key file
that only its owner can read (on Unix it refuses a link, another user's file,
or one others can read; on Windows it makes no such check, so keep the file
in a folder only you can open); --key-env reads the environment variable <VAR>,
for CI, filled from the CI's secret store. Never commit a secret key: a
key in a repository is a key anyone can sign with.

Exit status: 0 done or valid, 1 not.";

fn template_list() -> String {
    templates::TEMPLATES
        .iter()
        .map(|t| format!("  {:<12}{}", t.name, t.about))
        .collect::<Vec<_>>()
        .join("\n")
}

fn help(text: &str) -> String {
    text.replace("{templates}", &template_list())
}

/// A command-line mistake: the message and the help to show with it.
struct Usage(String, &'static str);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match dispatch(&args) {
        Ok(code) => code,
        Err(Usage(msg, text)) => {
            eprintln!("error: {msg}\n\n{}", help(text));
            ExitCode::from(2)
        }
    }
}

fn dispatch(args: &[String]) -> Result<ExitCode, Usage> {
    let Some((cmd, rest)) = args.split_first() else {
        println!("oss-pack {}\n{}", env!("CARGO_PKG_VERSION"), help(HELP));
        return Ok(ExitCode::SUCCESS);
    };
    let text = match cmd.as_str() {
        "new" => HELP_NEW,
        "validate" => HELP_VALIDATE,
        "pack" => HELP_PACK,
        "stubs" => HELP_STUBS,
        "run" => HELP_RUN,
        "feature" => HELP_FEATURE,
        "-h" | "--help" | "help" => {
            let text = match rest.first().map(String::as_str) {
                None => HELP,
                Some("new") => HELP_NEW,
                Some("validate") => HELP_VALIDATE,
                Some("pack") => HELP_PACK,
                Some("stubs") => HELP_STUBS,
                Some("run") => HELP_RUN,
                Some("feature") => HELP_FEATURE,
                Some(other) => return Err(Usage(format!("there is no command {other}"), HELP)),
            };
            println!("{}", help(text));
            return Ok(ExitCode::SUCCESS);
        }
        "-V" | "--version" => {
            println!("oss-pack {}", env!("CARGO_PKG_VERSION"));
            return Ok(ExitCode::SUCCESS);
        }
        other => return Err(Usage(format!("there is no command {other}"), HELP)),
    };
    if rest.iter().any(|a| a == "-h" || a == "--help") && !rest.iter().any(|a| a == "--") {
        println!("{}", help(text));
        return Ok(ExitCode::SUCCESS);
    }
    match cmd.as_str() {
        "new" => new(rest),
        "validate" => validate(rest),
        "pack" => pack(rest),
        "stubs" => stubs(rest),
        "feature" => feature(rest),
        _ => run(rest),
    }
}

/// Prints `p` (and its hint) and gives the failing exit status.
fn fail(p: &Problem) -> ExitCode {
    eprintln!("error: {p}");
    if let Some(h) = &p.hint {
        eprintln!("  {h}");
    }
    ExitCode::FAILURE
}

/// The positional arguments, and the `--flag value` pairs.
type Split = (Vec<String>, Vec<(String, String)>);

/// Splits `args` into the positional ones and `--flag value` pairs, for the
/// flags in `takes_value`; anything else starting with `-` is a mistake.
fn split(args: &[String], takes_value: &[&str], text: &'static str) -> Result<Split, Usage> {
    let mut plain = Vec::new();
    let mut flags = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if takes_value.contains(&a.as_str()) {
            let v = it
                .next()
                .ok_or_else(|| Usage(format!("{a} needs a value"), text))?;
            flags.push((a.clone(), v.clone()));
        } else if a.starts_with('-') && a.len() > 1 {
            return Err(Usage(format!("unknown option {a}"), text));
        } else {
            plain.push(a.clone());
        }
    }
    Ok((plain, flags))
}

fn new(args: &[String]) -> Result<ExitCode, Usage> {
    let (plain, flags) = split(args, &["--id"], HELP_NEW)?;
    let [template, dir] = plain.as_slice() else {
        return Err(Usage("new takes a template and a folder".into(), HELP_NEW));
    };
    let Some(t) = templates::find(template) else {
        return Err(Usage(format!("there is no template {template}"), HELP_NEW));
    };
    let dir = PathBuf::from(dir);
    let id = match flags.last() {
        Some((_, id)) => id.clone(),
        None => match oss_pack::pack_id_for(&dir) {
            Some(id) => id,
            None => {
                return Err(Usage(
                    format!(
                        "no pack id can be made from the folder name {}; give one with --id",
                        dir.display()
                    ),
                    HELP_NEW,
                ));
            }
        },
    };
    match oss_pack::new_pack(t, &dir, &id) {
        Ok(files) => {
            println!(
                "Made pack {id} in {} from the {} template:",
                dir.display(),
                t.name
            );
            for f in files {
                println!("  {}", f.display());
            }
            println!(
                "Next: edit {}, then `oss-pack validate {}`.",
                dir.join("manifest.toml").display(),
                dir.display()
            );
            Ok(ExitCode::SUCCESS)
        }
        Err(p) => Ok(fail(&p)),
    }
}

fn stubs(args: &[String]) -> Result<ExitCode, Usage> {
    let server = args.iter().any(|a| a == "--server");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--server").cloned().collect();
    let (plain, _) = split(&rest, &[], HELP_STUBS)?;
    let [dir] = plain.as_slice() else {
        return Err(Usage("stubs takes one folder".into(), HELP_STUBS));
    };
    let kind = if server {
        oss_pack::luals::Kind::Server
    } else {
        oss_pack::luals::Kind::Client
    };
    let dir = PathBuf::from(dir);
    match oss_pack::luals::write(&dir, kind) {
        Ok(files) => {
            let api = if server {
                "server module"
            } else {
                "client pack"
            };
            println!("Wrote the {api} API stubs in {}:", dir.display());
            for f in files {
                println!("  {}", f.display());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(p) => Ok(fail(&p)),
    }
}

fn summary(path: &Path, pack: &oss_session::pack::Pack) -> String {
    let m = &pack.manifest;
    let entry = pack
        .entry
        .as_deref()
        .map_or("no script".to_string(), |e| format!("entry {e}"));
    format!(
        "{}: valid pack {} {} (\"{}\"), {} file(s), {entry}",
        path.display(),
        m.pack_id,
        m.version,
        m.name,
        pack.files.len()
    )
}

fn validate(args: &[String]) -> Result<ExitCode, Usage> {
    let (plain, _) = split(args, &[], HELP_VALIDATE)?;
    let [path] = plain.as_slice() else {
        return Err(Usage(
            "validate takes one pack folder or zip".into(),
            HELP_VALIDATE,
        ));
    };
    let path = PathBuf::from(path);
    match oss_pack::validate(&path) {
        Ok(pack) => {
            println!("{}", summary(&path, &pack));
            for note in oss_pack::ship_sheet_notes(&pack) {
                println!("  {note}");
            }
            for note in layout_notes(&pack.manifest) {
                println!("  {note}");
            }
            for note in hud_notes(&pack.manifest) {
                println!("  {note}");
            }
            if let Some(sha) = pack.archive_sha256 {
                println!(
                    "  identity (the zip's SHA-256): {}",
                    oss_session::pack::hex(&sha)
                );
            } else if pack.manifest.files.is_none() {
                println!(
                    "  [files] is not filled in yet; `oss-pack pack {}` does that when it writes the zip.",
                    path.display()
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(p) => Ok(fail(&p)),
    }
}

/// What `[[hud_slot]]` and `[[hud_panel]]` (pack-format 0.13.0) ask for, and
/// a warning for each entry the client skips: a bad entry leaves the pack
/// valid, and its other entries still apply.
fn hud_notes(m: &oss_session::pack::Manifest) -> Vec<String> {
    let mut out = Vec::new();
    let hud = &m.hud;
    if !hud.slots.is_empty() {
        let names: Vec<&str> = hud.slots.iter().map(|(s, _)| s.name()).collect();
        out.push(format!("HUD slots: {}", names.join(", ")));
    }
    if !hud.panels.is_empty() {
        let names: Vec<&str> = hud.panels.iter().map(|p| p.name.as_str()).collect();
        out.push(format!("HUD panels: {}", names.join(", ")));
    }
    for p in &hud.problems {
        let at = p.at.as_deref().unwrap_or("hud_slot");
        out.push(format!(
            "warning: {at}: {} [{}] The pack stays valid; the client skips this entry.",
            p.message, p.code
        ));
    }
    out
}

/// What `[[layout]]` (pack-format 0.4.0) offers, or why it offers nothing: a
/// bad table leaves the pack valid, so this is a warning for the author.
fn layout_notes(m: &oss_session::pack::Manifest) -> Vec<String> {
    if let Some(p) = &m.layout_problem {
        let at = p.at.as_deref().unwrap_or("layout");
        return vec![format!(
            "warning: {at}: {} [{}] The pack stays valid, but offers no layouts until this is fixed.",
            p.message, p.code
        )];
    }
    match m.layouts.split_first() {
        None => Vec::new(),
        Some((first, rest)) => {
            let mut ids = vec![format!("{} (the default)", first.id)];
            ids.extend(rest.iter().map(|l| l.id.clone()));
            vec![format!("layouts: {}", ids.join(", "))]
        }
    }
}

fn pack(args: &[String]) -> Result<ExitCode, Usage> {
    match args.split_first() {
        Some((cmd, rest)) if cmd == "sign" => return archive_sign(rest, true),
        Some((cmd, rest)) if cmd == "verify" => return pack_verify(rest),
        _ => {}
    }
    let (plain, flags) = split(args, &["-o", "--output"], HELP_PACK)?;
    let [dir] = plain.as_slice() else {
        return Err(Usage("pack takes one pack folder".into(), HELP_PACK));
    };
    let dir = PathBuf::from(dir);
    let packed = match oss_pack::pack_dir(&dir) {
        Ok(p) => p,
        Err(p) => return Ok(fail(&p)),
    };
    let out = flags
        .last()
        .map(|(_, o)| PathBuf::from(o))
        .unwrap_or_else(|| PathBuf::from(oss_pack::zip_name(&packed.pack)));
    if packed.manifest_changed {
        let manifest = dir.join("manifest.toml");
        if let Err(e) = std::fs::write(&manifest, &packed.manifest) {
            return Ok(fail(&Problem {
                file: manifest.display().to_string(),
                message: format!("Could not save [files] in it: {e}."),
                hint: None,
            }));
        }
        println!("Filled in [files] in {}.", manifest.display());
    }
    if let Err(e) = std::fs::write(&out, &packed.zip) {
        return Ok(fail(&Problem {
            file: out.display().to_string(),
            message: format!("Could not write the zip: {e}."),
            hint: None,
        }));
    }
    for s in &packed.skipped {
        println!("Left out hidden {s}.");
    }
    for note in layout_notes(&packed.pack.manifest) {
        println!("  {note}");
    }
    for note in hud_notes(&packed.pack.manifest) {
        println!("  {note}");
    }
    println!(
        "Wrote {} ({} bytes): pack {} {}, {} file(s).",
        out.display(),
        packed.zip.len(),
        packed.pack.manifest.pack_id,
        packed.pack.manifest.version,
        packed.pack.files.len()
    );
    println!(
        "  identity (the zip's SHA-256): {}",
        oss_session::pack::hex(&oss_session::pack::sha256(&packed.zip))
    );
    Ok(ExitCode::SUCCESS)
}

fn feature(args: &[String]) -> Result<ExitCode, Usage> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(Usage(
            "feature takes build, check, sign or keygen".into(),
            HELP_FEATURE,
        ));
    };
    match sub.as_str() {
        "build" => feature_build(rest),
        "check" => feature_check(rest),
        "sign" => archive_sign(rest, false),
        "keygen" => feature_keygen(rest),
        other => Err(Usage(
            format!("feature has no command {other}"),
            HELP_FEATURE,
        )),
    }
}

/// The secret key from `--key` or `--key-env`, if one was given.
fn secret_from(
    help: &'static str,
    flags: &[(String, String)],
) -> Result<Option<Result<[u8; 32], String>>, Usage> {
    let given: Vec<&(String, String)> = flags
        .iter()
        .filter(|(f, _)| f == "--key" || f == "--key-env")
        .collect();
    match given.as_slice() {
        [] => Ok(None),
        [(f, v)] if f == "--key" => Ok(Some(oss_pack::sign::read_secret(
            oss_pack::sign::SecretFrom::File(Path::new(v)),
        ))),
        [(_, v)] => Ok(Some(oss_pack::sign::read_secret(
            oss_pack::sign::SecretFrom::Env(v),
        ))),
        _ => Err(Usage("give one key: --key or --key-env, once".into(), help)),
    }
}

fn write_or_fail(path: &Path, data: &[u8], what: &str) -> Result<(), ExitCode> {
    std::fs::write(path, data).map_err(|e| {
        fail(&Problem {
            file: path.display().to_string(),
            message: format!("Could not write {what}: {e}."),
            hint: None,
        })
    })
}

/// The `--key` file, if the key came from one.
fn key_file(flags: &[(String, String)]) -> Option<PathBuf> {
    flags
        .iter()
        .rev()
        .find(|(f, _)| f == "--key")
        .map(|(_, v)| PathBuf::from(v))
}

/// Refuses an output path that is one of the files in `keep` (the key file,
/// the archive signed): writing there would destroy it. Files are compared
/// by identity, not by name, so a link to one of them (a hard link too) is
/// refused as well. A path not there yet is none of them.
fn refuse_clobber(out: &Path, keep: &[PathBuf]) -> Result<(), ExitCode> {
    for k in keep {
        if same_file::is_same_file(out, k).unwrap_or(false) {
            return Err(fail(&Problem {
                file: out.display().to_string(),
                message: format!(
                    "Not written: that is {}, and writing here would replace it.",
                    k.display()
                ),
                hint: Some("Give -o a different file.".into()),
            }));
        }
    }
    Ok(())
}

/// Whether two output paths are one file: the same file now (a link
/// included), or the same path once made absolute, for files not there yet.
fn same_path(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
        || matches!(
            (std::path::absolute(a), std::path::absolute(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Where a bundle's embedded pack, at `pack_path` in the bundle
/// (`pack/<pack_id>-<version>.zip`), gets its signature beside the bundle's
/// signature `out`: `<pack_id>-<version>.pack.sig`.
fn pack_sig_path(pack_path: &str, out: &Path) -> Result<PathBuf, String> {
    let file = Path::new(pack_path)
        .file_name()
        .ok_or_else(|| format!("the bundle's pack has no file name: {pack_path}"))?;
    Ok(out.with_file_name(file).with_extension("pack.sig"))
}

fn sign_to(
    secret: &[u8; 32],
    bundle: &oss_pack::feature::Bundle,
    out: &Path,
    keep: &[PathBuf],
) -> Result<(), ExitCode> {
    refuse_clobber(out, keep)?;
    let sig = oss_pack::sign::sign(&bundle.archive_sha256, secret);
    let mut names = out.display().to_string();
    let mut carried = None;
    if let Some(pack) = &bundle.pack {
        let path = pack_sig_path(&pack.path, out).map_err(|e| {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        })?;
        if path == out {
            eprintln!("error: the bundle and pack signatures need different paths");
            return Err(ExitCode::FAILURE);
        }
        // A bundle that carries its pack's signature (feature-bundle 0.13.0)
        // keeps that signer's file: beside it goes the same file, byte for
        // byte, never one signed with this key, so a signer's .pack.sig given
        // to --pack-sig is never written over with another.
        match bundle.pack_signature() {
            oss_pack::feature::PackSignature::None => {
                refuse_clobber(&path, keep)?;
                let pack_sig = oss_pack::sign::sign_pack(&pack.archive_sha256, secret);
                write_or_fail(&path, pack_sig.as_bytes(), "the pack signature")?;
                names.push_str(&format!(" and {}", path.display()));
            }
            oss_pack::feature::PackSignature::Verified { text, key } => {
                if std::fs::read(&path).ok().as_deref() != Some(text.as_bytes()) {
                    refuse_clobber(&path, keep)?;
                    write_or_fail(&path, text.as_bytes(), "the pack signature")?;
                }
                carried = Some(format!(
                    "Beside it: {}, the pack signature the bundle carries (key {}).",
                    path.display(),
                    oss_session::pack::hex(&key)
                ));
            }
            oss_pack::feature::PackSignature::Fails(bad) => {
                carried = Some(format!(
                    "No pack signature written: the one the bundle carries does not verify ({} [{}]).",
                    bad.message, bad.code
                ));
            }
        }
    }
    write_or_fail(out, sig.as_bytes(), "the signature")?;
    println!(
        "Signed: {names} (key {}).",
        oss_session::pack::hex(&oss_pack::sign::public_key(secret))
    );
    if let Some(c) = carried {
        println!("{c}");
    }
    Ok(())
}

fn feature_build(args: &[String]) -> Result<ExitCode, Usage> {
    let (plain, flags) = split(
        args,
        &[
            "--pack",
            "--pack-sig",
            "-o",
            "--output",
            "--key",
            "--key-env",
        ],
        HELP_FEATURE,
    )?;
    let [dir] = plain.as_slice() else {
        return Err(Usage(
            "feature build takes one feature folder".into(),
            HELP_FEATURE,
        ));
    };
    let flag = |names: &[&str]| {
        flags
            .iter()
            .rev()
            .find(|(f, _)| names.contains(&f.as_str()))
            .map(|(_, v)| PathBuf::from(v))
    };
    let secret = match secret_from(HELP_FEATURE, &flags)? {
        None => None,
        Some(Ok(s)) => Some(s),
        Some(Err(e)) => {
            eprintln!("error: {e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let dir = PathBuf::from(dir);
    let pack = flag(&["--pack"]);
    let pack_sig = flag(&["--pack-sig"]);
    if pack_sig.is_some() && pack.is_none() {
        return Err(Usage(
            "--pack-sig needs --pack: it is the signature of that pack".into(),
            HELP_FEATURE,
        ));
    }
    let built = match oss_pack::feature_dir::build_with(&dir, pack.as_deref(), pack_sig.as_deref())
    {
        Ok(b) => b,
        Err(p) => return Ok(fail(&p)),
    };
    let out =
        oss_pack::feature_dir::output_path(flag(&["-o", "--output"]).as_deref(), &built.bundle);
    // The bundle may not land on a pack zip given with --pack, nor on the
    // pack signature given with --pack-sig; signing, it and its signatures
    // may not land on the key file either, nor on each other. Checked before
    // anything is written, the bundle included. Writing over an earlier build
    // of the same bundle is a rebuild, and allowed. The pack signature beside
    // a bundle that carries one is the carried file, byte for byte, so it may
    // be the --pack-sig input itself (sign_to leaves an identical file alone).
    let mut keep: Vec<PathBuf> = pack.iter().filter(|p| p.is_file()).cloned().collect();
    let pack_sig_input: Vec<PathBuf> = pack_sig.iter().filter(|p| p.is_file()).cloned().collect();
    let mut outs = vec![out.clone()];
    let mut pack_out = None;
    if secret.is_some() {
        keep.extend(key_file(&flags));
        let sig = oss_pack::feature_dir::sig_path(&out);
        if let Some(pack) = &built.bundle.pack {
            match pack_sig_path(&pack.path, &sig) {
                Ok(path) => {
                    pack_out = Some(path.clone());
                    outs.push(path);
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    return Ok(ExitCode::FAILURE);
                }
            }
        }
        outs.insert(1, sig);
    }
    for o in &outs {
        let mut kept = keep.clone();
        if pack_out.as_ref() != Some(o) {
            kept.extend(pack_sig_input.iter().cloned());
        }
        if let Err(c) = refuse_clobber(o, &kept) {
            return Ok(c);
        }
    }
    for (i, a) in outs.iter().enumerate() {
        if let Some(b) = outs[i + 1..].iter().find(|b| same_path(a, b)) {
            return Ok(fail(&Problem {
                file: a.display().to_string(),
                message: format!(
                    "Not written: {} goes there too, and one would replace the other.",
                    b.display()
                ),
                hint: Some("Give -o a different file.".into()),
            }));
        }
    }
    if built.feature_toml_changed {
        let at = dir.join("feature.toml");
        if let Err(c) = write_or_fail(&at, built.feature_toml.as_bytes(), "the pack table") {
            return Ok(c);
        }
        println!("Filled in pack in {}.", at.display());
    }
    if let Err(c) = write_or_fail(&out, &built.zip, "the bundle") {
        return Ok(c);
    }
    for s in &built.skipped {
        println!("Left out hidden {s}.");
    }
    let f = &built.bundle.feature;
    println!(
        "Wrote {} ({} bytes): feature {} {}.",
        out.display(),
        built.zip.len(),
        f.id,
        f.version
    );
    print_bundle(&built.bundle);
    if let Some(secret) = secret
        && let Err(c) = sign_to(
            &secret,
            &built.bundle,
            &oss_pack::feature_dir::sig_path(&out),
            &[key_file(&flags), Some(out.clone())]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>(),
        )
    {
        return Ok(c);
    }
    Ok(ExitCode::SUCCESS)
}

fn print_bundle(b: &oss_pack::feature::Bundle) {
    if let Some(m) = &b.module {
        println!("  module {} {}, server API {}", m.id, m.version, m.api);
    }
    if let Some(p) = &b.pack {
        println!(
            "  pack {}, identity {}",
            p.path,
            oss_session::pack::hex(&p.archive_sha256)
        );
    }
    match (b.pack_signature(), b.feature.pack_sig_path()) {
        (oss_pack::feature::PackSignature::Verified { key, .. }, Some(at)) => println!(
            "  pack signature {at}, by key {} (it verifies; trusting that key is the client's choice)",
            oss_session::pack::hex(&key)
        ),
        (oss_pack::feature::PackSignature::Fails(bad), Some(at)) => println!(
            "  pack signature {at} does not verify: {} [{}]. A zone installs the pack as unsigned.",
            bad.message, bad.code
        ),
        _ => {}
    }
    if let Some(n) = &b.npc_pack {
        println!(
            "  NPC pack ({}): {} NPCs, {} quests",
            if n.hooks { "with hooks" } else { "data-only" },
            n.npcs.len(),
            n.quests.len()
        );
    }
    println!(
        "  identity (the bundle's SHA-256): {}",
        oss_session::pack::hex(&b.archive_sha256)
    );
}

fn feature_check(args: &[String]) -> Result<ExitCode, Usage> {
    let (plain, flags) = split(args, &["--sig", "--trust"], HELP_FEATURE)?;
    let [path] = plain.as_slice() else {
        return Err(Usage("feature check takes one bundle".into(), HELP_FEATURE));
    };
    let trusted = trusted_keys(&flags, HELP_FEATURE)?;
    let path = PathBuf::from(path);
    let bundle = match oss_pack::feature_dir::check_file(&path) {
        Ok(b) => b,
        Err(p) => return Ok(fail(&p)),
    };
    let f = &bundle.feature;
    println!(
        "{}: valid feature {} {} (\"{}\")",
        path.display(),
        f.id,
        f.version,
        f.name
    );
    print_bundle(&bundle);
    let sig = flags
        .iter()
        .rev()
        .find(|(f, _)| f == "--sig")
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| (!trusted.is_empty()).then(|| oss_pack::feature_dir::sig_path(&path)));
    let Some(sig) = sig else {
        return Ok(ExitCode::SUCCESS);
    };
    check_signature(&sig, &bundle.archive_sha256, trusted, false)
}

fn trusted_keys(flags: &[(String, String)], help: &'static str) -> Result<Vec<[u8; 32]>, Usage> {
    let mut trusted = Vec::new();
    for (f, v) in flags {
        if f == "--trust" {
            match oss_pack::sign::parse_key(v) {
                Some(k) => trusted.push(k),
                None => {
                    return Err(Usage(
                        format!("--trust takes a public key of 64 hex digits, not {v}"),
                        help,
                    ));
                }
            }
        }
    }
    Ok(trusted)
}

fn check_signature(
    sig: &Path,
    sha: &[u8; 32],
    trusted: Vec<[u8; 32]>,
    pack: bool,
) -> Result<ExitCode, Usage> {
    let text = match std::fs::read(sig) {
        Ok(t) => t,
        Err(e) => {
            return Ok(fail(&Problem {
                file: sig.display().to_string(),
                message: format!("Could not read the signature: {e}."),
                hint: None,
            }));
        }
    };
    check_signature_text(&sig.display().to_string(), &text, sha, trusted, pack)
}

/// [`check_signature`] of a signature file's text; `shown` is where it is.
fn check_signature_text(
    shown: &str,
    text: &[u8],
    sha: &[u8; 32],
    mut trusted: Vec<[u8; 32]>,
    pack: bool,
) -> Result<ExitCode, Usage> {
    let only_own = !pack && trusted.is_empty();
    if only_own && let Ok((k, _)) = oss_pack::sign::parse_file(text) {
        trusted.push(k);
    }
    let verify = if pack {
        oss_pack::sign::verify_pack_signature
    } else {
        oss_pack::sign::verify
    };
    match verify(sha, text, &trusted) {
        Ok(k) if only_own => {
            println!(
                "  signed by {} (a valid signature; give --trust to say whose keys to accept)",
                oss_session::pack::hex(&k)
            );
            Ok(ExitCode::SUCCESS)
        }
        Ok(k) => {
            println!("  signed by {}, a trusted key", oss_session::pack::hex(&k));
            Ok(ExitCode::SUCCESS)
        }
        Err(b) => Ok(fail(&Problem {
            file: shown.to_string(),
            message: format!("{} [{}]", b.message, b.code),
            hint: None,
        })),
    }
}

fn pack_verify(args: &[String]) -> Result<ExitCode, Usage> {
    let (plain, flags) = split(args, &["--sig", "--trust"], HELP_PACK)?;
    let [path] = plain.as_slice() else {
        return Err(Usage("pack verify takes one pack zip".into(), HELP_PACK));
    };
    let trusted = trusted_keys(&flags, HELP_PACK)?;
    if trusted.is_empty() {
        return Err(Usage("pack verify needs --trust <key>".into(), HELP_PACK));
    }
    let path = Path::new(path);
    // a feature bundle: the pack signature it carries (feature-bundle 0.13.0)
    if path.to_string_lossy().ends_with(".feature.zip") {
        if flags.iter().any(|(f, _)| f == "--sig") {
            return Err(Usage(
                "pack verify of a bundle checks the pack signature it carries; --sig is for a pack zip"
                    .into(),
                HELP_PACK,
            ));
        }
        let bundle = match oss_pack::feature_dir::check_file(path) {
            Ok(b) => b,
            Err(p) => return Ok(fail(&p)),
        };
        let (Some(pack), Some(at)) = (&bundle.pack, bundle.feature.pack_sig_path()) else {
            return Ok(fail(&Problem {
                file: path.display().to_string(),
                message: "The bundle has no pack, so it carries no pack signature.".into(),
                hint: None,
            }));
        };
        let Some(text) = bundle.files.get(&at) else {
            return Ok(fail(&Problem {
                file: path.display().to_string(),
                message: format!("The bundle carries no pack signature ({at})."),
                hint: Some(
                    "`oss-pack feature build --pack <zip> --pack-sig <file>` puts one in.".into(),
                ),
            }));
        };
        return check_signature_text(
            &format!("{}:{at}", path.display()),
            text,
            &pack.archive_sha256,
            trusted,
            true,
        );
    }
    let (sha, default) = match oss_pack::feature_dir::pack_identity(path) {
        Ok(p) => p,
        Err(p) => return Ok(fail(&p)),
    };
    let sig = flags
        .iter()
        .rev()
        .find(|(f, _)| f == "--sig")
        .map(|(_, v)| PathBuf::from(v))
        .unwrap_or(default);
    check_signature(&sig, &sha, trusted, true)
}

fn archive_sign(args: &[String], pack: bool) -> Result<ExitCode, Usage> {
    let (cmd, help) = if pack {
        ("pack sign", HELP_PACK)
    } else {
        ("feature sign", HELP_FEATURE)
    };
    let (plain, flags) = split(args, &["--key", "--key-env", "-o", "--output"], help)?;
    let [path] = plain.as_slice() else {
        return Err(Usage(format!("{cmd} takes one archive"), help));
    };
    let secret = match secret_from(help, &flags)? {
        None => {
            return Err(Usage(
                format!("{cmd} needs a key: --key <file> or --key-env <VAR>"),
                help,
            ));
        }
        Some(Ok(s)) => s,
        Some(Err(e)) => {
            eprintln!("error: {e}");
            return Ok(ExitCode::FAILURE);
        }
    };
    let path = PathBuf::from(path);
    let out = flags
        .iter()
        .rev()
        .find(|(f, _)| f == "-o" || f == "--output")
        .map(|(_, v)| PathBuf::from(v));
    let keep: Vec<PathBuf> = [key_file(&flags), Some(path.clone())]
        .into_iter()
        .flatten()
        .collect();
    if pack {
        let (sha, default) = match oss_pack::feature_dir::pack_identity(&path) {
            Ok(p) => p,
            Err(p) => return Ok(fail(&p)),
        };
        let out = out.unwrap_or(default);
        if let Err(c) = refuse_clobber(&out, &keep) {
            return Ok(c);
        }
        let sig = oss_pack::sign::sign_pack(&sha, &secret);
        if let Err(c) = write_or_fail(&out, sig.as_bytes(), "the pack signature") {
            return Ok(c);
        }
        println!(
            "Signed: {} (key {}).",
            out.display(),
            oss_session::pack::hex(&oss_pack::sign::public_key(&secret))
        );
    } else {
        let bundle = match oss_pack::feature_dir::check_file(&path) {
            Ok(b) => b,
            Err(p) => return Ok(fail(&p)),
        };
        let out = out.unwrap_or_else(|| oss_pack::feature_dir::sig_path(&path));
        if let Err(c) = sign_to(&secret, &bundle, &out, &keep) {
            return Ok(c);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn feature_keygen(args: &[String]) -> Result<ExitCode, Usage> {
    let (plain, _) = split(args, &[], HELP_FEATURE)?;
    let [path] = plain.as_slice() else {
        return Err(Usage(
            "feature keygen takes the file to write".into(),
            HELP_FEATURE,
        ));
    };
    let path = PathBuf::from(path);
    let made = oss_pack::sign::new_secret().and_then(|s| oss_pack::sign::write_secret(&path, &s));
    match made {
        Ok(public) => {
            println!(
                "Wrote a new secret key to {} (only you can read it).",
                path.display()
            );
            println!("  public key: {}", oss_session::pack::hex(&public));
            println!("Keep the file out of every repository; zones trust the public key.");
            Ok(ExitCode::SUCCESS)
        }
        Err(e) => Ok(fail(&Problem {
            file: path.display().to_string(),
            message: format!("Could not write the key: {e}."),
            hint: None,
        })),
    }
}

fn seconds(flag: &str, v: &str) -> Result<f32, Usage> {
    v.parse::<f32>()
        .ok()
        .filter(|t| t.is_finite() && *t >= 0.0)
        .ok_or_else(|| Usage(format!("{flag} must be seconds, not {v}"), HELP_RUN))
}

/// `x,y,ship,freq`, or with `named` `name,x,y,ship,freq`: a player for an
/// offline run.
fn game_player(flag: &str, v: &str, named: bool) -> Result<Player, Usage> {
    let want = if named {
        "<name,x,y,ship,freq>, e.g. Rival,8300,8150,3,1"
    } else {
        "<x,y,ship,freq>, e.g. 8192,8192,1,0"
    };
    let bad = || Usage(format!("{flag} must be {want}"), HELP_RUN);
    let mut parts: Vec<&str> = v.split(',').map(str::trim).collect();
    let name = if named {
        if parts.len() != 5 || parts[0].is_empty() {
            return Err(bad());
        }
        Some(parts.remove(0).to_string())
    } else {
        None
    };
    let [x, y, ship, freq] = parts.as_slice() else {
        return Err(bad());
    };
    let coord = |s: &str| s.parse::<f64>().ok().filter(|v| v.is_finite());
    let int = |s: &str| s.parse::<i64>().ok();
    Ok(Player {
        pid: None,
        name,
        x: Some(coord(x).ok_or_else(bad)?),
        y: Some(coord(y).ok_or_else(bad)?),
        ship: Some(int(ship).filter(|s| (0..=8).contains(s)).ok_or_else(bad)?),
        freq: Some(
            int(freq)
                .filter(|f| (0..10000).contains(f))
                .ok_or_else(bad)?,
        ),
        ..Player::default()
    })
}

/// `<secs>:<rest>`.
fn timed<'a>(flag: &str, v: &'a str, example: &str) -> Result<(f32, &'a str), Usage> {
    v.split_once(':')
        .filter(|(_, r)| !r.is_empty())
        .and_then(|(t, r)| Some((t.parse::<f32>().ok()?, r)))
        .filter(|(t, _)| t.is_finite() && *t >= 0.0)
        .ok_or_else(|| Usage(format!("{flag} must be <secs>:{example}"), HELP_RUN))
}

fn run(args: &[String]) -> Result<ExitCode, Usage> {
    let (ours, passed) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], &args[i + 1..]),
        None => (args, &[][..]),
    };
    let (plain, flags) = split(
        ours,
        &[
            "--key",
            "--ext",
            "--duration",
            "--server",
            "--name",
            "--me",
            "--player",
            "--arena",
        ],
        HELP_RUN,
    )?;
    let [path] = plain.as_slice() else {
        return Err(Usage("run takes one pack folder or zip".into(), HELP_RUN));
    };
    let path = PathBuf::from(path);
    let mut script = Script::default();
    let mut server = None;
    let mut name = "oss-pack".to_string();
    let mut me = None;
    for (flag, v) in &flags {
        match flag.as_str() {
            "--key" => {
                let (t, k) = timed(flag, v, "<key>, e.g. 1.5:F3")?;
                script.keys.push((t, k.to_string()));
            }
            "--ext" => {
                let (t, h) = timed(flag, v, "<hex>, e.g. 2:02020700")?;
                let bytes = oss_pack::parse_hex(h)
                    .ok_or_else(|| Usage(format!("--ext: {h} is not hex bytes"), HELP_RUN))?;
                script.ext.push((t, bytes));
            }
            "--duration" => script.duration = Some(seconds(flag, v)?),
            "--server" => server = Some(v.clone()),
            "--me" => me = Some(game_player(flag, v, false)?),
            "--player" => {
                let mut p = game_player(flag, v, true)?;
                p.pid = Some(script.players.len() as i64 + 1);
                script.players.push(p);
            }
            "--arena" => script.arena = Some(v.clone()),
            _ => name = v.clone(),
        }
    }
    script.me = me.map(|mut p: Player| {
        p.pid = Some(0);
        p.name = Some(name.clone());
        p
    });
    let pack = match oss_pack::validate(&path) {
        Ok(p) => p,
        Err(p) => return Ok(fail(&p)),
    };
    println!("{}", summary(&path, &pack));
    let Some(server) = server else {
        if !passed.is_empty() {
            return Err(Usage(
                "options after -- are for oss-bot, which runs only with --server".into(),
                HELP_RUN,
            ));
        }
        let ok = oss_pack::run_offline(&pack, &script, |t, line| println!("[{t:6.2}s] {line}"));
        return Ok(if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    };
    if !script.ext.is_empty() {
        return Err(Usage(
            "--ext is for offline runs; with --server the zone sends the DATA".into(),
            HELP_RUN,
        ));
    }
    if script.me.is_some() || !script.players.is_empty() || script.arena.is_some() {
        return Err(Usage(
            "--me, --player and --arena are for offline runs; with --server the zone is the game"
                .into(),
            HELP_RUN,
        ));
    }
    let mut bot_args: Vec<String> = vec![
        "--server".into(),
        server,
        "--name".into(),
        name,
        "--new-user".into(),
        "--pack".into(),
        path.display().to_string(),
    ];
    for (t, k) in &script.keys {
        bot_args.extend(["--key".into(), format!("{t}:{k}")]);
    }
    if let Some(d) = script.duration {
        bot_args.extend(["--duration".into(), d.to_string()]);
    }
    bot_args.extend(passed.iter().cloned());
    let program = bot_program();
    println!("{}", starting_line(&program, &bot_args));
    match std::process::Command::new(&program)
        .args(&bot_args)
        .status()
    {
        Ok(status) if status.success() => Ok(ExitCode::SUCCESS),
        Ok(_) => Ok(ExitCode::FAILURE),
        Err(e) => Ok(fail(&Problem {
            file: program.display().to_string(),
            message: format!(
                "Could not start oss-bot ({e}); build it with `cargo build -p oss-bot`, which puts it beside oss-pack, or set OSS_BOT to its path."
            ),
            hint: None,
        })),
    }
}

/// `$OSS_BOT`, else `oss-bot` beside this program, else `oss-bot` on the PATH.
fn bot_program() -> PathBuf {
    if let Some(p) = std::env::var_os("OSS_BOT") {
        return PathBuf::from(p);
    }
    let name = format!("oss-bot{}", std::env::consts::EXE_SUFFIX);
    std::env::current_exe()
        .ok()
        .map(|me| me.with_file_name(&name))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from(name))
}

/// The "Starting" line `run --server` prints: the bot's command line, with any
/// password shown as `***`, so it stays out of the terminal and logs.
fn starting_line(program: &Path, args: &[String]) -> String {
    let mut shown = Vec::with_capacity(args.len());
    let mut hide_next = false;
    for a in args {
        if hide_next {
            shown.push("***".to_string());
            hide_next = false;
        } else if a == "--password" {
            shown.push(a.clone());
            hide_next = true;
        } else if a.starts_with("--password=") {
            shown.push("--password=***".to_string());
        } else {
            shown.push(a.clone());
        }
    }
    format!("Starting {} {}", program.display(), shown.join(" "))
}

#[cfg(test)]
mod tests {
    use super::starting_line;
    use std::path::Path;

    fn line(args: &[&str]) -> String {
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        starting_line(Path::new("/bin/oss-bot"), &args)
    }

    #[test]
    fn the_starting_line_hides_the_password() {
        let l = line(&[
            "--server",
            "127.0.0.1:5000",
            "--name",
            "Bot",
            "--password",
            "hunter2",
            "--arena",
            "2",
        ]);
        assert_eq!(
            l,
            "Starting /bin/oss-bot --server 127.0.0.1:5000 --name Bot --password *** --arena 2"
        );
        assert!(!line(&["--password=hunter2"]).contains("hunter2"));
        assert_eq!(
            line(&["--password=hunter2"]),
            "Starting /bin/oss-bot --password=***"
        );
    }

    #[test]
    fn the_starting_line_keeps_everything_else() {
        assert_eq!(
            line(&["--name", "Bot", "--duration", "5"]),
            "Starting /bin/oss-bot --name Bot --duration 5"
        );
        // a trailing --password with no value hides nothing that isn't there
        assert_eq!(line(&["--password"]), "Starting /bin/oss-bot --password");
    }
}
