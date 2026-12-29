//! Entity, relation and motif candidate extraction (DEC-023, DEC-024).
//!
//! Deterministic signals first, model second, candidates only:
//!
//! * wikilink/embed targets and frontmatter values under entity keys
//!   propose entity candidates with the exact source fragment as
//!   evidence;
//! * the configured Ollama model, only when the author explicitly runs
//!   extraction, proposes entities and relations as strict JSON. Model
//!   output is untrusted: a proposal whose evidence quote is not an
//!   exact substring of a source block, or whose name does not appear
//!   exactly in its evidence, is discarded and counted, never stored.
//!   A relation's evidence must contain both names exactly.
//!   Co-occurrence alone proposes no relation;
//! * motif candidates (DEC-024): distinctive phrases recurring across
//!   documents (nie-analysis), frontmatter motif keys, and model motif
//!   proposals whose evidence quote is exact. A model entity of kind
//!   `motif` is routed to the motif queue, not queued twice.
//!
//! Nothing is accepted here. Acceptance is a recorded human judgement
//! (DEC-019 pattern); a rejected name or relation does not resurface.
//! Extraction is bounded and author-triggered, never silent on ingest:
//! at most [`MAX_EXTRACTION_DOCUMENTS`] live documents of the active
//! vault, [`MAX_CHUNKS_PER_DOCUMENT`] chunks of about [`CHUNK_CHARS`]
//! characters each, and [`MAX_PROPOSALS_PER_CHUNK`] proposals of each
//! kind per chunk are considered.

use std::time::Duration;

use nie_analysis::{
    motif_label_key, name_key, propose_motif_candidates, MotifBlock, MotifDocument,
};
use nie_domain::{
    BlockId, BlockKind, CandidateDecision, DecodedSource, DocumentId, DocumentLifecycle, Entity,
    EntityCandidateId, EntityId, EntityJudgement, EntityJudgementKind, EntityKind, EntityLink,
    EntityLinkId, EntityLinkKind, MentionId, ProposalSource, Relation, RelationCandidateId,
    RelationEvidenceId, RelationId, RelationJudgement, RelationJudgementKind, RelationLink,
    RelationLinkId, RelationLinkKind, ReviewState, RevisionId, SourceRootId,
};
use nie_ollama::{generate, OllamaError, Timeouts};
use nie_storage::{
    EntityCandidateRecord, EntityRecord, MentionRecord, MotifBasis, NewEntityCandidate, NewMention,
    NewMotifCandidate, NewRelationCandidate, ProposalCounts, RecurrenceBasis,
    RelationCandidateRecord, RelationRecord, StoredBlock, StoredDocument,
};
use serde_json::Value;

use crate::app::{App, AppError};
use crate::story::HumanJudgement;

/// Live documents one extraction run considers at most.
pub const MAX_EXTRACTION_DOCUMENTS: usize = 200;
/// Model chunks per document at most.
pub const MAX_CHUNKS_PER_DOCUMENT: usize = 20;
/// Approximate characters per model chunk (whole blocks only).
pub const CHUNK_CHARS: usize = 4000;
/// Entity (and relation) proposals considered per chunk at most.
pub const MAX_PROPOSALS_PER_CHUNK: usize = 50;
/// Longest name or predicate considered.
pub const MAX_NAME_CHARS: usize = 80;
/// Longest evidence quote considered.
pub const MAX_EVIDENCE_CHARS: usize = 500;

/// Why the model part of an extraction did not run or stopped. The
/// deterministic part still ran; its candidates are stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractionModelError {
    /// Stable code for the page to localize (`no_model`,
    /// `model_unreachable`, `model_http`, `model_malformed`).
    pub code: &'static str,
    /// Detail for the author.
    pub message: String,
}

/// One entity merge or split link with the other entity named
/// (DEC-029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityLinkDetail {
    /// The link itself, superseded or not.
    pub link: EntityLink,
    /// The entity at the other end.
    pub other_entity_id: EntityId,
    /// Its current label.
    pub other_label: String,
    /// Its registered kind (merge does not require kinds to match).
    pub other_kind: EntityKind,
}

/// Everything the page shows for one accepted entity (DEC-029): the
/// mentions it currently owns, its merge/split links, and the
/// merge/unmerge/split judgements that touched those links, oldest
/// first. (Candidate acceptance is the candidate judgement's record,
/// shown with the candidate.)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityDetail {
    /// The entity itself.
    pub entity: Entity,
    /// Mentions it currently owns.
    pub mention_count: usize,
    /// Those mentions with exact evidence, oldest first.
    pub mentions: Vec<MentionRecord>,
    /// All links touching the entity, current and superseded.
    pub links: Vec<EntityLinkDetail>,
    /// The judgements behind those links and their unmerges.
    pub judgements: Vec<EntityJudgement>,
}

/// One relation merge or split link with the other relation named
/// (DEC-032).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationLinkDetail {
    /// The link itself, superseded or not.
    pub link: RelationLink,
    /// The relation at the other end.
    pub other_relation_id: RelationId,
    /// Its subject name.
    pub other_subject: String,
    /// Its accepted predicate.
    pub other_predicate: String,
    /// Its object name.
    pub other_object: String,
}

/// Everything the page shows for one accepted relation (DEC-032):
/// the evidence it currently owns, its merge/split links, the
/// merge/unmerge/split judgements that touched those links, and —
/// when the subject or object name is an accepted entity merged
/// with others (DEC-029) — those partners' labels, so the author
/// sees the name is one of a merged group. The triple itself is
/// never rewritten to a partner's name: annotation and detail name
/// the relation as accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationDetail {
    /// The relation itself.
    pub relation: Relation,
    /// Evidence fragments it currently owns.
    pub evidence_count: usize,
    /// Those fragments with exact evidence, oldest first.
    pub evidence: Vec<MentionRecord>,
    /// All links touching the relation, current and superseded.
    pub links: Vec<RelationLinkDetail>,
    /// The judgements behind those links and their unmerges.
    pub judgements: Vec<RelationJudgement>,
    /// Labels of entities merged with the subject's entity, when
    /// the subject name is an accepted entity in a merge group.
    pub subject_merged_with: Vec<String>,
    /// The same for the object name.
    pub object_merged_with: Vec<String>,
}

