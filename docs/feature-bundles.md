# Making a feature bundle

A **feature** is something a zone owner adds to a zone as one thing: a game mode, a shop,
kill streaks. Most features have two halves that only work together, a server module (Lua)
that runs the rules and a client pack that shows them. A **feature bundle** carries both in
one archive, `<id>-<version>.feature.zip`, with one version, what the feature needs from the
zone, and what it may do there. The format is the `feature-bundle` page of the extension
spec; `oss-pack feature` builds bundles and runs the same checks a catalogue and a zone run,
and passes the spec's conformance vectors.

Make the pack first, as [packs.md](packs.md) shows. A bundle can also have only a module,
or only a pack whose server half is built into the zone.

## The feature folder

```
round-mode/
  feature.toml        the bundle's manifest
  module.toml         the module's manifest (server/module.toml in the bundle)
  main.lua            the module's main chunk
  scripts/            the module's other scripts, if any
  README.md           optional, shown by a catalogue; so are CHANGELOG.md and media/
```

`feature.toml` says what the feature is, what it needs and what it may do:

```toml
id = "example.round-mode"
version = "0.1.0"
name = "Round mode"
summary = "Rounds with a timer on the HUD."
license = "MIT"
module = "server/"

[requires]
server_api = ">=0.4"      # the module API versions the module runs on

[uses]
store = "none"            # the module keeps no saved data
scope = ["arena"]         # installed in chosen arenas, not the whole zone
```

`[uses]` is a limit the zone enforces, not a label: a module that declares no ledger access
gets none, and one that declares a cap cannot pay out past it. The spec page lists every
field.

### Graphics slots

A mode can let each arena pick some of its pictures (feature-bundle 0.12.0). Each
`[[graphics_slot]]` is one picture: a stock sheet the arena wears in place of the game's
own (`sheet`, such as `flag`), or a picture a level-file object shows, which the module
moves (`object`, its number, with the largest size it takes). A slot's own picture, worn
while nothing else is picked, goes in the folder's `graphics/`:

```toml
[[graphics_slot]]
id = "flag"
label = "Flag"
sheet = "flag"
stock = "graphics/flag.png"

[[graphics_slot]]
id = "beacon"
label = "Beacon"
object = 7000
max_width = 96
max_height = 96
stock = "graphics/beacon.bmp"
```

A bundle has at most 16 slots, and an `object` slot needs a module. `graphics/` holds only
the slots' `stock` pictures, `.png` or `.bmp`, at most 1 MiB each. Each must fit its slot:
exactly the sheet's size, or at most the object's. `check` reads only each picture's
header for its size, and reports the spec's codes: `[graphics_missing]`,
`[graphics_undeclared]`, `[graphics_image]` (a header it can't read) and
`[graphics_size]`.

## Build it

```bash
oss-pack feature build round-mode --pack round-hud
```

```
Filled in pack in round-mode/feature.toml.
Wrote example.round-mode-0.1.0.feature.zip (2066 bytes): feature example.round-mode 0.1.0.
  module round_mode 0.1.0, server API 0.4.0
  pack pack/example.round-hud-0.1.0.zip, identity 9e18…37b1
  identity (the bundle's SHA-256): 96d4…cdcd
```

`--pack` is the pack's folder (packed as `oss-pack pack` packs it) or its zip (used
unchanged). `build` writes the pack's id, version and SHA-256 into `feature.toml`'s `pack`
table, so the bundle pins exactly that pack; it checks the bundle and writes nothing if
the check fails. The same files always make the same bundle, byte for byte. `-o` names the
file, or a folder to write it in.

## Check it

```bash
oss-pack feature check example.round-mode-0.1.0.feature.zip
```

A problem is one line, the file it is in, the spec's message and the spec's code:

```
error: round-mode/module.toml: server/module.toml has version "0.2.0", but the bundle is version "0.1.0". [version_mismatch]
```

`check` runs the spec's checks in the spec's order: the archive, the layout, `feature.toml`,
`module.toml` against the module manifest rules, and the embedded pack against the pack
format. Then it compiles every script in `server/` and reports one that does not compile
as `[syntax]`.

## Sign it

