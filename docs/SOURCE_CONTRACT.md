# Source Contract
## Raw bytes, decoded text, derived views, spans, and identity

**Status:** Draft v0.2 — partially implemented; not yet frozen  
**Applies to:** Milestone 0 — Source Integrity  
**Rule:** No implementation is accepted or frozen until this contract is reviewed. Experimental code may exist, but its status and known gaps must be recorded. Every invariant below gets a failing-capable test.

### Implementation snapshot

The repository currently contains an experimental `nie-domain` crate implementing raw/decoded source handling, coordinate-space spans, content hashing, and derived-to-decoded offset mapping. Scanner, parser, identity matching, SQLite storage, and blob-store integration are not yet implemented. The presence of code or tests does not by itself mean that the corresponding contract items have been fully verified or accepted.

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

Keeping Decoded = Raw minus BOM is deliberate. It keeps the exact-reconstruction guarantee trivial and pushes every non-trivial mapping into explicitly marked Derived Views.

## 4. Derived views and offset maps

A derived view exists for matching and search. It may lose information. Its mapping back must say how much.

An **OffsetMap** is an ordered list of segments:

```text
Segment {
    derived: Range<u64>,            // range in the derived text
    decoded: Vec<Range<u64>>,       // one or more ranges in Decoded Source
    fidelity: Exact | Collapsed | Synthetic,
}
```

- **Exact:** the derived text is byte-identical to the mapped decoded text. This must be verified against the actual derived and source text; equal byte lengths alone are insufficient. An `Exact` segment maps to exactly one contiguous decoded range. A mapping assembled from multiple decoded ranges is not `Exact`, even if the concatenated byte count matches.
- **Collapsed:** several decoded code points became fewer derived ones (Arabic Yeh/Kaf unification, digit mapping, NFC/NFKC, whitespace collapsing). The mapped decoded range covers *all* contributing source.
- **Synthetic:** derived text with no source counterpart (a separator inserted between blocks). It maps to an empty decoded range at the insertion position and can never be cited as evidence.

Rules:

- **M1.** Segments are sorted by `derived.start`, do not overlap in derived space, and together cover the whole derived text.
- **M2.** Mapping a derived span to Decoded returns the **minimal covering set of ranges** plus the weakest `fidelity` among the segments it touched. It never returns a narrower range than what produced the text.
- **M3.** A derived span that touches only `Synthetic` segments has no source mapping and cannot become evidence.
- **M4.** Normalization policy is versioned (`normalizer_version`). A policy change produces a new derived view, not a mutation of an old one.
- **M5.** The ZWNJ policy is explicit and recorded in the view's configuration. "Delete all ZWNJ" is not an acceptable default.
- **M6.** Evidence is always stored in `Raw` coordinates. Under the current contract, if a derived span maps to multiple disjoint source ranges, the covering hull is stored and the view id plus fidelity are recorded in provenance. This is a conservative display/context range, not a claim that every byte inside the hull contributed to the derived text. The possibility of storing an exact set of disjoint Raw spans instead is an open design review item; it must be resolved together with E1 and E2 before evidence schema is frozen.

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
5. **A path and content change observed together** always creates a new document. A `move_and_edit` hypothesis is emitted only if a similarity measure is configured; Milestone 0 configures none.

- **I6.** An unnecessary split is repairable by review; an unnecessary merge can corrupt evidence. The engine never merges two `DocumentId`s automatically.
- **I7.** A path match never bridges an observed absence. A hash match alone never establishes identity when the match is ambiguous or spans a tombstone.
- **I8.** Deletion creates a terminal tombstone for automatic processing. Revisions, blocks, evidence, and hypotheses are retained. Only an explicit human judgement may record continuity from a tombstoned document; the IDs remain distinct.
- **I9.** Writing an identifier into the source file (such as `nie_id` in frontmatter) is a non-goal, since the vault is read-only.
- **I10.** Automatic identity continuity is allowed only through uninterrupted presence at the same path or a unique-hash rename detected within the same scan. Every other continuity is represented as a hypothesis and requires human judgement; accepting it links IDs without merging them.

## 6. Parsed blocks