/// What one extraction run did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtractionReport {
    /// Live documents considered.
    pub documents_scanned: usize,
    /// Live documents beyond the bound, not considered.
    pub truncated_documents: usize,
    /// Deterministic proposals collected (wikilink/frontmatter).
    pub deterministic_proposals: usize,
    /// Valid model proposals (entities plus relations).
    pub model_proposals: usize,
    /// Model chunks sent.
    pub model_chunks: usize,
    /// Model proposals discarded by evidence/shape validation.
    pub discarded: usize,
    /// Model chunks whose answer was not the required JSON shape.
    pub malformed_chunks: usize,
    /// Entity candidates newly created.
    pub entity_candidates_new: usize,
    /// Relation candidates newly created.
    pub relation_candidates_new: usize,
    /// Motif candidates newly created.
    pub motif_candidates_new: usize,
    /// Motif occurrences newly stored.
    pub motif_occurrences_added: usize,
    /// Recurrence motif candidates beyond the per-run cap, not proposed.
    pub motif_candidates_truncated: usize,
    /// Evidence mentions newly added.
    pub mentions_added: usize,
    /// Proposals suppressed by an earlier judgement.
    pub suppressed: usize,
    /// The model used, when one was.
    pub model: Option<String>,
    /// Why the model part did not run or stopped, when it did not finish.
    pub model_error: Option<ExtractionModelError>,
}

/// One text block as model extraction sees it: exact source text and the
/// raw offset it starts at, so an evidence quote found inside it names
/// exact raw bytes.
struct ModelBlock {
    text: String,
    raw_start: u64,
    block_id: Option<BlockId>,
}

/// One live document prepared for extraction.
struct DocData {
    document_id: DocumentId,
    revision_id: RevisionId,
    deterministic: Vec<NewEntityCandidate>,
    motif_frontmatter: Vec<NewMotifCandidate>,
    model_blocks: Vec<ModelBlock>,
}

/// The kind a frontmatter key implies, when it names entities at all.
/// Other keys (title, date, tags, status, ...) propose nothing: their
/// values are metadata about the note, not names of things in it.
fn frontmatter_kind(key: &str) -> Option<EntityKind> {
    Some(match key.trim().to_lowercase().as_str() {
        "character" | "characters" | "شخصیت" | "شخصیت‌ها" => EntityKind::Character,
        "person" | "people" | "author" | "شخص" | "نویسنده" => EntityKind::Person,
        "place" | "places" | "location" | "مکان" | "جا" => EntityKind::Place,
        "organization" | "organisation" | "سازمان" => EntityKind::Organization,
        "object" | "objects" | "شیء" | "چیز" => EntityKind::Object,
        "event" | "events" | "رویداد" => EntityKind::Event,
        "concept" | "concepts" | "مفهوم" => EntityKind::Concept,
        "entity" | "entities" | "موجودیت" => EntityKind::Unknown,
        _ => return None,
    })
}

/// A wikilink-ish reference reduced to the name it names: brackets,
/// alias, heading, block reference, path prefix and `.md` stripped.
fn reference_name(text: &str) -> String {
    let text = text.trim();
    let text = text
        .strip_prefix("[[")
        .and_then(|rest| rest.strip_suffix("]]"))
        .unwrap_or(text);
    let text = text.split('|').next().unwrap_or(text);
    let text = text.split('#').next().unwrap_or(text);
    let text = text.split('^').next().unwrap_or(text);
    let text = text.rsplit('/').next().unwrap_or(text);
    text.strip_suffix(".md").unwrap_or(text).trim().to_string()
}

/// Whether a proposed name is worth queueing: readable, bounded, and not
/// a date, a bare number, or a URL (daily-note links and the like).
fn usable_name(name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_CHARS {
        return false;
    }
    if name.contains("://") || name.contains('\n') {
        return false;
    }
    if !name.chars().any(|c| c.is_alphabetic()) {
        return false;
    }
    // A date-shaped name (2026-12-27) is a daily note, not an entity.
    let digits = name.chars().filter(|c| c.is_ascii_digit()).count();
    !(digits >= 6
        && name
            .chars()
            .all(|c| c.is_ascii_digit() || c == '-' || c == '/'))
}

/// The stored block with exactly this span, when the stored parse has it.
fn stored_block_id(blocks: &[StoredBlock], raw_start: u64, raw_end: u64) -> Option<BlockId> {
    blocks
        .iter()
        .find(|block| block.raw_start == raw_start as i64 && block.raw_end == raw_end as i64)
        .map(|block| block.block_id)
}

