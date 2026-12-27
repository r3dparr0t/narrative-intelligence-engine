# Data Model
## Entities, relations, evidence, and narrative uncertainty

**Status:** Proposed logical schema, reconciled with SOURCE_CONTRACT v0.3  
**Persistence:** SQLite  
**Rule:** The graph is derived; evidence-backed records are authoritative.

> Where this document and `SOURCE_CONTRACT.md` disagree about source fidelity, offsets, document identity, or evidence, the contract wins. Physical tables arrive milestone by milestone (contract §13, item 12); sections marked *(contract)* are already fixed there.

---

## 1. Modelling principles

The data model must preserve distinctions that ordinary note graphs tend to erase:

- a **document** is not the same thing as a document revision;
- a **mention** is not the same thing as an entity;
- an **alias hypothesis** is not an accepted identity;
- a **relation candidate** is not an established relation;
- a **narrator's claim** is not necessarily a fact about the story world;
- two events appearing near each other does not establish causality;
- absence of a mention is not proof of absence.

Every claim should answer:
1. What is being claimed?
2. Who or what proposed it?
3. Which exact source spans support or challenge it?
4. Which document revisions were used?
5. How confident is the system, and on what basis?
6. Has a human reviewed it?

Two further rules come from the source contract:

- **A span without a coordinate space is meaningless.** Every persisted offset is a byte offset into the **raw file bytes** of a stated revision. Offsets in decoded text, normalized text, or a UI (for example UTF-16) are derived on demand and never stored.
- **Conversions between knowledge kinds create new records.** A mention is never promoted to a claim in place, and a judgement supersedes a candidate by reference without overwriting it.

## 2. Core records

### 2.1 Document

Represents a logical source file across its life.

Suggested fields:
- `document_id` — stable NIE UUID;
- `source_root_id` — the configured root the document lives under;
- `source_uri` — connector-specific source identifier;
- `current_path` — relative to the root, UTF-8, `/`-separated, not Unicode-normalized, so moving the vault folder on disk changes no identity;
- `format`;
- `created_at`, `updated_at`;
- `active_revision_id`;
- `state` — `live` or `tombstoned`; a tombstone is terminal for automatic processing (DEC-001);
- `tombstoned_at`;
- `metadata_json`.

Path is mutable and must not be the sole identity key. A path that returns after an observed absence never revives a tombstoned document; see 2.2b.

### 2.2 DocumentRevision

Immutable snapshot of a document's content at an observed point in time.

Fields:
- `revision_id`;
- `document_id`;
- `content_hash` — over the **raw bytes**; `content_hash_algo` is stored beside it (`blake3-256`);
- `byte_length` (raw length);
- `raw_blob_ref` — the exact bytes in NIE's own content-addressed blob store, so reconstruction survives deletion of the source file *(contract R3)*; null only for `too_large` revisions;
- `encoding` (`utf-8` in Milestone 0);
- `bom_len` (0 or 3);
- `decode_status` (`decoded`, `undecodable`, `binary_suspect`, `too_large`) — an undecodable or binary-suspect file still gets a revision and a blob, but no blocks; a `too_large` revision has a streamed hash and length but no blob and no blocks *(contract D7)*;
- `source_modified_at`;
- `ingested_at`;
- `parser_version`;
- `normalizer_version`.

A revision is immutable. Reprocessing under a new parser/configuration should be represented by a processing run, not by rewriting the source revision. A document has at most one revision per `content_hash`: content that returns to bytes seen before re-activates the existing revision instead of creating a duplicate *(contract I4)*. The size cap is 16 MiB in Milestone 0 (DEC-005).

### 2.2a RevisionObservation

One row per scan that saw a file *(contract I5)*. History lives here, not in duplicated revisions.

Fields:
- `observation_id`;
- `run_id` (the `ingest` AnalysisRun, §8);
- `document_id`, `revision_id`;
- `observed_path`;
- `source_modified_at`;
- `observed_at`.

### 2.2b ContinuityHypothesis and DocumentContinuity

A `ContinuityHypothesis` is a candidate link between an earlier and a later document (DEC-001):
- `hypothesis_id`;
- `from_document_id`, `to_document_id`;
- `kind` (`rename`, `revival`, `path_reuse`, `move_and_edit`);
- `basis` (a set of `path_match`, `hash_match_revision(revision_id)`, `partial_content_similarity`);
- `rank` (`low`, `medium`, `high`);
- `review_state` (`unreviewed`, `accepted`, `rejected`, `needs_more_evidence`);
- `provenance` (run and the rule that proposed it).

