# Narrative Intelligence Engine (NIE)

Local-first Rust engine that reads a Markdown/Obsidian vault and builds an evidence-grounded model of its narrative structure. Source of truth: `docs/SOURCE_CONTRACT.md`.

## Status

Milestone 0 (Source Integrity), step A: `nie-domain` is implemented and tested (37 tests): raw/decoded source, coordinate-space spans, content-verified offset maps bound to their source, evidence fragments.
Not yet built: `nie-ingest` (scan, parse, identity), `nie-storage` (SQLite, blob store), `nie-cli`.

## Requirements

Rust 1.85 or newer (the dev-dependency tree needs it).

## Run the tests

```sh
cargo test
```

## Layout

```text
crates/nie-domain/   ids, hash, RawSource/DecodedSource, spans, OffsetMap (no I/O)
docs/                design documents and the decision log
```
