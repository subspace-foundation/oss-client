//! `oss-pack feature build`, `check` and signing on invented feature folders.

use std::path::Path;

use oss_pack::feature_dir::{self, sig_path};
use oss_pack::{module_toml, sign, templates};
use oss_session::pack;

const FEATURE: &str = r#"id = "example.round-mode"
version = "0.1.0"
name = "Round mode"
summary = "Rounds with a timer on the HUD."
license = "MIT"
module = "server/"

[requires]
server_api = ">=0.4"
"#;

const MODULE: &str = r#"id = "round_mode"
name = "Round mode"
version = "0.1.0"
api = "0.4.0"
pack = "example.round-hud"

[[setting]]
key = "RoundSecs"
type = "int"
label = "Round length"
min = 60
max = 3600
default = 300
"#;

fn write(dir: &Path, rel: &str, text: &str) {
    let p = dir.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

/// A feature folder and a pack folder in `root`: `(feature, pack)`.
fn folders(root: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let feat = root.join("feat");
    write(&feat, "feature.toml", FEATURE);
    write(&feat, "module.toml", MODULE);
    write(&feat, "main.lua", "function on_load() end\n");
    write(&feat, "scripts/util.lua", "local x = 1\n");
    write(&feat, "README.md", "# Round mode\n");
    let hud = root.join("hud");
    let blank = templates::find("blank").unwrap();
    oss_pack::new_pack(blank, &hud, "example.round-hud").unwrap();
    (feat, hud)
}

#[test]
fn build_fills_in_the_pack_and_is_repeatable() {
    let tmp = tempfile::tempdir().unwrap();
    let (feat, hud) = folders(tmp.path());
    let a = feature_dir::build(&feat, Some(&hud)).unwrap();
    assert!(a.feature_toml_changed);
    let p = a.bundle.pack.as_ref().unwrap();
    assert_eq!(p.path, "pack/example.round-hud-0.1.0.zip");
    assert!(a.feature_toml.contains(&pack::hex(&p.archive_sha256)));
    assert_eq!(a.bundle.module.as_ref().unwrap().id, "round_mode");
    let files: Vec<&str> = a.bundle.files.keys().map(String::as_str).collect();
    assert_eq!(
        files,
        [
            "README.md",
            "feature.toml",
            "pack/example.round-hud-0.1.0.zip",
            "server/main.lua",
            "server/module.toml",
            "server/scripts/util.lua",
        ]
    );
    // Saved, then built again: nothing to change, the same bytes.
    std::fs::write(feat.join("feature.toml"), &a.feature_toml).unwrap();
    let b = feature_dir::build(&feat, Some(&hud)).unwrap();
    assert!(!b.feature_toml_changed);
    assert_eq!(a.zip, b.zip);
    // The pack as a zip gives the same bundle as the pack as a folder.
    let zip = tmp.path().join("hud.zip");
    std::fs::write(&zip, oss_pack::pack_dir(&hud).unwrap().zip).unwrap();
    assert_eq!(feature_dir::build(&feat, Some(&zip)).unwrap().zip, a.zip);
    assert_eq!(
        oss_pack::feature::check(&a.zip).unwrap().archive_sha256,
        pack::sha256(&a.zip)
    );
}

#[test]
fn a_pack_folder_inside_the_feature_folder_is_the_pack() {
    let tmp = tempfile::tempdir().unwrap();
    let (feat, hud) = folders(tmp.path());
    let inner = feat.join("hud");
    std::fs::rename(&hud, &inner).unwrap();
    let b = feature_dir::build(&feat, Some(&inner)).unwrap();
    assert!(b.bundle.files.keys().all(|k| !k.contains("hud/")));
}

#[test]
fn build_refuses_what_check_refuses() {
    let tmp = tempfile::tempdir().unwrap();
    let (feat, hud) = folders(tmp.path());
    // No pack given, but the module says it sends DATA as one: fine.
    // Without --pack, feature.toml names no pack and none is embedded.
    assert!(
        feature_dir::build(&feat, None)
            .unwrap()
            .bundle
            .pack
            .is_none()
    );

    write(&feat, "notes.txt", "x");
    let p = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert!(p.message.contains("notes.txt has no place"), "{p}");
    std::fs::remove_file(feat.join("notes.txt")).unwrap();

    write(&feat, "scripts/bad.lua", "function (");
    let p = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert!(p.message.ends_with("[syntax]"), "{p}");
    assert!(p.file.ends_with("scripts/bad.lua"), "{p}");
    std::fs::remove_file(feat.join("scripts/bad.lua")).unwrap();

    write(&feat, "module.toml", &MODULE.replace("0.1.0", "0.2.0"));
    let p = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert!(p.message.ends_with("[version_mismatch]"), "{p}");
    assert!(p.file.ends_with("module.toml"), "{p}");
    write(&feat, "module.toml", MODULE);

    write(
        &feat,
        "feature.toml",
        &FEATURE.replace("license = \"MIT\"", "license = \"\""),
    );
    let p = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert!(p.message.ends_with("[bad_length]"), "{p}");
    assert!(p.file.ends_with("feature.toml"), "{p}");
}

#[test]
fn bytecode_is_not_source() {
    let mut files = std::collections::BTreeMap::new();
    files.insert("server/main.lua".to_string(), b"\x1bLua".to_vec());
    let b = feature_dir::compile_scripts(&files).unwrap_err();
    assert_eq!(b.code, "syntax");
    // Luau bytecode starts with its version byte, not 0x1B.
    files.insert("server/main.lua".to_string(), vec![6, 3, 0, 0]);
    let b = feature_dir::compile_scripts(&files).unwrap_err();
    assert_eq!(b.code, "syntax");
}

#[test]
fn sign_then_verify() {
    let secret = [7u8; 32];
    let sha = pack::sha256(b"an invented archive");
    let file = sign::sign(&sha, &secret);
    let public = sign::public_key(&secret);
    assert_eq!(sign::verify(&sha, file.as_bytes(), &[public]), Ok(public));
    let other = pack::sha256(b"another archive");
    assert_eq!(
        sign::verify(&other, file.as_bytes(), &[public])
            .unwrap_err()
            .code,
        "bad_signature"
    );
    assert_eq!(
        sign::verify(&sha, file.as_bytes(), &[[1; 32]])
            .unwrap_err()
            .code,
        "untrusted_key"
    );
}

#[test]
fn secret_keys_stay_private() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("k.key");
    let secret = sign::new_secret().unwrap();
    let public = sign::write_secret(&path, &secret).unwrap();
    assert_eq!(public, sign::public_key(&secret));
    // Never replaced.
    assert!(sign::write_secret(&path, &[1; 32]).is_err());
    assert_eq!(sign::read_secret(sign::SecretFrom::File(&path)), Ok(secret));
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(sign::parse_secret(&text), Some(secret));
    assert_eq!(sign::parse_secret(&pack::hex(&secret)), Some(secret));
    assert_eq!(
        sign::parse_secret("feature-bundle-secret-key 1\nseed 12\n"),
        None
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = sign::read_secret(sign::SecretFrom::File(&path)).unwrap_err();
        assert!(e.contains("chmod 600"), "{e}");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.path().join("link.key");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        let e = sign::read_secret(sign::SecretFrom::File(&link)).unwrap_err();
        assert!(e.contains("plain file"), "{e}");
    }
}

#[test]
fn signature_files_beside_bundles() {
    assert_eq!(
        sig_path(Path::new("out/a.b-1.0.0.feature.zip")),
        Path::new("out/a.b-1.0.0.feature.sig")
    );
}

