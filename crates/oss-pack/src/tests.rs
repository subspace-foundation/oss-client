use std::path::{Path, PathBuf};

use super::*;

fn examples() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

fn new_from(template: &str, dir: &Path) {
    let t = templates::find(template).expect("the template exists");
    let id = pack_id_for(dir).expect("an id from the folder name");
    new_pack(t, dir, &id).expect("new writes the pack");
}

/// `oss-pack new voice-menu x && oss-pack validate x` passes, for every
/// template, and the new pack takes its id from the folder.
#[test]
fn every_template_makes_a_valid_pack() {
    for t in templates::TEMPLATES {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("x");
        new_from(t.name, &dir);
        let pack = validate(&dir).unwrap_or_else(|p| panic!("{}: {p}", t.name));
        assert_eq!(pack.manifest.pack_id, "x", "{}", t.name);
        assert!(pack.manifest.files.is_none(), "a new folder has no [files]");
        assert_eq!(
            pack.entry.as_deref(),
            Some("scripts/main.lua"),
            "{}",
            t.name
        );
    }
}

/// The voice-menu template is the shipped example, file for file.
#[test]
fn the_voice_menu_template_is_the_example() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("my-menu");
    new_from("voice-menu", &dir);
    let made = validate(&dir).unwrap();
    let example = validate(&examples().join("voice-menu")).unwrap();
    assert_eq!(made.files, example.files);
    assert_eq!(made.content_hash, example.content_hash);
    assert_eq!(made.manifest.name, "Voice Menu");
    assert_eq!(made.manifest.pack_id, "my-menu");
}

/// `pack` output loads as a downloaded archive, with `[files]` matching
/// every file's SHA-256 and the same content hash as the folder; the folder
/// itself then validates with its new `[files]`.
#[test]
fn pack_output_loads_with_matching_hashes() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("voice-menu", &dir);
    let loose = validate(&dir).unwrap();
    let packed = pack_dir(&dir).unwrap();
    assert!(packed.manifest_changed);
    let back = pack::validate_archive(&packed.zip, API_VERSION, PROTO).unwrap();
    assert_eq!(back, packed.pack);
    assert_eq!(back.archive_sha256, Some(pack::sha256(&packed.zip)));
    assert_eq!(back.content_hash, loose.content_hash);
    let listed = back.manifest.files.clone().expect("[files] is filled in");
    assert_eq!(listed.len(), back.files.len());
    for (path, data) in &back.files {
        assert_eq!(listed[path], pack::hex(&pack::sha256(data)), "{path}");
    }
    assert_eq!(zip_name(&back), "x-1.0.1.zip");

    std::fs::write(dir.join("manifest.toml"), &packed.manifest).unwrap();
    assert_eq!(validate(&dir).unwrap().manifest.files, Some(listed));
    // Packing again changes nothing: the same folder is the same pack.
    let again = pack_dir(&dir).unwrap();
    assert!(!again.manifest_changed);
    assert_eq!(again.zip, packed.zip);
}

/// Packing the example folder gives the same files as the shipped zip.
#[test]
fn packing_the_example_matches_the_shipped_zip() {
    let packed = pack_dir(&examples().join("voice-menu")).unwrap();
    assert!(!packed.manifest_changed, "the example's [files] is current");
    let shipped = validate(&examples().join("voice-menu.zip")).unwrap();
    assert_eq!(packed.pack.files, shipped.files);
    assert_eq!(packed.pack.manifest, shipped.manifest);
}

/// Hidden files such as `.DS_Store` are left out of the zip, and said so.
#[test]
fn pack_leaves_out_hidden_files() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("blank", &dir);
    std::fs::write(dir.join(".DS_Store"), b"finder").unwrap();
    std::fs::create_dir(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), b"ref").unwrap();
    let packed = pack_dir(&dir).unwrap();
    assert_eq!(
        packed.skipped,
        [".DS_Store", ".git", ".luals", ".luarc.json"]
    );
    assert_eq!(
        packed.pack.files.keys().collect::<Vec<_>>(),
        ["scripts/main.lua"]
    );
}

