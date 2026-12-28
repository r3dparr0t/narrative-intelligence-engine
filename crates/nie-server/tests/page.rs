//! The embedded browser page (PRODUCT_REQUIREMENTS UI-1, UI-3, UI-6 to UI-14, step E3).
//! These tests read the page as text: they pin the controls, the API endpoints it must use,
//! the bilingual catalogs and the right-to-left handling, without snapshotting the whole page.

use std::collections::BTreeSet;

const PAGE: &str = include_str!("../src/index.html");

/// The keys of one catalog (`en` or `fa`) inside `const CATALOGS = { ... }` in the page.
/// Catalog entries are written one per line as `"key": "text",`.
fn catalog_keys(language: &str) -> BTreeSet<String> {
    let start_marker = format!("\n  {language}: {{");
    let start = PAGE
        .find(&start_marker)
        .unwrap_or_else(|| panic!("the page has no {language} catalog"));
    let body = &PAGE[start + start_marker.len()..];
    // The catalog ends at the first line that is only the closing brace of the object.
    let end = body
        .find("\n  }")
        .unwrap_or_else(|| panic!("the {language} catalog is not closed"));
    let mut keys = BTreeSet::new();
    for line in body[..end].lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix('"') {
            if let Some((key, _)) = rest.split_once('"') {
                assert!(
                    keys.insert(key.to_string()),
                    "duplicate key {key} in {language}"
                );
            }
        }
    }
    keys
}

#[test]
fn catalogs_have_identical_keys() {
    let english = catalog_keys("en");
    let persian = catalog_keys("fa");
    assert!(!english.is_empty(), "the English catalog is empty");
    let only_english: Vec<_> = english.difference(&persian).collect();
    let only_persian: Vec<_> = persian.difference(&english).collect();
    assert!(
        only_english.is_empty() && only_persian.is_empty(),
        "catalog keys differ; only in en: {only_english:?}, only in fa: {only_persian:?}"
    );
}