#[test]
fn module_manifest_rules() {
    assert_eq!(module_toml::check(MODULE).unwrap().id, "round_mode");
    let bad = [
        ("not toml", "id = "),
        (
            "id case",
            "id = \"Round\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n",
        ),
        (
            "no name",
            "id = \"r\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n",
        ),
        (
            "bad version",
            "id = \"r\"\nname = \"x\"\nversion = \"1.0\"\napi = \"0.4.0\"\n",
        ),
        (
            "no default",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n\
             [[setting]]\nkey = \"N\"\ntype = \"int\"\nlabel = \"N\"\n",
        ),
        (
            "default out of range",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n\
             [[setting]]\nkey = \"N\"\ntype = \"int\"\nlabel = \"N\"\nmax = 5\ndefault = 6\n",
        ),
        (
            "keys differing in case",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n\
             [[setting]]\nkey = \"N\"\ntype = \"bool\"\nlabel = \"N\"\ndefault = true\n\
             [[setting]]\nkey = \"n\"\ntype = \"bool\"\nlabel = \"n\"\ndefault = true\n",
        ),
        (
            "stops without a path",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n\
             [[setting]]\nkey = \"S\"\ntype = \"stops\"\nlabel = \"S\"\npath = \"Route\"\n",
        ),
        (
            "a pack id starting with a dot",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\npack = \".x\"\n",
        ),
        (
            "a hud id of ..",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\nhud = \"..\"\n",
        ),
        (
            "show_if on itself",
            "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.4.0\"\n\
             [[setting]]\nkey = \"N\"\ntype = \"bool\"\nlabel = \"N\"\ndefault = true\n\
             show_if = { key = \"N\", equals = true }\n",
        ),
    ];
    for (what, text) in bad {
        assert!(module_toml::check(text).is_err(), "{what}");
    }
    // A map-bound setting may have no default; api is not checked here.
    let ok = "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"9.9.0\"\n\
              [[setting]]\nkey = \"Route\"\ntype = \"path\"\nlabel = \"Route\"\n";
    assert!(module_toml::check(ok).is_ok());
}

/// A pack-only feature folder (feature-bundle 0.3.0): feature.toml and nothing for the server.
const PACK_ONLY: &str = r#"id = "example.round-skin"
version = "1.0.0"
name = "Round skin"
summary = "A HUD for rounds, with no server part."
license = "MIT"

[requires]
client_api = ">=0.14"
"#;

#[test]
fn a_pack_only_bundle_builds_signs_and_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, hud) = folders(tmp.path());
    let feat = tmp.path().join("skin");
    write(&feat, "feature.toml", PACK_ONLY);
    write(&feat, "README.md", "# Round skin\n");
    let b = feature_dir::build(&feat, Some(&hud)).unwrap();
    assert!(b.bundle.module.is_none());
    assert_eq!(
        b.bundle.pack.as_ref().unwrap().path,
        "pack/example.round-hud-0.1.0.zip"
    );
    let files: Vec<&str> = b.bundle.files.keys().map(String::as_str).collect();
    assert_eq!(
        files,
        [
            "README.md",
            "feature.toml",
            "pack/example.round-hud-0.1.0.zip"
        ]
    );
    let checked = oss_pack::feature::check(&b.zip).unwrap();
    assert!(checked.module.is_none());
    // Signed and verified like any bundle: the signature covers the archive's hash only.
    let secret = [7u8; 32];
    let sha = pack::sha256(&b.zip);
    let file = sign::sign(&sha, &secret);
    assert_eq!(
        sign::verify(&sha, file.as_bytes(), &[sign::public_key(&secret)]),
        Ok(sign::public_key(&secret))
    );
}

#[test]
fn a_bundle_with_nothing_to_install_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let feat = tmp.path().join("empty");
    // No client_api either: that alone would be bad_requires without a pack.
    write(
        &feat,
        "feature.toml",
        &PACK_ONLY.replace("client_api = \">=0.14\"\n", ""),
    );
    let p = feature_dir::build(&feat, None).unwrap_err();
    assert!(p.message.ends_with("[no_server_half]"), "{p}");
    assert!(p.message.contains("no module and no pack"), "{p}");
    assert!(p.file.ends_with("feature.toml"), "{p}");
}

/// A pack with a look (pack-format 0.5.0): a per-team colour, a banner
/// variant with two styles, a scale, an int, a per-team int with no range of
/// its own, and a number.
const LOOK_PACK: &str = r##"pack_id = "example.lap-hud"
version = "1.0.0"
api_version = 2
name = "Lap HUD"
description = "Shows laps under the arena's banner."

[[variant]]
set = "banner"
id = "classic"
name = "Classic"
dir = "assets/banners/classic"

[[variant]]
set = "banner"
id = "neon"
name = "Neon"
dir = "assets/banners/neon"

[[setting]]
key = "team_colors"
type = "color"
name = "Team colours"
per_team = 2
default = ["#F5D04A", "#4AA8F5"]

[[setting]]
key = "banner"
type = "variant"
from = "banner"
name = "Banner style"

[[setting]]
key = "panel_scale"
type = "scale"
name = "Panel size"
max = 1.5

[[setting]]
key = "laps"
type = "int"
name = "Laps shown"
min = 1
max = 20
default = 3

[[setting]]
key = "lead"
type = "int"
name = "Lead marker"
per_team = 2
default = [0, 0]

[[setting]]
key = "fade"
type = "number"
name = "Fade time"
min = 0
max = 10
default = 2.5
"##;

/// A pack-only feature whose `[owner]` lets an arena's owner set the pack's
/// look (feature-bundle 0.8.0), with `owner` as its `[owner.settings]` body.
fn look_feature(root: &Path, owner: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let pk = root.join("lap-hud");
    write(&pk, "manifest.toml", LOOK_PACK);
    write(&pk, "scripts/main.lua", "function on_load() end\n");
    write(&pk, "assets/banners/classic/style.txt", "classic\n");
    write(&pk, "assets/banners/neon/style.txt", "neon\n");
    let feat = root.join("laps");
    write(
        &feat,
        "feature.toml",
        &format!(
            "id = \"example.laps\"\nversion = \"1.0.0\"\nname = \"Laps\"\n\
             summary = \"Laps under the arena's banner.\"\nlicense = \"MIT\"\n\n\
             [requires]\nclient_api = \">=0.15\"\n\n[owner.settings]\n{owner}"
        ),
    );
    (feat, pk)
}

#[test]
fn a_bundle_whose_owner_sets_the_look_builds_signs_and_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let (feat, pk) = look_feature(
        tmp.path(),
        "\"look.Banner\" = { choices = [\"classic\", \"neon\"] }\n\
         \"look.panel_scale\" = { min = 0.75, max = 1.25 }\n\
         \"look.team_colors\" = {}\n",
    );
    let b = feature_dir::build(&feat, Some(&pk)).unwrap();
    let owner = b.bundle.feature.owner.as_ref().unwrap();
    let keys: Vec<&str> = owner.settings.keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        ["look.Banner", "look.panel_scale", "look.team_colors"]
    );
    let checked = oss_pack::feature::check(&b.zip).unwrap();
    assert_eq!(checked.pack.unwrap().path, "pack/example.lap-hud-1.0.0.zip");
    // Signed and verified like any bundle.
    let secret = [9u8; 32];
    let sha = pack::sha256(&b.zip);
    let file = sign::sign(&sha, &secret);
    assert_eq!(
        sign::verify(&sha, file.as_bytes(), &[sign::public_key(&secret)]),
        Ok(sign::public_key(&secret))
    );
}