/// A folder with hidden files in it (a git checkout, Finder's `.DS_Store`,
/// the editor stubs `new` writes) still validates as a loose pack, and with
/// the same content hash as the zip `pack` makes from it, which leaves them
/// out.
#[test]
fn a_folder_with_hidden_files_validates_with_its_zips_hash() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("voice-menu", &dir);
    std::fs::write(dir.join(".DS_Store"), b"finder").unwrap();
    std::fs::create_dir(dir.join(".git")).unwrap();
    std::fs::write(dir.join(".git/HEAD"), b"ref").unwrap();
    std::fs::write(dir.join("scripts/.notes.lua"), b"-- not packed").unwrap();
    assert!(dir.join(".luarc.json").exists() && dir.join(".luals").is_dir());
    let loose = validate(&dir).unwrap_or_else(|p| panic!("{p}"));
    assert!(
        loose
            .files
            .keys()
            .all(|p| !p.split('/').any(|c| c.starts_with('.')))
    );
    let packed = pack_dir(&dir).unwrap();
    let zipped = pack::validate_archive(&packed.zip, API_VERSION, PROTO).unwrap();
    assert_eq!(loose.content_hash, zipped.content_hash);
    assert_eq!(
        loose.files.keys().collect::<Vec<_>>(),
        zipped.files.keys().collect::<Vec<_>>()
    );
}

/// `new` writes the editor stubs: the client API and the sandbox's in
/// `.luals/`, and `.luarc.json` pointing the language server at them, as the
/// files in `luals/` (the ones CI's `luals` job checks).
#[test]
fn new_writes_the_editor_stubs() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("blank", &dir);
    let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
    assert_eq!(read(".luals/sandbox.lua"), luals::SANDBOX);
    assert_eq!(read(".luals/client.lua"), luals::CLIENT);
    assert_eq!(read(".luarc.json"), luals::LUARC);
    assert!(!dir.join(".luals/server.lua").exists());
    assert!(luals::LUARC.contains("\"workspace.library\": [\".luals\"]"));
}

/// `stubs --server` swaps the client API for the server's, and keeps a
/// `.luarc.json` the author already has; `stubs` puts the client API back.
#[test]
fn stubs_switch_the_api_and_keep_the_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join(".luarc.json"), "{}").unwrap();
    let written = luals::write(dir, luals::Kind::Client).unwrap();
    assert_eq!(written.len(), 2, "the settings file is not rewritten");
    luals::write(dir, luals::Kind::Server).unwrap();
    assert!(!dir.join(".luals/client.lua").exists());
    assert_eq!(
        std::fs::read_to_string(dir.join(".luals/server.lua")).unwrap(),
        luals::SERVER
    );
    assert_eq!(
        std::fs::read_to_string(dir.join(".luarc.json")).unwrap(),
        "{}"
    );
    luals::write(dir, luals::Kind::Client).unwrap();
    assert!(!dir.join(".luals/server.lua").exists());
    assert!(dir.join(".luals/client.lua").exists());
    assert!(luals::write(&dir.join("missing"), luals::Kind::Client).is_err());
}