/// Prepare one live document: deterministic proposals from its stored
/// parse, and its text blocks for the model. A missing parse means no
/// deterministic signals and no model blocks, never a failed run.
fn prepare_document(app: &App, document: &StoredDocument) -> Option<DocData> {
    let raw = app.store().raw_bytes(document.active_revision).ok()?;
    let source = DecodedSource::decode(raw).ok()?;
    let stored_blocks = app
        .store()
        .blocks_of_document(document.document_id)
        .unwrap_or_default();
    let mut deterministic = Vec::new();
    let mut motif_frontmatter: Vec<NewMotifCandidate> = Vec::new();
    let mut model_blocks = Vec::new();
    let Ok(Some(parsed)) = app
        .store()
        .load_parse(document.active_revision, app.parser_version())
    else {
        return Some(DocData {
            document_id: document.document_id,
            revision_id: document.active_revision,
            deterministic,
            motif_frontmatter: Vec::new(),
            model_blocks,
        });
    };

    let mut propose = |name: String,
                       kind: EntityKind,
                       source_kind: ProposalSource,
                       raw_start: u64,
                       raw_end: u64,
                       evidence_text: String| {
        if !usable_name(&name) || !evidence_text.contains(&name) {
            return;
        }
        deterministic.push(NewEntityCandidate {
            normalized_name: name_key(&name),
            name: name.clone(),
            kind,
            source: source_kind,
            model_name: None,
            mention: NewMention {
                document_id: document.document_id,
                revision_id: document.active_revision,
                block_id: stored_block_id(&stored_blocks, raw_start, raw_end),
                raw_start,
                raw_end,
                surface_form: name,
                evidence_text,
                source: source_kind,
            },
        });
    };

    for block in parsed.tree().blocks() {
        match block.kind() {
            BlockKind::Frontmatter { fields } => {
                for field in fields {
                    if matches!(
                        field.key.trim().to_lowercase().as_str(),
                        "motif" | "motifs" | "موتیف" | "موتیف‌ها"
                    ) {
                        for value in &field.values {
                            let label = reference_name(&value.text);
                            if !usable_name(&label) || !value.text.contains(&label) {
                                continue;
                            }
                            motif_frontmatter.push(NewMotifCandidate {
                                normalized_label: motif_label_key(&label),
                                entity_name_key: name_key(&label),
                                label: label.clone(),
                                basis: MotifBasis {
                                    recurrence: None,
                                    model_name: None,
                                    frontmatter: true,
                                },
                                document_count: 1,
                                occurrence_total: 1,
                                occurrences: vec![NewMention {
                                    document_id: document.document_id,
                                    revision_id: document.active_revision,
                                    block_id: stored_block_id(
                                        &stored_blocks,
                                        value.span.start(),
                                        value.span.end(),
                                    ),
                                    raw_start: value.span.start(),
                                    raw_end: value.span.end(),
                                    surface_form: label,
                                    evidence_text: value.text.clone(),
                                    source: ProposalSource::Frontmatter,
                                }],
                            });
                        }
                        continue;
                    }
                    let Some(kind) = frontmatter_kind(&field.key) else {
                        continue;
                    };
                    for value in &field.values {
                        let name = reference_name(&value.text);
                        propose(
                            name,
                            kind,
                            ProposalSource::Frontmatter,
                            value.span.start(),
                            value.span.end(),
                            value.text.clone(),
                        );
                    }
                }
            }
            BlockKind::Paragraph
            | BlockKind::Heading { .. }
            | BlockKind::ListItem
            | BlockKind::Quote => {
                if let Ok(text) = source.text_of_raw(block.span()) {
                    if !text.trim().is_empty() {
                        model_blocks.push(ModelBlock {
                            text: text.to_string(),
                            raw_start: block.span().start(),
                            block_id: stored_block_id(
                                &stored_blocks,
                                block.span().start(),
                                block.span().end(),
                            ),
                        });
                    }
                }
            }
            _ => {}
        }
        // Wikilinks and embeds are inline children of text blocks. An
        // embed of a media file names a file, not an entity.
        for child in block.children() {
            let (target, is_embed) = match child.kind() {
                BlockKind::Wikilink(target) => (target, false),
                BlockKind::Embed(target) => (target, true),
                _ => continue,
            };
            if target.target.trim().is_empty() {
                continue;
            }
            if is_embed {
                let lower = target.target.to_lowercase();
                if [
                    ".png", ".jpg", ".jpeg", ".gif", ".webp", ".svg", ".mp3", ".mp4", ".pdf",
                ]
                .iter()
                .any(|extension| lower.ends_with(extension))
                {
                    continue;
                }
            }
            let name = reference_name(&target.target);
            if let Ok(evidence) = source.text_of_raw(child.span()) {
                propose(
                    name,
                    EntityKind::Unknown,
                    ProposalSource::Wikilink,
                    child.span().start(),
                    child.span().end(),
                    evidence.to_string(),
                );
            }
        }
    }
    Some(DocData {
        document_id: document.document_id,
        revision_id: document.active_revision,
        deterministic,
        motif_frontmatter,
        model_blocks,
    })
}

/// Whole blocks grouped into chunks of about [`CHUNK_CHARS`] characters.
/// The join is prompt-only; evidence is validated per block, so no
/// synthetic text can become evidence.
fn chunks(blocks: &[ModelBlock]) -> Vec<Vec<&ModelBlock>> {
    let mut out: Vec<Vec<&ModelBlock>> = Vec::new();
    let mut current: Vec<&ModelBlock> = Vec::new();
    let mut size = 0usize;
    for block in blocks {
        if !current.is_empty() && size + block.text.chars().count() > CHUNK_CHARS {
            out.push(std::mem::take(&mut current));
            size = 0;
            if out.len() >= MAX_CHUNKS_PER_DOCUMENT {
                return out;
            }
        }
        size += block.text.chars().count();
        current.push(block);
    }
    if !current.is_empty() && out.len() < MAX_CHUNKS_PER_DOCUMENT {
        out.push(current);
    }
    out
}

fn prompt(chunk_text: &str) -> String {
    format!(
        "Extract named entities and relations from the note text below. \
         The text may be Persian or English; Persian names have no capital letters, \
         so rely on meaning, not capitalization.\n\
         Answer with JSON only, exactly this shape:\n\
         {{\"entities\":[{{\"name\":\"...\",\"kind\":\"character|person|place|organization|object|event|concept|motif|document-world|unknown\",\"evidence\":\"...\"}}],\
         \"relations\":[{{\"subject\":\"...\",\"predicate\":\"...\",\"object\":\"...\",\"evidence\":\"...\"}}],\
         \"motifs\":[{{\"label\":\"...\",\"evidence\":\"...\"}}]}}\n\
         Rules: every evidence value must be copied exactly, character for character, \
         from the text below; an entity name must appear exactly inside its evidence; \
         a relation evidence must contain both the subject and the object exactly; \
         a motif is a recurring phrase, image or pattern, and its label is a short \
         name for it in the language of the text; \
         the predicate is a short phrase in the language of the text; \
         do not invent names that are not in the text; \
         if there is nothing to extract, answer {{\"entities\":[],\"relations\":[],\"motifs\":[]}}.\n\
         Text:\n{chunk_text}"
    )
}