#[test]
fn a_bundle_whose_owner_look_does_not_fit_the_pack_is_refused() {
    let mismatch = |k: &str, d: &str| {
        format!("[owner] settings \"{k}\" does not fit the module: {d} [owner_mismatch]")
    };
    let cases = [
        // shape, from the manifest alone
        (
            "\"look.team-colors\" = {}\n",
            "owner.settings \"look.team-colors\" is not allowed in [owner]. [bad_owner]"
                .to_string(),
        ),
        (
            "\"look.banner\" = {}\n\"look.Banner\" = {}\n",
            "owner.settings \"look.banner\" is not allowed in [owner]. [bad_owner]".to_string(),
        ),
        // against the pack (step 13.6), in byte order of the keys
        (
            "\"look.trail\" = {}\n",
            mismatch("look.trail", "the pack has no such look setting."),
        ),
        (
            "\"look.banner\" = { choices = [\"stencil\"] }\n\"look.Trail\" = {}\n",
            mismatch("look.Trail", "the pack has no such look setting."),
        ),
        (
            "\"look.banner\" = { choices = [\"stencil\"] }\n",
            mismatch(
                "look.banner",
                "\"stencil\" is not a variant of the set \"banner\".",
            ),
        ),
        (
            "\"look.team_colors\" = { choices = [\"red\"] }\n",
            mismatch(
                "look.team_colors",
                "choices is not allowed for a color setting.",
            ),
        ),
        (
            "\"look.banner\" = { max = 1 }\n",
            mismatch("look.banner", "max is not allowed for a variant setting."),
        ),
        (
            "\"look.panel_scale\" = { max = 2.0 }\n",
            mismatch(
                "look.panel_scale",
                "max is outside the setting's own range.",
            ),
        ),
        (
            "\"look.panel_scale\" = { min = 1.25, max = 1.0 }\n",
            mismatch("look.panel_scale", "min is greater than max."),
        ),
        // an int: whole numbers only, within its own range
        (
            "\"look.laps\" = { min = 1.5 }\n",
            mismatch("look.laps", "min is not allowed for a int setting."),
        ),
        (
            "\"look.laps\" = { max = 21 }\n",
            mismatch("look.laps", "max is outside the setting's own range."),
        ),
        // min alone, over the setting's own max
        (
            "\"look.laps\" = { min = 21 }\n",
            mismatch("look.laps", "min is greater than max."),
        ),
        // a number: fractions, within its own range
        (
            "\"look.fade\" = { min = -0.5 }\n",
            mismatch("look.fade", "min is outside the setting's own range."),
        ),
        // a per-team int without a range of its own: the type's, for each team
        (
            "\"look.lead\" = { max = 2147483648 }\n",
            mismatch("look.lead", "max is outside the setting's own range."),
        ),
    ];
    for (owner, want) in cases {
        let tmp = tempfile::tempdir().unwrap();
        let (feat, pk) = look_feature(tmp.path(), owner);
        let e = feature_dir::build(&feat, Some(&pk)).unwrap_err();
        assert_eq!(e.message, want, "{owner}");
    }
    // and these fit: a fraction for a number, an int's whole numbers, a
    // per-team int's limits, a look choice of the set's variants
    let tmp = tempfile::tempdir().unwrap();
    let (feat, pk) = look_feature(
        tmp.path(),
        "\"look.banner\" = { choices = [\"neon\"] }\n\"look.fade\" = { min = 0.5, max = 4.5 }\n\
         \"look.laps\" = { min = 2, max = 10 }\n\"look.lead\" = { min = -5, max = 5 }\n",
    );
    feature_dir::build(&feat, Some(&pk)).unwrap();
}

/// Without a pack, a `look.` key names no look setting to check it against:
/// it is checked as any other key, against the module (step 11.6) or, with no
/// module, against none (step 12), and names no module setting.
#[test]
fn a_look_key_without_a_pack_names_no_module_setting() {
    let want = "[owner] settings \"look.banner\" does not fit the module: the module has no such setting. [owner_mismatch]";
    // a module and no pack
    let tmp = tempfile::tempdir().unwrap();
    let (feat, _) = folders(tmp.path());
    let text = std::fs::read_to_string(feat.join("feature.toml")).unwrap();
    write(
        &feat,
        "feature.toml",
        &format!("{text}\n[owner.settings]\n\"look.banner\" = {{}}\n"),
    );
    let e = feature_dir::build(&feat, None).unwrap_err();
    assert_eq!(e.message, want);
    // neither: a native capability is the server half
    let tmp = tempfile::tempdir().unwrap();
    let feat = tmp.path().join("native");
    write(
        &feat,
        "feature.toml",
        &PACK_ONLY.replace(
            "client_api = \">=0.14\"\n",
            "server = [\"lag_kick\"]\n\n[owner.settings]\n\"look.banner\" = {}\n",
        ),
    );
    let e = feature_dir::build(&feat, None).unwrap_err();
    assert_eq!(e.message, want);
}

/// A data-only NPC pack's folder (feature-bundle 0.9.0): kind = "npcs", no
/// module, only NPC files.
const NPC_PACK: &str = r#"id = "example.hollow-npcs"
version = "0.3.0"
name = "Hollow NPCs"
summary = "Sentries that guard the hollow."
license = "MIT"
kind = "npcs"

[requires]
server = ["npc>=1"]
"#;

const SENTRY: &str = r#"format = 1
id = "sentry"
name = "Hollow Sentry"
attitude = "hostile"
[stats]
hp = 450
ship = 2
[behaviour]
initial = "guard"
states = [ { id = "guard", kind = "idle" } ]
[rewards]
loot = "shards"
"#;

fn npc_folder(root: &Path) -> std::path::PathBuf {
    let feat = root.join("hollow");
    write(&feat, "feature.toml", NPC_PACK);
    write(&feat, "npcs/sentry.npc.toml", SENTRY);
    write(
        &feat,
        "loot/shards.toml",
        "drops = [ { credits = 12, chance = 0.25 } ]\n",
    );
    write(
        &feat,
        "places.toml",
        "[circle]\nhollow_gate = { x = 2048, y = 2048, r = 96 }\n",
    );
    write(&feat, "README.md", "# Hollow NPCs\n");
    feat
}

#[test]
fn a_data_only_npc_pack_builds_and_checks() {
    let tmp = tempfile::tempdir().unwrap();
    let feat = npc_folder(tmp.path());
    let b = feature_dir::build(&feat, None).unwrap();
    assert!(b.bundle.module.is_none());
    let files: Vec<&str> = b.bundle.files.keys().map(String::as_str).collect();
    assert_eq!(
        files,
        [
            "README.md",
            "feature.toml",
            "server/loot/shards.toml",
            "server/npcs/sentry.npc.toml",
            "server/places.toml",
        ]
    );
    let npc = b.bundle.npc_pack.as_ref().unwrap();
    assert_eq!(npc.npcs, ["sentry"]);
    assert!(npc.quests.is_empty());
    assert!(!npc.hooks);
    let zip = tmp.path().join("hollow.feature.zip");
    std::fs::write(&zip, &b.zip).unwrap();
    let checked = feature_dir::check_file(&zip).unwrap();
    assert_eq!(checked.npc_pack, b.bundle.npc_pack);
}

#[test]
fn a_broken_npc_pack_is_refused_with_its_code() {
    let tmp = tempfile::tempdir().unwrap();
    let feat = npc_folder(tmp.path());
    write(
        &feat,
        "npcs/sentry.npc.toml",
        &SENTRY.replace("hp = 450", "hp = 0"),
    );
    let p = feature_dir::build(&feat, None).unwrap_err();
    assert!(p.message.ends_with("[npc_pack_invalid]"), "{p}");
    assert!(
        p.message
            .starts_with("server/npcs/sentry.npc.toml is not a valid NPC pack file: "),
        "{p}"
    );
    assert_eq!(
        Path::new(&p.file),
        feat.join("npcs/sentry.npc.toml"),
        "the problem is located in the folder"
    );

    // NPC files without kind = "npcs" are not an NPC pack's.
    write(&feat, "npcs/sentry.npc.toml", SENTRY);
    write(
        &feat,
        "feature.toml",
        &NPC_PACK.replace("kind = \"npcs\"\n", ""),
    );
    let p = feature_dir::build(&feat, None).unwrap_err();
    assert!(p.message.ends_with("[npc_files_undeclared]"), "{p}");
    assert!(
        p.hint.as_deref().unwrap().contains("kind = \"npcs\""),
        "{p:?}"
    );

    // An NPC pack carries no arena/ files.
    write(&feat, "feature.toml", NPC_PACK);
    write(&feat, "arena/hollow.lvl", "");
    let p = feature_dir::build(&feat, None).unwrap_err();
    assert!(p.message.ends_with("[arena_in_npc_pack]"), "{p}");
}

