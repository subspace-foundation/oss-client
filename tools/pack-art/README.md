# Pack art: generate a pack's UI art

`packart.py` makes one piece of art for a UI pack (a window frame, a panel, a
button, an icon) from a sentence describing it. It asks OpenAI's Images API
for the picture, then finishes it for the pack: the exact size in pixels,
clean transparency, an optional margin for 9-slice frames, an optional
colour limit, and a small PNG.

Calls cost money, so the tool is careful about it:

- **Nothing is sent unless you add `--paid`.** Without it you see the request
  and what it could cost.
- **Every pack has a budget.** Each paid call is written to the pack's ledger
  (`--ledger`). A call that could take the pack past `--budget` (5.00 USD
  unless you say otherwise) is refused, and the tool says how much is left.
- **Every image says where it came from.** `--provenance` adds one line per
  image (file, model, date, prompt) to a Markdown file you can quote in the
  pack's pull request.

## 1. Install

You need Python 3.10 or later and numpy (the tool is tested with 2.2.6):

```bash
python -m pip install numpy==2.2.6
```

## 2. Try it for free

From this folder (`tools/pack-art`):

```bash
python packart.py --prompt "a dark teal glass window frame with thin mint edges" \
    --size 784x446 --transparent --pad 6 --out frame.png \
    --ledger my-pack/art-ledger.json --provenance my-pack/ART.md
```

This sends nothing. It prints the request and the most it could cost, and
how much of the pack's budget is left.

## 3. Pay for it

You need an OpenAI API key. Put it in the `OPENAI_API_KEY` environment variable, or
in a file only you can read, and name that file with `--key-file`. Never put
the key on the command line or in the repository. Then add `--paid` to the same command:

```bash
python packart.py --prompt "a dark teal glass window frame with thin mint edges" \
    --size 784x446 --transparent --pad 6 --out frame.png \
    --ledger my-pack/art-ledger.json --provenance my-pack/ART.md --paid
```

It writes `frame.png`, keeps the API's own image beside it as
`frame.raw.png`, records the call and its cost in the ledger, and adds a line
to `ART.md`. The original is saved before anything else, so if the image cannot be finished,
what you paid for is still there. The tool never overwrites a file: choose a
new `--out` for each try.

The tool refuses `--paid` when the `CI` environment variable is set: CI never
pays.

## Options

| Option | What it does |
|---|---|
| `--prompt` or `--prompt-file` | What to draw. Say what it is for ("a button", "a 9-slice frame") and the style. |
| `--size WxH` | The finished size in pixels. The tool asks for the API size nearest that shape (1024x1024, 1536x1024 or 1024x1536), then scales it to cover your size and trims the middle. |
| `--transparent` | Ask for a transparent background. |
| `--pad N` | Shrink the art inside a transparent margin of N pixels, so a 9-slice frame's edges sit inside the image. |
| `--alpha keep\|clean\|hard` | `clean` (the default) clears near-transparent haze and makes near-solid pixels solid; `hard` makes every pixel fully solid or fully clear; `keep` leaves alpha alone. |
| `--colours N` | At most N colours (2 to 256), for a crisp, flat look. The PNG is then written with a palette. |
| `--model` | The image model (default `gpt-image-2.5-sunburst`). |
| `--quality` | `low`, `medium` or `high` (the default). Higher costs more. The API's `xhigh` and `max` are not offered: OpenAI publishes no per-image figures for them, so the tool could not bound their cost. |
| `--allow-text` | Let the art contain text. Without it the tool asks for none and warns if the image seems to have some. |
| `--ledger FILE` | The pack's spend ledger. Required with `--paid`. Keep it with the pack's working files. |
| `--budget USD` | What the ledger may reach (default 5.00; a finite amount, 0 or more). |
| `--provenance FILE` | A Markdown file to add a line to for each image. |
| `--key-file FILE` | Read the key from this file instead of `OPENAI_API_KEY`. |
| `--paid` | Send the request. This costs money. |

## What a call costs

OpenAI charges image models by token. On 2026-12-08 the page at
<https://developers.openai.com/api/docs/pricing> listed $30 per million
image-output tokens and $5 per million text-input tokens for the current GPT
image models; check it before relying on these figures. The rates the tool uses are at the top of `packart.py`, with the date they were
read.

OpenAI does not publish a per-image price for the current models. The tool
estimates one on purpose too high: its table of output tokens per quality is
taken from the per-image prices OpenAI published for an earlier model, rounded up, and then doubled. That estimate only decides
whether a call may go ahead. After the call, the ledger records the cost of
the tokens the API reports using, and that cost is what counts against the
budget. A call that fails without reporting stays in the ledger at its
estimate, because it may still have been charged, and so does one whose
reported usage is incomplete, or says no tokens went in or came out of a call
that made an image. That includes a connection cut off partway through the
answer: the tool says so plainly, without a traceback. If the ledger file is
deleted while a call is in flight, the call is recorded again in a new ledger
when it comes back, with a warning, so its cost is never dropped.

Runs side by side are safe: a run holds the ledger's lock file
(`<ledger>.lock`) while it checks the budget and records its call, so two
runs never both spend the last of a budget or drop each other's entries.

The lock file and the API's originals are working files, not part of a pack.
In a pack kept in git, add them to its `.gitignore`:

```
art-ledger.json.lock
*.raw.png
*.raw.response.json
```

with the lock named after your ledger (`<ledger>.lock`). The ledger itself is
worth keeping: it is the pack's record of what its art cost.

The key must be a single word of printable characters: one with spaces or
control characters in it is refused (without being shown). The tool sends
only to `https://api.openai.com` and never follows a redirect, so the key
cannot be carried anywhere else. On Linux and macOS it warns when the key
file can be read by other users.

## Text and logos

Pack art should not carry words or brands. Unless you pass `--allow-text`, the tool adds a
sentence to the prompt asking for no text, letters, numbers, logos or
watermarks. It then looks for a row of small, evenly spaced marks of one
height, the way letters sit. This is a rough check, not reading: it can miss
text and can flag a row of rivets. Always look at the image yourself before
using it.

## Tests

```bash
python -I test_packart.py
```

The tests use a fake API on your own machine. They need no key and cost nothing. CI runs them,
and CI never calls the real API.
