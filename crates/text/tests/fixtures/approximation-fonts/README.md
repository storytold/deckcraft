# Approximation fallback fixtures

The two TrueType fonts in this directory are tiny test-only faces generated from
scratch by `make_fixtures.py` with FontTools 4.62.1. Their glyph outlines are
simple geometric squares. The primary face is weight 700 and covers digits,
period, comma, slash, and space while omitting U+2248. The fallback face is
weight 400 and covers the same characters plus U+2248.

The script is the complete source for both files. There are no upstream font
inputs, copied outlines, or product font assets. The fixtures are dedicated to
the `deckcraft-text` unit test and are not bundled in application builds. Both
generated files and the script are released under CC0-1.0. They remain under
`crates/text/tests/fixtures` following the repository's existing local font
fixture pattern, rather than the product-font source location in `craft-fonts`.