#[test]
fn module_manifest_npc_keys() {
    let head = "id = \"r\"\nname = \"x\"\nversion = \"0.1.0\"\napi = \"0.10.0\"\n";
    let m = module_toml::check(&format!(
        "{head}npc = true\nnpcs = [\"example.a\", \"example.b\"]\nnpc_access = [\"spawn\", \"quests\"]\n"
    ))
    .unwrap();
    assert!(m.npc);
    assert_eq!(m.npcs, ["example.a", "example.b"]);
    let plain = module_toml::check(head).unwrap();
    assert!(!plain.npc);
    assert!(plain.npcs.is_empty());
    let too_many: Vec<String> = (0..17).map(|i| format!("\"example.p{i}\"")).collect();
    for (what, extra) in [
        ("npc not a boolean", "npc = \"yes\"\n".to_string()),
        ("npcs not a list", "npcs = \"example.a\"\n".into()),
        (
            "a repeated npcs id",
            "npcs = [\"example.a\", \"example.a\"]\n".into(),
        ),
        (
            "an npcs id that is not a pack id",
            "npcs = [\"Example A\"]\n".into(),
        ),
        (
            "more than 16 npcs",
            format!("npcs = [{}]\n", too_many.join(", ")),
        ),
        ("an unknown npc_access", "npc_access = [\"fly\"]\n".into()),
        (
            "a repeated npc_access",
            "npc_access = [\"spawn\", \"spawn\"]\n".into(),
        ),
    ] {
        assert!(
            module_toml::check(&format!("{head}{extra}")).is_err(),
            "{what}"
        );
    }
}

/// The layout rules of feature-bundle 0.9.0 that no vector reaches: where NPC
/// files and arena files may be, their limits, and an NPC file that is not
/// UTF-8.
#[test]
fn npc_and_arena_layout_rules() {
    let bundle = |extra: &[(&str, Vec<u8>)]| {
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("feature.toml".into(), NPC_PACK.as_bytes().to_vec()),
            (
                "server/npcs/sentry.npc.toml".into(),
                SENTRY.as_bytes().to_vec(),
            ),
            (
                "server/loot/shards.toml".into(),
                b"drops = [ { credits = 12, chance = 0.25 } ]\n".to_vec(),
            ),
        ];
        for (p, d) in extra {
            files.retain(|(q, _)| q != p);
            files.push(((*p).into(), d.clone()));
        }
        oss_pack::feature::check(&oss_pack::zip::write(&files))
    };
    let code = |extra: &[(&str, Vec<u8>)]| bundle(extra).map(|_| ()).unwrap_err();
    assert!(bundle(&[]).is_ok());
    for (what, path) in [
        (
            "an NPC file in a subfolder",
            "server/npcs/old/sentry.npc.toml",
        ),
        ("an NPC file without .npc.toml", "server/npcs/sentry.toml"),
        ("a quest without .quest.toml", "server/quests/hunt.toml"),
        ("a loot table that is not TOML", "server/loot/shards.txt"),
        ("an arena file in a subfolder", "arena/old/hollow.lvl"),
        ("an arena file that is neither kind", "arena/hollow.png"),
    ] {
        let b = code(&[(path, b"x".to_vec())]);
        assert_eq!(
            (b.code, b.at.as_deref()),
            ("file_type", Some(path)),
            "{what}"
        );
    }
    let b = code(&[("server/spawners.toml", vec![b'#'; 65_537])]);
    assert_eq!(b.code, "file_too_large", "an NPC file over 64 KiB");
    assert!(b.message.ends_with("it may be at most 65536 bytes."), "{b}");
    let b = code(&[("server/other.toml", b"x".to_vec())]);
    assert_eq!(b.code, "unexpected_path");
    // a file that is not text is check_npc_pack's input problem wrong_type
    // (more in the not_text tests below)
    let npc_file = "server/npcs/sentry.npc.toml";
    assert_eq!(
        seen(code(&[(npc_file, vec![0xFF, 0xFE])])),
        not_text(npc_file)
    );

    // arena/ in a mode: at most 16 files, a map up to 2 MiB, a level file up to 4 MiB
    let mode = |extra: Vec<(String, Vec<u8>)>| {
        let mut files: Vec<(String, Vec<u8>)> = vec![(
            "feature.toml".into(),
            b"id = \"example.hollow-run\"\nversion = \"1.0.0\"\nname = \"Hollow run\"\n\
              summary = \"Runs through the hollow.\"\nlicense = \"MIT\"\n\n[requires]\n\
              server = [\"ledger\"]\n"
                .to_vec(),
        )];
        files.extend(extra);
        oss_pack::feature::check(&oss_pack::zip::write(&files))
    };
    let tile = (1u32 | (2 << 12) | (5 << 24)).to_le_bytes().to_vec();
    assert!(mode(vec![("arena/hollow.lvl".into(), tile.clone())]).is_ok());
    let many = (0..17)
        .map(|i| (format!("arena/m{i:02}.lvz"), b"x".to_vec()))
        .collect();
    let b = mode(many).unwrap_err();
    assert_eq!(
        (b.code, b.at.as_deref()),
        ("too_many_files", Some("arena/"))
    );
    assert_eq!(
        b.message,
        "The bundle has 17 files in arena/; bundles may have at most 16 there."
    );
    let b = mode(vec![(
        "arena/hollow.lvl".into(),
        vec![0; 2 * 1024 * 1024 + 4],
    )])
    .unwrap_err();
    assert!(b.message.ends_with("at most 2097152 bytes."), "{b}");
    let b = mode(vec![(
        "arena/hollow.lvz".into(),
        vec![0; 4 * 1024 * 1024 + 1],
    )])
    .unwrap_err();
    assert!(b.message.ends_with("at most 4194304 bytes."), "{b}");
    let b = mode(vec![("arena/hollow.lvl".into(), vec![0, 0, 0, 0])]).unwrap_err();
    assert_eq!(
        b.message,
        "arena/hollow.lvl does not pass the zone link's check for a map."
    );
}

/// A data-only NPC pack's bundle with `extra` files added or replaced.
fn data_only(
    extra: &[(&str, Vec<u8>)],
) -> Result<oss_pack::feature::Bundle, oss_pack::feature::Bad> {
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("feature.toml".into(), NPC_PACK.as_bytes().to_vec()),
        (
            "server/npcs/sentry.npc.toml".into(),
            SENTRY.as_bytes().to_vec(),
        ),
        (
            "server/loot/shards.toml".into(),
            b"drops = [ { credits = 12, chance = 0.25 } ]\n".to_vec(),
        ),
    ];
    for (p, d) in extra {
        files.retain(|(q, _)| q != p);
        files.push(((*p).into(), d.clone()));
    }
    oss_pack::feature::check(&oss_pack::zip::write(&files))
}

/// The same NPC pack with hooks: a module with `npc = true` and, after its
/// manifest's keys, `module_extra`.
fn hooked(
    module_extra: &str,
    extra: &[(&str, Vec<u8>)],
) -> Result<oss_pack::feature::Bundle, oss_pack::feature::Bad> {
    let feature = NPC_PACK.replace(
        "kind = \"npcs\"\n",
        "kind = \"npcs\"\nmodule = \"server/\"\n",
    ) + "server_api = \">=0.10\"\n";
    let module = format!(
        "id = \"hollow_npcs\"\nname = \"Hollow NPCs\"\nversion = \"0.3.0\"\n\
         api = \"0.10.0\"\nnpc = true\n{module_extra}"
    );
    let mut all: Vec<(&str, Vec<u8>)> = vec![
        ("feature.toml", feature.into_bytes()),
        ("server/module.toml", module.into_bytes()),
        ("server/main.lua", b"-- hooks\n".to_vec()),
    ];
    all.extend(extra.iter().cloned());
    data_only(&all)
}

/// What a refusal says: code, inner code, where and message.
fn seen(b: oss_pack::feature::Bad) -> (&'static str, Option<&'static str>, Option<String>, String) {
    (b.code, b.inner, b.at, b.message)
}

/// The refusal of a server/ file that is not text.
fn not_text(path: &str) -> (&'static str, Option<&'static str>, Option<String>, String) {
    (
        "npc_pack_invalid",
        Some("wrong_type"),
        Some(path.to_string()),
        format!("{path} is not a valid NPC pack file: {path} must be text."),
    )
}

/// A file that is not text is reported before any file's own problem, here
/// an invalid places.toml that the checker reads first.
#[test]
fn not_text_comes_before_an_invalid_places_toml() {
    let places = ("server/places.toml", b"[circle]\nbroken = 3\n".to_vec());
    let alone = data_only(std::slice::from_ref(&places)).unwrap_err();
    assert_eq!(
        (alone.code, alone.at.as_deref()),
        ("npc_pack_invalid", Some("server/places.toml")),
        "places.toml alone is invalid: {alone}"
    );
    let npc_file = "server/npcs/sentry.npc.toml";
    let b = data_only(&[places, (npc_file, vec![0xFF])]).unwrap_err();
    assert_eq!(seen(b), not_text(npc_file));
}

