# Source Contract
## Raw bytes, decoded text, derived views, spans, and identity

**Status:** Draft v0.3 — partially implemented; not yet frozen  
**Applies to:** Milestone 0 — Source Integrity  
**Rule:** No implementation is accepted or frozen until this contract is reviewed. Experimental code may exist, but its status and known gaps must be recorded. Every invariant below gets a failing-capable test.

### Implementation snapshot

Implemented: `nie-domain`; in `nie-ingest`, the scanner (DEC-008), identity matching (§5.3) and the Markdown/Obsidian parser (DEC-009); `nie-storage` (DEC-010); the composition root `nie-app` with `App::ingest`, vault registration and relocation (DEC-011); and, for the browser step (PRODUCT_REQUIREMENTS), `nie-ollama` (finding Ollama and listing its models) and the settings model with its file (DEC-012). Also implemented (step E2a): cooperative control of the scan and the ingest, so a job can report progress, be paused between files and be stopped with nothing saved (DEC-013). Also implemented (step E2b): the job controller that runs the ingest in the background with start, pause, resume and stop, one job at a time. Also implemented (step E2c): the workspace, which keeps the settings, switches vaults by path, and locks the model, address, folder, language and port while a job runs. Also implemented (step E2d): the local web server with its JSON API and guards, the real listener (port fallback, moving to a new port, shutdown), the browser opener and the `nie` program (DEC-014). Also implemented (step E3): the bilingual browser page with the gear icon — job controls with progress, settings for model, address, vault folder, port and language, the folder browser, the moved-vault question, and locking shown while a job runs (DEC-015). Also implemented: normalization as a derived view in `nie-normalize` — Persian/Arabic search keys with a versioned policy, an explicit recorded ZWNJ policy, and an offset map back to exact source fragments (DEC-016). Also implemented: lexical search in `nie-search` — a derived, rebuildable in-memory inverted index over normalized tokens (ZWNJ parts and joined forms, Arabic/Persian variants and digits unified), transparent lexical score with a separate heading boost, exact-fragment evidence, `GET /api/search` and the page's search box (DEC-017; Tantivy deferred). Also implemented: Story tables (DEC-006, DEC-018) — story identity, multi-role memberships of documents and blocks, merge/split links, supersede-never-delete, and the recorded human judgement every story write requires, at `GET/POST /api/stories` with a minimal page section. Also implemented: human judgement on continuity hypotheses (DEC-019) — the pending queue with judging context, accept/reject by a recorded named judgement, changed decisions superseding the old, rejected hypotheses not resurfacing, at `GET /api/hypotheses` with a bilingual review card. Also implemented: deterministic candidate generation in `nie-analysis` (DEC-020) — a moved-and-edited note is proposed as a `move_and_edit` hypothesis from Dice similarity over normalized token forms, with the score recorded in its basis, for the same human-judgement queue; nothing is accepted automatically. Also implemented: story-aware search filtering (DEC-021) — `GET /api/search` accepts `story` and `role`, only current members are eligible (document- or block-level, merge partners included, superseded memberships never), the filter applies before the hit cap, memberships are read fresh so the cached index never serves stale membership, and every hit is annotated with its current memberships. Also implemented: story-membership candidates (DEC-022) — deterministic signals (heading/file-name label match, frontmatter/wikilink reference, similarity to a current member at 700‰) propose that a live document belongs to an existing story, stored in schema v4 with a judgement history, the (story, document) pair as resurface key so a rejection never resurfaces, acceptance only through the judgement gate with the role chosen at accept time, generated after ingest and story writes, at `GET /api/membership-candidates` with a bilingual page section. Also implemented: entity and relation candidates (DEC-023) — wikilink/frontmatter signals and explicit, author-triggered model extraction whose proposals are stored only when their evidence quote is an exact substring of a source block (a relation's evidence containing both names), schema v5 with judgement histories, (normalized name, kind) and normalized-triple resurface keys so rejections never resurface, acceptance only by named human judgement with kind choice / predicate edit, at `GET /api/entity-candidates`, `GET /api/relation-candidates`, `GET /api/entities` and `POST /api/entities/extract` with a bilingual page card. Also implemented: motif candidates (DEC-024) — distinctive phrases recurring across documents (n-grams with document-frequency bounds and stopword suppression, ranked by distinctiveness), frontmatter motif keys and validated model proposals merged on the normalized label with both bases recorded, schema v6 with judgement history, the normalized label as resurface key so a rejection never resurfaces, acceptance only by named human judgement with label edit, proposed in the same explicit extraction run, at `GET /api/motif-candidates` and `GET /api/motifs` with a bilingual page section. Also implemented: semantic retrieval (DEC-025) — a separately chosen embedding model (no default), explicit author-triggered indexing of text-block chunks into schema v7 with exact fragments, provenance and chunk hashes, unchanged chunks skipped, stale rows kept and ignored, brute-force cosine search and hybrid reciprocal-rank fusion keeping each score's part, story/role filtering and membership annotation in every mode, at `GET /api/search?mode=`, `GET/POST /api/search/index` and `PUT /api/settings/ollama-embedding-model` with a bilingual mode toggle, index button and status line. Also implemented: scan preview (DEC-026) — the ingest plan (scan plus identity matching, the same code path ingest commits) classified per path as new, changed, reactivated, moved, unchanged, absent or unreadable (unreadable never absent, DEC-008), writing nothing, refused while a job runs, at `POST /api/scan/preview` with a bilingual preview button, summary and expandable file list in the job card. Also implemented: entity and motif search filters (DEC-027) — `GET /api/search` accepts `entity` and `motif` naming accepted records only, a document matches on mentions/occurrences in its active revision (stale evidence neither includes nor annotates), filters combine AND with story/role and apply before the hit cap in lexical, semantic and hybrid modes, presence is read fresh each search, and every hit is annotated with the accepted entities and motifs present (capped for display), with bilingual dropdowns in the search card. Also implemented: the story merge/split page workflow (DEC-028) — expandable story detail with members and document paths, add/remove/role-change, merge/unmerge/split with plain-language confirmations, decision history, two new judgement kinds in schema v8, at `GET /api/stories/:id`, `POST /api/stories/:id/merge|unmerge|split`, membership remove/role endpoints and `GET /api/documents`. Also implemented: entity and motif merge/split (DEC-029) — merge links between accepted records by recorded judgement (entity kinds need not match), unmerge superseding the link, search entity/motif filters covering the merged group transitively with annotation naming the record actually present, split moving selected mentions/occurrences onto a fresh accepted record by recorded assignment rows (evidence rows never rewritten or deleted, split-all and split-none refused, rejected labels never resurrected, extraction absorbing into the split record), schema v9, at `GET /api/entities/:id`, `GET /api/motifs/:id`, `POST /api/entities/:id/merge|unmerge|split`, `POST /api/motifs/:id/merge|unmerge|split` with expandable accepted records in the entities card. Also implemented: the block-membership picker (DEC-030) — the story add-member flow offers the whole note or one top-level block listed with kind, heading context and an exact capped preview from the stored parse, the membership binding to that parse's block id and never silently re-pointed, adding a target that is already a current member of the story refused, at `GET /api/documents/:id/blocks` with the scope choice in the stories card. Also implemented: the remaining §2.7 search filters (DEC-031) — `GET /api/search` accepts `source` (top-level folder, `.` for the vault root), `relation` (exact predicate of an accepted relation, evidence in the active revision), `modified_from`/`modified_to` (Unix-ms instants on the source file's recorded modified time) and `review=pending|none` (whether a judgement is still owed on the document in any queue), AND-composed with story/role/entity/motif before the hit cap in every mode, hits annotated with accepted relations present and `pending_review`, values listed at `GET /api/search/filters` with bilingual dropdowns and date inputs in the search card. Also implemented: relation merge and split (DEC-032) — record-level merge links between accepted relations by recorded judgement (predicate spellings do not become synonyms for other pairs), unmerge superseding the link, the relation-type filter covering the merged group transitively with annotation naming the relation actually evidenced, split moving selected evidence onto a fresh accepted relation by recorded assignment rows (evidence rows never rewritten or deleted, split-all and split-none refused, rejected triples never resurrected, extraction absorbing into merged, split and predicate-edited records), subject/object entity merge partners named in the detail for display only, schema v10, at `GET /api/relations/:id`, `POST /api/relations/:id/merge|unmerge|split` with an expandable accepted-relations section in the entities card and merged predicates named together in the search dropdown. The §11 register marks each invariant's tests **✅ implemented** or **⏳ planned**; that column, not a count of tests, is the status of each invariant. The presence of code or tests does not by itself mean an item has been verified or accepted.

---

## 0. Purpose and precedence

NIE's evidence model is only as trustworthy as its link to the source. This contract defines what "the source" is, how a position inside it is named, and how a document keeps its identity over time.

Where this contract conflicts with earlier documents, **this contract wins**:

| Earlier text | Superseded by |
|---|---|
| ARCHITECTURE §2.2: offsets are UTF-8 byte offsets in the *decoded* text | §2 and §3: authoritative offsets are over **raw file bytes** |
| DATA_MODEL §2.3 / §3.2: bare `start_byte`, `end_byte` | §2: every span names its coordinate space |
| README §5: eight crates | §10: three library crates plus a binary |
| README §5: `nie-index`, `nie-analysis`, `nie-discovery`, `nie-graph`, `nie-api` | Deferred. Their concepts remain in the design; their crates do not exist yet |

Everything else in the earlier documents stays in force.

## 1. Three layers of text

```text
Raw Source        exact file bytes. Immutable. The only ground truth.
      |
Decoded Source    raw bytes interpreted with a declared encoding. No normalization.
      |
Derived Views     normalized, stripped, tokenized, searchable forms. Always rebuildable.
```

1. **Raw Source** is the byte sequence read from disk, with its length and content hash. Nothing is ever added, removed, or reordered.
2. **Decoded Source** is the text obtained by decoding Raw Source. It performs no Unicode normalization, no line-ending conversion, no whitespace cleanup, and no ZWNJ handling.
3. **Derived Views** are every other textual form (normalized search text, plain-text extraction, token streams). A derived view is never evidence by itself. It must carry a mapping back to Decoded Source (§4).

## 2. Coordinate spaces and spans

An offset without a coordinate space is meaningless. Every stored span names its space through its type.

| Space | Unit | Range | Stored? |
|---|---|---|---|
| `Raw` | byte of the file | `0..=raw_len` | **Yes. Authoritative.** |
| `Decoded` | byte of the UTF-8 decoded text | `0..=decoded_len` | Derivable from Raw; may be cached |
| `Derived(view_id)` | byte of that view's UTF-8 text | per view | Only with its offset map |
| `Ui` | UTF-16 code unit (or whatever the client uses) | per client | **Never stored.** Computed at the edge |

Rules:

- **S1.** Spans are half-open: `[start, end)`, with `start <= end`. An empty span is valid and means a position.
- **S2.** `Raw` is the only space in which evidence, blocks, and mentions are persisted as authoritative. Other spaces are derived on demand.
- **S3.** Each space has its own Rust type (`RawSpan`, `DecodedSpan`, `DerivedSpan`). They do not implicitly convert. Conversion is an explicit, fallible function.
- **S4.** A `Raw` span that is used as evidence must start and end on UTF-8 character boundaries of the Decoded text. Spans that cut through a multi-byte sequence are rejected at construction.
- **S5.** Grapheme-cluster alignment is **not** required. Persian text with ZWNJ and combining marks is a sequence of code points, and a span may legitimately begin or end next to a ZWNJ. The contract does not claim grapheme correctness.
- **S6.** Every span is bound to one immutable revision. A span with no revision is invalid.

### Why bytes, concretely

| Text | UTF-8 bytes | Code points | UTF-16 units |
|---|---:|---:|---:|
| `علی` | 6 | 3 | 3 |
| `می‌رود` (contains ZWNJ U+200C) | 13 | 6 | 6 |
| `😀` | 4 | 1 | 2 |

Three plausible units give three different numbers for the same text. Only one is stored; the others are computed.

## 3. Decoding contract

**Milestone 0 supports UTF-8 only.**

- **D1.** A file whose bytes are not valid UTF-8 is **not** decoded lossily. It receives a revision with `status = undecodable`, a diagnostic with the offending raw offset, and no blocks. Replacement characters are never inserted.
- **D2.** A leading UTF-8 BOM (`EF BB BF`) is part of Raw Source. It is recorded as `bom_len = 3` on the revision. Decoded Source excludes it.
- **D3.** Therefore for UTF-8 files: `decoded_offset = raw_offset - bom_len`. This is the only Raw↔Decoded conversion. It is exact and invertible.
- **D4.** Line endings are preserved byte for byte at every layer up to Derived Views. CRLF, LF, and a lone CR all remain as read. Normalizing line endings is a Derived View operation only.
- **D5.** UTF-16 and other encodings are out of scope. A file with a UTF-16 BOM is `undecodable` with a specific diagnostic, not silently converted.
- **D6.** Embedded NUL bytes: a file containing `0x00` is classified `binary_suspect` and is not parsed in Milestone 0.
- **D7.** A file larger than the size cap (Milestone 0: 16 MiB) is never read into memory whole and never silently skipped. It receives a revision with `status = too_large`, whose `content_hash` and `byte_length` are computed by streaming the raw bytes, plus a diagnostic. It has no stored blob, no decoding, and no blocks. It still counts as observed present, so it keeps its identity and is not tombstoned (DEC-005).

Keeping Decoded = Raw minus BOM is deliberate. It keeps the exact-reconstruction guarantee trivial and pushes every non-trivial mapping into explicitly marked Derived Views.

## 4. Derived views and offset maps

A derived view exists for matching and search. It may lose information. Its mapping back must say how much.

An **OffsetMap** is an ordered list of segments:

```text
Segment {
    derived: Range<u64>,            // range in the derived text
    decoded: Vec<Range<u64>>,       // Exact: exactly one range; Collapsed: one or more; Synthetic: one empty position
    fidelity: Exact | Collapsed | Synthetic,
}
```

- **Exact:** the derived text is byte-identical to **one contiguous** range of decoded text. `OffsetMap::build` receives the complete derived text and verifies this byte for byte; equal lengths are not enough. An `Exact` segment with zero or several decoded ranges is rejected. Text assembled from discontiguous source ranges is expressed as several adjacent `Exact` segments, never as one.
- **Collapsed:** several decoded code points became fewer derived ones (Arabic Yeh/Kaf unification, digit mapping, NFC/NFKC, whitespace collapsing). The mapped decoded range covers *all* contributing source.
- **Synthetic:** derived text with no source counterpart (a separator inserted between blocks). It maps to an empty decoded range at the insertion position and can never be cited as evidence.

Rules:

- **M1.** Segments are sorted by `derived.start`, do not overlap in derived space, and together cover the whole derived text.
- **M2.** Mapping a derived span to Decoded returns the **minimal covering set of ranges** plus the weakest `fidelity` among the segments it touched. It never returns a narrower range than what produced the text.
- **M3.** A derived span that touches only `Synthetic` segments has no source mapping and cannot become evidence.
- **M4.** Normalization policy is versioned (`normalizer_version`). A policy change produces a new derived view, not a mutation of an old one.
- **M5.** The ZWNJ policy is explicit and recorded in the view's configuration. "Delete all ZWNJ" is not an acceptable default.
- **M6.** Evidence is always stored in `Raw` coordinates, as an ordered set of **exact fragments** (see §7). When a derived span maps to several disjoint source ranges, each range becomes one fragment, and the fidelity and view id are recorded in provenance. The covering hull is kept only as a display and context range and is never evidence by itself (DEC-003).
- **M7.** An offset map is bound to the decoded source it was built against and cannot outlive it. A derived span remembers the map that minted it; a span from another map is rejected even when its offsets fit. A mapped result stays bound to the same source, so it cannot be converted using a different one (DEC-004).

## 5. Identity

Three things are kept strictly separate.

| Concept | Meaning | Mutable? |
|---|---|---|
| `DocumentId` | logical identity of a source file across its life | never changes once assigned |
| `RevisionId` | one distinct byte content observed for a document | immutable |
| `Path` | where the document currently lives in the vault | **yes** |

### 5.1 Content hash

- **I1.** `content_hash` is computed over the **raw bytes**, algorithm BLAKE3, and stored together with an algorithm identifier (`blake3-256`) so the algorithm can change later.
- **I2.** The hash is never computed over decoded or normalized text.

### 5.2 Revisions

- **I3.** A revision is immutable after creation. Reprocessing under a new parser version is a new *processing run* attached to the same revision, not a rewrite.
- **I4.** A document has at most one revision per `content_hash`. If content returns to bytes seen before (a revert), the existing revision becomes active again and a new observation is logged. No duplicate revision is created, and old evidence remains valid.
- **I5.** Every scan that sees a file records a `RevisionObservation` (document, revision, scan id, observed path, source mtime). History lives here, not in duplicated revisions.

### 5.3 Document identity across scans

The accepted identity procedure is defined by [DEC-001](decisions/DEC-001.md) and [DEC-002](decisions/DEC-002.md). The consolidated rules are:

1. **Same path as a live document observed in the previous scan** → same `DocumentId`. Different bytes create a new revision; equal bytes create no new revision.
2. **New path whose raw content hash matches exactly one document that disappeared in the same scan** → rename; retain the `DocumentId` and update its path.
3. **Every other new path** → new `DocumentId`. A continuity hypothesis may be recorded, but it does not change identity.
4. **A tombstone is terminal for automatic identity matching.** Reappearance at the same path, even with identical bytes, creates a new `DocumentId` and may create a `ContinuityHypothesis`. A human judgement may link the IDs; it never merges them.
5. **A path and content change observed together** always creates a new document. A `move_and_edit` hypothesis is emitted only if a similarity measure is configured; DEC-020 configures one: Dice similarity over normalized token forms, proposed for human judgement, never accepted automatically.

- **I6.** An unnecessary split is repairable by review; an unnecessary merge can corrupt evidence. The engine never merges two `DocumentId`s automatically.
- **I7.** A path match never bridges an observed absence. A hash match alone never establishes identity when the match is ambiguous or spans a tombstone.
- **I8.** Deletion creates a terminal tombstone for automatic processing. Revisions, blocks, evidence, and hypotheses are retained. Only an explicit human judgement may record continuity from a tombstoned document; the IDs remain distinct.
- **I9.** Writing an identifier into the source file (such as `nie_id` in frontmatter) is a non-goal, since the vault is read-only.
- **I10.** Automatic identity continuity is allowed only through uninterrupted presence at the same path or a unique-hash rename detected within the same scan. Every other continuity is represented as a hypothesis and requires human judgement; accepting it links IDs without merging them.
- **I11.** A document is tombstoned only when its path is **observed absent**: the scan has no entry for it, the path is not excluded by configuration, and it lies in no scope the scan could not observe (an unreadable file or directory, or a symlink, together with everything beneath it). The scan states this itself through its coverage; identity never infers absence from a missing entry (DEC-008).

## 6. Parsed blocks

- **B1.** Blocks are produced by a parser versioned as `parser_version`. Their authoritative spans are `Raw`.
- **B2.** **Total coverage.** For a decodable revision, the union of top-level block spans and explicit `Unparsed` spans equals the whole file `[0, raw_len)`. The BOM, if present, is its own `Preamble` span. No byte may be absent from the accounting.
- **B3.** Siblings are ordered and do not overlap. A child lies fully inside its parent.
- **B4.** Malformed input (broken frontmatter, unterminated fence) produces a diagnostic carrying a span, and the affected region becomes an `Unparsed` span. The scan continues and no content is dropped.
- **B5.** Frontmatter, headings, paragraphs, list items, blockquotes, code blocks, wikilinks, embeds, block references, and tags each carry their own span. Obsidian constructs inside code blocks are **not** interpreted.
- **B6.** The parser is a pure function of `(raw bytes, parser_version, config)`. No clock, no filesystem access, no randomness.
- **B7.** The parser's supported syntax is an explicit subset (DEC-009). Anything outside it is read as plain text inside the nearest supported block: it is never dropped, never guessed at, and never makes a parse fail. Parsing is linear in the size of the input.

## 7. Evidence

- **E1.** Evidence stores `(revision_id, fragments, role)`. `fragments` is a non-empty ordered list of `RawSpan`s: sorted, disjoint, non-empty, and **not touching** (touching fragments are merged, so the representation is canonical). Each fragment is a valid raw span of that revision (S4) and lies after the preamble. `role` is one of `support`, `counterevidence`, `context`, `source_link`. The `hull` (first fragment start to last fragment end) is derived data for display and never replaces the fragments.
- **E2.** An optional cached excerpt is stored **per fragment** and must equal the decoded text of that fragment exactly. `verify_evidence(evidence)` re-reads every fragment from the stored revision and fails on any difference. The hull text is display-only and is not an excerpt.
- **E3.** Evidence never refers to a path or a document without a revision.
- **E4.** Evidence from a derived view is rejected unless it maps to at least one non-`Synthetic` segment (M3). Its fidelity is the weakest fidelity among the segments it touched.

## 8. Read-only guarantee and storage of raw content

- **R1.** The vault is never modified. The scanner opens files read-only and the ingest crate exposes no write operation on vault paths.
- **R2.** NIE's analysis data lives in a location outside every configured vault root. Configuration that points the database inside a vault root is rejected.
- **R3.** To make **exact reconstruction** possible after the original file changes or is deleted, the Raw Source of each revision is stored in NIE's own store (a content-addressed blob keyed by `content_hash`). Reconstruction reads that blob, never the vault. `too_large` revisions (D7) have no blob and cannot be reconstructed; they are the one documented exception.
- **R4.** Symlinks are not followed outside configured roots. Paths are canonicalized once, at scan time.

## 9. Idempotence

- **P1.** Scanning an unchanged vault twice produces no new revisions, no new blocks, no new observations beyond the scan record itself.
- **P2.** Scanning the same vault state from a clean database twice produces identical `DocumentId`-independent content: the same revisions by hash, the same blocks by span and type.
- **P3.** An interrupted scan leaves the database consistent: every persisted revision has a complete block set or a recorded failure. Revision and blocks are written in one transaction.
- **P4.** A job that is stopped, fails, or is abandoned before its commit leaves the store exactly as it was: no scan run, no document, revision, blob reference, observation or parse. A pause never holds a database transaction open. Once the commit has begun it completes; a stop that arrives then is reported as too late (DEC-013).

## 10. Crate boundaries

```text
nie-domain   <-  nie-ingest
nie-domain   <-  nie-storage
nie-app      ->  nie-domain, nie-ingest, nie-storage     (composition root)
```

| Crate | Owns | Must not |
|---|---|---|
| `nie-domain` | IDs, `RawSpan`/`DecodedSpan`/`DerivedSpan`, `RawSource`/`DecodedSource`, `VaultPath`, `OffsetMap`, `EvidenceFragments`, `BlockTree`/`ParsedDocument`, `ContinuityHypothesis`, invariant-checking constructors | do I/O, touch SQLite, depend on any other NIE crate, depend on an async runtime |
| `nie-ingest` | scanning, decoding, parsing, identity matching | depend on `nie-storage`, depend on SQLite, write to disk |
| `nie-storage` | SQLite schema, migrations, repositories, blob store | interpret text, parse Markdown, decide identity |
| `nie-app` | wiring of scan, identity, parsing and storage; configuration; later the local web server | contain domain logic |

The browser step adds `nie-ollama` (depends on no NIE crate) and `nie-server` (depends on `nie-app` and `nie-ollama`); neither may be depended on by the engine crates. Their edges join the C1 test when they exist (PRODUCT_REQUIREMENTS). Normalization adds `nie-normalize` (depends on `nie-domain` only, no external crates; DEC-016), so the future search layer can use it without pulling in ingest or storage. Search adds `nie-search` (depends on `nie-domain` and `nie-normalize` only, no external crates; DEC-017): a derived, rebuildable in-memory inverted index behind a backend seam, fed documents by the composition root and never depended on by the server directly.

- **C1.** These dependency edges are enforced by a test that inspects `cargo metadata` and fails when a forbidden edge appears.
- **C2.** `nie-ingest` returns plain values (`ScanResult`, `ParsedDocument`). It never receives a repository handle.
- **C3.** Domain types have private fields and constructors that validate invariants (S1, S4, B3). An invalid span cannot be built.

## 11. Invariant and test register

Every row below must map to at least one test that fails when the invariant is broken. A test name here is a commitment, not a suggestion.

| ID | Invariant | Test (name) | Required fixtures | Status |
|---|---|---|---|---|
| S1 | Spans are half-open, `start <= end` | `span_rejects_reversed_bounds` | — | ✅ |
| S3 | Spaces do not convert implicitly | `compile_fail` doctests on `Span` and `OffsetMap` | — | ✅ |
| S4 | Evidence spans lie on UTF-8 boundaries | `raw_span_rejects_mid_codepoint` | `persian_basic`, `emoji` | ✅ |
| D1 | Invalid UTF-8 is never repaired | `invalid_utf8_is_undecodable_not_lossy` | `invalid_utf8` | ✅ |
| D2/D3 | BOM recorded, Decoded = Raw − BOM | `bom_shifts_decoded_offsets_exactly` | `bom_utf8` | ✅ |
| D4 | CRLF/LF/CR preserved | `line_endings_survive_roundtrip` | `crlf`, `lf`, `mixed_eol`, `lone_cr` | ✅ |
| D6 | NUL bytes flagged | `nul_bytes_mark_binary_suspect` | `nul_inside` | ✅ |
| D7 | Oversized files get a `too_large` revision, no blob, no parse | `oversized_revision_has_no_blob_and_cannot_be_reconstructed` | oversized payload | ✅ |
| M1 | Offset map covers its view, no overlap | `offsetmap_is_total_and_sorted` | property test | ✅ |
| M2 | Derived→Decoded returns covering ranges | `collapsed_mapping_covers_all_sources` | `arabic_yeh_kaf`, `digits_mixed` | ✅ |
| M2/Exact | Exact mappings are content-verified and single-range | `exact_mapping_rejects_content_mismatch_and_multiple_ranges` | ASCII, Persian, discontiguous-source fixture | ✅ |
| M3/E4 | Synthetic text is never evidence | `synthetic_span_cannot_be_evidence` | — | ✅ |
| M5 | ZWNJ policy explicit and recorded | `zwnj_policy_recorded_in_view_config`, `zwnj_policies_change_the_view_but_never_the_source` | `zwnj_names` | ✅ |
| M4 | Normalizer policy versioned and recorded in the view config | `zwnj_policy_recorded_in_view_config` | — | ✅ |
| M2/M6 | Normalized span maps back to exact source fragments, removed code points included | `normalized_span_maps_back_to_exact_source_fragments` | `arabic_yeh_kaf`, `digits_mixed`, `combining_marks`, `zwnj_names` | ✅ |
| §2.3 | Yeh/Kaf variants, digits, diacritics/tatweel, whitespace normalize to search keys; source unchanged; idempotent | `arabic_yeh_and_kaf_become_persian_forms`, `persian_and_arabic_indic_digits_become_ascii`, `diacritics_and_tatweel_are_removed`, `whitespace_runs_collapse_to_one_space`, `source_text_is_never_changed`, `normalization_is_idempotent`, `query_text_normalizes_the_same_way_as_documents`, `empty_and_ascii_only_input_pass_through` | `arabic_yeh_kaf`, `digits_mixed`, `combining_marks` | ✅ |
| I1/I2 | Hash is over raw bytes | `hash_changes_on_crlf_only_change` | `crlf`, `lf` | ✅ |
| I4 | Revert reuses the existing revision | `revert_reactivates_existing_revision` | scan-sequence fixture | ✅ |
| I5 | Observations are logged, not duplicated revisions | `repeated_scans_log_observations_only` | — | ✅ |
| I6/I10 | Unique-hash disappearance + appearance within one scan = rename | `unique_hash_move_is_rename` | scan-sequence fixture | ✅ |
| I6/I7/I10 | Ambiguous hash is not a rename | `duplicate_content_is_not_rename` | `duplicate_files` | ✅ |
| I7/I8/I10 | Reappearing path never automatically revives a tombstone | `path_reappearance_does_not_revive_tombstone` | scan-sequence fixture | ✅ |
| I8/I10 | Same bytes at a tombstoned path create a new document plus hypothesis | `reappearance_same_bytes_makes_revival_hypothesis_not_revival` | scan-sequence fixture | ✅ |
| I8/I10 | Different bytes at a tombstoned path create a new document plus path-reuse hypothesis | `reappearance_different_bytes_makes_new_document_and_path_reuse_hypothesis` | scan-sequence fixture | ✅ |
| I8/I10 | A tombstone is terminal without human judgement | `tombstone_is_terminal_without_judgement` | scan-sequence fixture | ✅ |
| I8/I10 | Accepted continuity links IDs without merging them | `accepted_continuity_links_ids_without_merging` | scan-sequence fixture | ✅ |
| I8/I10 | Rejected continuity does not resurface | `rejected_continuity_does_not_resurface`, `a_v2_database_upgrades_in_place_and_judgements_work` | scan-sequence fixture | ✅ |
| I8/I10 | Changing a continuity decision supersedes the old judgement; the same decision twice is refused | `changing_a_decision_supersedes_the_old_judgement` | scan-sequence fixture | ✅ |
| I8/I10 | Hypotheses are listed with judging context and judged through the API | `hypotheses_can_be_listed_accepted_and_rejected`, `the_page_has_a_continuity_review_section` | scan-sequence fixture | ✅ |
| I6/I10 | Path and content change together = new document; hypothesis only when configured | `move_and_edit_creates_new_document` | scan-sequence fixture | ✅ |
| I8/I10 | A moved note with a small edit is proposed as `move_and_edit` with its similarity score, for judgement only | `a_move_with_a_small_edit_is_proposed_with_its_score`, `a_moved_and_edited_note_is_proposed_for_judgement` | scan-sequence fixture | ✅ |
| I10 | Below the similarity threshold, and for tiny documents, nothing is proposed | `a_heavy_rewrite_below_the_threshold_is_not_proposed`, `a_heavy_rewrite_after_a_move_is_not_proposed`, `tiny_and_empty_documents_propose_nothing`, `tiny_notes_do_not_false_positive` | — | ✅ |
| I10 | Arabic-script variants and ZWNJ spellings score as the same text | `arabic_script_variants_of_the_same_text_score_as_the_same`, `zwnj_forms_match_across_spellings` | — | ✅ |
| I8/I10 | Ambiguous predecessors are all proposed ranked; a still-present document is never a predecessor | `ambiguous_predecessors_are_all_proposed_ranked_none_chosen`, `two_similar_predecessors_are_both_proposed`, `a_similar_note_beside_a_live_note_is_not_proposed` | scan-sequence fixture | ✅ |
| I8/I10 | A rejected `move_and_edit` candidate does not resurface | `a_rejected_move_and_edit_candidate_does_not_resurface` | scan-sequence fixture | ✅ |
| B2 | Blocks plus `Unparsed` cover every byte | `blocks_cover_whole_file` | structured and arbitrary text, with and without BOM | ✅ |
| B3 | Child inside parent, siblings disjoint | `blocks_cover_whole_file` | property test (every parse is validated by `BlockTree::build`) | ✅ |
| B4 | Malformed input yields diagnostics, no loss | `broken_frontmatter_is_unparsed_with_diagnostic` | `broken_frontmatter`, `unterminated_fence` | ✅ |
| B5 | Obsidian syntax inside code is ignored | `wikilink_in_code_block_not_a_link` | `wikilink_in_code` | ✅ |
| B6 | Parser is deterministic | `parse_twice_identical` | all fixtures | ✅ |
| E2 | Cached excerpt equals source | `evidence_excerpt_verifies_against_blob` | `persian_basic`, `emoji` | ⏳ storage (R3); the source-level check is E2 below |
| R1 | Vault is never modified | `scan_leaves_vault_bytes_and_mtimes_unchanged` | read-only fixture directory | ✅ |
| R2 | Database inside a vault root is refused | `db_path_inside_vault_is_rejected` | — | ✅ |
| R3 | Reconstruction works after source deletion | `reconstruct_after_source_deleted` | scan-sequence fixture | ✅ |
| P1 | Unchanged rescan is a no-op | `rescan_unchanged_creates_nothing` | — | ✅ |
| P2 | Clean rebuild is content-identical | `clean_scan_is_reproducible_and_input_order_does_not_matter` | all fixtures | ✅ |
| P3 | Interrupted scan leaves consistent state | `interrupted_scan_is_atomic_per_revision` | fault-injection | ✅ |
| DEC-032 | Merged relations filter together transitively by either predicate, annotation names the relation actually evidenced, predicate spellings become synonyms everywhere so a third unmerged relation under either spelling is covered by both filters (author's 2026-12-29 choice), unmerge restores and re-merge works, extraction proposing a merged variant absorbs with no duplicate or resurface | `merged_relations_filter_together_and_unmerge_restores` | Persian vault, fake Ollama | ✅ |
| DEC-032 | Split moves selected evidence only onto a fresh accepted relation, counts/history follow, split-none/split-all/rejected-triple/accepted-triple/unknown-evidence refused, split link cannot unmerge, extraction afterwards absorbs into the split relation | `split_relation_moves_selected_evidence_only_and_extraction_absorbs` | Persian vault, fake Ollama | ✅ |
| DEC-032 | Extraction proposing the predicate edited at accept time absorbs into the accepted relation instead of re-queueing, even beside a rejected same-triple candidate | `extraction_absorbs_the_edited_predicate_of_an_accepted_relation` | Persian vault, fake Ollama | ✅ |
| DEC-032 | Schema v9 → v10 migration adds link/judgement/assignment tables and widens the candidate source CHECK, every row copied; split works on the migrated database | `a_v9_database_upgrades_in_place_and_relation_split_works` | v9-shaped database | ✅ |
| DEC-032 | Merge/unmerge/split over the API by named judgement (anonymous refused), merged relation-type filter covers both records, accepted list and filter values name the partners, detail shows evidence ids/links/history, unknown ids are named 404s, split-all/none are 409 `relation_conflict` | `relations_merge_unmerge_split_by_judgement` | Persian vault, fake Ollama | ✅ |
| DEC-032 | The entities card has the accepted-relations merge/split workflow: expandable relations, confirmations, bilingual keys, merged predicates named together in the dropdown | `the_page_has_accepted_relations_with_merge_and_split`, `catalogs_have_identical_keys` | — | ✅ |
| C1 | Crate edges are enforced | `domain_has_no_io_or_nie_dependencies`, `ingest_depends_only_on_domain_and_whitelisted_crates` | `cargo metadata` | ✅ |
| C3 | Domain constructors reject invalid values | `compile_fail` doctest on `Span::new`; validating constructors tested per type | — | ✅ |
| M7 | Derived spans and mapped results are bound to their map and source | `derived_span_from_another_map_is_rejected` | — | ✅ |
| M6/E1 | Evidence keeps exact fragments; the hull is display-only | `fragments_are_exact_and_the_hull_is_display_only` | gap-in-source fixture | ✅ |
| E1 | Fragments are non-empty, sorted, disjoint, not touching | `evidence_fragments_reject_invalid_shapes` | — | ✅ |
| E1/S4 | Evidence cannot target the preamble or a foreign source | `evidence_cannot_point_into_the_preamble_or_a_foreign_source` | `bom_utf8` | ✅ |
| E2 | Per-fragment excerpts verify against the source text | `evidence_from_a_raw_span_is_exact` | `persian_basic`, `zwnj_names`, `emoji`, `mixed_script` | ✅ |
| M2/Exact | Derived ranges must be valid slices of the derived text | `derived_ranges_must_be_valid_slices_of_the_derived_text` | Persian fixture | ✅ |
| B2 | Block tree top level covers every byte (domain-level validation) | `top_level_must_cover_every_byte` | — | ✅ |
| B2 | A BOM is its own first Preamble block; Preamble appears nowhere else | `preamble_rules` | `bom_utf8` | ✅ |
| B3 | Children lie inside the parent, sorted and disjoint | `children_stay_inside_sorted_and_disjoint` | — | ✅ |
| B5 | Code, unparsed, frontmatter, blank, thematic-break blocks have no children | `code_unparsed_frontmatter_and_friends_never_have_children` | — | ✅ |
| B3/C3 | Inline blocks only inside text blocks; payload spans stay inside their block; foreign spans rejected | `inline_blocks_only_inside_text_blocks`, `payload_spans_must_lie_inside_their_block`, `spans_from_another_source_are_rejected` | — | ✅ |
| I1/R4 | Document paths are root-relative, UTF-8, `/`-separated, not normalized | `vault_path_accepts_relative_paths_including_persian_names`, `vault_path_rejects_absolute_empty_and_dot_segments`, `vault_path_does_not_normalize_unicode` | Persian paths | ✅ |
| I10 | A continuity hypothesis has a basis that fits its kind and starts unreviewed | `hypothesis_basis_must_fit_the_kind`, `hypothesis_starts_unreviewed_and_keeps_its_provenance` | — | ✅ |
| ST1 | StoryId is stable; label change does not change identity (DEC-006) | `story_label_change_preserves_id` | `story_single_document` | ✅ |
| ST2 | Membership role is registered, not free text | `membership_role_must_be_registered` | — | ✅ |
| ST3 | One block can be primary in one story and frame in another | `frame_narrative_block_has_two_memberships` | `frame_narrative_blocks` | ✅ |
| ST4 | Co-occurrence alone never creates a membership | `co_occurrence_does_not_create_membership` | `document_multi_story` | ✅ |
| ST5 | No candidate writes to Story or StoryMembership directly | `candidate_requires_judgement_to_become_membership` | — | ✅ |
| ST6/ST7 | Merge preserves both StoryIds and links; unmerge supersedes the link | `merge_preserves_ids_and_creates_link`, `unmerge_supersedes_link_without_rewriting_evidence` | `merge_scenario` | ✅ |
| ST8/ST9 | Split keeps the original StoryId on one branch; moved memberships are superseded, not deleted | `split_keeps_original_id_on_primary_branch`, `split_supersedes_moved_memberships` | `split_scenario` | ✅ |
| ST10/ST11 | Missing membership is not evidence of absence; document-level membership can be superseded by block-level | `missing_membership_is_not_evidence_of_absence`, `document_membership_superseded_by_block_memberships` | `ambiguous_boundary` | ✅ |
| D7 | Scanner: a file at the cap is read, one byte over is `Oversized` with a streamed hash and a `TooLarge` issue; nothing beyond the cap is kept | `a_file_exactly_at_the_cap_is_read_and_one_byte_over_is_oversized`, `oversized_files_are_hashed_by_streaming_without_being_kept` | generated oversize files | ✅ (entry level; revision level ⏳ above) |
| I1 | Scanner keeps the exact bytes and their raw hash; nothing is decoded or repaired | `entries_keep_the_exact_bytes_and_their_hash` | `bom_utf8`, `crlf`, `invalid_utf8`, `nul_inside`, empty file | ✅ |
| R4 | Root is canonicalized once; identity paths are root-relative, also through a symlinked or `..` root | `root_is_canonicalized_once_and_identity_is_root_relative`, `a_symlinked_root_gives_the_same_relative_paths` | — | ✅ |
| R4 | Symlinks are never followed; each is reported; `follow_symlinks = true` is refused | `symlinks_are_skipped_with_an_issue_never_followed`, `following_symlinks_is_refused_not_ignored` | symlink fixtures | ✅ |
| P2 | Scanning the same vault twice is identical; entries sorted by path | `scanning_the_same_vault_twice_is_identical`, `entries_are_sorted_relative_utf8_paths` | Persian names | ✅ |
| I7 | Scanner: unreadable files and directories are issues, not silent omissions | `an_unreadable_file_is_an_issue_and_the_scan_continues`, `an_unreadable_directory_is_reported_by_its_own_path` | permission fixtures (non-root) | ✅ |
| R1 | Only configured extensions are scanned, ignored directories skipped; non-UTF-8 names reported | `only_configured_extensions_are_scanned_case_insensitively`, `ignored_directories_are_skipped_at_any_depth`, `non_utf8_names_are_reported_not_scanned` | — | ✅ |
| DEC-008/I11 | Identity: an unobserved path is not tombstoned and records no observation | `unreadable_file_does_not_tombstone`, `unreadable_directory_does_not_tombstone_documents_beneath_it`, `symlink_replacing_a_directory_does_not_tombstone_its_documents`, `configuration_excluded_documents_are_not_tombstoned`, `unobserved_path_records_no_observation`, `genuinely_deleted_document_is_tombstoned_once_the_directory_is_readable_again` | scan-sequence fixture, hand-built coverage | ✅ |
| DEC-008/I11 | A symlink replacing a directory hides all its former descendants; prefixes match at segment boundaries | `a_symlink_replacing_a_directory_hides_all_of_its_former_descendants`, `a_symlink_standing_in_for_a_file_hides_only_that_path` | symlink fixtures | ✅ |
| DEC-008/I11 | An unreadable directory hides its descendants; an unreadable file only itself | `an_unreadable_directory_hides_its_descendants_and_an_unreadable_file_only_itself` | permission fixtures | ✅ as non-root; fails loudly as root unless `NIE_SKIP_PERMISSION_TESTS=1` |
| DEC-008/I11 | Configuration-excluded paths are not observed absent | `configuration_excluded_paths_are_not_observed_absent` | — | ✅ |
| DEC-008/I11 | Unrepresentable names create no scope (they cannot equal a recorded path) | `names_that_cannot_be_represented_hide_no_recorded_path` | non-UTF-8 fixture | ✅ |
| DEC-008/I11 | Coverage can be stated directly, so identity tests do not depend on OS permissions | `coverage_can_be_stated_directly_without_touching_the_filesystem` | — | ✅ |
| I4/I5/I7/I8/I10/I11 | Stateful property: over random scan sequences there is one live document per path, tombstones never change, revisions are unique per document, every present file has a live document, and a tombstone appears only for an absent, observable path | `random_scan_sequences_keep_every_identity_invariant` | generated sequences with a blockable directory | ✅ |
| I6 | A copy of a live document is a new document with no hypothesis | `a_copy_of_a_live_document_is_a_new_document_without_hypothesis` | — | ✅ |
| DEC-001 | Path-match and hash-match hypotheses can point at different tombstones; a hash shared by several tombstones gives none | `path_and_hash_hypotheses_can_point_at_different_tombstones`, `a_hash_shared_by_several_tombstones_makes_no_hash_only_hypothesis` | scan-sequence fixture | ✅ |
| DEC-005 | An oversized entry counts as present, keeps identity, and can create a document | `oversized_entry_counts_as_present_and_keeps_identity` | oversized entries | ✅ |
| I10 | A scan for another root, or a corrupt previous state, is refused rather than guessed at | `a_scan_for_another_root_is_refused`, `corrupt_previous_state_is_refused` | — | ✅ |
| B2/B3/B5 | Property: for any text, with or without a BOM, the tree is valid, top-level blocks reproduce the file byte for byte, opaque blocks have no children, and each inline span reads as the construct it claims to be | `blocks_cover_whole_file` | structured and arbitrary text | ✅ |
| B4 | An unterminated code fence becomes an Unparsed block with a diagnostic; nothing inside it is interpreted | `unterminated_fence_is_unparsed_with_diagnostic` | `unterminated_fence` | ✅ |
| B5 | Fenced code is opaque; fence closing rules (length, tilde, indentation, info string) | `fenced_code_is_opaque`, `fence_closing_rules` | code fixtures | ✅ |
| B1 | ATX headings, setext not supported, thematic breaks, blank runs, list items with continuations, interruption of paragraphs | `headings_follow_atx_rules`, `setext_underlines_are_not_headings_a_dash_line_is_a_thematic_break`, `thematic_breaks_and_blank_runs`, `list_items_with_continuations`, `a_new_block_interrupts_a_paragraph`, `blocks_split_a_plain_document_and_keep_their_terminators` | — | ✅ |
| B5 | Frontmatter fields carry exact value spans; frontmatter only at the start of the file | `alias_frontmatter_fields_have_exact_value_spans`, `frontmatter_only_at_the_start_and_other_shapes` | `alias_frontmatter` | ✅ |
| B5 | Wikilinks and embeds with target, heading, block and alias; Persian targets keep ZWNJ; malformed or escaped links are literal text | `wikilinks_and_embeds_are_parsed_with_their_parts`, `persian_link_targets_keep_zwnj`, `malformed_or_escaped_links_are_literal_text` | `zwnj_names` | ✅ |
| B5 | Inline code hides links only with matching backtick runs | `inline_code_hides_links_only_with_matching_backtick_runs` | — | ✅ |
| B5 | Tags follow Obsidian rules including Persian and ZWNJ; block references only at the end of a line | `tags_follow_obsidian_rules_including_persian`, `block_references_only_at_the_end_of_a_line` | `block_reference` | ✅ |
| D4 | The line-ending convention changes spans, not structure (LF, CRLF, lone CR) | `line_endings_do_not_change_the_structure_only_the_spans`, `line_ending_convention_does_not_change_structure` | `crlf`, `lf`, `mixed_eol`, `lone_cr` | ✅ |
| D2/B2 | A BOM is a Preamble and shifts every raw span; empty inputs parse | `bom_is_a_preamble_and_shifts_every_raw_span`, `empty_inputs` | `bom_utf8` | ✅ |
| B6 | The parser version is recorded on the result | `the_parser_version_is_recorded` | — | ✅ |
| B7 | Parsing is linear: hostile inputs (unclosed links, backtick runs, hashes, tags, carets, many lines) finish in bounded time | `pathological_input_does_not_blow_up` | generated hostile inputs | ✅ |
| B1 | A Persian story with frontmatter, heading, ZWNJ, emoji, quote and code parses with exact spans | `a_persian_story_parses_with_exact_spans` | `persian_basic`, `emoji`, `mixed_script` | ✅ |
| P3 | A decoded revision must come with a parse that covers its bytes; a parse for another revision, or for a non-decoded one, is refused | `decoded_revision_without_parse_is_refused`, `a_parse_for_the_wrong_revision_is_refused`, `a_parse_of_other_bytes_is_refused`, `inconsistent_payloads_are_refused` | — | ✅ |
| R3 | Blobs are content-addressed, written atomically (also under racing writers), idempotent, and verified on every read | `blob_roundtrip_bytes_are_exact`, `blob_put_is_idempotent_and_content_addressed`, `blob_get_detects_corruption`, `blob_get_reports_a_missing_blob`, `blob_writes_leave_no_temporary_files_even_when_racing`, `a_large_blob_round_trips`, `opening_twice_keeps_existing_blobs` | blob samples | ✅ |
| R2 | The data directory may neither contain nor be contained by a vault, also through symlinks; nothing is created by a refused attempt | `db_path_inside_vault_is_rejected`, `a_symlink_cannot_smuggle_the_data_directory_into_the_vault` | — | ✅ |
| DEC-001 | A tombstoned document cannot be renamed, revised, reactivated or tombstoned again, also in storage | `a_tombstoned_document_cannot_be_changed_automatically` | scan-sequence fixture | ✅ |
| I4 | Revisions are unique per (document, hash) in the database; reactivating another document's revision is refused | `revision_unique_per_document_by_hash`, `reactivating_another_documents_revision_is_refused` | — | ✅ |
| I8 | One live document per path is enforced by the database; a tombstone frees its path inside the same commit | `one_live_document_per_path_is_enforced_by_the_database`, `tombstone_keeps_everything_and_frees_the_path_in_the_same_commit` | scan-sequence fixture | ✅ |
| I3/B2 | Block kinds, spans, fields, children and diagnostics round-trip exactly (with and without a BOM); a reloaded parse is re-validated against the bytes | `block_kinds_roundtrip_exactly`, `a_reloaded_parse_is_revalidated_against_the_bytes` | every block kind | ✅ |
| I3 | Another parser version adds a parse and keeps the old one | `another_parser_version_adds_a_parse_and_keeps_the_old_one` | — | ✅ |
| D7 | An oversized revision stores no bytes, cannot be reconstructed, and still has identity | `oversized_revision_has_no_blob_and_cannot_be_reconstructed` | oversized payload | ✅ |
| D1/D6 | Undecodable and binary-suspect revisions keep their bytes and have no parse | `undecodable_and_binary_revisions_keep_their_bytes_and_have_no_parse` | `invalid_utf8`, `nul_inside` | ✅ |
| Schema | Fresh database has the schema and version; reopening keeps data; a newer database is refused | `open_creates_the_layout_and_schema`, `reopening_keeps_the_data_and_the_version`, `a_database_from_a_newer_build_is_refused` | — | ✅ |
| P3 | verify() finds missing and corrupt blobs, invalid active revisions and decoded revisions without a parse | `verify_finds_missing_and_corrupt_blobs_and_broken_rows` | — | ✅ |
| I5 | Observations are logged per scan; hypotheses round-trip with basis, rank, rule and review state | `observations_are_logged_per_scan`, `continuity_hypotheses_round_trip` | — | ✅ |
| P3/R3 | End to end: a real vault is ingested; stored blocks equal a fresh parse; bytes and parse survive deletion of the vault and reopening | `first_ingest_stores_documents_blocks_and_bytes`, `reconstruct_after_the_vault_is_deleted`, `identities_and_history_survive_reopening` | Persian names, BOM, CRLF, ZWNJ | ✅ |
| P1 | End to end: an unchanged vault ingests as no change; every ingest is one scan run with its own observations | `a_second_ingest_of_an_unchanged_vault_changes_nothing`, `every_ingest_is_one_scan_run_with_its_own_observations` | — | ✅ |
| I4/I8/DEC-001 | End to end: edit, revert, rename, delete, and return are handled across scans; a returning path is a new document with a revival hypothesis | `edit_revert_rename_delete_and_return_across_scans` | scan-sequence on a real vault | ✅ |
| DEC-008 | End to end: symlinks, configuration exclusions and unreadable directories tombstone nothing | `a_symlink_replacing_a_directory_does_not_tombstone_its_documents`, `changing_the_ignore_list_does_not_tombstone_documents`, `an_unreadable_directory_does_not_tombstone_its_documents` | symlink, ignore list, permissions (non-root) | ✅ |
| D1/D6/D7 | End to end: oversized files keep identity with a hash only; undecodable and binary files keep their bytes without a parse | `an_oversized_file_keeps_its_identity_and_stores_only_its_hash`, `undecodable_files_are_stored_but_not_parsed` | oversized, invalid UTF-8, UTF-16, NUL | ✅ |
| R1 | End to end: ingesting never touches the vault (files, directories, times, bytes) | `ingest_never_touches_the_vault` | — | ✅ |
| R4/I1 | The vault folder can move without changing any identity; a missing folder is an error that changes nothing | `the_vault_can_move_without_losing_identity` | — | ✅ |
| R2 | Vaults are validated on registration and relocation: not twice, only directories, never overlapping the data directory; roots already stored are re-checked on open | `vault_registration_is_checked`, `roots_are_listed_and_can_be_relocated`, `a_vault_inside_the_data_directory_cannot_be_registered_or_relocated_there`, `opening_refuses_a_stored_root_that_now_overlaps_the_data_directory` | — | ✅ |
| I1 | Spellings differing only in Yeh/Kaf or ZWNJ are different documents; identical files are two documents sharing one blob | `spellings_that_differ_only_in_yeh_and_kaf_are_different_documents`, `identical_files_are_two_documents_sharing_one_blob` | `arabic_yeh_kaf`, `zwnj_names` | ✅ |
| C1 | The composition root depends on NIE crates and a short whitelist only | `app_depends_only_on_nie_crates_and_whitelisted_libraries` | `cargo metadata` | ✅ |
| UI-7 | Settings have valid defaults, round-trip through their file, reject invalid values, ignore unknown fields, and never overwrite a corrupt file silently | `defaults_are_valid_and_follow_the_requirements`, `settings_round_trip_through_the_file`, `invalid_values_are_rejected`, `unknown_fields_are_ignored_and_missing_ones_default`, `a_corrupt_file_falls_back_to_defaults_with_a_warning_and_is_not_overwritten`, `saving_is_atomic_and_creates_the_data_directory`, `language_can_be_automatic` | — | ✅ |
| UI-4 | Ollama addresses are normalized and classified (loopback or not); candidates are ordered without duplicates | `address_normalization_accepts_common_spellings`, `address_normalization_rejects_bad_input`, `loopback_detection`, `candidates_are_ordered_and_deduplicated` | — | ✅ |
| UI-4 | Ollama discovery lists models with sizes, tells an empty list from a failure, reports refused, timed-out, HTTP-error and malformed answers distinctly, and lists every address tried | `models_are_listed_with_sizes_and_sorted`, `an_empty_model_list_is_not_an_error`, `an_unreachable_address_is_reported_as_such`, `a_slow_server_times_out`, `an_http_error_is_reported_with_its_status`, `a_malformed_response_is_reported`, `discovery_returns_the_first_working_address_and_what_failed_before_it`, `discovery_reports_every_address_tried_when_none_answers` | fake Ollama server | ✅ |
| UI-8 | The English and Persian catalogs have exactly the same keys | `catalogs_have_identical_keys` | — | ✅ |
| UI-6/UI-7/UI-11/UI-13/UI-14 | The page has the gear icon, the settings controls, the job buttons, the locked reason and the error box | `the_page_has_the_gear_settings_and_the_job_buttons` | — | ✅ |
| UI-3/UI-4/UI-7/UI-9/UI-12 | The page calls the state, Ollama, folders, settings, vault, moved and job endpoints it must | `the_page_uses_the_api_endpoints_it_must` | — | ✅ |
| UI-8 | Persian sets `lang`/`dir` to rtl, paths and model names stay ltr, and the first-run language follows the browser | `persian_sets_rtl_and_paths_and_model_names_stay_ltr` | — | ✅ |
| UI-1 | The page loads no external resource, so it works offline | `the_page_loads_no_external_resources` | — | ✅ |
| UI-7 | The API changes language, port, Ollama address and model; reports invalid values as a 400 naming the field and changes nothing; asks for a restart only when the port really changes and refuses a taken port | `settings_can_be_changed_and_read_back`, `invalid_values_are_a_400_with_the_field_and_change_nothing`, `a_port_that_is_taken_is_refused_and_a_free_one_asks_for_a_restart`, `changing_to_a_different_port_signals_a_restart_and_the_same_port_does_not` | — | ✅ |
| UI-4 | The Ollama client reads a chunked answer and an answer without a length; a server that trickles bytes cannot stretch the deadline; an oversized answer is refused as too large; an address that is not http cannot be listed; discovery finds an Ollama with no models | `a_chunked_answer_is_decoded`, `an_answer_without_content_length_is_read_until_the_connection_closes`, `a_server_that_trickles_bytes_cannot_stretch_the_deadline`, `a_malformed_response_is_reported`, `an_address_that_is_not_http_ollama_cannot_be_listed`, `discovery_finds_an_ollama_with_no_models_installed` | fake Ollama server | ✅ |
| C1 | nie-ollama depends on no NIE crate and only std-level libraries | `ollama_depends_on_no_nie_crate_and_only_whitelisted_libraries` | `cargo metadata` | ✅ |
| UI-7 | Settings: the file's wrong fields are named; wrong shapes are parse errors; a newer file version is refused | `invalid_file_content_is_rejected_with_the_field_that_is_wrong` | — | ✅ |
| P4 | A stopped ingest commits nothing, in every phase (scanning, parsing); the store is unchanged | `a_stopped_ingest_commits_nothing`, `a_stopped_ingest_of_a_first_scan_leaves_an_empty_store`, `a_stop_asked_for_just_before_saving_is_honoured` | generated vault with every kind of change | ✅ |
| P4 | Pause parks the job between files holding no lock (another connection can write); resume continues; stop wakes a parked job; stop while paused ends it with nothing saved; start-then-stop rounds leave the store untouched or fully committed | `pause_parks_the_job_holding_no_lock_and_resume_continues`, `checkpoint_blocks_while_paused_and_wakes_on_resume_and_on_stop`, `stop_while_paused_ends_the_job_and_changes_nothing`, `stop_right_after_start_never_leaves_a_partial_scan` | generated vaults | ✅ |
| UI-12 | One job at a time; a job runs to completion and reports Finished; a failing or panicking job is Failed and frees the controller; status shows progress and the last outcome; stop and pause need a running job; a stop during saving is too late; is_busy covers running, paused and stopping | `a_job_runs_to_completion_and_reports_its_outcome`, `job_numbers_increase_and_the_controller_is_reusable`, `a_second_job_cannot_start_while_one_is_active`, `status_exposes_progress_and_the_last_outcome`, `a_failing_job_is_reported_as_failed_and_frees_the_controller`, `a_panicking_job_is_reported_as_failed`, `control_requests_need_a_running_job`, `is_busy_covers_running_paused_and_stopping_only`, `a_stop_after_saving_began_is_reported_too_late` | — | ✅ |
| UI-14 | While a job runs (running, paused or stopping) the model, address, folder, language and port cannot be changed, the refusal names the setting and says to stop first, a refused change touches nothing, and after the job ends the same changes go through | `everything_is_locked_while_a_job_runs`, `a_moved_vault_report_is_locked_too` | parked job | ✅ |
| UI-9 | The canonical path identifies a vault: a known folder (any spelling, also a symlink) switches to that vault with its history, a new folder starts a new vault; a missing folder, a file, or a folder overlapping the data directory is refused and changes nothing; "moved" is a separate action allowed only for a missing folder | `switching_vault_by_path_keeps_each_vault_s_history`, `the_path_is_what_matters_not_how_it_is_written`, `a_folder_that_does_not_exist_or_is_a_file_is_refused_and_changes_nothing`, `a_vault_inside_the_data_directory_is_refused`, `a_moved_vault_is_a_separate_explicit_action_for_a_missing_folder_only` | folders, symlink | ✅ |
| P4/UI-11 | The scanner stops at any checkpoint with no partial result, also inside a large file; a stop ends the work at the checkpoint that said so | `a_stop_at_any_checkpoint_ends_the_scan_without_a_partial_result`, `a_stop_inside_a_huge_file_ends_the_scan_too`, `a_scan_without_control_equals_one_that_never_stops` | generated vault, large file | ✅ |
| P4 | A stop that arrives while saving is too late and the save completes; the error for a stop says nothing was changed | `a_stop_that_arrives_during_saving_is_too_late`, `stopped_is_its_own_error_and_says_nothing_changed` | — | ✅ |
| UI-12 | Progress is reported per phase and in order: files found, matching, files parsed of the total, saving | `progress_is_reported_in_phase_order`, `scanning_reports_how_many_files_it_has_found` | generated vault | ✅ |
| UI-7 | Workspace settings changes are saved and survive reopening; a bad value changes nothing; a corrupt file gives defaults and a warning and is kept; an unknown active vault is dropped with a warning | `a_new_workspace_has_default_settings_and_no_vault`, `settings_changes_are_saved_and_survive_reopening`, `a_bad_value_changes_nothing`, `a_corrupt_settings_file_gives_defaults_and_a_warning_and_is_kept`, `an_unknown_active_vault_in_the_file_is_dropped_with_a_warning` | — | ✅ |
| UI-12 | The workspace starts a job on the active vault (never without one), refuses a second job, passes pause, resume and stop through, unlocks the settings when the job ends, and can be shared between threads | `start_job_needs_an_active_vault`, `a_job_runs_on_the_active_vault_and_unlocks_the_settings_when_it_ends`, `a_second_job_is_refused_and_control_requests_pass_through`, `a_workspace_can_be_shared_between_threads` | — | ✅ |
| UI-1/ARCH §9 | Only the server's own host names with its own port are answered; a foreign Origin, a cross-site Sec-Fetch-Site and a non-JSON body cannot change anything; unknown routes answer in JSON | `only_the_local_host_names_with_the_right_port_are_answered`, `another_origin_cannot_change_anything`, `a_cross_site_request_is_refused_even_without_an_origin_header`, `a_body_must_be_json`, `unknown_routes_and_methods_answer_in_json`, `the_page_itself_is_served_at_the_root` | — | ✅ |
| UI-9 | The vault is set by path through the API and reported with its folder; bad paths are refused; "moved" is refused while the folder exists | `the_vault_is_set_by_path_and_reported_with_its_folder`, `moved_is_refused_while_the_folder_exists` | folders | ✅ |
| UI-14 | Through the API every setting is a 409 "locked" while a job runs, with a message that says to stop first, and works again afterwards | `every_setting_is_a_409_while_a_job_runs_and_the_state_says_locked` | parked job | ✅ |
| UI-11/UI-13 | The job buttons map to the controller with clear refusals; a started job runs to the end and the state reports its outcome | `job_buttons_map_to_the_controller_with_clear_refusals`, `a_started_job_runs_to_the_end_and_the_state_reports_its_outcome` | generated vault | ✅ |
| UI-3 | The folder browser lists directory names only, never files, resolves `..`, starts at home and refuses bad paths | `the_folder_browser_lists_directory_names_only`, `the_folder_browser_starts_at_home_and_refuses_bad_paths` | folders, a file with secret content | ✅ |
| UI-4 | The Ollama endpoint lists models with sizes and marks the active one, reports a chosen model that is not installed, lists every address tried when nothing answers, and raises the privacy warning for a non-loopback address | `ollama_is_found_and_its_models_listed_with_the_active_one_marked`, `a_chosen_model_that_is_not_installed_is_reported_as_such`, `when_nothing_answers_every_address_tried_is_listed_with_its_reason`, `an_ollama_that_is_not_on_this_machine_raises_the_privacy_warning` | fake Ollama server | ✅ |
| UI-1/UI-7b | The listener answers real HTTP on loopback only, falls back to the next free port, moves to a new port by itself when the user changes it (the guard follows), and shuts down | `the_server_answers_real_http_on_loopback_and_refuses_other_host_names`, `a_taken_port_falls_back_to_the_next_free_one`, `binding_only_ever_uses_the_loopback_address`, `changing_the_port_moves_the_listener`, `shutdown_stops_listening` | — | ✅ |
| UI-1 | The browser opener prefers termux-open-url, then xdg-open, skips files that cannot run, and failure never matters | `termux_open_url_is_preferred_over_xdg_open`, `xdg_open_is_used_when_it_is_all_there_is`, `the_first_directory_that_has_an_opener_wins_and_later_ones_are_searched`, `without_an_opener_nothing_happens_and_the_answer_is_false`, `an_opener_that_fails_to_start_is_not_an_error`, `a_file_that_is_not_executable_does_not_hide_a_working_opener` | fake opener scripts | ✅ |
| UI-2 | The nie program documents its options, rejects bad ones with code 2, starts, prints its address, answers, and stops cleanly on interrupt | `help_prints_the_options_and_exits_cleanly`, `bad_options_exit_with_code_two_and_a_message`, `it_starts_prints_its_address_answers_and_stops_on_interrupt` | the compiled program | ✅ |
| ARCH §2.7/DEC-017 | ZWNJ, space and joined spellings all find each other; Arabic variants and digits match across scripts | `zwnj_space_and_joined_forms_all_find_each_other`, `arabic_variants_and_digits_match_across_scripts` | `zwnj_names`, `arabic_yeh_kaf` | ✅ |
| M2/M6/DEC-017 | A search match carries the exact original fragment with decoded/raw ranges and fidelity, highlighted in its context | `a_match_carries_the_exact_original_fragment`, `latin_case_is_folded_but_the_fragment_is_exact` | diacritics, tatweel | ✅ |
| ARCH §2.7/DEC-017 | Ranking is deterministic, the heading boost is separate, and the score is the sum of its parts; matches per document are capped but counted | `ranking_is_deterministic_and_heading_matches_boost`, `matches_per_document_are_capped_but_counted`, `multi_word_queries_need_every_word`, `empty_and_unmatched_queries_return_no_hits` | — | ✅ |
| C1 | nie-search depends on nie-domain and nie-normalize only | `search_depends_only_on_nie_domain_and_nie_normalize` | `cargo metadata` | ✅ |
| DEC-017 | End to end: an ingested Persian vault is searchable through the workspace with exact fragments, and the cached index follows the next ingest | `ingested_persian_vault_is_searchable_with_exact_fragments`, `search_follows_the_vault_after_a_new_ingest`, `search_needs_an_active_vault` | Persian vault | ✅ |
| DEC-017 | `GET /api/search` answers hits with exact fragments and score parts; no vault is a 409, a missing query a 400, empty/unmatched an empty answer | `search_finds_ingested_notes_with_exact_fragments` | Persian vault | ✅ |
| UI-8/DEC-017 | The page has a search box and results list, highlights the exact fragment, and calls `/api/search` | `the_page_has_a_search_box_and_a_results_list`, `the_page_uses_the_api_endpoints_it_must` | — | ✅ |
| DEC-021 | Story-filtered search returns only current members (document- or block-level), merged stories filter together, superseded memberships never include, role filter combines, hits are annotated, membership changes need no restart, unknown story is refused | `story_filter_returns_only_current_members_and_annotates_hits`, `merged_stories_filter_together_and_superseded_memberships_never_include`, `story_filter_sees_membership_changes_without_restart_and_rejects_unknown_story` | Persian vault | ✅ |
| DEC-021 | The eligibility filter applies before the hit cap, so a filtered search is not starved by ineligible hits | `filtered_search_applies_the_filter_before_the_hit_cap` | — | ✅ |
| DEC-021 | `GET /api/search?story=&role=` filters and annotates; unknown story is 404 `unknown_story`, malformed id or unregistered role is 400 `invalid` | `search_can_be_filtered_to_a_story_and_annotates_memberships` | Persian vault | ✅ |
| DEC-022 | Heading/file-name label match, frontmatter and wikilink references propose membership candidates; acceptance creates the membership with the chosen role through the judgement gate; anonymous judgement is refused and nothing is auto-accepted (ST4/ST5) | `heading_label_match_is_proposed_and_acceptance_creates_the_membership`, `wikilink_and_frontmatter_signals_are_proposed`, `anonymous_judgement_is_refused_and_nothing_is_accepted` | Persian vault | ✅ |
| DEC-022 | Similarity to a current member proposes only at or above 700‰; co-occurrence below the threshold proposes nothing; members and superseded pairs are not re-proposed | `similarity_to_a_member_is_proposed_only_above_the_threshold`, `co_occurrence_alone_proposes_nothing` | Persian vault | ✅ |
| DEC-022 | A rejected (story, document) pair does not resurface on re-generation or rescan, whatever the signal; re-judgement supersedes, an accepted candidate cannot be judged again | `rejected_membership_candidate_does_not_resurface`, `a_v3_database_upgrades_in_place_and_candidates_work` | Persian vault | ✅ |
| DEC-022 | Schema v3 → v4 migration upgrades in place; candidate tables usable on the migrated database, story and document intact | `a_v3_database_upgrades_in_place_and_candidates_work` | v3-shaped database | ✅ |
| DEC-022 | `GET /api/membership-candidates` lists the pending queue with signals; accept (role) / reject decide; unknown candidate 404 `unknown_candidate`, re-judging accepted 409 `story_conflict`, unregistered role or empty `decided_by` 400 `invalid` | `membership_candidates_can_be_listed_accepted_and_rejected` | Persian vault | ✅ |
| DEC-022 | The page's stories card has a bilingual candidates section with signal words, role dropdown and lockable accept/reject controls | `the_page_has_a_membership_candidates_section`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-023 | Wikilink and frontmatter entity keys propose entity candidates with exact evidence; other frontmatter proposes nothing; acceptance creates the entity by named judgement, anonymous judgement refused, nothing auto-accepted | `wikilink_and_frontmatter_propose_entities_with_exact_evidence`, `anonymous_judgement_is_refused` | Persian vault | ✅ |
| DEC-023 | Model proposals are validated against exact evidence: invented evidence and a relation whose evidence lacks a name are discarded and counted, never stored; the predicate may be edited at accept time | `model_proposals_are_validated_against_exact_evidence` | fake Ollama | ✅ |
| DEC-023 | A rejected name does not resurface under the rejected kind and gains no mentions; the same name under another kind queues afresh and can be accepted, the recorded rejection preserved (author's 2026-12-29 choice); an accepted entity gains mentions without re-judgement; an accepted candidate cannot be judged again | `rejected_names_and_relations_do_not_resurface_and_accepted_gain_mentions`, `a_v4_database_upgrades_in_place_and_entity_candidates_work` | Persian vault | ✅ |
| DEC-023 | Extraction with an unreachable model reports `model_unreachable` and keeps the deterministic candidates; with no model chosen it reports `no_model` | `extraction_reports_an_unreachable_model_but_keeps_deterministic_candidates`, `entity_candidates_can_be_extracted_listed_accepted_and_rejected` | closed port | ✅ |
| DEC-023 | Schema v4 → v5 migration upgrades in place; candidate tables usable on the migrated database, document intact | `a_v4_database_upgrades_in_place_and_entity_candidates_work` | v4-shaped database | ✅ |
| DEC-023 | `generate` asks Ollama for JSON at temperature 0 and returns the response text; HTTP errors and malformed answers are told apart | `generate_asks_for_json_at_temperature_zero_and_returns_the_response`, `generate_tells_an_http_error_from_a_malformed_answer` | fake Ollama server | ✅ |
| DEC-023 | `GET /api/entity-candidates` lists the pending queue with evidence; extract/accept (kind) / reject decide; unknown candidate 404 `unknown_entity_candidate`, re-judging accepted 409 `entity_conflict`, unregistered kind or empty `decided_by` 400 `invalid`; accepted entities listed | `entity_candidates_can_be_extracted_listed_accepted_and_rejected` | Persian vault | ✅ |
| DEC-023 | The page's entities card has a bilingual extract button, entity queue with evidence and kind dropdown, relation queue with editable predicate, accepted list, lockable controls | `the_page_has_an_entities_section`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-024 | A distinctive phrase in two documents is proposed with exact occurrences; one document only, a ubiquitous phrase, and stopword-only phrases propose nothing; ZWNJ/Arabic spellings are one candidate; the longest phrase wins over its parts; candidates are capped with truncation reported | `a_phrase_in_two_documents_is_proposed_with_exact_occurrences`, `a_phrase_in_one_document_only_proposes_nothing`, `a_ubiquitous_phrase_is_suppressed`, `stopword_only_and_single_content_phrases_propose_nothing`, `arabic_and_zwnj_spellings_of_a_phrase_are_one_candidate`, `the_longest_phrase_wins_over_its_parts`, `distinctive_phrases_rank_above_common_ones`, `candidates_are_capped_and_truncation_is_reported` | Persian phrases | ✅ |
| DEC-024 | Recurrence, frontmatter motif keys and model motifs enter one queue with exact evidence; invented model evidence is discarded, never stored; deterministic and model proposals of one label merge with both bases; a model entity of kind `motif` is routed to the motif queue; acceptance edits the label and creates the motif by named judgement, nothing auto-accepted | `recurrence_proposes_a_motif_and_acceptance_edits_the_label`, `model_motifs_need_exact_evidence_and_merge_with_recurrence`, `frontmatter_motif_key_proposes_a_motif` | Persian vault, fake Ollama | ✅ |
| DEC-024 | A rejected motif label does not resurface and gains no occurrences; motif rejection is scoped (an entity of the same name is a separate judgement, and vice versa); an accepted candidate cannot be judged again and the same decision twice is refused | `rejected_motif_does_not_resurface_and_rejection_is_scoped`, `a_v5_database_upgrades_in_place_and_motif_candidates_work` | Persian vault | ✅ |
| DEC-024 | Schema v5 → v6 migration upgrades in place; motif candidate tables usable on the migrated database, document intact | `a_v5_database_upgrades_in_place_and_motif_candidates_work` | v5-shaped database | ✅ |
| DEC-024 | `GET /api/motif-candidates` lists the pending queue with basis and occurrences; accept (label edit) / reject decide; unknown candidate 404 `unknown_motif_candidate`, re-judging accepted 409 `motif_conflict`, empty label 400 `invalid`; accepted motifs listed | `motif_candidates_can_be_extracted_listed_accepted_and_rejected` | Persian vault | ✅ |
| DEC-024 | The page's entities card has a bilingual motifs section with basis words, occurrence evidence, editable label, accepted list and lockable controls | `the_page_has_a_motifs_section`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-025 | `embed` sends one batch to `/api/embed` and returns one vector per input; an HTTP error, a missing embeddings list, a short answer and ragged dimensions are told apart, never guessed | `embed_sends_a_batch_and_returns_one_vector_per_input`, `embed_tells_an_http_error_from_a_malformed_answer` | fake Ollama server | ✅ |
| DEC-025 | Cosine ranking orders by similarity with exact fragments and the cosine as the score; orthogonal/opposite chunks are not hits; chunks group by document; the eligible set filters before the cap; a zero or mismatched query vector ranks nothing | `cosine_ranking_orders_by_similarity_and_shows_exact_fragments`, `semantic_hits_group_chunks_by_document_and_respect_the_eligible_set` | keyword vectors | ✅ |
| ARCH §2.7/DEC-025 | Hybrid fusion is reciprocal-rank: a document in both lists ranks first, the fused score is not a merge of the two scales, and lexical/semantic parts stay on the hit | `hybrid_fusion_ranks_a_document_in_both_lists_first_and_keeps_score_parts` | keyword vectors | ✅ |
| DEC-025 | Schema v6 → v7 migration upgrades in place; chunk vectors round-trip as f32 with provenance and hash; re-indexing the same chunk updates the derived row, other models' rows stay | `a_v6_database_upgrades_in_place_and_embedding_chunks_round_trip` | v6-shaped database | ✅ |
| DEC-025 | Indexing stores chunks and semantic search finds the nearest with its exact fragment and cosine; re-indexing unchanged chunks embeds nothing again; status counts indexed/missing/stale | `indexing_then_semantic_search_finds_the_nearest_chunk_with_exact_fragment` | Persian vault, fake Ollama | ✅ |
| DEC-025 | A changed revision stales its old vectors (kept, ignored, counted) until re-indexed under the new text; changing the embedding model ignores the old vectors the same way | `a_changed_revision_stales_its_old_vectors_until_reindexed`, `changing_the_embedding_model_ignores_the_old_vectors` | Persian vault, fake Ollama | ✅ |
| DEC-021/DEC-025 | Story filtering and membership annotation apply to semantic and hybrid hits exactly as to lexical ones | `story_filter_and_annotation_apply_to_semantic_and_hybrid_hits` | Persian vault, fake Ollama | ✅ |
| DEC-025 | No embedding model and an empty index are clear status, never fake results; hybrid falls back to lexical with `no_model`, an unreachable model is `model_unreachable`, and lexical search is unaffected | `no_model_and_empty_index_are_clear_and_lexical_still_works` | Persian vault, fake Ollama, closed port | ✅ |
| DEC-025 | Long blocks split into bounded overlapping chunks whose fragments are exact substrings | `long_blocks_are_split_into_bounded_exact_chunks` | Persian vault, fake Ollama | ✅ |
| DEC-025 | `GET /api/search?mode=` ranks semantically and hybridly with score parts; an unregistered mode is 400 `invalid`; `GET/POST /api/search/index` report status and indexing; the embedding model is a separate setting | `semantic_search_index_and_status_endpoints` | Persian vault, fake Ollama | ✅ |
| DEC-025 | The page has the mode toggle (واژگانی/معنایی/ترکیبی), index button, status line and embedding-model setting, bilingual with identical catalog keys | `the_page_has_semantic_search_controls`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-026 | Preview classifies new, changed, reactivated, moved (old path shown), unchanged and absent paths with size movement, from the same plan ingest commits | `preview_classifies_new_changed_moved_unchanged_and_absent` | Persian vault | ✅ |
| DEC-026 | Preview writes nothing (data directory byte-identical, no scan row or candidates) and the ingest that follows matches its counts, hypotheses and issues exactly | `preview_writes_nothing_and_ingest_then_matches_it` | Persian vault | ✅ |
| DEC-008/DEC-026 | An unobserved scope is shown unreadable, never absent; the document beneath it is not classified and is not tombstoned by the following ingest | `an_unreadable_path_is_shown_unreadable_never_absent` | symlink over a folder | ✅ |
| DEC-026 | Preview of a disappeared vault folder is the scan's root-missing error; items are capped with truncation reported | `preview_of_a_moved_vault_folder_is_the_scan_error`, `preview_items_are_capped_and_truncation_is_reported` | Persian vault | ✅ |
| DEC-026 | Preview is refused while a job runs and with no vault chosen; it answers once the job ends | `scan_preview_is_refused_while_a_job_runs` | parked job | ✅ |
| DEC-026 | `POST /api/scan/preview` classifies without saving and the job then matches it; no vault is 409 `no_vault`, a disappeared folder 409 `vault_missing` | `scan_preview_classifies_without_saving_and_the_job_then_matches` | Persian vault | ✅ |
| DEC-026 | The job card has a bilingual preview button, summary and expandable classified list, unreadable named apart from absent, lockable while a job runs | `the_page_has_a_scan_preview_in_the_job_card`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-027 | Entity and motif filters return only documents with that evidence in the active revision, combine AND with each other and with a story filter, and hits are annotated with accepted entities/motifs present (candidates never annotate) | `entity_and_motif_filters_return_only_documents_with_current_evidence` | Persian vault | ✅ |
| DEC-027 | Unknown entity/motif ids are refused; evidence naming an older revision neither includes nor annotates after an edit and re-ingest | `entity_and_motif_filters_reject_unknown_ids_and_ignore_stale_evidence` | Persian vault | ✅ |
| DEC-027 | The entity filter applies before the 50-hit cap | `entity_filter_applies_before_the_hit_cap` | 61 notes | ✅ |
| DEC-027 | Entity filtering restricts semantic and hybrid hits exactly as lexical ones, with annotation | `entity_filter_restricts_semantic_and_hybrid_search` | Persian vault, fake Ollama | ✅ |
| DEC-027 | `GET /api/search?entity=&motif=` filters and annotates; unknown ids 404 `unknown_entity`/`unknown_motif`, malformed id 400 `invalid` naming the field | `search_filters_by_accepted_entity_and_motif` | Persian vault | ✅ |
| DEC-027 | The search card has bilingual entity/motif dropdowns from the accepted lists, disabled with a hint when nothing is accepted | `the_page_has_entity_and_motif_search_filters`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-028 | Removing a membership and changing its role supersede by recorded judgement, never delete; the same role again is refused; detail shows paths and judgement history | `membership_removed_and_role_changed_by_judgement_supersede_not_delete` | Persian vault | ✅ |
| DEC-028 | Schema v7 → v8 migration rebuilds `story_judgement` with the wider kind CHECK, every row copied; new kinds usable after | `a_v7_database_upgrades_in_place_and_judgements_survive_the_rebuild` | v7-shaped database | ✅ |
| DEC-028 | Merge/unmerge/split/remove/role over the API by named judgement (anonymous refused), merged search filter covers both stories, split lands members on the fresh story, history lists every kind | `stories_merge_unmerge_split_and_membership_edits_by_judgement` | Persian vault | ✅ |
| DEC-028 | The stories card has the merge/split workflow: detail, confirmations, lockable controls, bilingual keys | `the_stories_card_has_the_merge_split_workflow`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-029 | Merged entities filter together transitively; annotation names the entity actually present, group members first; unmerge narrows the filter again and the superseded link stays in history; self/unknown/already-merged merges refused | `merged_entities_filter_together_transitively_and_unmerge_restores` | Persian vault | ✅ |
| DEC-029 | Entity merge allows a kind mismatch (same name accepted as character and person); both records keep their kinds | `entity_merge_allows_a_kind_mismatch` | Persian vault | ✅ |
| DEC-029 | Split moves selected mentions only, counts/filter/history follow, split-none/split-all/rejected-label/accepted-label/unknown-mention refused, split link cannot unmerge, extraction afterwards absorbs into the split entity with no duplicate or resurface | `split_entity_moves_selected_mentions_only_and_extraction_absorbs` | Persian vault | ✅ |
| DEC-029 | Motifs merge and filter together, unmerge restores, split moves one occurrence, split-none/split-all/accepted-label refused, extraction afterwards absorbs into the split motif | `motif_merge_split_filter_and_extraction` | Persian vault | ✅ |
| DEC-029 | Schema v8 → v9 migration adds link/judgement/assignment tables and widens the candidate source CHECK, every row copied; split works on the migrated database | `a_v8_database_upgrades_in_place_and_entity_split_works` | v8-shaped database | ✅ |
| DEC-029 | Merge/unmerge/split over the API by named judgement (anonymous refused), merged search filter covers both records, detail shows evidence ids/links/history, unknown ids are named 404s, split-all/none are 409 conflicts | `entities_and_motifs_merge_unmerge_split_by_judgement` | Persian vault | ✅ |
| DEC-029 | The entities card has the merge/split workflow: expandable accepted entities/motifs, confirmations, bilingual keys | `the_entities_card_has_the_merge_split_workflow`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-030 | Block choices list top-level blocks only (no blanks, preamble or inline children) with kind, heading context and exact capped previews, cap reported, unknown document is `None`; the same block/document twice in one story is refused, another story may take it, re-add after removal works | `document_block_choices_list_top_level_blocks_with_exact_previews` | Persian vault | ✅ |
| DEC-030 | `GET /api/documents/:id/blocks` lists blocks, unknown document 404 `unknown_document`, malformed id 400 `invalid`; a block joins a story by named judgement (anonymous refused), the duplicate is 409 `story_conflict`, story-filtered search includes the document with the in-block match marked, removal and history follow | `document_blocks_are_listed_and_a_block_joins_a_story_by_judgement` | Persian vault | ✅ |
| DEC-030 | The stories card has the block picker: whole-note/block scope, block kinds and previews, plain confirmation, bilingual keys | `the_stories_card_has_the_block_picker`, `catalogs_have_identical_keys` | — | ✅ |
| DEC-031 | Source (top-level folder, `.` for the root), modified-date range and review-state (pending/none) filters return only matching documents, compose AND, hits carry `pending_review`, filter values list present sources and accepted predicates, unknown source and inverted range are refused | `source_date_and_review_filters_compose` | Persian vault | ✅ |
| DEC-031 | Relation-type filter names accepted predicates only (pending or edited-away predicates refused), matches evidence in the active revision, annotates hits, stale evidence neither includes nor annotates | `relation_type_filter_uses_accepted_relations_with_current_evidence` | Persian vault, fake Ollama | ✅ |
| DEC-031 | Source filtering restricts semantic and hybrid hits through the same scope; unknown source refused in semantic mode too | `entity_filter_restricts_semantic_and_hybrid_search` | Persian vault, fake Ollama | ✅ |
| DEC-031 | `GET /api/search?source=&modified_from=&modified_to=&review=` filters and annotates; `GET /api/search/filters` lists values; unknown source/relation type 404 `unknown_source`/`unknown_relation_type`, malformed instant, inverted range and unregistered review value 400 `invalid` naming the field | `search_filters_by_source_date_and_review_state` | Persian vault | ✅ |
| DEC-031 | The search card has bilingual source/relation/review dropdowns and modified-date inputs, values from `/api/search/filters`, disabled with a hint when empty, relation and pending-review annotation on hits | `the_page_has_source_relation_date_and_review_search_filters`, `catalogs_have_identical_keys` | — | ✅ |
| C1 | The server depends only on nie-app, nie-ollama and the web stack; nothing depends on the server | `server_depends_on_nie_app_nie_ollama_and_the_web_stack_only` | `cargo metadata` | ✅ |

### Required fixtures (Persian and Obsidian edge cases)

`persian_basic`, `zwnj_names` (نیم‌فاصله inside personal names and compound words), `arabic_yeh_kaf` (ي/ی and ك/ک mixed), `digits_mixed` (۱۲۳ / ١٢٣ / 123), `emoji` (astral code points), `mixed_script` (Persian with Latin and numerals), `combining_marks` (diacritics, tatweel), `bom_utf8`, `crlf`, `lf`, `mixed_eol`, `lone_cr`, `invalid_utf8`, `nul_inside`, `broken_frontmatter`, `unterminated_fence`, `wikilink_in_code`, `alias_frontmatter`, `block_reference`, `duplicate_files`, plus scan-sequence fixtures (rename, move+edit, delete, reappear, revert).

## 12. Knowledge kinds — conceptual boundaries (not yet schema)

These concepts are fixed now so that later tables do not blur them. Milestone 0 stores none of them except the structural layer above.

| Concept | Nature | Created by | Must never be turned into |
|---|---|---|---|
| **Mention** | source-grounded occurrence of a surface form, `Raw` span | deterministic extractor | a claim or an entity by mutation |
| **Source assertion** | statement or link explicit in the text | deterministic extractor, evidence required | an inference |
| **Extracted observation** | date, place, speaker cue, structural feature | deterministic extractor | an accepted fact |
| **Inference candidate** | proposed relation, identity, cause, motif | rule, statistics, or model | an accepted fact without a judgement record |
| **Human judgement** | accept, reject, correct, annotate | the user | an overwrite of the candidate it judged |

- **K1.** A conversion between kinds creates a **new record** that references the old one. It does not change the type of an existing record.
- **K2.** A mention is never promoted to a claim in place. A claim is a separate record whose evidence includes the mention's span.
- **K3.** A judgement supersedes a candidate by reference. The candidate stays.

## 13. Decisions for review

These are the choices made in this draft that deserve explicit approval or change:

1. **UTF-8 only** in Milestone 0; everything else is `undecodable` (D1, D5).
2. **BOM excluded from Decoded**, included in Raw (D2).
3. **No line-ending normalization below Derived Views** (D4).
4. **BLAKE3 over raw bytes** (I1).
5. **Revisions deduplicated per document by hash**, history in observations (I4, I5).
6. **Tombstoned document identity is never automatically reactivated** — resolved by DEC-001.
7. **Path and content both changed → new document; hypothesis only when similarity is configured** — resolved by DEC-002.
8. **Raw bytes stored in NIE's own blob store** for exact reconstruction (R3). This costs disk space (roughly the vault's size per distinct revision) and buys independence from the vault.
9. **No grapheme-alignment guarantee** (S5).
10. **Three library crates plus a composition-root crate, `nie-app`** (§10; DEC-011 proposes the name).
11. **Maximum file size: 16 MiB** — a guard, not a practical limit; oversized files get a `too_large` revision (D7). Resolved by DEC-005.
12. **Concepts complete, schema staged:** §12 fixes the conceptual boundaries now, and database tables for them arrive with the milestone that needs them. Story (DEC-006) follows the same staged approach: its concepts and invariants are decided, its tables arrive later.

13. **Evidence stores exact raw fragments plus a display hull** — resolved by DEC-003.
14. **Exact is content-verified and single-range; offset maps, mapped results and derived spans are bound to their source** — resolved by DEC-004.
15. **Open: file types in scope.** The overview promises `.md` and `.txt`; the Milestone 0 scanner design reads `.md` only. Plain text has no Markdown structure, so a `.txt` parser (paragraph-only) must be specified before it is enabled.
16. **Open: symlink policy.** ARCHITECTURE §2.1 says symlinks outside approved roots are not followed. The Milestone 0 scanner proposal is stricter: never follow symlinks, record them as skipped entries. Needs a decision before Step B.
17. **Where normalization lives** — resolved by DEC-016 (proposed): a separate crate, `nie-normalize`, depending on `nie-domain` only; its outputs are derived views over `nie-domain` types.

18. **Unobserved is not absent** — resolved by DEC-008 (accepted).

Resolved by the append-only decision log: items **6** and **7** (DEC-001, DEC-002), **11** (DEC-005), **13** and **14** (DEC-003, DEC-004), **18** (DEC-008). The contract text above is the consolidated current wording; the DEC files remain the authoritative decision records.