/// Find an evidence quote inside one of the chunk's blocks, exactly.
/// Returns the mention to store, or `None` when the quote is not an
/// exact substring of any source block (synthetic evidence is refused).
fn evidence_mention(
    document: &DocData,
    chunk: &[&ModelBlock],
    evidence: &str,
    surface_form: &str,
) -> Option<NewMention> {
    if evidence.is_empty() || evidence.chars().count() > MAX_EVIDENCE_CHARS {
        return None;
    }
    for block in chunk {
        if let Some(index) = block.text.find(evidence) {
            let raw_start = block.raw_start + index as u64;
            return Some(NewMention {
                document_id: document.document_id,
                revision_id: document.revision_id,
                block_id: block.block_id,
                raw_start,
                raw_end: raw_start + evidence.len() as u64,
                surface_form: surface_form.to_string(),
                evidence_text: evidence.to_string(),
                source: ProposalSource::Model,
            });
        }
    }
    None
}

fn text_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str).map(str::trim)
}

impl App {
    /// Run entity/relation extraction over the live documents of one
    /// vault: deterministic proposals always, model proposals when
    /// `ollama` names an address and a chosen model. Explicit and
    /// author-triggered; ingest never calls this. A model failure is
    /// reported in the report and never discards the deterministic
    /// candidates, which are stored either way. Nothing is accepted.
    pub fn extract_entity_candidates(
        &mut self,
        vault: SourceRootId,
        ollama: Option<(&str, &str)>,
    ) -> Result<ExtractionReport, AppError> {
        if !self
            .store()
            .roots()?
            .iter()
            .any(|root| root.source_root_id == vault)
        {
            return Err(AppError::UnknownVault(vault));
        }
        let live: Vec<StoredDocument> = self
            .store()
            .documents(vault)?
            .into_iter()
            .filter(|document| document.lifecycle == DocumentLifecycle::Live)
            .collect();
        let mut report = ExtractionReport {
            truncated_documents: live.len().saturating_sub(MAX_EXTRACTION_DOCUMENTS),
            ..ExtractionReport::default()
        };
        let mut documents = Vec::new();
        for document in live.iter().take(MAX_EXTRACTION_DOCUMENTS) {
            if let Some(prepared) = prepare_document(self, document) {
                report.documents_scanned += 1;
                documents.push(prepared);
            }
        }

        // Specific-kind proposals are inserted before unknown-kind
        // ones, so a character/place candidate absorbs the unknown
        // wikilink or relation-name proposal for the same name instead
        // of queueing twice. Deterministic proposals are stored even
        // when the model part fails.
        let mut model_entities: Vec<NewEntityCandidate> = Vec::new();
        let mut model_relations: Vec<NewRelationCandidate> = Vec::new();
        let mut model_motifs: Vec<NewMotifCandidate> = Vec::new();
        match ollama {
            None => {
                report.model_error = Some(ExtractionModelError {
                    code: "no_model",
                    message: "no Ollama model is chosen; deterministic candidates only".to_string(),
                });
            }
            Some((address, model)) => {
                report.model = Some(model.to_string());
                let timeouts = Timeouts {
                    connect: Duration::from_secs(2),
                    read: Duration::from_secs(180),
                };
                'documents: for document in &documents {
                    for chunk in chunks(&document.model_blocks) {
                        let chunk_text = chunk
                            .iter()
                            .map(|block| block.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        report.model_chunks += 1;
                        let answer = match generate(address, model, &prompt(&chunk_text), &timeouts)
                        {
                            Ok(answer) => answer,
                            Err(error) => {
                                report.model_error = Some(match error {
                                    OllamaError::Http { status } => ExtractionModelError {
                                        code: "model_http",
                                        message: format!(
                                            "Ollama answered HTTP {status} for model {model} \
                                             (is it installed?)"
                                        ),
                                    },
                                    OllamaError::Malformed(reason) => ExtractionModelError {
                                        code: "model_malformed",
                                        message: format!(
                                            "Ollama's answer was not understood: {reason}"
                                        ),
                                    },
                                    other => ExtractionModelError {
                                        code: "model_unreachable",
                                        message: format!(
                                            "Ollama did not answer at {address}: {other}"
                                        ),
                                    },
                                });
                                break 'documents;
                            }
                        };
                        let Ok(value) = serde_json::from_str::<Value>(&answer) else {
                            report.malformed_chunks += 1;
                            continue;
                        };
                        let (Some(entities), Some(relations)) = (
                            value.get("entities").and_then(Value::as_array),
                            value.get("relations").and_then(Value::as_array),
                        ) else {
                            report.malformed_chunks += 1;
                            continue;
                        };
                        for item in entities.iter().take(MAX_PROPOSALS_PER_CHUNK) {
                            let (Some(name), Some(kind), Some(evidence)) = (
                                text_field(item, "name"),
                                text_field(item, "kind").and_then(EntityKind::parse),
                                text_field(item, "evidence"),
                            ) else {
                                report.discarded += 1;
                                continue;
                            };
                            if !usable_name(name) || !evidence.contains(name) {
                                report.discarded += 1;
                                continue;
                            }
                            let Some(mention) = evidence_mention(document, &chunk, evidence, name)
                            else {
                                report.discarded += 1;
                                continue;
                            };
                            report.model_proposals += 1;
                            if kind == EntityKind::Motif {
                                // A motif is its own record (DEC-024);
                                // queueing it as an entity too would
                                // make the author judge it twice.
                                model_motifs.push(NewMotifCandidate {
                                    label: name.to_string(),
                                    normalized_label: motif_label_key(name),
                                    entity_name_key: name_key(name),
                                    basis: MotifBasis {
                                        recurrence: None,
                                        model_name: Some(model.to_string()),
                                        frontmatter: false,
                                    },
                                    document_count: 1,
                                    occurrence_total: 1,
                                    occurrences: vec![mention],
                                });
                            } else {
                            model_entities.push(NewEntityCandidate {
                                name: name.to_string(),
                                normalized_name: name_key(name),
                                kind,
                                source: ProposalSource::Model,
                                model_name: Some(model.to_string()),
                                mention,
                            });
                        }
                        }
                        if entities.len() > MAX_PROPOSALS_PER_CHUNK {
                            report.discarded += entities.len() - MAX_PROPOSALS_PER_CHUNK;
                        }
                        for item in relations.iter().take(MAX_PROPOSALS_PER_CHUNK) {
                            let (Some(subject), Some(predicate), Some(object), Some(evidence)) = (
                                text_field(item, "subject"),
                                text_field(item, "predicate"),
                                text_field(item, "object"),
                                text_field(item, "evidence"),
                            ) else {
                                report.discarded += 1;
                                continue;
                            };
                            if !usable_name(subject)
                                || !usable_name(object)
                                || predicate.is_empty()
                                || predicate.chars().count() > MAX_NAME_CHARS
                                || name_key(subject) == name_key(object)
                                || !evidence.contains(subject)
                                || !evidence.contains(object)
                            {
                                report.discarded += 1;
                                continue;
                            }
                            let Some(mention) =
                                evidence_mention(document, &chunk, evidence, subject)
                            else {
                                report.discarded += 1;
                                continue;
                            };
                            report.model_proposals += 1;
                            // The relation's names are entity candidates too
                            // (kind unknown until judged), with the same
                            // exact evidence.
                            for name in [subject, object] {
                                let mut name_mention = mention.clone();
                                name_mention.surface_form = name.to_string();
                                model_entities.push(NewEntityCandidate {
                                    name: name.to_string(),
                                    normalized_name: name_key(name),
                                    kind: EntityKind::Unknown,
                                    source: ProposalSource::Model,
                                    model_name: Some(model.to_string()),
                                    mention: name_mention,
                                });
                            }
                            model_relations.push(NewRelationCandidate {
                                subject_name: subject.to_string(),
                                subject_normalized: name_key(subject),
                                predicate: predicate.to_string(),
                                predicate_normalized: name_key(predicate),
                                object_name: object.to_string(),
                                object_normalized: name_key(object),
                                source: ProposalSource::Model,
                                model_name: Some(model.to_string()),
                                evidence: mention,
                            });
                        }
                        if relations.len() > MAX_PROPOSALS_PER_CHUNK {
                            report.discarded += relations.len() - MAX_PROPOSALS_PER_CHUNK;
                        }
                        // Motifs are optional in the answer: a model
                        // answering the older shape proposes none.
                        let motifs = value
                            .get("motifs")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        for item in motifs.iter().take(MAX_PROPOSALS_PER_CHUNK) {
                            let (Some(label), Some(evidence)) =
                                (text_field(item, "label"), text_field(item, "evidence"))
                            else {
                                report.discarded += 1;
                                continue;
                            };
                            // The label names the pattern and need not
                            // appear in the quote; the quote itself
                            // must be exact source text.
                            if !usable_name(label) || motif_label_key(label).is_empty() {
                                report.discarded += 1;
                                continue;
                            }
                            let Some(mention) = evidence_mention(document, &chunk, evidence, label)
                            else {
                                report.discarded += 1;
                                continue;
                            };
                            report.model_proposals += 1;
                            model_motifs.push(NewMotifCandidate {
                                label: label.to_string(),
                                normalized_label: motif_label_key(label),
                                entity_name_key: name_key(label),
                                basis: MotifBasis {
                                    recurrence: None,
                                    model_name: Some(model.to_string()),
                                    frontmatter: false,
                                },
                                document_count: 1,
                                occurrence_total: 1,
                                occurrences: vec![mention],
                            });
                        }
                        if motifs.len() > MAX_PROPOSALS_PER_CHUNK {
                            report.discarded += motifs.len() - MAX_PROPOSALS_PER_CHUNK;
                        }
                    }
                }
            }
        }

        // Motif recurrence over the same prepared documents
        // (DEC-024): deterministic, explicit like the rest of
        // extraction, never silent on ingest.
        let motif_documents: Vec<MotifDocument> = documents
            .iter()
            .map(|document| MotifDocument {
                document_id: document.document_id,
                revision_id: document.revision_id,
                blocks: document
                    .model_blocks
                    .iter()
                    .map(|block| MotifBlock {
                        text: block.text.clone(),
                        raw_start: block.raw_start,
                        block_id: block.block_id,
                    })
                    .collect(),
            })
            .collect();
        let motif_scan = propose_motif_candidates(&motif_documents);
        report.motif_candidates_truncated = motif_scan.truncated;
        let mut motif_proposals: Vec<NewMotifCandidate> = motif_scan
            .proposals
            .into_iter()
            .map(|proposal| NewMotifCandidate {
                entity_name_key: name_key(&proposal.label),
                basis: MotifBasis {
                    recurrence: Some(RecurrenceBasis {
                        document_count: proposal.document_count,
                        occurrence_total: proposal.occurrence_total,
                        score_milli: proposal.score_milli,
                    }),
                    model_name: None,
                    frontmatter: false,
                },
                document_count: proposal.document_count,
                occurrence_total: proposal.occurrence_total,
                occurrences: proposal
                    .occurrences
                    .into_iter()
                    .map(|occurrence| NewMention {
                        document_id: occurrence.document_id,
                        revision_id: occurrence.revision_id,
                        block_id: occurrence.block_id,
                        raw_start: occurrence.raw_start,
                        raw_end: occurrence.raw_end,
                        surface_form: occurrence.surface_form,
                        evidence_text: occurrence.evidence_text,
                        source: ProposalSource::Recurrence,
                    })
                    .collect(),
                label: proposal.label,
                normalized_label: proposal.normalized_label,
            })
            .collect();

        let mut deterministic: Vec<NewEntityCandidate> = Vec::new();
        for document in documents {
            deterministic.extend(document.deterministic);
            motif_proposals.extend(document.motif_frontmatter);
        }
        motif_proposals.extend(model_motifs);
        report.deterministic_proposals = deterministic.len()
            + motif_proposals
                .iter()
                .filter(|proposal| proposal.basis.frontmatter)
                .count();

        let now_ms = self.now_ms();
        fn add(counts: &mut ProposalCounts, batch: ProposalCounts) {
            counts.new_candidates += batch.new_candidates;
            counts.mentions_added += batch.mentions_added;
            counts.suppressed += batch.suppressed;
            counts.duplicates += batch.duplicates;
        }
        let (model_specific, model_unknown): (Vec<_>, Vec<_>) = model_entities
            .into_iter()
            .partition(|proposal| proposal.kind != EntityKind::Unknown);
        let (deterministic_specific, deterministic_unknown): (Vec<_>, Vec<_>) = deterministic
            .into_iter()
            .partition(|proposal| proposal.kind != EntityKind::Unknown);
        let mut counts = ProposalCounts::default();
        for batch_proposals in [
            &model_specific,
            &deterministic_specific,
            &model_unknown,
            &deterministic_unknown,
        ] {
            let batch = self
                .store_mut()
                .insert_entity_proposals(batch_proposals, now_ms)?;
            report.entity_candidates_new += batch.new_candidates;
            add(&mut counts, batch);
        }
        let relation_counts = self
            .store_mut()
            .insert_relation_proposals(&model_relations, now_ms)?;
        report.relation_candidates_new = relation_counts.new_candidates;
        add(&mut counts, relation_counts);
        let motif_counts = self
            .store_mut()
            .insert_motif_proposals(&motif_proposals, now_ms)?;
        report.motif_candidates_new = motif_counts.new_candidates;
        report.motif_occurrences_added = motif_counts.mentions_added;
        counts.suppressed += motif_counts.suppressed;
        report.mentions_added = counts.mentions_added;
        report.suppressed = counts.suppressed;
        Ok(report)
    }

