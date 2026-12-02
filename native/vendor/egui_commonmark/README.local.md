# Local renderer patch

This is the crates.io source of `egui_commonmark` 0.26.0, with its original
MIT and Apache-2.0 licenses. The workbench selects it via `[patch.crates-io]`.

The local change is in `src/parsers/pulldown.rs`, in `item_list_wrapping`.
The list marker and the item body are separate widgets. The original body's
centered wrapping layout reserved the height of an interactive widget for its
first row, pushing the text down relative to the marker. The patched layout
starts at the height of one body-text row, aligns at the top, and keeps
continuation lines in the body column.

The viewer also exposes optional prose leading, used by chat replies. Prose
galleys and list marker boxes use the same expanded line height, so increasing
the spacing between wrapped lines keeps the markers aligned on the first line.
