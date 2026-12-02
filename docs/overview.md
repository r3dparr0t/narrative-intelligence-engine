# Narrative Intelligence Engine
### A local-first engine for discovering structure across a body of text

> **Project status:** Architecture, with Milestone 0 (source integrity) in progress  
> **Primary language:** Rust  
> **Initial corpus:** Obsidian vaults and plain Markdown/text  
> **Operating principle:** Every meaningful claim must be traceable to evidence.

> Where this document and `SOURCE_CONTRACT.md` disagree about source fidelity, offsets, document identity, or evidence, the contract wins.

---

## 1. What this project is

Narrative Intelligence Engine (NIE) is an independent, local-first system for analysing relationships and patterns across one or many texts. It is designed to work especially well with long-running fictional worlds, linked short stories, research notes, and large personal knowledge bases.

NIE is not merely a backlink visualiser, tag browser, or semantic search box. Its purpose is to discover and help inspect the *latent structure* of a corpus:

- entities, aliases, names, identities, and identity uncertainty;
- explicit and inferred relationships between entities, events, places, documents, and concepts;
- causal chains, temporal order, parallel events, and narrative dependencies;
- recurring motifs, symbols, phrases, objects, and thematic patterns;
- character and concept evolution across documents and versions;
- contradictions, unreliable accounts, missing links, and unresolved questions;
- structures that the user did not explicitly annotate but that may be worth investigating.

The system must distinguish what a text **says**, what the engine **infers**, what a statistical method **suggests**, and what a human reviewer **confirms**.

## 2. Product principles

1. **Evidence before assertion.** A relation without source evidence is not a trusted result.
2. **Inference is not fact.** Every result carries provenance, confidence, and review state.
3. **Preserve the source.** The original vault is read-only by default. Analysis data lives separately.
4. **Local-first.** The corpus, indexes, and analysis database remain on the user's machine unless the user explicitly configures an external service.
5. **Model independence.** LLMs can assist extraction and interpretation, but the core system must remain useful without one.
6. **Incremental by design.** Reanalyse changed documents, not the entire vault, whenever dependencies allow.
7. **Inspectable discovery.** Autonomous findings must be explainable, reproducible, dismissible, and reviewable.
8. **Obsidian-aware, not Obsidian-dependent.** Obsidian syntax is a supported input format, not a required runtime.

## 3. Initial scope

### Inputs

- Obsidian vault folders;
- Markdown files (`.md`);
- plain text files (`.txt`) — *scope still open: plain text has no Markdown structure, so a paragraph-only parser must be specified before it is enabled (SOURCE_CONTRACT §13, item 15)*;
- frontmatter, tags, aliases, `[[wikilinks]]`, headings, block references, and user-authored metadata;
- optional user-defined rules and guided discovery questions.

### Outputs

- searchable corpus index;
- structured entities, mentions, relations, events, motifs, and evidence spans;
- candidate discoveries with confidence and provenance;
- graph views that represent typed, weighted, time-aware relationships;
- document and entity timelines;
- contradiction and unresolved-question worklists;
- machine-readable exports and a local API.

### Explicit non-goals for the first release

- editing or reorganising source notes automatically;
- replacing Obsidian;
- treating an LLM response as ground truth;
- building a general-purpose web crawler;
- requiring a cloud account or hosted database;
- promising perfect literary interpretation or fully automatic identity resolution.

## 4. Architecture at a glance

```text
Obsidian Vault / Markdown / Text
              |
       Vault Scanner
              |
     Parser + Normalizer
              |
       Document Store
          /       \
  Full-text Index  Structural Extraction
   (Tantivy)       (mentions, links, metadata)
          \       /
       Narrative Analysis
   entities / relations / events
   motifs / timelines / conflicts
              |
       Evidence & Provenance
              |
      SQLite Analysis Store
              |
       Discovery Engine
   guided + autonomous candidates
              |
       Graph / Timeline / UI
              |
        Local Axum API
```

**Core technology choices**