Zones install only bundles signed by a publisher they trust. A signature is a small file,
`<id>-<version>.feature.sig`, published beside the bundle; it signs the bundle's SHA-256,
so signing never changes the bundle. A bundle with a pack also gets the pack's signature
beside it, made with the same key, except for a bundle that carries its pack's signature:
that one gets the carried file instead ([Carry the pack's
signature](#carry-the-packs-signature)).

```bash
oss-pack feature keygen ~/keys/round-mode.key     # once: prints the public key
oss-pack feature sign example.round-mode-0.1.0.feature.zip --key ~/keys/round-mode.key
oss-pack feature check example.round-mode-0.1.0.feature.zip --trust <public key>
```

A zone's operator adds the public key to the zone's `[Features] Keys`. `build` signs too,
given `--key`.

A bundle that holds a pack signs that pack as well. `feature sign`, and `feature build`
given `--key`, also write `<pack_id>-<version>.pack.sig` beside the bundle's signature
(here `example.round-hud-0.1.0.pack.sig`): the signature of the exact pack zip inside the
bundle, for a client whose "Zone scripts" setting runs only signed packs. A zone does not
read it from beside the bundle, so to have zones send it to clients, build the bundle again
with the file inside it ([Carry the pack's signature](#carry-the-packs-signature)).
`oss-pack pack sign` signs a pack's zip on its own ([Making a pack](packs.md#sign-it)).

Neither command writes over the key file or the archive it signs, nor a link to either:
`-o` naming one of them is refused. `feature build` checks before it writes anything,
the bundle included. With or without `--key`, it never writes the bundle over a pack zip
given with `--pack`, nor a link to it. With `--key`, the bundle and its two signatures
also may not land on the key file, on that pack zip, or on each other. Building over an
earlier build of the same bundle is allowed.

The secret key never goes on the command line. `--key` reads a key file that only its
owner can read (`keygen` makes it that way and never replaces a file). On Unix it refuses
a key file that is a link, belongs to another user, or that others can read; on Windows it
makes no such check, so keep the key in a folder only you can open. In CI, keep the key
file's text in the CI's secret store and pass the name of the environment variable that
holds it with `--key-env`:

```bash
oss-pack feature build round-mode --pack round-hud --key-env FEATURE_SIGNING_KEY
```

**Never commit a secret key.** A key in a repository is a key anyone can sign with, and the
only way to stop trusting it is for every zone to remove it, which also refuses everything
it ever signed.

### Carry the pack's signature

A bundle can carry its pack's signature: the pack's own `.pack.sig` file, unchanged, at
`pack/<pack_id>-<version>.pack.sig` beside the pack's zip (feature-bundle 0.13.0). The
signature then goes wherever the bundle goes, and a zone that installs the bundle checks it
and keeps it beside the pack, to send to clients with the pack. Sign the pack's zip first,
then build with `--pack-sig`:

```bash
oss-pack pack sign example.round-hud-0.1.0.zip --key ~/keys/round-hud.key
oss-pack feature build round-mode --pack example.round-hud-0.1.0.zip \
    --pack-sig example.round-hud-0.1.0.pack.sig
```

```
  pack signature pack/example.round-hud-0.1.0.pack.sig, by key 060309c7…0ec7 (it verifies; trusting that key is the client's choice)
```

`--pack-sig` needs `--pack`, and the zip must be the one the signature signs: `build`
checks it against that zip with the key it names, as a zone does, and writes nothing if it
fails (`[bad_signature]` for another zip's signature, `[bad_signature_file]` for a file that
is not a pack signature, a bundle's `.feature.sig` included). The pack's signer may be
someone other than the bundle's: the signature is the pack's, whoever signs the bundle.
Without `--pack-sig` the bundle is exactly what it was before.

Since the bundle's signature covers the whole bundle, sign it after building, or build
with `--key`. Signing a bundle that carries its pack's signature writes beside it the
bundle's `.feature.sig` and, as its `.pack.sig`, the carried file again, byte for byte:
never a pack signature made with your key. So the pack signer's file you gave to
`--pack-sig` is never written over, even with `-o` beside it. If the carried signature does
not verify, no `.pack.sig` is written beside the bundle, and the command says why. `feature check` shows a carried signature and whether it verifies; one that
fails never makes the bundle invalid (a zone installs the pack as unsigned). To check it
against the keys you trust, as a client does:

```bash
oss-pack pack verify example.round-mode-0.1.0.feature.zip --trust <public key>
```

A `.pack.sig` in `pack/` with any other name, or in a bundle with no pack, is refused
(`[pack_signature_undeclared]`), and any other `.sig` file there is `[file_type]`.
