# docs

Canonical design documents live here, in git. The Dropbox folder `Narrative-Intelligence-Engine` is a snapshot of this directory.

| File | Purpose |
|---|---|
| `overview.md` | Project overview (the original README) |
| `ARCHITECTURE.md` | Components, data flow, crate boundaries |
| `DATA_MODEL.md` | Logical schema and provenance model |
| `SOURCE_CONTRACT.md` | Source integrity, offsets, identity, evidence; test register |
| `PRODUCT_REQUIREMENTS.md` | How the finished program is used: browser-first, vault path and Ollama in the browser |
| `decisions/` | Append-only decision log, one file per decision |
| `decisions/DEC-006.md` | Story identity, membership, merge, split |
| `decisions/DEC-007.md` | Proposed: block-level story membership and revisions |
| `decisions/DEC-008.md` | Unobserved is not absent (accepted) |
| `decisions/DEC-009.md` | Milestone 0 parser grammar choices and known limits (accepted) |
| `decisions/DEC-010.md` | Proposed: Milestone 0 storage design |
| `decisions/DEC-011.md` | Proposed: the composition root `nie-app` |
| `decisions/DEC-012.md` | Proposed: Ollama discovery and the settings model |
| `decisions/DEC-013.md` | Proposed: jobs (start, pause, resume, stop) and locking |
| `decisions/DEC-014.md` | Proposed: the local web server, its guards and the nie program |
| `decisions/DEC-015.md` | Proposed: the bilingual browser page |
| `decisions/DEC-016.md` | Normalization in `nie-normalize`; the search-key policy, version 1 (accepted) |
| `decisions/DEC-017.md` | Proposed: lexical search in `nie-search`; in-memory inverted index, Tantivy deferred |
| `decisions/DEC-018.md` | Proposed: Story tables — schema v2, the judgement gate, supersede-never-delete |
| `decisions/DEC-019.md` | Proposed: human judgement on continuity hypotheses — schema v3, superseding decisions, the resurface key |
| `decisions/DEC-020.md` | Proposed: deterministic candidate generation in `nie-analysis`; `move_and_edit` from token similarity |
| `decisions/DEC-021.md` | Proposed: story-aware search filtering — current members only, merge partners included, filter before the cap, hits annotated |
| `decisions/DEC-022.md` | Proposed: story-membership candidates — deterministic signals, schema v4, pair resurface key, acceptance through the judgement gate |
| `decisions/DEC-023.md` | Entity and relation candidates — deterministic signals and validated model proposals, schema v5, exact evidence, judgement-only acceptance (accepted; rejection kind-scoped) |
| `decisions/DEC-024.md` | Proposed: motif candidates — phrase recurrence across documents, frontmatter and model proposals, schema v6, exact occurrences, judgement-only acceptance |
| `decisions/DEC-025.md` | Proposed: semantic retrieval — separate embedding model, schema v7 chunk vectors, cosine search and hybrid reciprocal-rank fusion |
| `decisions/DEC-026.md` | Proposed: scan preview — the ingest plan classified per path (new/changed/moved/unchanged/absent/unreadable), writing nothing |
| `decisions/DEC-027.md` | Proposed: entity and motif search filters — accepted-only, active-revision evidence, AND with story/role, before the cap in every mode, hits annotated |
| `decisions/DEC-028.md` | Proposed: story merge/split page UI — expandable detail, member add/remove/role, merge/unmerge/split with confirmations, decision history, schema v8 judgement kinds |
| `decisions/DEC-029.md` | Proposed: entity and motif merge/split — merge links read through transitively by search, split moves selected evidence by recorded assignment, split labels join the resurface rules, schema v9 |
| `decisions/DEC-030.md` | Proposed: block-membership picker — whole note or one top-level block with kind, heading context and exact preview; duplicate member refused |
| `decisions/DEC-031.md` | Source, relation-type, date and review-state search filters — top-level folder, accepted predicate, file modified time, judgement still owed (accepted) |
| `decisions/DEC-032.md` | Proposed: relation merge and split — record-level merge read through transitively by the relation-type filter, split moves selected evidence by recorded assignment, split triples join the resurface rules, schema v10 |
| `reviews/` | Implementation reviews and their resolutions |
| `SEARCH_DESIGN.md`, `ROADMAP.md` | Not yet in git. Copy them unchanged from the Dropbox folder |

Decision log rule: one file per decision, append-only. A new decision supersedes an old one by reference, never by editing it.