    /// Entity candidates with judging context; `state` keeps one review
    /// state (`Unreviewed` is the pending queue).
    pub fn entity_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<EntityCandidateRecord>, AppError> {
        Ok(self.store().entity_candidates(state)?)
    }

    /// Relation candidates with judging context.
    pub fn relation_candidates(
        &self,
        state: Option<ReviewState>,
    ) -> Result<Vec<RelationCandidateRecord>, AppError> {
        Ok(self.store().relation_candidates(state)?)
    }

    /// Accepted entities with mention counts.
    pub fn entities(&self) -> Result<Vec<EntityRecord>, AppError> {
        Ok(self.store().entities()?)
    }

    /// Accepted relations with evidence counts.
    pub fn relations(&self) -> Result<Vec<RelationRecord>, AppError> {
        Ok(self.store().relations()?)
    }

    /// Accept an entity candidate with a recorded judgement. `kind`
    /// overrides the proposed kind when the author chooses another
    /// registered kind; `None` accepts the proposed kind.
    pub fn accept_entity_candidate(
        &mut self,
        candidate: EntityCandidateId,
        kind: Option<EntityKind>,
        judgement: &HumanJudgement,
    ) -> Result<Entity, AppError> {
        let kind = match kind {
            Some(kind) => kind,
            None => self
                .store()
                .entity_candidates(None)?
                .into_iter()
                .find(|record| record.id == candidate)
                .map(|record| record.kind)
                .unwrap_or(EntityKind::Unknown),
        };
        let judgement_id = self.ids().judgement_id();
        let entity_id = self.ids().entity_id();
        let now_ms = self.now_ms();
        let (_, entity) = self.store_mut().judge_entity_candidate(
            judgement_id,
            entity_id,
            candidate,
            CandidateDecision::Accept,
            Some(kind),
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(entity.expect("acceptance creates the entity"))
    }

    /// Reject an entity candidate with a recorded judgement: the name
    /// does not resurface under that candidate's kind; another kind
    /// may still queue (DEC-023, author's 2026-12-29 choice).
    pub fn reject_entity_candidate(
        &mut self,
        candidate: EntityCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let judgement_id = self.ids().judgement_id();
        let entity_id = self.ids().entity_id();
        let now_ms = self.now_ms();
        self.store_mut().judge_entity_candidate(
            judgement_id,
            entity_id,
            candidate,
            CandidateDecision::Reject,
            None,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(())
    }

    /// Accept a relation candidate with a recorded judgement.
    /// `predicate` replaces the proposed label when the author edits it;
    /// `None` accepts the proposed label as-is.
    pub fn accept_relation_candidate(
        &mut self,
        candidate: RelationCandidateId,
        predicate: Option<String>,
        judgement: &HumanJudgement,
    ) -> Result<Relation, AppError> {
        let predicate = match predicate {
            Some(predicate) => predicate.trim().to_string(),
            None => self
                .store()
                .relation_candidates(None)?
                .into_iter()
                .find(|record| record.id == candidate)
                .map(|record| record.predicate)
                .unwrap_or_default(),
        };
        if predicate.is_empty() {
            return Err(nie_domain::EntityError::EmptyPredicate.into());
        }
        let normalized = name_key(&predicate);
        let judgement_id = self.ids().judgement_id();
        let relation_id = self.ids().relation_id();
        let now_ms = self.now_ms();
        let (_, relation) = self.store_mut().judge_relation_candidate(
            judgement_id,
            relation_id,
            candidate,
            CandidateDecision::Accept,
            Some((predicate, normalized)),
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(relation.expect("acceptance creates the relation"))
    }

    /// Reject a relation candidate with a recorded judgement: the
    /// normalized triple does not resurface.
    pub fn reject_relation_candidate(
        &mut self,
        candidate: RelationCandidateId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let judgement_id = self.ids().judgement_id();
        let relation_id = self.ids().relation_id();
        let now_ms = self.now_ms();
        self.store_mut().judge_relation_candidate(
            judgement_id,
            relation_id,
            candidate,
            CandidateDecision::Reject,
            None,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        Ok(())
    }
    /// Entity merge/split links; superseded ones only when asked.
    pub fn entity_links(&self, include_superseded: bool) -> Result<Vec<EntityLink>, AppError> {
        Ok(self.store().entity_links(include_superseded)?)
    }

    /// One accepted entity in full (DEC-029), or `None` when it does
    /// not exist.
    pub fn entity_detail(&self, entity: EntityId) -> Result<Option<EntityDetail>, AppError> {
        let records = self.store().entities()?;
        let Some(record) = records.iter().find(|record| record.entity.id() == entity) else {
            return Ok(None);
        };
        let labels: std::collections::HashMap<EntityId, (String, EntityKind)> = records
            .iter()
            .map(|record| {
                (
                    record.entity.id(),
                    (record.entity.label().to_string(), record.entity.kind()),
                )
            })
            .collect();
        let mut judgement_ids = std::collections::HashSet::new();
        let mut links = Vec::new();
        for link in self.store().entity_links(true)? {
            let other = if link.entity_a() == entity {
                link.entity_b()
            } else if link.entity_b() == entity {
                link.entity_a()
            } else {
                continue;
            };
            judgement_ids.insert(link.judgement_id());
            if let Some(superseding) = link.superseded_by_judgement() {
                judgement_ids.insert(superseding);
            }
            let (other_label, other_kind) = labels
                .get(&other)
                .cloned()
                .unwrap_or_else(|| (String::new(), EntityKind::Unknown));
            links.push(EntityLinkDetail {
                link,
                other_entity_id: other,
                other_label,
                other_kind,
            });
        }
        let judgements = self
            .store()
            .entity_judgements()?
            .into_iter()
            .filter(|judgement| judgement_ids.contains(&judgement.id()))
            .collect();
        Ok(Some(EntityDetail {
            entity: record.entity.clone(),
            mention_count: record.mention_count,
            mentions: self.store().entity_mentions(entity)?,
            links,
            judgements,
        }))
    }

    /// Merge two accepted entities by a recorded judgement (DEC-029):
    /// both records keep their names, kinds and evidence; search
    /// filtering reads through the merged group. Kinds need not
    /// match.
    pub fn merge_entities(
        &mut self,
        a: EntityId,
        b: EntityId,
        judgement: &HumanJudgement,
    ) -> Result<EntityLink, AppError> {
        let now_ms = self.now_ms();
        let record = EntityJudgement::new(
            self.ids().judgement_id(),
            EntityJudgementKind::Merge,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        let link = EntityLink::new(
            self.ids().entity_link_id(),
            a,
            b,
            EntityLinkKind::Merge,
            record.id(),
            now_ms,
        )?;
        self.store_mut().merge_entities(&link, &record)?;
        Ok(link)
    }

    /// Unmerge by a recorded judgement: the link is superseded,
    /// evidence untouched (DEC-029).
    pub fn unmerge_entity(
        &mut self,
        link: EntityLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let record = EntityJudgement::new(
            self.ids().judgement_id(),
            EntityJudgementKind::Unmerge,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            self.now_ms(),
        )?;
        self.store_mut().unmerge_entity(link, &record)?;
        Ok(())
    }

    /// Split selected mentions of an accepted entity onto a fresh
    /// accepted entity with the chosen label and kind, by a recorded
    /// judgement (DEC-029). The mentions keep their exact evidence
    /// and provenance; the reassignment is recorded, never a silent
    /// rewrite, and nothing is deleted.
    pub fn split_entity(
        &mut self,
        entity: EntityId,
        label: &str,
        kind: EntityKind,
        moved: &[MentionId],
        judgement: &HumanJudgement,
    ) -> Result<(Entity, EntityLink), AppError> {
        let label = label.trim();
        if label.is_empty() {
            return Err(nie_domain::EntityError::EmptyName.into());
        }
        let normalized = name_key(label);
        if normalized.is_empty() {
            return Err(nie_domain::EntityError::EmptyName.into());
        }
        let now_ms = self.now_ms();
        let record = EntityJudgement::new(
            self.ids().judgement_id(),
            EntityJudgementKind::Split,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        let link = EntityLink::new(
            self.ids().entity_link_id(),
            entity,
            self.ids().entity_id(),
            EntityLinkKind::Split,
            record.id(),
            now_ms,
        )?;
        let candidate_judgement_id = self.ids().judgement_id();
        let branch = self.store_mut().split_entity(
            label,
            &normalized,
            kind,
            &link,
            &record,
            candidate_judgement_id,
            moved,
            now_ms,
        )?;
        Ok((branch, link))
    }

    /// Relation merge/split links; superseded ones only when asked.
    pub fn relation_links(&self, include_superseded: bool) -> Result<Vec<RelationLink>, AppError> {
        Ok(self.store().relation_links(include_superseded)?)
    }

    /// One accepted relation in full (DEC-032), or `None` when it
    /// does not exist.
    pub fn relation_detail(
        &self,
        relation: RelationId,
    ) -> Result<Option<RelationDetail>, AppError> {
        let records = self.store().relations()?;
        let Some(record) = records
            .iter()
            .find(|record| record.relation.id() == relation)
        else {
            return Ok(None);
        };
        let triples: std::collections::HashMap<RelationId, (String, String, String)> = records
            .iter()
            .map(|record| {
                (
                    record.relation.id(),
                    (
                        record.relation.subject().to_string(),
                        record.relation.predicate().to_string(),
                        record.relation.object().to_string(),
                    ),
                )
            })
            .collect();
        let mut judgement_ids = std::collections::HashSet::new();
        let mut links = Vec::new();
        for link in self.store().relation_links(true)? {
            let other = if link.relation_a() == relation {
                link.relation_b()
            } else if link.relation_b() == relation {
                link.relation_a()
            } else {
                continue;
            };
            judgement_ids.insert(link.judgement_id());
            if let Some(superseding) = link.superseded_by_judgement() {
                judgement_ids.insert(superseding);
            }
            let (other_subject, other_predicate, other_object) =
                triples.get(&other).cloned().unwrap_or_default();
            links.push(RelationLinkDetail {
                link,
                other_relation_id: other,
                other_subject,
                other_predicate,
                other_object,
            });
        }
        let judgements = self
            .store()
            .relation_judgements()?
            .into_iter()
            .filter(|judgement| judgement_ids.contains(&judgement.id()))
            .collect();
        // Subject/object names follow entity merge groups for
        // display only (DEC-032): when the name is an accepted
        // entity merged with others, name the partners. The triple
        // and search annotation keep the accepted wording.
        let entities = self.store().entities()?;
        let entity_links = self.store().entity_links(false)?;
        let partners_of = |name: &str| -> Vec<String> {
            let key = name_key(name);
            let Some(entity) = entities.iter().find(|record| record.normalized_name == key) else {
                return Vec::new();
            };
            let mut group: std::collections::BTreeSet<EntityId> =
                [entity.entity.id()].into_iter().collect();
            loop {
                let before = group.len();
                for link in entity_links
                    .iter()
                    .filter(|link| link.kind() == EntityLinkKind::Merge)
                {
                    if group.contains(&link.entity_a()) {
                        group.insert(link.entity_b());
                    }
                    if group.contains(&link.entity_b()) {
                        group.insert(link.entity_a());
                    }
                }
                if group.len() == before {
                    break;
                }
            }
            let mut labels: Vec<String> = entities
                .iter()
                .filter(|record| {
                    group.contains(&record.entity.id()) && record.entity.id() != entity.entity.id()
                })
                .map(|record| record.entity.label().to_string())
                .collect();
            labels.sort();
            labels.dedup();
            labels
        };
        Ok(Some(RelationDetail {
            subject_merged_with: partners_of(record.relation.subject()),
            object_merged_with: partners_of(record.relation.object()),
            relation: record.relation.clone(),
            evidence_count: record.evidence_count,
            evidence: self.store().relation_evidence(relation)?,
            links,
            judgements,
        }))
    }

    /// Merge two accepted relations by a recorded judgement
    /// (DEC-032): both records keep their triples and evidence; the
    /// relation-type search filter reads through the merged group.
    /// The two predicates become synonyms everywhere for that
    /// filter until unmerged (author's 2026-12-29 choice).
    pub fn merge_relations(
        &mut self,
        a: RelationId,
        b: RelationId,
        judgement: &HumanJudgement,
    ) -> Result<RelationLink, AppError> {
        let now_ms = self.now_ms();
        let record = RelationJudgement::new(
            self.ids().judgement_id(),
            RelationJudgementKind::Merge,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        let link = RelationLink::new(
            self.ids().relation_link_id(),
            a,
            b,
            RelationLinkKind::Merge,
            record.id(),
            now_ms,
        )?;
        self.store_mut().merge_relations(&link, &record)?;
        Ok(link)
    }

    /// Unmerge by a recorded judgement: the link is superseded,
    /// evidence untouched (DEC-032).
    pub fn unmerge_relation(
        &mut self,
        link: RelationLinkId,
        judgement: &HumanJudgement,
    ) -> Result<(), AppError> {
        let record = RelationJudgement::new(
            self.ids().judgement_id(),
            RelationJudgementKind::Unmerge,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            self.now_ms(),
        )?;
        self.store_mut().unmerge_relation(link, &record)?;
        Ok(())
    }

    /// Split selected evidence of an accepted relation onto a fresh
    /// accepted relation with the chosen triple, by a recorded
    /// judgement (DEC-032). The evidence keeps its exact fragment
    /// and provenance; the reassignment is recorded, never a silent
    /// rewrite, and nothing is deleted.
    #[allow(clippy::too_many_arguments)]
    pub fn split_relation(
        &mut self,
        relation: RelationId,
        subject: &str,
        predicate: &str,
        object: &str,
        moved: &[RelationEvidenceId],
        judgement: &HumanJudgement,
    ) -> Result<(Relation, RelationLink), AppError> {
        let subject = subject.trim();
        let predicate = predicate.trim();
        let object = object.trim();
        if subject.is_empty() || object.is_empty() {
            return Err(nie_domain::EntityError::EmptyName.into());
        }
        if predicate.is_empty() {
            return Err(nie_domain::EntityError::EmptyPredicate.into());
        }
        let (subject_normalized, predicate_normalized, object_normalized) =
            (name_key(subject), name_key(predicate), name_key(object));
        if subject_normalized.is_empty()
            || predicate_normalized.is_empty()
            || object_normalized.is_empty()
        {
            return Err(nie_domain::EntityError::EmptyName.into());
        }
        let now_ms = self.now_ms();
        let record = RelationJudgement::new(
            self.ids().judgement_id(),
            RelationJudgementKind::Split,
            judgement.decided_by(),
            judgement.reason().map(str::to_string),
            now_ms,
        )?;
        let link = RelationLink::new(
            self.ids().relation_link_id(),
            relation,
            self.ids().relation_id(),
            RelationLinkKind::Split,
            record.id(),
            now_ms,
        )?;
        let candidate_judgement_id = self.ids().judgement_id();
        let branch = self.store_mut().split_relation(
            subject,
            &subject_normalized,
            predicate,
            &predicate_normalized,
            object,
            &object_normalized,
            &link,
            &record,
            candidate_judgement_id,
            moved,
            now_ms,
        )?;
        Ok((branch, link))
    }
}