#[test]
fn the_page_has_the_gear_settings_and_the_job_buttons() {
    for id in [
        "gear-button", // UI-6: settings open from a gear icon
        "settings-panel",
        "model-select", // UI-7a: choose among the discovered models
        "model-refresh",
        "ollama-address",
        "port-input", // UI-7b
        "vault-path", // UI-7c / UI-3
        "folder-browser",
        "language-select", // UI-7d
        "start-button",    // UI-13
        "pause-button",
        "resume-button",
        "stop-button", // UI-11
        "job-status",
        "locked-reason", // UI-14: the reason is shown, not only disabled controls
        "error-box",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    // The gear is drawn, not loaded: an inline SVG with no external resource.
    assert!(PAGE.contains("<svg"), "the gear icon is not an inline svg");
}

#[test]
fn the_page_uses_the_api_endpoints_it_must() {
    for endpoint in [
        "/api/state",
        "/api/ollama",
        "/api/folders",
        "/api/settings/language",
        "/api/settings/port",
        "/api/settings/ollama-address",
        "/api/settings/ollama-model",
        "/api/vault",
        "/api/vault/moved",
        "/api/job/start",
        "/api/job/pause",
        "/api/job/resume",
        "/api/job/stop",
        "/api/search",
        "/api/stories",
        "/api/hypotheses",
    ] {
        assert!(PAGE.contains(endpoint), "the page never calls {endpoint}");
    }
}

#[test]
fn persian_sets_rtl_and_paths_and_model_names_stay_ltr() {
    // UI-8: Persian sets lang and dir on the page; the layout mirrors from dir alone.
    assert!(
        PAGE.contains("document.documentElement.lang"),
        "the page never sets lang"
    );
    assert!(PAGE.contains("\"rtl\""), "the page never switches to rtl");
    assert!(
        PAGE.contains("\"ltr\""),
        "the page never switches back to ltr"
    );
    // Paths and model names stay left-to-right inside right-to-left text.
    assert!(
        PAGE.contains("dir=\"ltr\""),
        "no element is pinned ltr for paths/model names"
    );
    // First run follows the browser language when the setting is automatic (item 9).
    assert!(
        PAGE.contains("navigator.language"),
        "first-run language ignores the browser"
    );
}

#[test]
fn the_page_loads_no_external_resources() {
    // It must work offline (Termux): no CDN, no fonts, no scripts from elsewhere.
    for marker in [
        "src=\"http",
        "href=\"http",
        "src='http",
        "href='http",
        "@import",
        "url(",
    ] {
        assert!(
            !PAGE.contains(marker),
            "the page loads something external: {marker}"
        );
    }
}

#[test]
fn the_page_has_a_search_box_and_a_results_list() {
    for id in [
        "search-card",
        "search-input",
        "search-button",
        "search-results",
        "search-status",
        "search-story-select",
        "search-role-select",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    // Results show the exact fragment highlighted in its context, path pinned ltr.
    assert!(
        PAGE.contains("createElement(\"mark\")"),
        "matches are not highlighted"
    );
    assert!(
        PAGE.contains("fragment_start"),
        "the page ignores the fragment range"
    );
    // Story filtering (DEC-021): the dropdowns feed story/role parameters and
    // hits show their memberships with localized role names.
    assert!(PAGE.contains("&story="), "the page never filters by story");
    assert!(PAGE.contains("&role="), "the page never filters by role");
    assert!(
        PAGE.contains("search_all_stories"),
        "no all-stories option label"
    );
    assert!(
        PAGE.contains("hit_in_story"),
        "hits do not show story context"
    );
    for role in ["primary", "frame", "embedded", "parallel", "excerpt"] {
        assert!(
            PAGE.contains(&format!("role_{role}")),
            "no localized name for role {role}"
        );
    }
}

#[test]
fn the_page_has_a_stories_section() {
    for id in [
        "stories-card",
        "story-label-input",
        "story-create-button",
        "stories-list",
        "stories-status",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    assert!(
        PAGE.contains("/api/stories"),
        "the page never asks for stories"
    );
}

#[test]
fn the_page_has_a_continuity_review_section() {
    for id in ["review-card", "hypotheses-list", "hypotheses-status"] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    // Accept and reject are both offered, with an optional reason, and the
    // buttons are disabled while a job runs (the server refuses too).
    assert!(
        PAGE.contains("/api/hypotheses"),
        "the page never asks for hypotheses"
    );
    assert!(PAGE.contains("hypothesis_accept"), "no accept label");
    assert!(PAGE.contains("hypothesis_reject"), "no reject label");
    assert!(
        PAGE.contains("hypothesis_reason_placeholder"),
        "no reason field"
    );
    assert!(
        PAGE.contains("hypothesis-decide"),
        "review controls are not lockable"
    );
}

#[test]
fn the_page_has_a_membership_candidates_section() {
    for id in ["candidates-list", "candidates-status"] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    // Accept carries a role choice; both decisions post to the candidate
    // endpoints and are disabled while a job runs.
    assert!(
        PAGE.contains("/api/membership-candidates"),
        "the page never asks for membership candidates"
    );
    assert!(
        PAGE.contains("candidate-decide"),
        "candidate controls are not lockable"
    );
    assert!(PAGE.contains("CANDIDATE_ROLES"), "no role choice on accept");
    for signal in [
        "heading_title",
        "file_name",
        "frontmatter",
        "wikilink",
        "member_similarity",
    ] {
        assert!(
            PAGE.contains(&format!("candidate_signal_{signal}")),
            "no localized words for signal {signal}"
        );
    }
}

#[test]
fn the_page_has_an_entities_section() {
    for id in [
        "entities-card",
        "entities-extract-button",
        "entities-status",
        "entities-list",
        "relations-list",
        "relations-status",
        "accepted-entities-list",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    // Extraction is explicit, evidence is shown, accept carries a kind
    // choice (entities) or an editable predicate (relations), and the
    // controls are disabled while a job runs.
    for endpoint in [
        "/api/entities/extract",
        "/api/entity-candidates",
        "/api/relation-candidates",
        "/api/entities",
    ] {
        assert!(PAGE.contains(endpoint), "the page never calls {endpoint}");
    }
    assert!(
        PAGE.contains("entity-decide"),
        "entity controls are not lockable"
    );
    assert!(PAGE.contains("ENTITY_KINDS"), "no kind choice on accept");
    assert!(PAGE.contains("evidence_text"), "evidence is not shown");
    for kind in [
        "character",
        "person",
        "place",
        "organization",
        "object",
        "event",
        "concept",
        "motif",
        "document-world",
        "unknown",
    ] {
        assert!(
            PAGE.contains(&format!("kind_{kind}")),
            "no localized name for kind {kind}"
        );
    }
}

#[test]
fn the_page_has_a_motifs_section() {
    // Motif candidates (DEC-024) share the entities card and its
    // extraction: a bilingual queue with basis words, occurrence
    // evidence, an editable label, lockable controls, and the
    // accepted motifs list.
    for id in ["motifs-list", "motifs-status", "accepted-motifs-list"] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    for endpoint in ["/api/motif-candidates", "/api/motifs"] {
        assert!(PAGE.contains(endpoint), "the page never calls {endpoint}");
    }
    for key in [
        "motif_candidates",
        "motifs_empty",
        "motif_occurrences",
        "motif_basis_recurrence",
        "motif_basis_model",
        "motif_basis_frontmatter",
        "motif_accept",
        "motif_reject",
        "accepted_motifs",
        "entity_source_recurrence",
        "error_unknown_motif_candidate",
        "error_motif_conflict",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
}

#[test]
fn the_page_has_semantic_search_controls() {
    // DEC-025: a mode toggle (واژگانی/معنایی/ترکیبی), an explicit
    // index button with a status line, and a separate embedding-model
    // setting. All bilingual, controls lockable.
    for id in [
        "search-mode-select",
        "semantic-index-button",
        "semantic-status",
        "embedding-model-select",
        "active-embedding-model",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    for endpoint in ["/api/search/index", "/api/settings/ollama-embedding-model"] {
        assert!(PAGE.contains(endpoint), "the page never calls {endpoint}");
    }
    assert!(
        PAGE.contains("&mode="),
        "the page never sends the search mode"
    );
    for key in [
        "search_mode",
        "search_mode_lexical",
        "search_mode_semantic",
        "search_mode_hybrid",
        "search_semantic_score",
        "semantic_index_button",
        "semantic_indexing",
        "semantic_index_done",
        "semantic_status",
        "semantic_status_no_model",
        "semantic_status_empty",
        "active_embedding_model",
        "choose_embedding_model",
        "embedding_model_hint",
        "error_semantic_no_model",
        "error_semantic_model_unreachable",
        "error_semantic_model_http",
        "error_semantic_model_malformed",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    // The Persian mode names are the author's words for the three modes.
    for word in ["واژگانی", "معنایی", "ترکیبی"] {
        assert!(PAGE.contains(word), "no Persian mode name {word}");
    }
}

#[test]
fn the_page_has_a_scan_preview_in_the_job_card() {
    // DEC-026: a preview button beside the job buttons, a summary in
    // words, and an expandable classified list; unreadable is named
    // apart from absent. All bilingual, lockable while a job runs.
    for id in [
        "preview-button",
        "preview-status",
        "preview-details",
        "preview-list",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    assert!(
        PAGE.contains("/api/scan/preview"),
        "the page never calls the preview endpoint"
    );
    for key in [
        "preview_button",
        "preview_hint",
        "preview_running",
        "preview_summary",
        "preview_items",
        "preview_truncated",
        "preview_kind_new",
        "preview_kind_changed",
        "preview_kind_reactivated",
        "preview_kind_moved",
        "preview_kind_unchanged",
        "preview_kind_absent",
        "preview_kind_unreadable",
        "preview_moved_from",
        "preview_size",
        "preview_size_change",
        "error_vault_missing",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    assert!(PAGE.contains("پیش‌نمایش اسکن"), "no Persian preview button");
    assert!(
        PAGE.contains("خوانده‌نشده"),
        "unreadable is not named in Persian"
    );
}

#[test]
fn the_page_has_entity_and_motif_search_filters() {
    // DEC-027: entity and motif dropdowns in the search card, fed by
    // the accepted lists, disabled with a hint when nothing is
    // accepted yet; hits show the entity/motif annotation. Bilingual.
    for id in ["search-entity-select", "search-motif-select"] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    for param in ["&entity=", "&motif="] {
        assert!(PAGE.contains(param), "the page never sends {param}");
    }
    for key in [
        "search_entity_filter",
        "search_motif_filter",
        "search_all_entities",
        "search_all_motifs",
        "search_no_entities",
        "search_no_motifs",
        "hit_entity",
        "hit_motif",
        "error_unknown_entity",
        "error_unknown_motif",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    for word in ["همهٔ موجودیت‌ها", "همهٔ موتیف‌ها", "محدود به یک موجودیت"]
    {
        assert!(PAGE.contains(word), "no Persian filter wording {word}");
    }
}

#[test]
fn the_stories_card_has_the_merge_split_workflow() {
    // DEC-028: expandable story detail with member edits, merge/unmerge,
    // split and decision history, all through the API.
    for endpoint in [
        "/api/documents",
        "/merge",
        "/unmerge",
        "/split",
        "/remove",
        "/role",
    ] {
        assert!(PAGE.contains(endpoint), "the page never calls {endpoint}");
    }
    for key in [
        "story_details",
        "story_member_remove_confirm",
        "story_merge_confirm",
        "story_unmerge_confirm",
        "story_split_confirm",
        "story_history",
        "judgement_remove_membership",
        "judgement_change_membership_role",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    assert!(
        PAGE.contains("confirm("),
        "destructive-looking actions never confirm"
    );
    assert!(
        PAGE.contains("story-decide"),
        "story controls are not lockable during a job"
    );
}

#[test]
fn the_entities_card_has_the_merge_split_workflow() {
    // DEC-029: accepted entities and motifs expand in place with
    // their mentions/occurrences, merge/unmerge, split and decision
    // history, all through the API with plain confirmations.
    for endpoint in [
        "/api/entities/",
        "/api/motifs/",
        "/merge",
        "/unmerge",
        "/split",
    ] {
        assert!(PAGE.contains(endpoint), "the page never calls {endpoint}");
    }
    for key in [
        "entity_details",
        "entity_merge_confirm",
        "entity_unmerge_confirm",
        "entity_split_confirm",
        "entity_split_hint",
        "entity_history",
        "entity_judgement_merge",
        "entity_judgement_unmerge",
        "entity_judgement_split",
        "motif_details",
        "motif_merge_confirm",
        "motif_unmerge_confirm",
        "motif_split_confirm",
        "motif_split_hint",
        "motif_history",
        "motif_judgement_merge",
        "motif_judgement_unmerge",
        "motif_judgement_split",
        "entity_merged_with",
        "motif_merged_with",
        "error_unknown_entity_link",
        "error_unknown_motif_link",
        "error_unknown_mention",
        "error_unknown_occurrence",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    for word in ["هیچ چیزی حذف نمی‌شود", "یکی شوند", "جدا شد"] {
        assert!(PAGE.contains(word), "no Persian merge/split wording {word}");
    }
}

#[test]
fn the_stories_card_has_the_block_picker() {
    // DEC-030: after picking a note, the whole note or one of its
    // blocks can join the story, with kind and preview shown.
    assert!(
        PAGE.contains("/blocks"),
        "the page never asks for a document's blocks"
    );
    for key in [
        "story_add_member_whole",
        "story_add_member_block",
        "story_block_pick",
        "story_no_blocks",
        "story_blocks_truncated",
        "story_block_add_confirm",
        "block_kind_heading",
        "block_kind_paragraph",
        "block_kind_list_item",
        "block_kind_quote",
        "block_kind_code",
        "block_kind_frontmatter",
        "block_kind_thematic_break",
        "block_kind_unparsed",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    for word in ["کل یادداشت", "یک بلوک از یادداشت", "بند"] {
        assert!(
            PAGE.contains(word),
            "no Persian block-picker wording {word}"
        );
    }
}

#[test]
fn the_page_has_source_relation_date_and_review_search_filters() {
    // DEC-031: source, relation-type and review-state dropdowns plus
    // modified-date inputs in the search card; source/relation values
    // come from /api/search/filters, disabled with a hint when empty;
    // hits show relation and pending-review annotation. Bilingual.
    for id in [
        "search-source-select",
        "search-relation-select",
        "search-review-select",
        "search-modified-from",
        "search-modified-to",
    ] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    for param in [
        "&source=",
        "&relation=",
        "&review=",
        "&modified_from=",
        "&modified_to=",
        "/api/search/filters",
    ] {
        assert!(PAGE.contains(param), "the page never sends {param}");
    }
    for key in [
        "search_source_filter",
        "search_all_sources",
        "search_no_sources",
        "search_root_source",
        "search_relation_filter",
        "search_all_relations",
        "search_no_relations",
        "search_review_filter",
        "search_review_all",
        "search_review_pending",
        "search_review_none",
        "search_modified_from",
        "search_modified_to",
        "hit_relation",
        "hit_pending_review",
        "error_unknown_source",
        "error_unknown_relation_type",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    for word in [
        "همهٔ منابع",
        "ریشهٔ گنجینه",
        "محدود به یک نوع رابطه",
        "در انتظار بازبینی",
        "بدون بازبینیِ مانده",
    ] {
        assert!(PAGE.contains(word), "no Persian filter wording {word}");
    }
}

#[test]
fn the_page_has_accepted_relations_with_merge_and_split() {
    // DEC-032: accepted relations expand in the entities card —
    // evidence tickable for split, merge picker, unmerge, split with
    // a chosen triple, decision history, plain confirmations — and
    // the relation-type dropdown names merged predicates together.
    for id in ["accepted-relations-list", "accepted-relations-status"] {
        assert!(
            PAGE.contains(&format!("id=\"{id}\"")),
            "the page has no #{id}"
        );
    }
    for endpoint in [
        "/api/relations",
        "/api/relations/\" + relation.id + \"/merge",
        "/api/relations/\" + relation.id + \"/unmerge",
        "/api/relations/\" + relation.id + \"/split",
        "relation_type_groups",
        "merged_with",
    ] {
        assert!(PAGE.contains(endpoint), "the page never uses {endpoint}");
    }
    for key in [
        "accepted_relations",
        "accepted_relations_empty",
        "relation_details",
        "relation_merge",
        "relation_merge_pick",
        "relation_merge_confirm",
        "relation_merged_with",
        "relation_unmerge",
        "relation_unmerge_confirm",
        "relation_split",
        "relation_split_hint",
        "relation_split_confirm",
        "relation_split_none",
        "relation_history",
        "relation_judgement_merge",
        "relation_judgement_unmerge",
        "relation_judgement_split",
        "relation_name_merged_with",
        "error_unknown_relation",
        "error_unknown_relation_link",
        "error_unknown_relation_evidence",
        "error_relation_conflict",
    ] {
        assert!(PAGE.contains(&format!("\"{key}\"")), "no catalog key {key}");
    }
    for word in [
        "رابطه‌های پذیرفته‌شده",
        "هیچ چیزی حذف نمی‌شود",
        "رابطه‌ها یکی شدند",
        "جدا کردن شاهدهای انتخاب‌شده",
    ] {
        assert!(PAGE.contains(word), "no Persian relation wording {word}");
    }
}
