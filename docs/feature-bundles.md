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
so signing never changes the bundle.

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
bundle, for a client whose "Zone scripts" setting runs only signed packs. Publish it with
the bundle and its `.feature.sig`. A zone does not read it from beside the bundle: it reads
a pack's signature from beside the pack's archive, `pack/<pack_id>-<version>.pack.sig`, so
the zone's operator puts the file there, next to the pack archive the bundle installs.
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