/// Every refusal is one line: the file, then the client's sentence, which
/// names the field when the problem is in the manifest.
#[test]
fn problems_name_the_file_and_the_field() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("blank", &dir);
    let manifest = dir.join("manifest.toml");
    let good = std::fs::read_to_string(&manifest).unwrap();

    std::fs::write(&manifest, good.replace("0.1.0", "0.1")).unwrap();
    let p = validate(&dir).unwrap_err();
    assert_eq!(
        p.to_string(),
        format!(
            "{}: version \"0.1\" is not a version like \"1.0.0\" (each part at most 65535).",
            manifest.display()
        )
    );
    assert_eq!(
        pack_dir(&dir).unwrap_err(),
        p,
        "pack refuses it the same way"
    );

    std::fs::write(
        &manifest,
        good.replace("description = ", "# description = "),
    )
    .unwrap();
    assert_eq!(
        validate(&dir).unwrap_err().to_string(),
        format!(
            "{}: manifest.toml is missing the required field \"description\".",
            manifest.display()
        )
    );

    std::fs::write(&manifest, &good).unwrap();
    let script = dir.join("scripts/main.lua");
    std::fs::rename(&script, dir.join("scripts/Main.lua")).unwrap();
    let p = validate(&dir).unwrap_err();
    assert_eq!(p.file, dir.join("scripts/Main.lua").display().to_string());
    assert!(
        p.message
            .starts_with("scripts/Main.lua is not a valid pack path"),
        "{p}"
    );
    std::fs::rename(dir.join("scripts/Main.lua"), &script).unwrap();

    std::fs::write(dir.join("notes.txt"), b"todo").unwrap();
    assert_eq!(
        validate(&dir).unwrap_err().to_string(),
        format!(
            "{}: notes.txt is outside manifest.toml, scripts/, assets/ and sounds/.",
            dir.join("notes.txt").display()
        )
    );
    std::fs::remove_file(dir.join("notes.txt")).unwrap();

    // An edit after packing: the hint says how to bring [files] up to date.
    let packed = pack_dir(&dir).unwrap();
    std::fs::write(&manifest, &packed.manifest).unwrap();
    std::fs::write(&script, b"print('changed')").unwrap();
    let p = validate(&dir).unwrap_err();
    assert_eq!(
        p.to_string(),
        format!(
            "{}: scripts/main.lua does not match its hash in [files].",
            script.display()
        )
    );
    assert!(p.hint.unwrap().contains("oss-pack pack"));
    // pack itself refills [files], so it takes the edit.
    assert!(pack_dir(&dir).is_ok());
}

/// In a zip the file is shown inside it, `x.zip:manifest.toml`.
#[test]
fn problems_in_a_zip_name_the_file_inside_it() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("x.zip");
    let manifest = "pack_id = \"x\"\nversion = \"1.0.0\"\napi_version = 1\nname = \"X\"\n\
                    description = \"x\"\n[files]\n\"scripts/main.lua\" = \"00\"\n";
    let bytes = zip::write(&[
        ("manifest.toml".into(), manifest.as_bytes().to_vec()),
        ("scripts/main.lua".into(), b"print(1)".to_vec()),
    ]);
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(
        validate(&path).unwrap_err().to_string(),
        format!(
            "{}:manifest.toml: [files] entry \"scripts/main.lua\" must be a 64-character lowercase SHA-256.",
            path.display()
        )
    );
    assert_eq!(
        validate(&tmp.path().join("missing")).unwrap_err().message,
        "There is no such folder or file."
    );
}

#[test]
fn new_refuses_a_bad_id_or_a_full_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let t = templates::find("blank").unwrap();
    let dir = tmp.path().join("y");
    let p = new_pack(t, &dir, "Not An Id").unwrap_err();
    assert_eq!(p.file, "--id");
    assert!(p.message.contains("is not a valid pack id"), "{p}");
    assert!(!dir.exists(), "nothing is written for a bad id");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("keep.txt"), b"mine").unwrap();
    assert!(
        new_pack(t, &dir, "y")
            .unwrap_err()
            .message
            .contains("not empty")
    );
}

#[test]
fn pack_ids_come_from_folder_names() {
    assert_eq!(
        pack_id_for(Path::new("a/My Pack")).as_deref(),
        Some("my-pack")
    );
    assert_eq!(
        pack_id_for(Path::new("voice.menu_2")).as_deref(),
        Some("voice.menu_2")
    );
    assert_eq!(pack_id_for(Path::new("!!!")), None);
}