/// Of two files that are not text, the first in byte order of its path is
/// reported, not the first in the zip.
#[test]
fn not_text_in_byte_order_of_path() {
    let b = data_only(&[
        ("server/npcs/sentry.npc.toml", vec![0xFF]),
        ("server/loot/shards.toml", vec![0xC0]),
    ])
    .unwrap_err();
    assert_eq!(seen(b), not_text("server/loot/shards.toml"));
}

/// In a pack with hooks, a script in server/scripts/ that is not text is
/// refused too.
#[test]
fn a_hooks_script_that_is_not_text_is_refused() {
    let lua = "server/scripts/guard.lua";
    assert!(hooked("", &[(lua, b"local x = 1\n".to_vec())]).is_ok());
    let b = hooked("", &[(lua, vec![0x6C, 0xFF, 0x0A])]).unwrap_err();
    assert_eq!(seen(b), not_text(lua));
}

/// A problem with the module's settings (setting_clash) comes before a file
/// that is not text, as check_npc_pack orders its input problems.
#[test]
fn a_settings_problem_comes_before_not_text() {
    let clash = "[[setting]]\nkey = \"HpScale\"\ntype = \"number\"\nlabel = \"HP\"\ndefault = 1\n";
    let b = hooked(clash, &[("server/scripts/guard.lua", vec![0xFF])]).unwrap_err();
    assert_eq!(
        (b.code, b.inner),
        ("npc_pack_invalid", Some("setting_clash")),
        "{b}"
    );
}

#[test]
fn signing_a_bundle_also_signs_the_exact_pack_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_, hud) = folders(dir);
    let feat = dir.join("skin");
    write(&feat, "feature.toml", PACK_ONLY);
    let built = feature_dir::build(&feat, Some(&hud)).unwrap();
    let embedded = built.bundle.pack.as_ref().unwrap();
    std::fs::write(dir.join("skin.feature.zip"), &built.zip).unwrap();
    std::fs::write(dir.join("renamed.zip"), &built.bundle.files[&embedded.path]).unwrap();
    let secret = sign::new_secret().unwrap();
    let public = sign::write_secret(&dir.join("test.key"), &secret).unwrap();
    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_oss-pack"))
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let name = "example.round-hud-0.1.0.pack.sig";
    let stdout = run(&["feature", "sign", "skin.feature.zip", "--key", "test.key"]);
    assert!(stdout.lines().any(|line| line.starts_with("Signed:")
        && line.contains("skin.feature.sig")
        && line.contains(name)));
    let bundle_sig = std::fs::read(dir.join("skin.feature.sig")).unwrap();
    assert_eq!(
        sign::verify(&pack::sha256(&built.zip), &bundle_sig, &[public]),
        Ok(public)
    );
    let sig = std::fs::read(dir.join(name)).unwrap();
    std::fs::remove_file(dir.join(name)).unwrap();
    run(&["pack", "sign", "renamed.zip", "--key", "test.key"]);
    assert_eq!(std::fs::read(dir.join(name)).unwrap(), sig);
    run(&[
        "pack",
        "verify",
        "renamed.zip",
        "--trust",
        &pack::hex(&public),
    ]);
    run(&[
        "pack",
        "sign",
        "renamed.zip",
        "--key",
        "test.key",
        "-o",
        "custom.pack.sig",
    ]);
    assert_eq!(std::fs::read(dir.join("custom.pack.sig")).unwrap(), sig);
}

/// The folder `signing_a_bundle_*` and these tests share: a built pack-only
/// bundle, its pack archive as `renamed.zip`, and a test key in `test.key`.
fn signed_setup(dir: &Path) -> ([u8; 32], Vec<u8>) {
    let (_, hud) = folders(dir);
    let feat = dir.join("skin");
    write(&feat, "feature.toml", PACK_ONLY);
    let built = feature_dir::build(&feat, Some(&hud)).unwrap();
    let embedded = built.bundle.pack.as_ref().unwrap();
    std::fs::write(dir.join("renamed.zip"), &built.bundle.files[&embedded.path]).unwrap();
    let secret = sign::new_secret().unwrap();
    let public = sign::write_secret(&dir.join("test.key"), &secret).unwrap();
    (public, built.bundle.files[&embedded.path].clone())
}

fn oss_pack(dir: &Path, args: &[&str]) -> std::process::Output {
    std::process::Command::new(env!("CARGO_BIN_EXE_oss-pack"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap()
}

/// Exit failure with `want` in what it printed.
fn refused(o: &std::process::Output, want: &str) {
    assert!(!o.status.success(), "{o:?}");
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(all.contains(want), "wanted {want:?} in: {all}");
}

#[test]
fn pack_verify_refuses_what_it_should() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (public, _) = signed_setup(dir);
    let name = "example.round-hud-0.1.0.pack.sig";
    assert!(
        oss_pack(dir, &["pack", "sign", "renamed.zip", "--key", "test.key"])
            .status
            .success()
    );
    let trust = pack::hex(&public);
    assert!(
        oss_pack(dir, &["pack", "verify", "renamed.zip", "--trust", &trust])
            .status
            .success()
    );

    // a key that isn't the signer's
    let other = pack::hex(&sign::public_key(&sign::new_secret().unwrap()));
    refused(
        &oss_pack(dir, &["pack", "verify", "renamed.zip", "--trust", &other]),
        "[untrusted_key]",
    );

    // no --trust: a pack signature is only worth the keys the player chose
    refused(
        &oss_pack(dir, &["pack", "verify", "renamed.zip"]),
        "pack verify needs --trust",
    );

    // a truncated signature file
    let sig = std::fs::read(dir.join(name)).unwrap();
    std::fs::write(dir.join("short.pack.sig"), &sig[..sig.len() - 10]).unwrap();
    refused(
        &oss_pack(
            dir,
            &[
                "pack",
                "verify",
                "renamed.zip",
                "--sig",
                "short.pack.sig",
                "--trust",
                &trust,
            ],
        ),
        "[bad_signature_file]",
    );

    // --sig: this pack's signature, checked against another archive
    let other_zip = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../oss-session/tests/vectors/pack-format/fixtures/explicit-entry.zip");
    std::fs::copy(other_zip, dir.join("other.zip")).unwrap();
    refused(
        &oss_pack(
            dir,
            &[
                "pack",
                "verify",
                "other.zip",
                "--sig",
                name,
                "--trust",
                &trust,
            ],
        ),
        "[bad_signature]",
    );
    // and --sig names the file checked: without it, other.zip's own default is missing
    refused(
        &oss_pack(dir, &["pack", "verify", "other.zip", "--trust", &trust]),
        "Could not read the signature",
    );
}

#[test]
fn signing_never_overwrites_the_key_or_the_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_, zip) = signed_setup(dir);
    let key = std::fs::read(dir.join("test.key")).unwrap();
    for out in ["test.key", "renamed.zip", "./renamed.zip"] {
        refused(
            &oss_pack(
                dir,
                &[
                    "pack",
                    "sign",
                    "renamed.zip",
                    "--key",
                    "test.key",
                    "-o",
                    out,
                ],
            ),
            "Not written",
        );
    }
    assert_eq!(std::fs::read(dir.join("test.key")).unwrap(), key);
    assert_eq!(std::fs::read(dir.join("renamed.zip")).unwrap(), zip);
}

