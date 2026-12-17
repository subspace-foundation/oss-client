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