#[test]
fn hex_is_read_with_or_without_spaces() {
    assert_eq!(parse_hex("02 02 07 00"), Some(vec![2, 2, 7, 0]));
    assert_eq!(parse_hex("0102ff"), Some(vec![1, 2, 255]));
    assert_eq!(parse_hex("1"), None);
    assert_eq!(parse_hex("zz"), None);
    assert_eq!(hex_bytes(&[1, 0xab]), "01 ab");
}

/// The offline run drives the Voice Menu: F3 then 2 asks the zone for clip
/// 2, and the zone's PLAY plays it.
#[test]
fn an_offline_run_drives_the_voice_menu() {
    let pack = validate(&examples().join("voice-menu")).unwrap();
    let script = Script {
        keys: vec![(0.0, "F3".into()), (0.05, "2".into())],
        ext: vec![(0.1, vec![0x02, 0x02, 0x07, 0x00])],
        duration: Some(0.2),
        ..Default::default()
    };
    let mut lines = Vec::new();
    assert!(run_offline(&pack, &script, |_, l| lines.push(l)));
    for want in [
        "starts scripts/main.lua",
        "key F3",
        "key 2",
        "sends the zone DATA 01 02",
        "the zone sends DATA 02 02 07 00",
        "plays sounds/clip2.wav",
        "done",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want:?} in {lines:?}");
    }
    // No key hint is printed (oss-client#423): "key F3" working shows it.
    assert!(!lines.iter().any(|l| l.starts_with("prints:")), "{lines:?}");
}

/// A script that fails is reported, and the run says it did not go well.
#[test]
fn an_offline_run_reports_a_failing_script() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("blank", &dir);
    std::fs::write(
        dir.join("scripts/main.lua"),
        b"function on_load() error('boom') end",
    )
    .unwrap();
    let pack = validate(&dir).unwrap();
    let mut lines = Vec::new();
    let script = Script {
        duration: Some(0.05),
        ..Default::default()
    };
    assert!(!run_offline(&pack, &script, |_, l| lines.push(l)));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("error:") && l.contains("boom")),
        "{lines:?}"
    );
}

fn script_pack(source: &str) -> Pack {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("blank", &dir);
    std::fs::write(dir.join("scripts/main.lua"), source).unwrap();
    validate(&dir).unwrap()
}

/// An offline run gives an API 2 pack its graphics: `ui.image_size` knows
/// the pack's images, and `oss.burst` is said.
#[test]
fn an_offline_run_has_api_2_graphics() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("x");
    new_from("blank", &dir);
    let manifest = std::fs::read_to_string(dir.join("manifest.toml")).unwrap();
    assert!(manifest.contains("api_version = 1"), "{manifest}");
    std::fs::write(
        dir.join("manifest.toml"),
        manifest.replace("api_version = 1", "api_version = 2"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    // A 3 by 2 white PNG.
    std::fs::write(
        dir.join("assets/dot.png"),
        b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x03\x00\x00\x00\x02\x08\x06\x00\x00\x00\x9d\x74\x66\x1a\x00\x00\x00\x0e\x49\x44\x41\x54\x78\xda\x63\xf8\x8f\x04\x18\x90\x39\x00\x36\xf1\x17\xe9\x3d\x7f\x8b\xb4\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82",
    )
    .unwrap();
    std::fs::write(
        dir.join("scripts/main.lua"),
        "function on_draw_hud(ui)\n\
           local w, h = ui.image_size('assets/dot.png')\n\
           ui.text(0, 0, w .. 'x' .. h, { color = '#ff8800' })\n\
         end\n\
         function on_load() oss.burst({ x = 1, y = 2, image = 'assets/dot.png', count = 5 }) end\n",
    )
    .unwrap();
    let pack = validate(&dir).unwrap();
    let script = Script {
        duration: Some(0.15),
        ..Default::default()
    };
    let mut lines = Vec::new();
    assert!(
        run_offline(&pack, &script, |_, l| lines.push(l)),
        "{lines:?}"
    );
    for want in [
        "bursts 5 assets/dot.png at (1, 2) in the HUD",
        "on_draw_hud draws text(0, 0, \"3x2\")",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want:?} in {lines:?}");
    }
}

