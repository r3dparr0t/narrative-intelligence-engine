# Narrative Intelligence Engine (NIE)

Local-first Rust engine that reads a Markdown/Obsidian vault and builds an evidence-grounded model of its narrative structure. Source of truth: `docs/SOURCE_CONTRACT.md`.

## Status

Milestone 0 (Source Integrity) and the browser step are implemented through step E3: `nie-domain` (source integrity), `nie-ingest` (scan, identity matching, Markdown/Obsidian parser), `nie-storage` (SQLite, blob store, atomic scan commits), `nie-app` (composition root, settings, job controller, workspace), `nie-ollama` (finding Ollama and its models), `nie-server` (the local web server, its JSON API and guards, the bilingual English/Persian browser page, and the `nie` program) `nie-normalize` (Persian/Arabic search-key normalization as a derived view with an offset map back to exact source) and `nie-search` (lexical search over normalized tokens: ZWNJ-aware, Arabic/Persian variants unified, exact-fragment evidence, in the page and at `GET /api/search`).

Story tables are built too (DEC-006, DEC-018 proposed): story identity, multi-role memberships, merge/split links and the recorded human judgement every story write requires, in the page and at `GET/POST /api/stories`. So is human judgement on continuity hypotheses (DEC-019 proposed): a pending review queue in the page and at `GET /api/hypotheses`, accept linking the two document ids without merging them, reject remembered so it does not resurface, changed decisions superseding the old. Deterministic candidate generation is built too (DEC-020 proposed): a moved-and-edited note is proposed as a `move_and_edit` hypothesis from token similarity, with its score, for the same review queue. Story-aware search filtering is built too (DEC-021 proposed): search can be limited to one story (merge partners included) and/or one membership role, only current members match, and every hit shows its story memberships. Story-membership candidates are built too (DEC-022 proposed): deterministic signals — heading or file name matching the story label, frontmatter/wikilink references, likeness to a current member — propose that a note belongs to a story, for the author's accept (with role) or reject, and a rejection is remembered. Entity and relation candidates are built too (DEC-023 proposed): wikilinks and frontmatter propose entities, and an explicit extraction asks the chosen Ollama model for entities and relations — stored only when their evidence quote is an exact substring of the source — for the author's accept (kind choice, predicate edit) or reject, with rejections remembered. Motif candidates are built too (DEC-024 proposed): distinctive phrases recurring across notes, frontmatter motif keys, and the model propose motifs with their exact occurrences, for the author's accept (label editable) or reject, with rejections remembered. Semantic retrieval is built too (DEC-025 proposed): a separately chosen embedding model indexes note chunks when the author asks, search can rank by meaning or fuse both rankings, and every hit still shows its exact fragment and each score's part. Scan preview is built too (DEC-026 proposed): before starting, the author can see what a scan would find — new, changed, moved, unchanged, absent and unreadable files classified per path — with nothing saved. Entity and motif search filters are built too (DEC-027 proposed): search can be limited to notes mentioning an accepted entity or carrying an accepted motif in their current text, combined with the story filter in every ranking mode, and hits show the entities and motifs present. Story merge/split is built too (DEC-028 proposed): each story expands in the page to its members, links and decision history, with add/remove/role-change, merge/unmerge and split — every write a recorded judgement, nothing deleted. Entity and motif merge/split is built too (DEC-029 proposed): accepted entities and motifs merge by recorded judgement (kinds need not match) and search filters read through the merged group, and selected mentions or occurrences split onto a fresh accepted record by recorded assignment — evidence rows never rewritten, extraction absorbing into the split record instead of duplicating it. The block-membership picker is built too (DEC-030 proposed): in a story's detail a note can join whole or by one of its blocks, listed with kind, heading context and exact preview, and adding a member twice is refused. The remaining §2.7 search filters are built too (DEC-031 proposed): search can be limited by source folder, accepted relation type, the file's last-modified date and whether a judgement is still owed on a note, combined with every other filter in every ranking mode. Relation merge and split are built too (DEC-032 proposed): accepted relations naming one fact under variant wordings merge by recorded judgement and the relation-type filter reads through the merged group, and selected evidence splits onto a fresh accepted relation by recorded assignment — evidence rows never rewritten, extraction absorbing into merged and split records instead of duplicating them. Several decisions (DEC-007, DEC-009 to DEC-032) are still proposed, awaiting the author's decision; see `docs/decisions/`.

## Requirements

Rust 1.85 or newer (the dev-dependency tree needs it).

## Run

```sh
cargo run -p nie-server --bin nie
```

This starts the local server on loopback (default port 7878) and opens the page in the browser. Options: `--data-dir`, `--port`, `--no-browser`, `--help`.

## Run the tests

```sh
cargo test
```

## Layout

```text
crates/nie-domain/   ids, hash, RawSource/DecodedSource, spans, OffsetMap (no I/O)
crates/nie-ingest/   vault scan, identity matching, Markdown/Obsidian parser
crates/nie-storage/  SQLite store, blob store, atomic scan commits
crates/nie-app/      composition root: ingest, settings, jobs, workspace
crates/nie-ollama/   finding Ollama and listing its models
crates/nie-server/   local web server, JSON API, embedded page, the nie program
crates/nie-normalize/ Persian/Arabic search-key normalization, derived views
crates/nie-search/    lexical search, derived in-memory inverted index
crates/nie-analysis/  deterministic candidate generation from content similarity
docs/                design documents and the decision log
```