A `DocumentContinuity` is the human judgement that accepts one. It links the two `DocumentId`s and never merges them. A rejection is stored as well and keeps the same hypothesis from resurfacing. Milestone 0 never produces `move_and_edit`, because no similarity measure is configured (DEC-002). Implemented (DEC-019, proposed) as schema v3: judgements live in `continuity_judgement` (decision, who, why, superseded judgement, when), the hypothesis row's `review_state` is the current decision, and the resurface key is the ordered document pair plus kind.

### 2.3 ParsedBlock

A loss-aware structural unit. Blocks form a tree whose top level covers every byte of the file; content that cannot be parsed is an explicit `unparsed` block with a diagnostic *(contract B2–B4)*.

Fields:
- `block_id`;
- `revision_id`;
- `parent_block_id`;
- `block_type` (preamble, frontmatter, heading, paragraph, list item, quote, code, thematic break, blank, unparsed; inline children: wikilink, embed, tag, block reference; table cell is reserved for later);
- `ordinal`;
- `heading_level`;
- `raw_text` (optional cache; must equal the decoded text of the span);
- `raw_start`, `raw_end` — half-open byte span in the raw file bytes;
- `metadata_json`.

In the physical schema (DEC-010) blocks belong to a **parse** of a revision (revision plus parser version), not to the revision directly, so reprocessing under a new parser adds a parse and never rewrites the old one (contract I3). Offsets are raw file bytes (contract §2). The decoded text (raw minus BOM, no normalization, no line-ending conversion) and any normalized view are derived, and a derived view carries an offset map back to decoded text. Keep tests for Persian combining characters, ZWNJ, emoji, and mixed scripts. Obsidian syntax inside `code` and `unparsed` blocks is never interpreted.

### 2.4 Entity

A canonical analytical concept, not necessarily a person.

Fields:
- `entity_id`;
- `entity_type` (character, person, place, organization, object, event, concept, motif, document-world, unknown);
- `canonical_label`;
- `description`;
- `created_by` (system/user/import);
- `review_state`;
- `created_at`, `updated_at`.

Entity identity can remain unresolved. Do not force every mention into a canonical entity.
Implemented (DEC-023, proposed) as schema v5: `entity` rows are created only by a
recorded human judgement accepting an `entity_candidate`; kinds are the registered
set above, and the author may choose the kind at accept time.

### 2.5 Mention

A source-grounded occurrence of a possible entity.

Fields:
- `mention_id`;
- `revision_id`;
- `block_id`;
- `surface_form`;
- `normalized_form`;
- `raw_start`, `raw_end`;
- `mention_type`;
- `extractor_id`;
- `confidence`.

A mention may link to zero, one, or several entity candidates. A mention is never turned into a claim or entity by mutation; a claim is a separate record whose evidence includes the mention's span *(contract K2)*.
Implemented (DEC-023, proposed): `entity_mention` rows carry document, revision,
block, raw offsets, surface form and the exact evidence fragment; mentions
accumulate on pending and accepted candidates, never on a rejected one.

### 2.6 EntityLabel / AliasCandidate

Store labels separately from the entity record.

Fields:
- `label_id`;
- `entity_id` (nullable while unresolved);
- `surface_form`;
- `normalized_form`;
- `language`;
- `label_kind` (canonical, alias, transliteration, title, former_name, nickname, spelling_variant);
- `valid_from`, `valid_to`;
- `provenance_id`;
- `review_state`.

A possible alias between two entities should be a candidate relation, not a destructive merge. Support identity hypotheses that can later be accepted, rejected, or scoped to a particular narrative period or point of view.

## 3. Relations

### 3.1 RelationCandidate

A typed assertion between subjects and objects.

Fields:
- `relation_id`;
- `subject_id`;
- `predicate`;
- `object_id` (nullable for qualified or unresolved targets);
- `polarity` (positive, negative, uncertain);
- `modality` (asserted, possible, desired, feared, denied, hypothetical);
- `valid_time_start`, `valid_time_end`;
- `narrative_time_start`, `narrative_time_end`;
- `source_perspective` (narrator/speaker/entity/unknown);
- `provenance_id`;
- `confidence`;
- `review_state`;
- `supersedes_relation_id`.

