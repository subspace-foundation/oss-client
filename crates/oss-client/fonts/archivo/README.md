# Archivo

The typeface of the start-up screen (the lobby): zone names, headings and text. It is the variable
version, so one file gives every weight and width the lobby uses (`src/game/lobby/text.rs`). It is
built into the program with `include_bytes!` and rasterised into a glyph atlas when the lobby first
draws, so it needs no file at run time.

Archivo is by The Archivo Project Authors and is used unmodified under the SIL Open Font License
1.1, which is in [`OFL.txt`](OFL.txt) beside this file. The OFL, not this repository's GPL, covers
the font file.