/// #584: every signing command refuses an `-o` that is the key file or the
/// archive it signs, by the file and not its name, so a hard link to either
/// is refused too. `feature build --key` refuses before it writes anything,
/// the bundle included. Nothing refused is changed.
#[test]
fn no_signing_command_writes_over_the_key_or_the_archive() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_, zip) = signed_setup(dir);
    let key = std::fs::read(dir.join("test.key")).unwrap();
    let built = oss_pack(
        dir,
        &[
            "feature",
            "build",
            "skin",
            "--pack",
            "hud",
            "-o",
            "skin.feature.zip",
        ],
    );
    assert!(built.status.success(), "{built:?}");
    let bundle = std::fs::read(dir.join("skin.feature.zip")).unwrap();
    std::fs::hard_link(dir.join("test.key"), dir.join("key-link")).unwrap();
    std::fs::hard_link(dir.join("renamed.zip"), dir.join("pack-link.zip")).unwrap();
    std::fs::hard_link(dir.join("skin.feature.zip"), dir.join("bundle-link.zip")).unwrap();

    let sign = |cmd: &str, archive: &str, out: &str| {
        oss_pack(dir, &[cmd, "sign", archive, "--key", "test.key", "-o", out])
    };
    for out in ["test.key", "key-link", "renamed.zip", "pack-link.zip"] {
        refused(&sign("pack", "renamed.zip", out), "Not written");
    }
    for out in [
        "test.key",
        "key-link",
        "skin.feature.zip",
        "bundle-link.zip",
    ] {
        refused(&sign("feature", "skin.feature.zip", out), "Not written");
    }
    // feature build --key: refused before anything is written.
    let build = |pack: &str, out: &str| {
        let o = oss_pack(
            dir,
            &[
                "feature", "build", "skin", "--pack", pack, "--key", "test.key", "-o", out,
            ],
        );
        refused(&o, "Not written");
        assert!(
            !String::from_utf8_lossy(&o.stdout).contains("Wrote"),
            "refused before the bundle is written: {o:?}"
        );
    };
    // -o at the key, or a link to it
    #[cfg(unix)]
    std::os::unix::fs::symlink("test.key", dir.join("key-symlink")).unwrap();
    let mut outs = vec!["test.key", "key-link"];
    if cfg!(unix) {
        outs.push("key-symlink");
    }
    for out in outs {
        build("hud", out);
    }
    // -o at the pack zip given with --pack, or a link to it
    for out in ["renamed.zip", "pack-link.zip"] {
        build("renamed.zip", out);
    }
    // -o where the pack's signature goes: the bundle and its .pack.sig
    // would be one file
    let pack_sig = "example.round-hud-0.1.0.pack.sig";
    build("hud", pack_sig);
    assert!(!dir.join(pack_sig).exists());
    // a .feature.sig, or a .pack.sig, that is a link to the key
    std::fs::hard_link(dir.join("test.key"), dir.join("linked.feature.sig")).unwrap();
    build("hud", "linked.feature.zip");
    assert!(!dir.join("linked.feature.zip").exists());
    std::fs::hard_link(dir.join("test.key"), dir.join(pack_sig)).unwrap();
    build("hud", "other.feature.zip");
    assert!(!dir.join("other.feature.zip").exists());
    std::fs::remove_file(dir.join(pack_sig)).unwrap();

    assert_eq!(std::fs::read(dir.join("test.key")).unwrap(), key);
    assert_eq!(std::fs::read(dir.join("renamed.zip")).unwrap(), zip);
    assert_eq!(std::fs::read(dir.join("skin.feature.zip")).unwrap(), bundle);
    assert!(
        !feature_dir::sig_path(&dir.join("skin.feature.zip")).exists(),
        "no signature beside a refused bundle"
    );

    // Building over an earlier build of the same bundle is a rebuild, and
    // allowed, signing included.
    let again = oss_pack(
        dir,
        &[
            "feature",
            "build",
            "skin",
            "--pack",
            "renamed.zip",
            "--key",
            "test.key",
            "-o",
            "skin.feature.zip",
        ],
    );
    assert!(again.status.success(), "{again:?}");
    assert!(feature_dir::sig_path(&dir.join("skin.feature.zip")).exists());
    assert!(dir.join(pack_sig).exists());
    assert_eq!(std::fs::read(dir.join("test.key")).unwrap(), key);
    assert_eq!(std::fs::read(dir.join("renamed.zip")).unwrap(), zip);
}

/// #594: without a key too, `feature build` never writes the bundle over
/// the pack zip given with --pack, nor a hard link to it, and writes
/// nothing when it refuses; building over an earlier bundle still works.
#[test]
fn an_unsigned_build_never_writes_over_the_pack_zip() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_, zip) = signed_setup(dir);
    std::fs::hard_link(dir.join("renamed.zip"), dir.join("pack-link.zip")).unwrap();
    let toml = std::fs::read(dir.join("skin/feature.toml")).unwrap();
    let build = |out: &str| {
        oss_pack(
            dir,
            &[
                "feature",
                "build",
                "skin",
                "--pack",
                "renamed.zip",
                "-o",
                out,
            ],
        )
    };
    for out in ["renamed.zip", "./renamed.zip", "pack-link.zip"] {
        let o = build(out);
        refused(&o, "Not written");
        assert!(
            !String::from_utf8_lossy(&o.stdout).contains("Wrote"),
            "refused before the bundle is written: {o:?}"
        );
    }
    assert_eq!(std::fs::read(dir.join("renamed.zip")).unwrap(), zip);
    assert_eq!(
        std::fs::read(dir.join("skin/feature.toml")).unwrap(),
        toml,
        "feature.toml is not filled in by a refused build"
    );

    for _ in 0..2 {
        let o = build("skin.feature.zip");
        assert!(o.status.success(), "a build, then a rebuild over it: {o:?}");
    }
    assert_eq!(std::fs::read(dir.join("renamed.zip")).unwrap(), zip);
}

#[test]
fn feature_build_with_a_key_writes_the_pack_signature_too() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (public, zip) = signed_setup(dir);
    let o = oss_pack(
        dir,
        &[
            "feature",
            "build",
            "skin",
            "--pack",
            "hud",
            "--key",
            "test.key",
            "-o",
            "skin.feature.zip",
        ],
    );
    assert!(o.status.success(), "{o:?}");
    let name = "example.round-hud-0.1.0.pack.sig";
    let stdout = String::from_utf8(o.stdout).unwrap();
    assert!(
        stdout
            .lines()
            .any(|l| l.starts_with("Signed:") && l.contains(name)),
        "{stdout}"
    );
    let sig = std::fs::read(dir.join(name)).unwrap();
    assert_eq!(
        sign::verify_pack_signature(&pack::sha256(&zip), &sig, &[public]),
        Ok(public)
    );
}

/// feature-bundle 0.13.0: `feature build --pack-sig` puts the pack's own
/// signature into the bundle unchanged, `feature check` shows it, and `pack
/// verify` checks it against trusted keys; without it the bundle is as before.
#[test]
fn a_bundle_carries_its_packs_signature() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (public, zip) = signed_setup(dir);
    let name = "example.round-hud-0.1.0.pack.sig";
    assert!(
        oss_pack(dir, &["pack", "sign", "renamed.zip", "--key", "test.key"])
            .status
            .success()
    );
    let sig = std::fs::read(dir.join(name)).unwrap();

    // without --pack-sig: byte for byte what build makes, with nothing in pack/ but the zip
    let plain = feature_dir::build(&dir.join("skin"), Some(&dir.join("renamed.zip"))).unwrap();
    let none =
        feature_dir::build_with(&dir.join("skin"), Some(&dir.join("renamed.zip")), None).unwrap();
    assert_eq!(none.zip, plain.zip);
    assert!(
        oss_pack(
            dir,
            &[
                "feature",
                "build",
                "skin",
                "--pack",
                "renamed.zip",
                "-o",
                "plain.feature.zip"
            ]
        )
        .status
        .success()
    );
    assert_eq!(
        std::fs::read(dir.join("plain.feature.zip")).unwrap(),
        plain.zip
    );
    assert_eq!(
        plain.bundle.pack_signature(),
        oss_pack::feature::PackSignature::None
    );

    // with it: the file, unchanged, beside the pack; the same files make the same bundle
    let o = oss_pack(
        dir,
        &[
            "feature",
            "build",
            "skin",
            "--pack",
            "renamed.zip",
            "--pack-sig",
            name,
            "-o",
            "signed.feature.zip",
        ],
    );
    assert!(o.status.success(), "{o:?}");
    let out = String::from_utf8_lossy(&o.stdout);
    let shown = format!("pack signature pack/{name}, by key {}", pack::hex(&public));
    assert!(out.contains(&shown), "{out}");
    let bytes = std::fs::read(dir.join("signed.feature.zip")).unwrap();
    let b = oss_pack::feature::check(&bytes).unwrap();
    assert_eq!(b.files[&format!("pack/{name}")], sig);
    assert_eq!(b.files[&b.pack.as_ref().unwrap().path], zip);
    match b.pack_signature() {
        oss_pack::feature::PackSignature::Verified { text, key } => {
            assert_eq!(text.as_bytes(), sig.as_slice());
            assert_eq!(key, public);
        }
        other => panic!("{other:?}"),
    }
    let again = feature_dir::build_with(
        &dir.join("skin"),
        Some(&dir.join("renamed.zip")),
        Some(&dir.join(name)),
    )
    .unwrap();
    assert_eq!(again.zip, bytes);
    assert_ne!(again.zip, plain.zip);

    // feature check shows it; pack verify checks it against the keys you trust
    let o = oss_pack(dir, &["feature", "check", "signed.feature.zip"]);
    assert!(o.status.success(), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stdout).contains(&shown));
    let o = oss_pack(
        dir,
        &[
            "pack",
            "verify",
            "signed.feature.zip",
            "--trust",
            &pack::hex(&public),
        ],
    );
    assert!(o.status.success(), "{o:?}");
    assert!(String::from_utf8_lossy(&o.stdout).contains("a trusted key"));
    let other = pack::hex(&sign::public_key(&sign::new_secret().unwrap()));
    refused(
        &oss_pack(
            dir,
            &["pack", "verify", "signed.feature.zip", "--trust", &other],
        ),
        "[untrusted_key]",
    );
    refused(
        &oss_pack(
            dir,
            &["pack", "verify", "plain.feature.zip", "--trust", &other],
        ),
        "carries no pack signature",
    );
    refused(
        &oss_pack(
            dir,
            &[
                "pack",
                "verify",
                "signed.feature.zip",
                "--sig",
                name,
                "--trust",
                &other,
            ],
        ),
        "--sig is for a pack zip",
    );
}