Examples:
- `KNOWS`;
- `RELATED_TO`;
- `WORKS_FOR`;
- `LOCATED_AT`;
- `PARTICIPATED_IN`;
- `OWNS`;
- `SEEKS`;
- `OPPOSES`;
- `CAUSES_CANDIDATE`;
- `IDENTITY_CANDIDATE`;
- `CONTRADICTS`.

Use a controlled predicate registry. User-defined predicates should include a description and directionality semantics.
Implemented (DEC-023, proposed) in part: `relation_candidate`/`relation` rows with
exact evidence and judgement history; the predicate is for now the model's
free-text label, editable by the author at accept time, not yet a controlled
registry. Polarity, modality, time and perspective are not stored yet.

### 3.2 Evidence

Evidence is a first-class record and can support or challenge a claim. It is an ordered set of **exact raw fragments** of one immutable revision, plus a display-only hull *(contract E1, M6; DEC-003)*.

Fields:
- `evidence_id`;
- `revision_id`;
- `block_id` (optional and informational: the hull may span several blocks);
- `evidence_role` (support, counterevidence, context, source_link);
- `fidelity` (`exact` or `collapsed`: the weakest segment touched when the evidence came from a derived view; synthetic text can never be evidence);
- `view_id` (nullable: the derived view the evidence came from);
- `hull_start`, `hull_end` (display and context only; never evidence by itself);
- `created_at`.

Fragments: `evidence_fragment(evidence_id, ordinal, raw_start, raw_end, quoted_text)`. Fragments are non-empty, sorted, disjoint, and not touching (touching ranges are merged). `quoted_text` is an optional cached excerpt per fragment and must equal the decoded text of that fragment *(contract E2)*.

A relation can have multiple supporting and counter-evidence records. Evidence must point to a specific immutable revision.

### 3.3 Provenance

Describes how a claim entered the system.

Recommended provenance kinds:
- `explicit` — directly represented by source structure or an unambiguous textual statement;
- `inferred` — produced by a rule or reasoning pipeline;
- `statistical` — suggested by frequency, clustering, co-occurrence, or distributional signal;
- `model_generated` — proposed by an LLM;
- `user_confirmed` — explicitly accepted or authored by the user;
- `imported` — supplied by an external structured source.

Fields:
- `provenance_id`;
- `kind`;
- `producer_id`;
- `producer_version`;
- `model_provider`, `model_name`, `model_version` (nullable);
- `configuration_hash`;
- `run_id`;
- `created_at`;
- `explanation`.

Do not conflate provenance kind with confidence. A low-confidence explicit extraction and a high-confidence model candidate are still different kinds of claims.

## 4. Review state

Suggested lifecycle:
- `unreviewed`;
- `accepted`;
- `rejected`;
- `needs_more_evidence`;
- `superseded`;
- `disputed`.

A user correction should preserve the earlier candidate and record the decision that superseded it. Avoid destructive updates that erase why the engine originally proposed a result. Continuity hypotheses (2.2b) use the subset `unreviewed`, `accepted`, `rejected`, `needs_more_evidence`.

## 5. Events and time

Narrative corpora often contain multiple timelines:
- publication/authoring time;
- document chronology;
- story-world time;
- narrated/revealed order;
- uncertain or disputed time.

Model time with explicit dimensions rather than one universal timestamp.

### Event

Fields:
- `event_id`;
- `event_type`;
- `label`;
- `description`;
- `time_expression`;
- `time_start`, `time_end`;
- `time_precision` (exact, day, month, year, relative, approximate, unknown);
- `timeline_id`;
- `provenance_id`;
- `review_state`.

### EventParticipant

Join table linking entities to events with roles:
- actor;
- target;
- witness;
- narrator;
- location;
- object;
- beneficiary;
- unknown.

Causal links should be separate hypotheses with evidence. Temporal precedence alone must not create causality.

## 6. Motifs and patterns

A motif may be lexical, visual, symbolic, situational, or structural.

Suggested records:
- `motif`;
- `motif_occurrence`;
- `pattern_candidate`;
- `pattern_member`;
- `pattern_evidence`.

