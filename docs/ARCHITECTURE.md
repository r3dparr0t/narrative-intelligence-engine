# System Architecture
## Narrative Intelligence Engine

**Status:** Proposed architecture, reconciled with SOURCE_CONTRACT v0.3 (source integrity, identity, offsets, evidence)  
**Implementation language:** Rust  
**Deployment model:** Local-first, single-user initially

> Where this document and `SOURCE_CONTRACT.md` disagree about source fidelity, offsets, document identity, or evidence, the contract wins.

---

## 1. Architectural goals

The architecture must support a corpus that grows over time, contains inconsistent metadata, and may deliberately use ambiguity as a narrative device. It must not assume that one name maps to one entity, that chronological order equals narrative order, or that semantic similarity proves a relationship.

Primary quality attributes:

- **Correctness:** source text and offsets remain stable and inspectable.
- **Explainability:** each result has provenance and evidence.
- **Incrementality:** changed documents trigger bounded reprocessing.
- **Replaceability:** parsers, models, and index implementations sit behind interfaces.
- **Resilience:** a failed model call cannot corrupt the corpus or invalidate deterministic indexes.
- **Privacy:** no network call occurs unless explicitly configured.
- **Testability:** each pipeline stage has fixtures and deterministic tests.

## 2. High-level component model

### 2.1 Vault Connector

Responsibilities:
- traverse configured roots;
- include/exclude paths and file types;
- identify files using canonical paths and **raw-byte content hashes** (BLAKE3);
- detect additions, modifications, renames, and deletions under the identity rules of contract §5.3 (DEC-001, DEC-002);
- apply a per-file size cap (Milestone 0: 16 MiB; a larger file is hashed by streaming and recorded as a `too_large` revision with a diagnostic, never read whole and never silently skipped);
- never follow symlinks in Milestone 0 (each is reported as skipped; whether to allow following inside the root is an open decision, contract §13 item 16);
- state what it could not observe (unreadable files and directories, symlinks, configuration exclusions) as part of the scan result: unobserved is not absent, so nothing there is tombstoned (DEC-008);
- record scan checkpoints.

The connector is read-only. File identity must not rely on path alone: paths change, while content revisions and stable document IDs must remain distinguishable. Continuity of a document across scans requires uninterrupted observation; a path match never bridges an observed absence.

### 2.2 Parser

Parse source into a loss-aware intermediate representation (IR):

- raw document bytes and decoded text;
- frontmatter key/value structure;
- headings and section hierarchy;
- paragraphs, lists, blockquotes, code blocks;
- tags and aliases;
- Obsidian wikilinks, embeds, and block references;
- ordinary Markdown links;
- exact source spans for all extractable blocks.

The parser works on three layers (contract §1): **Raw Source** (exact file bytes, the only ground truth), **Decoded Source** (UTF-8 interpretation, BOM excluded, no normalization, no line-ending conversion), and **Derived Views** (normalized or extracted text). All persisted spans are **byte offsets in Raw Source**; other coordinate spaces are derived on demand and UI positions are never stored (contract §2). The tree of blocks covers every byte of the file: content that cannot be parsed becomes an explicit `Unparsed` span with a diagnostic.

Malformed frontmatter or unsupported Markdown must produce diagnostics, not silent data loss. The supported syntax is an explicit subset (DEC-009); anything outside it is read as plain text inside the nearest supported block, never dropped.

### 2.3 Normalization

Normalization is for matching and indexing only. It must never overwrite source text. Its output is a **Derived View** with an `OffsetMap` back to decoded source: each segment is `Exact` (verified byte-identical to one contiguous source range), `Collapsed` (several source code points became fewer), or `Synthetic` (inserted text that can never be evidence). Normalizer policy is versioned and the ZWNJ policy is explicit.

Persian-specific requirements:
- normalize Arabic Yeh/Kaf variants for search keys;
- handle ZWNJ ( نیم‌فاصله ) consistently without destroying meaningful token boundaries;
- preserve original spelling and punctuation;
- support Arabic and Persian digits as searchable variants;
- support Persian/Arabic inflection and morphology through a replaceable analyzer;
- handle transliteration and Latin/Persian name variants as candidate equivalences, not automatic identity facts.

Every normalized token or alias retains a pointer to its original source span through the offset map. Evidence that originates in a derived view is stored as exact raw fragments (contract M6, DEC-003).

### 2.4 Extraction

Deterministic extractors run before probabilistic ones:

1. Obsidian metadata and links;
2. headings, dates, and structured fields;
3. exact phrase and alias matches;
4. configurable dictionaries and patterns;
5. rule-based event/relationship extraction;
6. optional model-assisted extraction.

Extractor outputs are observations or candidates. They do not directly become accepted canonical facts.

### 2.5 Narrative Analysis

Subdomains should be logically separated even if initially implemented in one crate:

- entity and mention resolution;
- alias and identity hypotheses;
- typed relation extraction;
- event and temporal analysis;
- motif and theme candidates;
- character/concept state evolution;
- contradiction and narrative-gap detection;
- cross-document pattern discovery.

A narrative relation should have a defined type and semantics. “Appears in same document” is a co-occurrence observation, not proof of friendship, causality, or shared identity.

Story identity and membership (DEC-006) are implemented (DEC-018, proposed):
`story`, `story_membership`, `story_link` and `story_judgement` tables in
`nie-storage`, domain types in `nie-domain`, operations in `nie-app`. Only a
recorded human judgement creates a story, membership, merge or split;
co-occurrence and candidates never write these records directly, and rows are
superseded, never deleted.

Human judgement on continuity hypotheses is implemented (DEC-019, proposed):
the pending queue lists each hypothesis with both documents, kind, basis,
rank and rule; accepting records a named judgement and links the two
`DocumentId`s without merging them, rejecting is remembered so the
hypothesis does not resurface, and changing a decision supersedes the old
judgement instead of editing it. Judgement writes are locked while a job
runs; listing is not.

### 2.6 Discovery Engine

Two complementary modes:

**Guided Discovery**
- user asks a question or defines a pattern;
- engine compiles it into retrieval and analysis steps;
- candidate results are ranked and supported with evidence;
- user can refine or save the query as a reusable investigation.

**Autonomous Discovery**
- engine periodically evaluates corpus-wide signals;
- detects unusual recurrence, structural parallels, temporal gaps, possible aliases, relation changes, contradictions, and clusters;
- emits reviewable discovery candidates;
- explains the signal and the evidence that triggered it.

Autonomous discovery must be conservative. It should prefer “possible connection worth reviewing” over a confident but unsupported assertion.

### 2.7 Search and Retrieval

Tantivy handles lexical retrieval and fielded search. Semantic retrieval is a separate optional layer. (Implemented so far, DEC-017 proposed: lexical search is a derived, rebuildable in-memory inverted index in `nie-search` behind a backend seam, with ZWNJ-aware tokenization over the DEC-016 normalized views and exact-fragment evidence; Tantivy is deferred until corpus size or query needs justify it; the story/role fielded filter is implemented in DEC-021 proposed — current members only, applied before the hit cap, hits annotated with memberships. Semantic retrieval is implemented in DEC-025 proposed: author-triggered embedding indexing of text-block chunks into schema v7, brute-force cosine ranking with exact fragments, and hybrid reciprocal-rank fusion that keeps each signal's score separate. The entity and motif filters are implemented in DEC-027 proposed — accepted entities/motifs only, evidence in the active revision, combined AND with story/role before the hit cap in every mode, hits annotated with the entities and motifs present; source, relation-type, date and review-state filters are implemented in DEC-031 proposed — top-level folder as source, accepted predicate as relation type, the file's recorded modified time as date, and whether a judgement is still owed as review state, AND-composed before the hit cap in every mode.) Retrieval should support hybrid ranking without merging scores in an opaque way.

The search API should expose:
- lexical score;
- semantic score when available;
- structural boosts (title, alias, tag, heading);
- recency/version information;
- filters for source, entity, relation type, date, and review state.

### 2.8 Storage

SQLite is the authoritative store for NIE's structured analysis state:
- documents and revisions;
- revision observations (one per scan that saw a file);
- the raw bytes of every revision, in a content-addressed blob store owned by NIE (contract R3), so exact reconstruction never depends on the vault;
- parsed blocks and source spans;
- entities and mentions;
- relations and evidence;
- continuity hypotheses and human judgements;
- discovery runs and candidates;
- review decisions;
- configuration and processing checkpoints.

Tantivy indexes are derived and rebuildable. Embedding/vector indexes are also derived and rebuildable. SQLite must not depend on either index to remain internally coherent. NIE's database lives outside every configured vault root.

### 2.9 API and UI

Axum exposes a local API. The UI is a client of that API, not a second implementation of business logic.