/// A pack signature `build` refuses: nothing is written, with the pack
/// format's code. One by a key other than the publisher's is the pack's own
/// all the same, and goes in.
#[test]
fn build_refuses_a_pack_signature_that_does_not_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (_, zip) = signed_setup(dir);
    let skin = dir.join("skin");
    let pack_zip = dir.join("renamed.zip");
    let other_secret = sign::new_secret().unwrap();
    let mut changed = zip.clone();
    changed.extend_from_slice(b"\0");
    let cases: [(&str, Vec<u8>, &str); 4] = [
        (
            "another-zip.pack.sig",
            sign::sign_pack(&pack::sha256(&changed), &other_secret).into_bytes(),
            "[bad_signature]",
        ),
        (
            "bundle-sig.pack.sig",
            sign::sign(&pack::sha256(&zip), &other_secret).into_bytes(),
            "[bad_signature_file]",
        ),
        (
            "junk.pack.sig",
            b"not a signature\n".to_vec(),
            "[bad_signature_file]",
        ),
        ("empty.pack.sig", Vec::new(), "[bad_signature_file]"),
    ];
    for (file, text, code) in cases {
        std::fs::write(dir.join(file), &text).unwrap();
        let e = feature_dir::build_with(&skin, Some(&pack_zip), Some(&dir.join(file))).unwrap_err();
        assert!(e.message.ends_with(code), "{file}: {e:?}");
        assert_eq!(e.file, dir.join(file).display().to_string());
        let o = oss_pack(
            dir,
            &[
                "feature",
                "build",
                "skin",
                "--pack",
                "renamed.zip",
                "--pack-sig",
                file,
                "-o",
                "out.feature.zip",
            ],
        );
        refused(&o, code);
        assert!(
            !dir.join("out.feature.zip").exists(),
            "{file}: nothing written"
        );
    }
    // signed by someone else: verifies with the key it names, so it goes in
    std::fs::write(
        dir.join("theirs.pack.sig"),
        sign::sign_pack(&pack::sha256(&zip), &other_secret),
    )
    .unwrap();
    let b = feature_dir::build_with(&skin, Some(&pack_zip), Some(&dir.join("theirs.pack.sig")))
        .unwrap();
    assert!(
        matches!(b.bundle.pack_signature(), oss_pack::feature::PackSignature::Verified { key, .. } if key == sign::public_key(&other_secret))
    );
    // without its pack
    assert!(feature_dir::build_with(&skin, None, Some(&dir.join("theirs.pack.sig"))).is_err());
    refused(
        &oss_pack(
            dir,
            &["feature", "build", "skin", "--pack-sig", "theirs.pack.sig"],
        ),
        "--pack-sig needs --pack",
    );
}

/// A carried pack signature that fails never makes a bundle invalid: `feature
/// check` says so and passes, as a zone installs the pack as unsigned.
#[test]
fn check_passes_a_bundle_whose_pack_signature_fails() {
    let tmp = tempfile::tempdir().unwrap();
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/feature-bundle/fixtures");
    for (fixture, code) in [
        ("ps-tampered", "[bad_signature]"),
        ("ps-malformed", "[bad_signature_file]"),
    ] {
        let at = tmp.path().join(format!("{fixture}.feature.zip"));
        std::fs::copy(fixtures.join(format!("{fixture}.feature.zip")), &at).unwrap();
        let o = oss_pack(tmp.path(), &["feature", "check", at.to_str().unwrap()]);
        assert!(o.status.success(), "{o:?}");
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(
            out.contains("does not verify")
                && out.contains(code)
                && out.contains("installs the pack as unsigned"),
            "{out}"
        );
    }
}

/// Signing a bundle that carries its pack's signature, with any key, writes
/// that carried file beside it, byte for byte: never a pack signature by the
/// bundle's key, and never over the signer's `.pack.sig` given to --pack-sig.
#[test]
fn signing_a_carrying_bundle_keeps_the_pack_signers_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let (signer, _) = signed_setup(dir);
    let name = "example.round-hud-0.1.0.pack.sig";
    assert!(
        oss_pack(dir, &["pack", "sign", "renamed.zip", "--key", "test.key"])
            .status
            .success()
    );
    let theirs = std::fs::read(dir.join(name)).unwrap();
    let publisher =
        sign::write_secret(&dir.join("publisher.key"), &sign::new_secret().unwrap()).unwrap();
    assert_ne!(publisher, signer);

    // build --pack-sig with the publisher's key: the bundle is signed by the
    // publisher, and the pack signature beside it (the input, at its default
    // name) is still the signer's, unchanged
    let o = oss_pack(
        dir,
        &[
            "feature",
            "build",
            "skin",
            "--pack",
            "renamed.zip",
            "--pack-sig",
            name,
            "--key",
            "publisher.key",
            "-o",
            "skin.feature.zip",
        ],
    );
    assert!(o.status.success(), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("the pack signature the bundle carries"),
        "{o:?}"
    );
    assert_eq!(
        std::fs::read(dir.join(name)).unwrap(),
        theirs,
        "the signer's file is untouched"
    );
    let bundle = std::fs::read(dir.join("skin.feature.zip")).unwrap();
    let bundle_sig = std::fs::read(dir.join("skin.feature.sig")).unwrap();
    assert_eq!(
        sign::verify(&pack::sha256(&bundle), &bundle_sig, &[publisher]),
        Ok(publisher)
    );

    // feature sign of the carrying bundle, elsewhere: the carried bytes again
    std::fs::create_dir(dir.join("out")).unwrap();
    let o = oss_pack(
        dir,
        &[
            "feature",
            "sign",
            "skin.feature.zip",
            "--key",
            "publisher.key",
            "-o",
            "out/skin.feature.sig",
        ],
    );
    assert!(o.status.success(), "{o:?}");
    assert_eq!(std::fs::read(dir.join("out").join(name)).unwrap(), theirs);

    // a bundle carrying none: the pack is signed with the bundle's key, as before
    let o = oss_pack(
        dir,
        &[
            "feature",
            "build",
            "skin",
            "--pack",
            "renamed.zip",
            "--key",
            "publisher.key",
            "-o",
            "out/plain.feature.zip",
        ],
    );
    assert!(o.status.success(), "{o:?}");
    let beside = std::fs::read(dir.join("out").join(name)).unwrap();
    assert_eq!(
        sign::verify_pack_signature(
            &pack::sha256(&std::fs::read(dir.join("renamed.zip")).unwrap()),
            &beside,
            &[publisher]
        ),
        Ok(publisher)
    );
}