/// oss-client#107: an offline run can give the pack a player, players in
/// view and an arena, and runs the draw hooks, saying what they draw.
#[test]
fn an_offline_run_has_game_state_and_drawing() {
    let pack = validate(&examples().join("arena-clock")).unwrap();
    let me = |pid, name: &str, x, y| Player {
        pid: Some(pid),
        name: Some(name.into()),
        ship: Some(1),
        freq: Some(0),
        x: Some(x),
        y: Some(y),
        ..Player::default()
    };
    let script = Script {
        me: Some(me(0, "Tester", 8192.0, 8192.0)),
        players: vec![
            me(1, "Rival", 8300.0, 8150.0),
            me(2, "Other", 8000.0, 8000.0),
        ],
        arena: Some("Arena One".into()),
        duration: Some(0.2),
        ..Default::default()
    };
    let mut lines = Vec::new();
    assert!(run_offline(&pack, &script, |_, l| lines.push(l)));
    for want in [
        "enters arena Arena One",
        "on_draw_hud draws panel(437, 36, 150, 52, \"Arena One\"), \
         text(445, 52, \"Here 0:00\"), text(445, 68, \"2 in view\")",
    ] {
        assert!(lines.iter().any(|l| l == want), "{want:?} in {lines:?}");
    }
    // A drawing is said once, not every time it is drawn.
    assert_eq!(
        lines
            .iter()
            .filter(|l| l.starts_with("on_draw_hud"))
            .count(),
        1,
        "{lines:?}"
    );
}

/// A mistake in drawing code shows up offline, and fails the run.
#[test]
fn an_offline_run_catches_a_drawing_error() {
    let pack = script_pack("function on_draw_world(g) g.circle(1, 2, 3) end");
    let script = Script {
        duration: Some(0.05),
        ..Default::default()
    };
    let mut lines = Vec::new();
    assert!(!run_offline(&pack, &script, |_, l| lines.push(l)));
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("error:") && l.contains("on_draw_world")),
        "{lines:?}"
    );
}

/// Without a player or an arena, an offline run is as before: nobody, no
/// arena, and no arena hook.
#[test]
fn an_offline_run_without_a_game_has_no_player() {
    let pack = script_pack(
        "function on_load() print(tostring(oss.me()), #oss.visible_players(), tostring(oss.arena_name())) end\n\
         function on_arena_enter() print('entered') end",
    );
    let script = Script {
        duration: Some(0.05),
        ..Default::default()
    };
    let mut lines = Vec::new();
    assert!(run_offline(&pack, &script, |_, l| lines.push(l)));
    assert!(
        lines.iter().any(|l| l == "prints: nil\t0\tnil"),
        "{lines:?}"
    );
    assert!(!lines.iter().any(|l| l.contains("entered")), "{lines:?}");
}

/// `examples/README.md` lists every example zip with its id, version and
/// SHA-256, and each zip is its folder, packed: same files, same manifest
/// fields, a current `[files]`.
#[test]
fn the_examples_list_matches_the_zips() {
    let dir = examples();
    let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
    let rows: Vec<Vec<String>> = readme
        .lines()
        .filter(|l| l.starts_with("| ["))
        .map(|l| {
            l.trim_matches('|')
                .split('|')
                .map(|c| c.trim().trim_matches('`').to_string())
                .collect()
        })
        .collect();
    let mut zips: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            name.strip_suffix(".zip").map(String::from)
        })
        .collect();
    zips.sort();
    let mut listed = Vec::new();
    for row in &rows {
        let [link, id, version, sha] = row.as_slice() else {
            panic!("a row of four cells: {row:?}");
        };
        let name = link
            .split_once("](")
            .and_then(|(_, rest)| rest.strip_suffix(')'))
            .unwrap_or_else(|| panic!("a link to the folder: {link}"));
        listed.push(name.to_string());
        let zip = dir.join(format!("{name}.zip"));
        let bytes = std::fs::read(&zip).unwrap();
        assert_eq!(
            &pack::hex(&pack::sha256(&bytes)),
            sha,
            "{name}.zip's SHA-256"
        );
        let packed = validate(&zip).unwrap_or_else(|p| panic!("{p}"));
        assert_eq!(&packed.manifest.pack_id, id, "{name}");
        assert_eq!(&packed.manifest.version, version, "{name}");
        let folder = validate(&dir.join(name)).unwrap_or_else(|p| panic!("{p}"));
        assert_eq!(folder.manifest, packed.manifest, "{name}: folder and zip");
        assert_eq!(folder.files, packed.files, "{name}: folder and zip");
    }
    listed.sort();
    assert_eq!(listed, zips, "every example zip is listed once");
}

