# Skaf Docs proofing

The Docs engine and paragraph layout share this library. The checker returns
byte ranges in the original UTF-8 text. Normalization happens inside word
lookups. Custom dictionary file access and Review commands live in the engine.

## English data

The default build works offline. The two compressed indexes contain 160,495
words with the same ordering. Hyphenation loads the second index on demand.
The source is Grady Ward’s [Moby Hyphenator II](https://www.gutenberg.org/ebooks/3204),
released into the public domain in January 2001. To rebuild both indexes,
download [files.zip](https://www.gutenberg.org/files/3204/files.zip) and run
the following command from the workspace root.

```sh
cargo xtask generate english /path/to/files.zip
```

The generator verifies the uncompressed input size and SHA-256 digest. It
selects single ASCII words, keeps apostrophes, and intersects break positions
when a word has several entries. The spelling module also handles common
inflections, modern vocabulary and regional alternatives.

## Optional dictionaries and patterns

Select a dictionary folder in Docs or set `SKAF_DICTIONARIES`. The loader
also checks existing user installations, language packs, and system folders.
An explicit pack path must stay inside its pack directory. On Unix the loader
opens each component relative to a directory descriptor and rejects symlinks.

For embedded data, set `SKAF_DOCS_LANGUAGE_DIR` to a folder containing
locale subdirectories or to its parent if the folder is named `language-data`.
English spelling uses pairs of `spelling.aff` and `spelling.dic` files in
`en-us`, `en-gb`, `en-ca` or `en-au`. Supply the corresponding licence
files with them. For SCOWL, include `en-us/LICENCE-SCOWL.txt`. American
English can also use `en-us.dic` for explicit breaks. Supply
`hyphenation.pat` for English, German, Italian, Polish or Portuguese.

`SKAF_DOCS_LANGUAGES` accepts a comma-separated list of additional languages.
The default selects all available pattern files. Use `en` for English alone.
The older build variables `CRAFT_I18N_DIR` and `CRAFT_PROOF_EMBED` are
accepted. Set `CRAFT_I18N_REQUIRED=1` to fail the build on missing files.
Installed and optional data retain their own notices.

## Verification and limits

Run `cargo test --locked -p skaf-docs-proof -p skaf-docs-engine -p skaf-docs-layout`.
Tests cover byte offsets, dictionary file handling, pattern decoding, spelling,
grammar, and editor integration. The affix reader implements a subset of
Hunspell directives. Arbitrary third-party dictionaries can produce different
results. Search limits bound work on large inputs and can omit suggestions.