/// The pack archive's 4 MiB limit is the archive's: a pack signature file is
/// never read by checking, so a large one leaves the bundle valid.
#[test]
fn the_pack_size_limit_is_the_archives() {
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/feature-bundle/fixtures");
    let valid =
        oss_pack::feature::check(&std::fs::read(fixtures.join("ps-valid.feature.zip")).unwrap())
            .unwrap();
    let sig = valid.feature.pack_sig_path().unwrap();
    let mut files: Vec<(String, Vec<u8>)> = valid.files.clone().into_iter().collect();
    for (p, data) in files.iter_mut() {
        if *p == sig {
            *data = vec![b'x'; 5 * 1024 * 1024];
        }
    }
    let b = oss_pack::feature::check(&oss_pack::zip::write(&files)).unwrap();
    assert!(
        matches!(b.pack_signature(), oss_pack::feature::PackSignature::Fails(ref bad) if bad.code == "bad_signature_file")
    );
    // the archive itself still has its limit
    let zip = valid.pack.as_ref().unwrap().path.clone();
    for (p, data) in files.iter_mut() {
        if *p == zip {
            data.resize(5 * 1024 * 1024, 0);
        }
    }
    let e = oss_pack::feature::check(&oss_pack::zip::write(&files)).unwrap_err();
    assert_eq!(
        (e.code, e.at.as_deref()),
        ("file_too_large", Some(zip.as_str()))
    );
}

/// `feature sign` of a bundle whose carried pack signature fails writes the
/// bundle's signature and no pack signature beside it.
#[test]
fn signing_a_bundle_whose_carried_signature_fails_writes_no_pack_signature() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let fixtures =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/feature-bundle/fixtures");
    std::fs::copy(
        fixtures.join("ps-tampered.feature.zip"),
        dir.join("ps-tampered.feature.zip"),
    )
    .unwrap();
    let public = sign::write_secret(&dir.join("test.key"), &sign::new_secret().unwrap()).unwrap();
    let o = oss_pack(
        dir,
        &[
            "feature",
            "sign",
            "ps-tampered.feature.zip",
            "--key",
            "test.key",
        ],
    );
    assert!(o.status.success(), "{o:?}");
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("No pack signature written"),
        "{o:?}"
    );
    let bundle = std::fs::read(dir.join("ps-tampered.feature.zip")).unwrap();
    let sig = std::fs::read(dir.join("ps-tampered.feature.sig")).unwrap();
    assert_eq!(
        sign::verify(&pack::sha256(&bundle), &sig, &[public]),
        Ok(public)
    );
    let names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n.ends_with(".pack.sig")), "{names:?}");
}

/// `feature build -o` naming the pack signature given with --pack-sig is
/// refused, with or without a key, and the signer's file is untouched.
#[test]
fn build_never_writes_over_the_pack_sig_input() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    signed_setup(dir);
    let name = "example.round-hud-0.1.0.pack.sig";
    assert!(
        oss_pack(dir, &["pack", "sign", "renamed.zip", "--key", "test.key"])
            .status
            .success()
    );
    let theirs = std::fs::read(dir.join(name)).unwrap();
    for key in [&[][..], &["--key", "test.key"][..]] {
        let mut args = vec![
            "feature",
            "build",
            "skin",
            "--pack",
            "renamed.zip",
            "--pack-sig",
            name,
            "-o",
            name,
        ];
        args.extend_from_slice(key);
        refused(&oss_pack(dir, &args), "Not written");
        assert_eq!(std::fs::read(dir.join(name)).unwrap(), theirs, "{key:?}");
    }
}

/// A PNG header of `w` by `h`: the 24 bytes the page reads, all a check needs.
fn png_header(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend_from_slice(&w.to_be_bytes());
    b.extend_from_slice(&h.to_be_bytes());
    b
}

/// feature-bundle 0.12.0: a feature folder's `graphics/` goes into the
/// bundle, its slots checked; a stock picture that doesn't fit is refused at
/// its file, and a slot that breaks a rule at feature.toml.
#[test]
fn graphics_slots_build_and_check() {
    let tmp = tempfile::tempdir().unwrap();
    let (feat, hud) = folders(tmp.path());
    let slots = "\n[[graphics_slot]]\nid = \"flag\"\nlabel = \"Flag\"\nsheet = \"flag\"\nstock = \"graphics/flag.png\"\n\n\
                 [[graphics_slot]]\nid = \"beacon\"\nlabel = \"Beacon\"\nobject = 7000\nmax_width = 96\nmax_height = 96\nstock = \"graphics/beacon.png\"\n";
    write(&feat, "feature.toml", &format!("{FEATURE}{slots}"));
    std::fs::create_dir_all(feat.join("graphics")).unwrap();
    std::fs::write(feat.join("graphics/flag.png"), png_header(160, 32)).unwrap();
    std::fs::write(feat.join("graphics/beacon.png"), png_header(96, 40)).unwrap();
    let built = feature_dir::build(&feat, Some(&hud)).unwrap();
    assert_eq!(built.bundle.files["graphics/flag.png"], png_header(160, 32));
    let ids: Vec<&str> = built
        .bundle
        .feature
        .graphics_slots
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(ids, ["flag", "beacon"]);
    assert_eq!(
        oss_pack::feature::check(&built.zip)
            .unwrap()
            .feature
            .graphics_slots,
        built.bundle.feature.graphics_slots
    );

    std::fs::write(feat.join("graphics/beacon.png"), png_header(97, 40)).unwrap();
    let e = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert_eq!(
        e.file,
        feat.join("graphics/beacon.png").display().to_string()
    );
    assert!(e.message.ends_with("[graphics_size]"), "{e:?}");
    std::fs::write(feat.join("graphics/beacon.png"), png_header(96, 40)).unwrap();

    std::fs::write(feat.join("graphics/spare.png"), png_header(1, 1)).unwrap();
    let e = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert!(e.message.ends_with("[graphics_undeclared]"), "{e:?}");
    std::fs::remove_file(feat.join("graphics/spare.png")).unwrap();

    write(
        &feat,
        "feature.toml",
        &format!(
            "{FEATURE}{}",
            slots.replace("sheet = \"flag\"", "sheet = \"flags\"")
        ),
    );
    let e = feature_dir::build(&feat, Some(&hud)).unwrap_err();
    assert_eq!(e.file, feat.join("feature.toml").display().to_string());
    assert!(e.message.ends_with("[bad_graphics_slot]"), "{e:?}");
}

/// feature-bundle 0.12.0: a picture's size is read from its header alone:
/// a PNG's IHDR, a BMP's info header (a negative height counts as its
/// absolute value), and nothing for a header that isn't there.
#[test]
fn picture_sizes_come_from_headers() {
    use oss_pack::feature::picture_size;
    assert_eq!(picture_size("a.png", &png_header(160, 32)), Some((160, 32)));
    let mut no_ihdr = png_header(160, 32);
    no_ihdr[12..16].copy_from_slice(b"IDAT");
    assert_eq!(picture_size("a.png", &no_ihdr), None);
    assert_eq!(picture_size("a.png", &png_header(160, 32)[..23]), None);
    let bmp = |header: u32, w: i32, h: i32| {
        let mut b = b"BM".to_vec();
        b.resize(14, 0);
        b.extend_from_slice(&header.to_le_bytes());
        b.extend_from_slice(&w.to_le_bytes());
        b.extend_from_slice(&h.to_le_bytes());
        b
    };
    assert_eq!(picture_size("a.bmp", &bmp(40, 96, 40)), Some((96, 40)));
    assert_eq!(picture_size("a.bmp", &bmp(124, 96, -40)), Some((96, 40)));
    assert_eq!(picture_size("a.bmp", &bmp(12, 96, 40)), None);
    assert_eq!(picture_size("a.bmp", &bmp(40, 96, i32::MIN)), None);
    assert_eq!(picture_size("a.bmp", &bmp(40, -96, 40)), None);
    assert_eq!(picture_size("a.bmp", &bmp(40, 96, 40)[..25]), None);
}