/// `validate` describes each ship sheet, and says when one is invalid
/// without failing the pack.
#[test]
fn ship_sheets_are_described_and_a_bad_one_is_not_fatal() {
    let pack = validate(&examples().join("big-ship")).expect("valid");
    assert_eq!(
        ship_sheet_notes(&pack),
        ["ship sheet id 1: assets/big-ship.png, 40 frames of 56x56"]
    );

    let mut bad = pack.clone();
    bad.manifest.ship_sheets.push(pack::SheetDecl {
        id: Some(1),
        asset: Some("assets/big-ship.png".into()),
        ..Default::default()
    });
    let notes = ship_sheet_notes(&bad);
    assert_eq!(notes.len(), 2);
    assert!(notes.iter().all(|n| n.contains("is invalid")), "{notes:?}");
}

/// Just enough of a PNG for `png_size`: the signature and an `IHDR` size.
fn png_header(w: u32, h: u32) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    b.extend(w.to_be_bytes());
    b.extend(h.to_be_bytes());
    b
}

/// `validate` names a sheet's usable roll image, and says when one won't be
/// drawn without making the sheet invalid.
#[test]
fn roll_images_are_described() {
    let mut pack = validate(&examples().join("big-ship")).expect("valid");
    pack.manifest.ship_sheets[0].roll_asset = Some("assets/big-ship-roll.png".into());
    pack.files
        .insert("assets/big-ship-roll.png".into(), png_header(560, 2240));
    assert_eq!(
        ship_sheet_notes(&pack),
        [
            "ship sheet id 1: assets/big-ship.png, 40 frames of 56x56, roll image assets/big-ship-roll.png"
        ]
    );
    pack.files
        .insert("assets/big-ship-roll.png".into(), png_header(560, 224));
    let notes = ship_sheet_notes(&pack);
    assert!(
        notes[0].starts_with("ship sheet id 1: assets/big-ship.png, 40 frames of 56x56; roll image assets/big-ship-roll.png won't be drawn"),
        "{notes:?}"
    );
}

/// The example skins pack: three Warbird skins with roll images. A sheet
/// that claims to be a skin but isn't stock-sized is invalid, and the note
/// says what a skin needs.
#[test]
fn skins_are_described() {
    let mut pack = validate(&examples().join("skins")).expect("valid");
    let notes = ship_sheet_notes(&pack);
    assert_eq!(
        notes[0],
        "ship sheet id 1 \"Ember\": assets/ships/ember.png, 40 frames of 36x36, a skin for Warbird, roll image assets/ships/ember-roll.png"
    );
    assert_eq!(notes.len(), 3);
    let big = validate(&examples().join("big-ship")).expect("valid");
    pack.files.insert(
        "assets/ships/ember.png".into(),
        big.files["assets/big-ship.png"].clone(),
    );
    let notes = ship_sheet_notes(&pack);
    assert!(
        notes[0].starts_with("ship sheet 1 is invalid")
            && notes[0].contains("as a skin (skin_ships)"),
        "{notes:?}"
    );
}