| Concern | Initial choice | Rationale |
|---|---|---|
| Language | Rust | Reliability, performance, deployable local binary |
| Full-text search | Tantivy | Embedded Lucene-like indexing without a separate search server |
| Structured persistence | SQLite | Portable, transactional, easy to back up |
| API | Axum | Async local HTTP API with a small operational footprint |
| Parsing | Rust Markdown/frontmatter libraries behind adapters | Keep parsing replaceable and testable |
| LLM integration | Provider adapter; Ollama first | Optional assistance without model lock-in |
| Graph computation | Domain-specific Rust graph layer | Typed relations, provenance, temporal edges |
| UI | Local web UI | Fast iteration; API remains independently usable |

Tantivy is not a drop-in replacement for the entire Elasticsearch platform. It is the more appropriate starting point for NIE's embedded full-text retrieval needs. Distributed clustering, server-side administration, and Elasticsearch's broader ecosystem are not initial requirements.

## 5. Repository shape

Start with a small number of crates and split only when boundaries become real. Milestone 0 has three library crates plus a CLI (SOURCE_CONTRACT §10):

```text
narrative-intelligence-engine/
├── Cargo.toml                 # workspace
├── README.md
├── crates/
│   ├── nie-domain/            # IDs, hashes, source and span types, offset maps, evidence, invariants  [exists]
│   ├── nie-ingest/            # vault scan, parsing, identity matching                                 [Milestone 0, step B]
│   ├── nie-storage/           # SQLite, migrations, blob store                                         [Milestone 0, step C]
│   └── nie-cli/               # composition root                                                       [Milestone 0, step C]
└── docs/
    ├── overview.md
    ├── ARCHITECTURE.md
    ├── DATA_MODEL.md
    ├── SEARCH_DESIGN.md
    ├── ROADMAP.md
    ├── SOURCE_CONTRACT.md
    ├── decisions/             # append-only decision log, one file per decision
    └── reviews/
```

Deferred until their milestone needs them: `nie-index` (Tantivy), `nie-analysis` (entities, relations, events, motifs), `nie-discovery` (guided/autonomous candidate generation), `nie-graph` (graph queries and projections), `nie-api` (Axum endpoints), plus `ui/`, `migrations/`, `config/`, and file-based `fixtures/`.

Do not create all crates as empty shells on day one. The first vertical slice should prove scanning, parsing, indexing, evidence storage, and a query end to end.

## 6. The most important domain distinction

NIE must store at least four different kinds of knowledge:

- **Source assertion:** a statement or link explicitly present in a document.
- **Extracted observation:** a mention, date, place, speaker cue, or structural feature detected by deterministic parsing.
- **Inference candidate:** a possible relation, identity, cause, motif, or pattern proposed by rules, statistics, or a model.
- **Human judgement:** accepted, rejected, corrected, or annotated by the user.

These must never collapse into one undifferentiated graph edge. (SOURCE_CONTRACT §12 fixes the boundaries between them.)

## 7. First milestone

The first milestone is not “AI understands the whole vault.” It is:

1. scan one vault without modifying it;
2. parse Markdown and Obsidian structure while preserving source offsets;
3. index text in Tantivy;
4. store documents, revisions, mentions, and evidence in SQLite;
5. expose search and document/evidence APIs;
6. show a minimal UI that opens a result at its source passage.

Only after this foundation is reliable should NIE begin proposing complex narrative relations.

**Milestone 0 (Source Integrity)** is the reliable prefix of this list: items 1 and 2, plus the storage and evidence foundation of item 4, driven from a CLI. Tantivy, the API, and the UI follow it. Milestone 0 is defined by SOURCE_CONTRACT.md and proceeds in steps: A (`nie-domain`, done), B (`nie-ingest`), C (`nie-storage` and `nie-cli`).

## 8. Success criteria

A useful first release should let a user answer questions such as:

- Where does this character, alias, object, or phrase appear?
- Which documents explicitly connect these two entities?
- Which possible connections are inferred rather than stated?
- What evidence supports this candidate?
- How does a character or concept change across the corpus?
- Which apparent contradictions may be explained by unreliable narration, different time periods, or aliasing?
- What new pattern has the engine found, and why should I inspect it?

A result is successful when it helps the user see something meaningful *and* lets the user verify why the system proposed it.