A pattern candidate should state its detection basis: repeated phrase, semantic cluster, parallel scene structure, recurring object, role inversion, mirrored event, or another explicit pattern type.
Implemented (DEC-024, proposed) as schema v6: `motif`, `motif_candidate` (with its merged detection basis: recurrence counts and score, model name, frontmatter flag), `motif_occurrence` (exact fragments with provenance, stored ones capped, total recorded) and `motif_candidate_judgement`. Recurrence is distinctive normalized phrases (n = 2..4) in at least two documents and not most of the vault; frontmatter motif keys and validated model proposals merge on the normalized label; only a recorded human judgement accepts, and a rejected label does not resurface. Semantic clusters and structural patterns are not implemented.

## 7. Contradictions and unreliable narration

Contradiction detection must not assume one of two claims is false. Store both claims and a conflict candidate.

Fields:
- `conflict_id`;
- `claim_a_id`;
- `claim_b_id`;
- `conflict_type` (direct, temporal, perspective, identity, numeric, location, semantic);
- `explanation`;
- `resolution_state`;
- `provenance_id`.

Possible explanations include:
- different narrators;
- unreliable narrator;
- alias or identity shift;
- retcon/version change;
- different story-world timelines;
- deliberate ambiguity;
- actual continuity error;
- extraction error.

The system should surface alternatives rather than auto-resolve literary ambiguity.

## 8. Discovery runs

Every analysis execution should be reproducible.

### AnalysisRun

Fields:
- `run_id`;
- `run_type` (ingest, extraction, guided_discovery, autonomous_discovery, reindex);
- `scope`;
- `pipeline_version`;
- `configuration_hash`;
- `started_at`, `completed_at`;
- `status`;
- `diagnostics_json`.

### DiscoveryCandidate

Fields:
- `candidate_id`;
- `run_id`;
- `candidate_type`;
- `title`;
- `summary`;
- `rationale`;
- `confidence`;
- `review_state`;
- `created_at`.

Join candidates to the relevant entities, documents, relations, and evidence. A discovery card without inspectable evidence is not a valid result.

## 9. SQLite implementation notes

- Use foreign keys and enable `PRAGMA foreign_keys = ON`.
- Use migrations from the first schema version.
- Prefer explicit relational tables for core concepts; reserve JSON for flexible metadata and extractor payloads.
- Index common lookup paths: document/revision, entity labels, mention normalized form, relation subject/object/predicate, evidence revision/block, review state.
- Use transactions to persist a candidate and its provenance/evidence atomically; persist a revision and its complete block set in one transaction *(contract P3)*.
- Use immutable revision and evidence references.
- Store timestamps in UTC; preserve source-local date/time expressions separately.
- Use UUIDs or another stable ID strategy consistently.
- Do not store the only copy of a source excerpt in a mutable cache without a revision reference.
- Store offsets as `INTEGER` raw byte offsets only; never UTF-16 or other UI positions.
- Keep the raw bytes of every revision in a content-addressed blob store keyed by `content_hash`; the database holds the reference.
- Add a unique constraint on `(document_id, content_hash)` for revisions.
- Keep the database outside every configured vault root *(contract R2)*.
- Implemented (DEC-025, proposed) as schema v7: `embedding_chunk`, the derived vector index for semantic retrieval — exact fragment, document/revision/block provenance, raw and decoded ranges, chunk-text hash, embedding model, dimension, and the vector as little-endian f32. Rows are never deleted; a changed revision, tombstoned document or different model makes a row stale and the query ignores it. The database stays coherent without this table.

## 10. Graph projection

Graph nodes and edges are read models built from accepted facts and selected candidate states.

A graph edge should expose:
- predicate;
- provenance kind;
- confidence;
- review state;
- temporal scope;
- evidence count;
- source documents;
- whether it is contested.

The graph UI must allow hiding inferred edges, showing only explicit links, or isolating user-confirmed relations. Graph layout must never imply certainty that the underlying data does not possess.

## 11. Story

Story is a first-class identity with stable `StoryId`, multi-role memberships,
and human-judgement-only merge and split. See DEC-006 for the full model.
Implemented (DEC-018, proposed) as schema v2: `story`, `story_membership`
(exactly one of `document_id`/`block_id`, registered role), `story_link`
(merge/split) and `story_judgement` — every story write carries its judgement
row, and rows are superseded, never deleted.