Initial UI surfaces:
- corpus overview and ingestion status;
- full-text search;
- document reader with highlighted evidence;
- entity detail and alias review;
- relation/evidence inspector;
- graph explorer with filters;
- timeline and motif views;
- discovery inbox for autonomous candidates;
- settings, opened by a gear icon: the active model and the choice among discovered Ollama models, the port, the vault folder, and the interface language (English and Persian), plus privacy (PRODUCT_REQUIREMENTS UI-6 to UI-8).

## 3. Data flow

```text
SCAN
  -> identify file and compute raw-byte content hash
  -> compare with the last observed revision (contract §5.3)
  -> decode (UTF-8 only; otherwise record an undecodable revision)
  -> parse changed content
  -> persist document revision, raw blob, observation and parse diagnostics
  -> update Tantivy document
  -> extract deterministic observations
  -> schedule optional model-assisted tasks
  -> generate candidate entities/relations/events
  -> attach evidence and provenance
  -> persist candidate state
  -> refresh graph projections
```

Deletion handling (DEC-001):
- mark the source document as a **tombstone**; a tombstone is terminal for automatic processing;
- invalidate or supersede derived evidence from that revision;
- preserve historical analysis records, blocks, evidence, and hypotheses for audit;
- remove stale records from active search indexes;
- never physically delete user source files.

Rename and reappearance handling (DEC-001, DEC-002):
- a new path is a **rename** only when its raw-byte hash matches exactly one document that disappeared in the same scan, and no other new file shares that hash;
- every other new path, including a returning path with identical bytes and a path-and-content change observed together, is a **new document**;
- the engine may record a `ContinuityHypothesis` (`revival`, `path_reuse`, `move_and_edit`) but a hypothesis never changes identity; only a recorded human judgement links two `DocumentId`s, and it never merges them;
- file-system identity (inode and the like) is not used as an identity signal: sync clients commonly replace files on every write.

## 4. Processing model

Use explicit, versioned pipeline stages. Each stage records:
- input revision IDs;
- extractor/version identifier;
- configuration hash;
- model/provider and model version, if applicable;
- start/end time and status;
- output IDs;
- diagnostics and errors.

A stage is reusable only when its input and configuration fingerprints match. A change to a parser or normalization policy may require reprocessing even if source text is unchanged.

Recommended initial execution model:
- synchronous scan orchestration;
- bounded worker pool for parsing/indexing;
- separate bounded queue for model calls;
- long work runs as **jobs** in the backend (one at a time) with cooperative cancellation and pause points between files; a stopped job saves nothing (contract P4); the web UI only starts, observes and controls jobs (PRODUCT_REQUIREMENTS UI-11 to UI-14, DEC-013);
- SQLite write coordination through a single writer or carefully scoped transactions.

Do not introduce a distributed queue or microservices for a single-user local application.

## 5. Crate boundaries

Milestone 0 uses three library crates plus a composition-root crate, `nie-app` (contract §10, DEC-011). Dependency edges are enforced by tests.

| Crate | Owns | Must not own |
|---|---|---|
| `nie-domain` | IDs, hashes, `VaultPath`, `RawSource`/`DecodedSource`, coordinate-space spans, `OffsetMap`, `EvidenceFragments`, `BlockTree`/`ParsedDocument`, `ContinuityHypothesis`, invariants | filesystem, SQLite, HTTP, model SDKs, any other NIE crate |
| `nie-ingest` | scanning, decoding orchestration, parsing, identity matching | persistence, narrative truth decisions |
| `nie-storage` | SQLite schema and migrations, content-addressed blob store, atomic scan commits, reload with re-validation (DEC-010) | business interpretation, text parsing, identity decisions, any dependency on `nie-ingest` |
| `nie-app` | wiring of scan, identity, parsing and storage (composition root); later the local web server | domain logic |
| `nie-normalize` | Persian/Arabic search-key normalization as a derived view with an offset map (DEC-016) | persistence, parsing, narrative truth decisions, any dependency beyond `nie-domain` |
| `nie-search` | lexical search: derived in-memory inverted index over normalized tokens, transparent ranking, exact-fragment matches (DEC-017) | persistence, parsing, storage, any dependency beyond `nie-domain` and `nie-normalize` |
| `nie-analysis` | deterministic candidate generation: continuity candidates from content similarity (DEC-020) | persistence, parsing, storage, narrative truth decisions, any dependency beyond `nie-domain` and `nie-normalize` |