- **B1.** Blocks are produced by a parser versioned as `parser_version`. Their authoritative spans are `Raw`.
- **B2.** **Total coverage.** For a decodable revision, the union of top-level block spans and explicit `Unparsed` spans equals the whole file `[0, raw_len)`. The BOM, if present, is its own `Preamble` span. No byte may be absent from the accounting.
- **B3.** Siblings are ordered and do not overlap. A child lies fully inside its parent.
- **B4.** Malformed input (broken frontmatter, unterminated fence) produces a diagnostic carrying a span, and the affected region becomes an `Unparsed` span. The scan continues and no content is dropped.
- **B5.** Frontmatter, headings, paragraphs, list items, blockquotes, code blocks, wikilinks, embeds, block references, and tags each carry their own span. Obsidian constructs inside code blocks are **not** interpreted.
- **B6.** The parser is a pure function of `(raw bytes, parser_version, config)`. No clock, no filesystem access, no randomness.

## 7. Evidence

- **E1.** Evidence stores `(revision_id, RawSpan, role)`. `role` is one of `support`, `counterevidence`, `context`, `source_link`.
- **E2.** An optional cached excerpt must equal the decoded text of that raw span exactly. `verify_evidence(evidence)` re-reads from the stored revision and fails on any difference.
- **E3.** Evidence never refers to a path or a document without a revision.
- **E4.** Evidence from a derived view is rejected unless it maps to at least one non-`Synthetic` segment (M3).

## 8. Read-only guarantee and storage of raw content

- **R1.** The vault is never modified. The scanner opens files read-only and the ingest crate exposes no write operation on vault paths.
- **R2.** NIE's analysis data lives in a location outside every configured vault root. Configuration that points the database inside a vault root is rejected.
- **R3.** To make **exact reconstruction** possible after the original file changes or is deleted, the Raw Source of each revision is stored in NIE's own store (a content-addressed blob keyed by `content_hash`). Reconstruction reads that blob, never the vault.
- **R4.** Symlinks are not followed outside configured roots. Paths are canonicalized once, at scan time.

## 9. Idempotence

- **P1.** Scanning an unchanged vault twice produces no new revisions, no new blocks, no new observations beyond the scan record itself.
- **P2.** Scanning the same vault state from a clean database twice produces identical `DocumentId`-independent content: the same revisions by hash, the same blocks by span and type.
- **P3.** An interrupted scan leaves the database consistent: every persisted revision has a complete block set or a recorded failure. Revision and blocks are written in one transaction.

## 10. Crate boundaries

```text
nie-domain   <-  nie-ingest
nie-domain   <-  nie-storage
nie-cli      ->  nie-domain, nie-ingest, nie-storage     (composition root)
```

| Crate | Owns | Must not |
|---|---|---|
| `nie-domain` | IDs, `RawSpan`/`DecodedSpan`/`DerivedSpan`, `OffsetMap`, revision and block types, invariant-checking constructors | do I/O, touch SQLite, depend on any other NIE crate, depend on an async runtime |
| `nie-ingest` | scanning, decoding, parsing, identity matching | depend on `nie-storage`, depend on SQLite, write to disk |
| `nie-storage` | SQLite schema, migrations, repositories, blob store | interpret text, parse Markdown, decide identity |
| `nie-cli` | wiring, commands, configuration | contain domain logic |

- **C1.** These dependency edges are enforced by a test that inspects `cargo metadata` and fails when a forbidden edge appears.
- **C2.** `nie-ingest` returns plain values (`ScanResult`, `ParsedDocument`). It never receives a repository handle.
- **C3.** Domain types have private fields and constructors that validate invariants (S1, S4, B3). An invalid span cannot be built.

## 11. Invariant and test register

Every row below must map to at least one test that fails when the invariant is broken. A test name here is a commitment, not a suggestion.