The browser step (PRODUCT_REQUIREMENTS) adds `nie-ollama` (finding Ollama and its models, with timeouts, over plain `http`) and `nie-server` (the local Axum server, the embedded bilingual UI and the `nie` binary). Deferred until their milestone needs them (their concepts remain part of the design, their crates do not exist yet): `nie-index` (Tantivy), `nie-discovery` (guided/autonomous workflows), `nie-graph` (projections and traversals); `nie-api` is subsumed by `nie-server`. Normalization lives in `nie-normalize` (depends on `nie-domain` only; DEC-016, resolving contract §13 item 17): its output is a derived view, and the search layer uses it without pulling in ingest or storage. Lexical search lives in `nie-search` (depends on `nie-domain` and `nie-normalize` only; DEC-017): the index is derived and rebuildable, SQLite stays authoritative, and a Tantivy backend can later replace it behind the same seam. Candidate generation lives in `nie-analysis` (depends on `nie-domain` and `nie-normalize` only; DEC-020): deterministic extractors propose candidates, a recorded human judgement decides, and the composition root feeds it documents so it never touches ingest or storage.

Avoid premature splitting into a crate per noun. Split when compile-time dependencies, ownership, or test isolation justify it.

## 6. Core interfaces (conceptual)

```rust
trait DocumentParser {
    fn parse(&self, source: &DecodedSource) -> ParsedDocument;
}

trait Extractor {
    fn id(&self) -> ExtractorId;
    fn version(&self) -> &str;
    fn extract(&self, input: &ExtractionInput) -> Result<Vec<Observation>, ExtractError>;
}

trait SearchBackend {
    fn index_revision(&self, revision: &DocumentRevision) -> Result<(), IndexError>;
    fn search(&self, query: &SearchQuery) -> Result<SearchResults, SearchError>;
}

trait ModelProvider {
    fn capabilities(&self) -> ModelCapabilities;
    async fn complete(&self, request: ModelRequest) -> Result<ModelResponse, ModelError>;
}
```

These are illustrative contracts, not a mandate to implement async traits or object-safe abstractions everywhere. Prefer concrete types until multiple implementations are needed. The parser, for example, is a pure function of `(raw bytes, parser_version, config)` and is a plain function until a second implementation exists.

## 7. Graph architecture

The graph is a projection over evidence-backed domain records, not the primary source of truth.

Node types may include:
- document, revision, block;
- entity, entity mention, identity hypothesis;
- event, place, object, concept, motif;
- discovery candidate.

Edge types must be typed:
- `MENTIONED_IN`;
- `LINKS_TO`;
- `ALIAS_CANDIDATE_OF`;
- `POSSIBLY_SAME_AS`;
- `PARTICIPATED_IN`;
- `LOCATED_AT`;
- `PRECEDES`;
- `CAUSES_CANDIDATE`;
- `CONTRADICTS`;
- `REPEATS_MOTIF`;
- and user-defined relation types.

Do not render every edge equally. Visual encodings should distinguish explicit, inferred, statistical, and user-confirmed relations. Include edge evidence, confidence, time scope, and review state in the inspector.

## 8. LLM boundary

LLMs are optional workers behind a provider interface. They may:
- propose entity/relation candidates;
- classify a passage under a defined schema;
- explain why evidence may support a hypothesis;
- suggest questions for further investigation.

They must not:
- edit source files;
- silently merge identities;
- fabricate evidence spans;
- convert their own generated explanation into independent evidence;
- bypass schema validation;
- write directly into accepted-fact tables.

All model output must be validated, linked to supplied source spans, and stored as a candidate with model provenance.

## 9. Security and privacy

- Bind the local API to loopback by default.
- Require explicit opt-in for LAN access.
- Do not expose vault contents through unauthenticated network interfaces.
- Keep secrets out of configuration files and logs.
- Make outbound model requests visible and configurable.
- Support offline mode.
- Treat note contents as untrusted data; never execute embedded scripts or instructions.
- Provide a clear “what leaves this machine?” setting.

## 10. Architectural decisions to validate early

1. Markdown parser and source-offset fidelity. *Offsets: decided (raw bytes, contract §2); parser fidelity: Milestone 0, step B.*
2. Tantivy schema and incremental update strategy.
3. SQLite transaction and migration strategy.
4. Persian tokenization/normalization quality.
5. Stable document/revision identity under rename and move. *Decided: DEC-001, DEC-002; implementation in Milestone 0, step B.*
6. Evidence-span mapping through normalization and chunking. *Decided: exact fragments plus display hull (DEC-003); implemented in `nie-domain`.*
7. Whether vector search is justified by real queries, not fashion.
8. Graph layout performance on realistic corpus sizes.