| ID | Invariant | Test (name) | Required fixtures |
|---|---|---|---|
| S1 | Spans are half-open, `start <= end` | `span_rejects_reversed_bounds` | — |
| S3 | Spaces do not convert implicitly | compile-fail test (`trybuild`) | — |
| S4 | Evidence spans lie on UTF-8 boundaries | `raw_span_rejects_mid_codepoint` | `persian_basic`, `emoji` |
| D1 | Invalid UTF-8 is never repaired | `invalid_utf8_is_undecodable_not_lossy` | `invalid_utf8` |
| D2/D3 | BOM recorded, Decoded = Raw − BOM | `bom_shifts_decoded_offsets_exactly` | `bom_utf8` |
| D4 | CRLF/LF/CR preserved | `line_endings_survive_roundtrip` | `crlf`, `lf`, `mixed_eol`, `lone_cr` |
| D6 | NUL bytes flagged | `nul_bytes_mark_binary_suspect` | `nul_inside` |
| M1 | Offset map covers its view, no overlap | `offsetmap_is_total_and_sorted` | property test |
| M2 | Derived→Decoded returns covering ranges | `collapsed_mapping_covers_all_sources` | `arabic_yeh_kaf`, `digits_mixed` |
| M2/Exact | Exact mappings are content-verified and single-range | `exact_mapping_rejects_content_mismatch_and_multiple_ranges` | ASCII, Persian, discontiguous-source fixture |
| M3/E4 | Synthetic text is never evidence | `synthetic_span_cannot_be_evidence` | — |
| M5 | ZWNJ policy explicit and recorded | `zwnj_policy_recorded_in_view_config` | `zwnj_names` |
| I1/I2 | Hash is over raw bytes | `hash_changes_on_crlf_only_change` | `crlf`, `lf` |
| I4 | Revert reuses the existing revision | `revert_reactivates_existing_revision` | scan-sequence fixture |
| I5 | Observations are logged, not duplicated revisions | `repeated_scans_log_observations_only` | — |
| I6/I10 | Unique-hash disappearance + appearance within one scan = rename | `unique_hash_move_is_rename` | scan-sequence fixture |
| I6/I7/I10 | Ambiguous hash is not a rename | `duplicate_content_is_not_rename` | `duplicate_files` |
| I7/I8/I10 | Reappearing path never automatically revives a tombstone | `path_reappearance_does_not_revive_tombstone` | scan-sequence fixture |
| I8/I10 | Same bytes at a tombstoned path create a new document plus hypothesis | `reappearance_same_bytes_makes_revival_hypothesis_not_revival` | scan-sequence fixture |
| I8/I10 | Different bytes at a tombstoned path create a new document plus path-reuse hypothesis | `reappearance_different_bytes_makes_new_document_and_path_reuse_hypothesis` | scan-sequence fixture |
| I8/I10 | A tombstone is terminal without human judgement | `tombstone_is_terminal_without_judgement` | scan-sequence fixture |
| I8/I10 | Accepted continuity links IDs without merging them | `accepted_continuity_links_ids_without_merging` | scan-sequence fixture |
| I8/I10 | Rejected continuity does not resurface | `rejected_continuity_does_not_resurface` | scan-sequence fixture |
| I6/I10 | Path and content change together = new document; hypothesis only when configured | `move_and_edit_creates_new_document` | scan-sequence fixture |
| B2 | Blocks plus `Unparsed` cover every byte | `blocks_cover_whole_file` | all fixtures, property test |
| B3 | Child inside parent, siblings disjoint | `block_tree_is_well_formed` | property test |
| B4 | Malformed input yields diagnostics, no loss | `broken_frontmatter_is_unparsed_with_diagnostic` | `broken_frontmatter`, `unterminated_fence` |
| B5 | Obsidian syntax inside code is ignored | `wikilink_in_code_block_not_a_link` | `wikilink_in_code` |
| B6 | Parser is deterministic | `parse_twice_identical` | all fixtures |
| E2 | Cached excerpt equals source | `evidence_excerpt_verifies_against_blob` | `persian_basic`, `emoji` |
| R1 | Vault is never modified | `scan_leaves_vault_bytes_and_mtimes_unchanged` | read-only fixture directory |
| R2 | Database inside a vault root is refused | `db_path_inside_vault_is_rejected` | — |
| R3 | Reconstruction works after source deletion | `reconstruct_after_source_deleted` | scan-sequence fixture |
| P1 | Unchanged rescan is a no-op | `rescan_unchanged_creates_nothing` | — |
| P2 | Clean rebuild is content-identical | `clean_scan_is_reproducible` | all fixtures |
| P3 | Interrupted scan leaves consistent state | `interrupted_scan_is_atomic_per_revision` | fault-injection |
| C1 | Crate edges are enforced | `forbidden_dependency_edges_fail_build` | `cargo metadata` |
| C3 | Domain constructors reject invalid values | `domain_types_cannot_be_built_invalid` | — |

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
10. **Three library crates plus a CLI binary** (§10).
11. **Maximum file size** for Milestone 0 is not decided here. A limit is needed before the first scan of a real vault.
12. **Concepts complete, schema staged:** §12 fixes the conceptual boundaries now, and database tables for them arrive with the milestone that needs them.

Resolved by the append-only decision log: items **6** and **7**. The contract text above is the consolidated current wording; DEC-001 and DEC-002 remain the authoritative decision records.
