//! Search end to end (DEC-017): ingest a Persian vault, then search it through the
//! workspace — Arabic-script queries, exact fragments, and the cache following ingest.

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use nie_app::{AppConfig, Workspace, WorkspaceError};
use tempfile::{tempdir, TempDir};

struct Fx {
    _dir: TempDir,
    base: PathBuf,
    ws: Workspace,
}

impl Fx {
    fn new() -> Self {
        let dir = tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let ws = Workspace::open(AppConfig::new(base.join("data"))).unwrap();
        Self {
            _dir: dir,
            base,
            ws,
        }
    }

    fn vault(&self, files: &[(&str, &str)]) -> PathBuf {
        let path = self.base.join("vault");
        fs::create_dir_all(&path).unwrap();
        for (name, text) in files {
            fs::write(path.join(name), text).unwrap();
        }
        path
    }

    fn ingest(&self) {
        self.ws.start_job().unwrap();
        assert!(
            self.ws.jobs().wait_idle(Duration::from_secs(30)),
            "the ingest job finishes"
        );
    }
}

#[test]
fn search_needs_an_active_vault() {
    let fx = Fx::new();
    assert!(matches!(
        fx.ws.search("کتاب"),
        Err(WorkspaceError::NoActiveVault)
    ));
}

#[test]
fn ingested_persian_vault_is_searchable_with_exact_fragments() {
    let fx = Fx::new();
    let vault = fx.vault(&[
        (
            "داستان.md",
            "# كتاب\nاو ك\u{650}ت\u{640}\u{640}اب را در ۱۲۳ صفحه خواند و می‌رود.\n",
        ),
        ("دیگر.md", "چیزی دربارهٔ میرود و کتاب خوب\n"),
    ]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();

    // Arabic-script query, Persian-digit document: both files, exact fragments.
    let results = fx.ws.search("كتاب").unwrap();
    assert_eq!(results.documents_searched, 2);
    assert_eq!(results.hits.len(), 2);
    let story = results
        .hits
        .iter()
        .find(|hit| hit.path == "داستان.md")
        .expect("the story matches");
    let fragments: Vec<&str> = story.matches.iter().map(|m| m.fragment.as_str()).collect();
    assert!(
        fragments.contains(&"كتاب"),
        "heading fragment exact: {fragments:?}"
    );
    assert!(
        fragments.contains(&"ك\u{650}ت\u{640}\u{640}اب"),
        "diacritic/tatweel fragment exact: {fragments:?}"
    );
    assert!(
        story.matches.iter().any(|m| m.in_heading),
        "the heading match is marked"
    );
    assert!(story.heading_boost > 0.0);

    // Digits across scripts, and ZWNJ forms across files.
    assert_eq!(fx.ws.search("123").unwrap().hits.len(), 1);
    let zwnj = fx.ws.search("می رود").unwrap();
    assert_eq!(zwnj.hits.len(), 2, "می‌رود and میرود both match می رود");

    // Empty and unmatched queries are empty answers, not errors.
    assert!(fx.ws.search("").unwrap().hits.is_empty());
    assert!(fx.ws.search("نبود").unwrap().hits.is_empty());
}

#[test]
fn search_follows_the_vault_after_a_new_ingest() {
    let fx = Fx::new();
    let vault = fx.vault(&[("a.md", "یک کتاب\n")]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    assert!(fx.ws.search("دفتر").unwrap().hits.is_empty());

    // The cached index must not hide the new content after the next ingest.
    fs::write(vault.join("a.md"), "یک دفتر\n").unwrap();
    fx.ingest();
    let results = fx.ws.search("دفتر").unwrap();
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].matches[0].fragment, "دفتر");
    assert!(fx.ws.search("کتاب").unwrap().hits.is_empty());
}

// ---- story-aware filtering (DEC-021) ------------------------------------------------

use nie_app::{AppError, HumanJudgement, MembershipRole, MembershipTarget, StoreError, StoryId};

fn judgement() -> HumanJudgement {
    HumanJudgement::new("منوچهر", None).unwrap()
}

fn hit_paths(results: &nie_app::SearchResults) -> Vec<&str> {
    let mut paths: Vec<&str> = results.hits.iter().map(|hit| hit.path.as_str()).collect();
    paths.sort();
    paths
}

/// Three notes all containing کتاب; returns their document ids by path order
/// (a.md, b.md, c.md) after ingest.
fn three_notes(fx: &Fx) -> Vec<nie_app::DocumentId> {
    let vault = fx.vault(&[
        ("a.md", "# کاتب\nکتاب روی میز بود و او خواند.\n"),
        ("b.md", "# قاب\nکتاب دیگری هم اینجاست.\n"),
        ("c.md", "کتاب سوم بی‌ربط است.\n"),
    ]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    let results = fx.ws.search("کتاب").unwrap();
    assert_eq!(results.hits.len(), 3);
    ["a.md", "b.md", "c.md"]
        .iter()
        .map(|path| {
            results
                .hits
                .iter()
                .find(|hit| hit.path == *path)
                .unwrap()
                .document_id
        })
        .collect()
}

#[test]
fn story_filter_returns_only_current_members_and_annotates_hits() {
    let fx = Fx::new();
    let docs = three_notes(&fx);
    let kateb = fx.ws.create_story("کاتب", None, &judgement()).unwrap();
    let frame = fx.ws.create_story("قاب", None, &judgement()).unwrap();
    fx.ws
        .add_membership(
            kateb.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    // b.md joins through one of its blocks, as frame.
    let paragraph = fx
        .ws
        .document_blocks(docs[1])
        .unwrap()
        .into_iter()
        .find(|block| block.block_type == "paragraph")
        .expect("a paragraph block");
    fx.ws
        .add_membership(
            frame.id(),
            MembershipTarget::Block(paragraph.block_id),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();

    // Unfiltered: all three, annotated with their current memberships.
    let all = fx.ws.search("کتاب").unwrap();
    assert_eq!(hit_paths(&all), vec!["a.md", "b.md", "c.md"]);
    let a = all.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert_eq!(a.stories.len(), 1);
    assert_eq!(a.stories[0].label, "کاتب");
    assert_eq!(a.stories[0].role, MembershipRole::Primary);
    assert!(!a.stories[0].via_block);
    let b = all.hits.iter().find(|hit| hit.path == "b.md").unwrap();
    assert_eq!(b.stories.len(), 1);
    assert_eq!(b.stories[0].label, "قاب");
    assert_eq!(b.stories[0].role, MembershipRole::Frame);
    assert!(b.stories[0].via_block);
    assert!(
        b.matches.iter().any(|m| m.in_member_block),
        "the match inside the member block is marked"
    );
    let c = all.hits.iter().find(|hit| hit.path == "c.md").unwrap();
    assert!(c.stories.is_empty());

    // Filtered to one story: only its members, document- or block-level.
    let only_kateb = fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&only_kateb), vec!["a.md"]);
    assert_eq!(only_kateb.documents_searched, 1);
    let only_frame = fx
        .ws
        .search_filtered("کتاب", Some(frame.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&only_frame), vec!["b.md"]);

    // Role filter, alone and combined with a story.
    let frames = fx
        .ws
        .search_filtered("کتاب", None, Some(MembershipRole::Frame))
        .unwrap();
    assert_eq!(hit_paths(&frames), vec!["b.md"]);
    let none = fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), Some(MembershipRole::Frame))
        .unwrap();
    assert!(none.hits.is_empty());
    assert_eq!(none.documents_searched, 0);
}

#[test]
fn merged_stories_filter_together_and_superseded_memberships_never_include() {
    let fx = Fx::new();
    let docs = three_notes(&fx);
    let kateb = fx.ws.create_story("کاتب", None, &judgement()).unwrap();
    let frame = fx.ws.create_story("قاب", None, &judgement()).unwrap();
    let other = fx.ws.create_story("دیگر", None, &judgement()).unwrap();
    fx.ws
        .add_membership(
            kateb.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    fx.ws
        .add_membership(
            frame.id(),
            MembershipTarget::Document(docs[1]),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();
    let moved = fx
        .ws
        .add_membership(
            other.id(),
            MembershipTarget::Document(docs[2]),
            MembershipRole::Excerpt,
            &judgement(),
        )
        .unwrap();
    // A second member so the split keeps both branches non-empty (ST8/ST9).
    fx.ws
        .add_membership(
            other.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Parallel,
            &judgement(),
        )
        .unwrap();

    // Merged stories are one story for filtering: either id finds both members.
    fx.ws
        .merge_stories(kateb.id(), frame.id(), &judgement())
        .unwrap();
    for id in [kateb.id(), frame.id()] {
        let results = fx.ws.search_filtered("کتاب", Some(id), None).unwrap();
        assert_eq!(hit_paths(&results), vec!["a.md", "b.md"]);
    }

    // Split supersedes c.md's membership in `other`; it must not include it
    // there any more, only in the branch that received it.
    let (branch, _link) = fx
        .ws
        .split_story(other.id(), "شاخه", &[moved.id()], &judgement())
        .unwrap();
    let in_other = fx
        .ws
        .search_filtered("کتاب", Some(other.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&in_other), vec!["a.md"]);
    let in_branch = fx
        .ws
        .search_filtered("کتاب", Some(branch.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&in_branch), vec!["c.md"]);
}

#[test]
fn story_filter_sees_membership_changes_without_restart_and_rejects_unknown_story() {
    let fx = Fx::new();
    let docs = three_notes(&fx);
    let kateb = fx.ws.create_story("کاتب", None, &judgement()).unwrap();

    // Warm the index cache, then change membership: the next filtered search
    // must reflect it without a restart or a re-ingest.
    assert!(fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), None)
        .unwrap()
        .hits
        .is_empty());
    fx.ws
        .add_membership(
            kateb.id(),
            MembershipTarget::Document(docs[0]),
            MembershipRole::Primary,
            &judgement(),
        )
        .unwrap();
    let results = fx
        .ws
        .search_filtered("کتاب", Some(kateb.id()), None)
        .unwrap();
    assert_eq!(hit_paths(&results), vec!["a.md"]);

    let unknown = StoryId::parse("00000000-0000-0000-0000-000000000099").unwrap();
    assert!(matches!(
        fx.ws.search_filtered("کتاب", Some(unknown), None),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownStory(_)
        )))
    ));
}

// ---- entity and motif filtering (DEC-027) -------------------------------------------

use nie_app::{EntityId, EntityKind, MotifId, ReviewState, SearchFilters};

/// Three notes containing کتاب; a.md names ایرج (frontmatter character)
/// and the motif سایهٔ خط‌خطی (frontmatter + body). Extraction proposes
/// both; the author accepts both. Returns (entity, motif, doc ids).
fn accepted_entity_and_motif(fx: &Fx) -> (EntityId, MotifId, Vec<nie_app::DocumentId>) {
    let vault = fx.vault(&[
        (
            "a.md",
            "---\ncharacter: ایرج\nmotif: سایهٔ خط‌خطی\n---\n# کاتب\nکتاب روی میز بود و سایهٔ خط‌خطی روی دیوار افتاد.\n",
        ),
        ("b.md", "# قاب\nکتاب دیگری هم اینجاست و [[مشهد]] دور است.\n"),
        ("c.md", "کتاب سوم بی‌ربط است.\n"),
    ]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    let docs: Vec<_> = ["a.md", "b.md", "c.md"]
        .iter()
        .map(|path| {
            fx.ws
                .search("کتاب")
                .unwrap()
                .hits
                .iter()
                .find(|hit| hit.path == *path)
                .unwrap()
                .document_id
        })
        .collect();
    fx.ws.extract_entities().unwrap();
    let entity_candidate = fx
        .ws
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == "ایرج")
        .expect("ایرج proposed");
    let entity = fx
        .ws
        .accept_entity_candidate(entity_candidate.id, None, &judgement())
        .unwrap();
    let motif_candidate = fx
        .ws
        .motif_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.label.contains("سایه"))
        .expect("motif proposed");
    let motif = fx
        .ws
        .accept_motif_candidate(motif_candidate.id, None, &judgement())
        .unwrap();
    (entity.id(), motif.id(), docs)
}

#[test]
fn entity_and_motif_filters_return_only_documents_with_current_evidence() {
    let fx = Fx::new();
    let (entity, motif, docs) = accepted_entity_and_motif(&fx);

    // Unfiltered hits are annotated with accepted entities/motifs present
    // in the document's active revision.
    let all = fx.ws.search("کتاب").unwrap();
    let a = all.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert_eq!(a.entities.len(), 1);
    assert_eq!(a.entities[0].entity_id, entity);
    assert_eq!(a.entities[0].label, "ایرج");
    assert_eq!(a.entities[0].kind, EntityKind::Character);
    assert!(a.entities[0].mention_count >= 1);
    assert_eq!(a.motifs.len(), 1);
    assert_eq!(a.motifs[0].motif_id, motif);
    assert!(a.motifs[0].label.contains("سایه"));
    assert!(a.motifs[0].occurrence_count >= 1);
    let b = all.hits.iter().find(|hit| hit.path == "b.md").unwrap();
    assert!(
        b.entities.is_empty(),
        "مشهد is only a candidate, not accepted"
    );
    assert!(b.motifs.is_empty());

    // Each filter alone, and both together (AND).
    for filters in [
        SearchFilters {
            entity: Some(entity),
            ..SearchFilters::default()
        },
        SearchFilters {
            motif: Some(motif),
            ..SearchFilters::default()
        },
        SearchFilters {
            entity: Some(entity),
            motif: Some(motif),
            ..SearchFilters::default()
        },
    ] {
        let results = fx.ws.search_filtered_by("کتاب", &filters).unwrap();
        assert_eq!(hit_paths(&results), vec!["a.md"], "{filters:?}");
        assert_eq!(results.documents_searched, 1);
    }

    // Composition with a story filter is AND too.
    let story = fx.ws.create_story("قاب", None, &judgement()).unwrap();
    fx.ws
        .add_membership(
            story.id(),
            MembershipTarget::Document(docs[1]),
            MembershipRole::Frame,
            &judgement(),
        )
        .unwrap();
    let none = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                story: Some(story.id()),
                entity: Some(entity),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    assert!(none.hits.is_empty());
    assert_eq!(none.documents_searched, 0);
}

#[test]
fn entity_and_motif_filters_reject_unknown_ids_and_ignore_stale_evidence() {
    let fx = Fx::new();
    let (entity, motif, _docs) = accepted_entity_and_motif(&fx);

    let unknown_entity = EntityId::parse("00000000-0000-0000-0000-000000000099").unwrap();
    assert!(matches!(
        fx.ws.search_filtered_by(
            "کتاب",
            &SearchFilters {
                entity: Some(unknown_entity),
                ..SearchFilters::default()
            },
        ),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownEntity(_)
        )))
    ));
    let unknown_motif = MotifId::parse("00000000-0000-0000-0000-000000000099").unwrap();
    assert!(matches!(
        fx.ws.search_filtered_by(
            "کتاب",
            &SearchFilters {
                motif: Some(unknown_motif),
                ..SearchFilters::default()
            },
        ),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownMotif(_)
        )))
    ));

    // Edit a.md so the active revision no longer mentions ایرج or the
    // motif. The stored evidence names the old revision: it must not
    // include or annotate the document any more.
    let vault = fx.base.join("vault");
    fs::write(vault.join("a.md"), "# کاتب\nکتاب روی میز بود.\n").unwrap();
    fx.ingest();
    for filters in [
        SearchFilters {
            entity: Some(entity),
            ..SearchFilters::default()
        },
        SearchFilters {
            motif: Some(motif),
            ..SearchFilters::default()
        },
    ] {
        let results = fx.ws.search_filtered_by("کتاب", &filters).unwrap();
        assert!(results.hits.is_empty(), "stale evidence: {filters:?}");
        assert_eq!(results.documents_searched, 0);
    }
    let all = fx.ws.search("کتاب").unwrap();
    let a = all.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert!(a.entities.is_empty());
    assert!(a.motifs.is_empty());
}

#[test]
fn entity_filter_applies_before_the_hit_cap() {
    let fx = Fx::new();
    // Sixty notes match کتاب; only the last mentions ایرج. Without
    // filtering before the 50-hit cap it could be starved out.
    let mut files: Vec<(String, String)> = (0..60)
        .map(|n| (format!("n{n:02}.md"), "کتاب کتاب کتاب\n".to_string()))
        .collect();
    files.push((
        "z.md".to_string(),
        "---\ncharacter: ایرج\n---\nکتاب\n".to_string(),
    ));
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()))
        .collect();
    let vault = fx.vault(&refs);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    fx.ws.extract_entities().unwrap();
    let candidate = fx
        .ws
        .entity_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .find(|candidate| candidate.name == "ایرج")
        .expect("ایرج proposed");
    let entity = fx
        .ws
        .accept_entity_candidate(candidate.id, None, &judgement())
        .unwrap();
    let results = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                entity: Some(entity.id()),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    assert_eq!(hit_paths(&results), vec!["z.md"]);
    assert_eq!(results.documents_searched, 1);
}

// ---- source, relation-type, date and review-state filters (DEC-031) ----------------

use nie_app::ReviewFilter;

#[test]
fn source_date_and_review_filters_compose() {
    let fx = Fx::new();
    let vault = fx.base.join("vault");
    fs::create_dir_all(vault.join("Stories")).unwrap();
    fs::create_dir_all(vault.join("Notes")).unwrap();
    fs::write(
        vault.join("Stories/a.md"),
        "کتاب کهنه و [[مشهد]] در آن بود.\n",
    )
    .unwrap();
    fs::write(vault.join("Notes/b.md"), "کتاب تازه روی قفسه ماند.\n").unwrap();
    fs::write(vault.join("c.md"), "کتاب ریشه زیر درخت افتاد.\n").unwrap();
    // a.md was last modified at a known instant; the others are new.
    let old_ms = 1_700_000_000_000i64;
    fs::File::options()
        .write(true)
        .open(vault.join("Stories/a.md"))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_millis(old_ms as u64))
        .unwrap();
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    // Extraction proposes مشهد from a.md only: a.md alone awaits review.
    fx.ws.extract_entities().unwrap();

    let values = fx.ws.search_filter_values().unwrap();
    assert_eq!(values.sources, vec![".", "Notes", "Stories"]);
    assert!(values.relation_types.is_empty());

    let by = |filters: SearchFilters| {
        hit_paths(&fx.ws.search_filtered_by("کتاب", &filters).unwrap())
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        by(SearchFilters {
            source: Some("Stories".to_string()),
            ..SearchFilters::default()
        }),
        vec!["Stories/a.md".to_string()]
    );
    assert_eq!(
        by(SearchFilters {
            source: Some(".".to_string()),
            ..SearchFilters::default()
        }),
        vec!["c.md".to_string()],
        "the vault root is a source of its own"
    );
    assert_eq!(
        by(SearchFilters {
            modified_from_ms: Some(old_ms - 1),
            modified_to_ms: Some(old_ms + 1),
            ..SearchFilters::default()
        }),
        vec!["Stories/a.md".to_string()]
    );
    assert_eq!(
        by(SearchFilters {
            modified_from_ms: Some(old_ms + 1),
            ..SearchFilters::default()
        }),
        vec!["Notes/b.md".to_string(), "c.md".to_string()]
    );
    assert_eq!(
        by(SearchFilters {
            review: Some(ReviewFilter::Pending),
            ..SearchFilters::default()
        }),
        vec!["Stories/a.md".to_string()]
    );
    assert_eq!(
        by(SearchFilters {
            review: Some(ReviewFilter::None),
            ..SearchFilters::default()
        }),
        vec!["Notes/b.md".to_string(), "c.md".to_string()]
    );
    // All of them together are AND.
    assert_eq!(
        by(SearchFilters {
            source: Some("Stories".to_string()),
            review: Some(ReviewFilter::Pending),
            modified_to_ms: Some(old_ms + 1),
            ..SearchFilters::default()
        }),
        vec!["Stories/a.md".to_string()]
    );
    assert!(by(SearchFilters {
        source: Some("Notes".to_string()),
        review: Some(ReviewFilter::Pending),
        ..SearchFilters::default()
    })
    .is_empty());

    // Hits say whether review is still owed on them.
    let all = fx.ws.search("کتاب").unwrap();
    let a = all
        .hits
        .iter()
        .find(|hit| hit.path == "Stories/a.md")
        .unwrap();
    assert!(a.pending_review);
    let b = all
        .hits
        .iter()
        .find(|hit| hit.path == "Notes/b.md")
        .unwrap();
    assert!(!b.pending_review);

    // Unknown source and an inverted range are refused, never empty.
    assert!(matches!(
        fx.ws.search_filtered_by(
            "کتاب",
            &SearchFilters {
                source: Some("Nowhere".to_string()),
                ..SearchFilters::default()
            },
        ),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownSource(_)
        )))
    ));
    assert!(matches!(
        fx.ws.search_filtered_by(
            "کتاب",
            &SearchFilters {
                modified_from_ms: Some(old_ms + 1),
                modified_to_ms: Some(old_ms - 1),
                ..SearchFilters::default()
            },
        ),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::InvalidSearchFilter(_)
        )))
    ));
}

/// A fake Ollama answering every generate request with `response`.
fn fake_generate_ollama(response: &'static str) -> String {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut buffer = [0u8; 4096];
            let mut body_len = None;
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        request.extend_from_slice(&buffer[..n]);
                        if body_len.is_none() {
                            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                                let head = String::from_utf8_lossy(&request[..end]).to_lowercase();
                                body_len = head
                                    .lines()
                                    .find_map(|line| line.strip_prefix("content-length:"))
                                    .and_then(|value| value.trim().parse::<usize>().ok())
                                    .map(|len| end + 4 + len);
                            }
                        }
                        if body_len.is_some_and(|total| request.len() >= total) {
                            break;
                        }
                    }
                }
            }
            let body = format!(
                "{{\"response\":{},\"done\":true}}",
                serde_json::to_string(response).unwrap()
            );
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes());
            let _ = stream.flush();
        }
    });
    address
}

#[test]
fn relation_type_filter_uses_accepted_relations_with_current_evidence() {
    let fx = Fx::new();
    let vault = fx.vault(&[
        ("a.md", "کتاب ایرج در تهران زندگی می‌کرد.\n"),
        ("b.md", "کتاب دیگری بی‌ربط ماند.\n"),
    ]);
    fx.ws.switch_vault(&vault).unwrap();
    fx.ingest();
    let address = fake_generate_ollama(
        r#"{"entities":[],"relations":[{"subject":"ایرج","predicate":"زندگی می‌کند در","object":"تهران","evidence":"ایرج در تهران زندگی می‌کرد"}]}"#,
    );
    fx.ws.change_ollama_address(Some(address)).unwrap();
    fx.ws
        .change_ollama_model(Some("fake-model".to_string()))
        .unwrap();
    fx.ws.extract_entities().unwrap();

    // A pending candidate's predicate is not a filterable relation type.
    assert!(matches!(
        fx.ws.search_filtered_by(
            "کتاب",
            &SearchFilters {
                relation_type: Some("زندگی می‌کند در".to_string()),
                ..SearchFilters::default()
            },
        ),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownRelationType(_)
        )))
    ));

    let candidate = fx
        .ws
        .relation_candidates(Some(ReviewState::Unreviewed))
        .unwrap()
        .into_iter()
        .next()
        .expect("relation proposed");
    fx.ws
        .accept_relation_candidate(candidate.id, Some("ساکن است در".to_string()), &judgement())
        .unwrap();

    let values = fx.ws.search_filter_values().unwrap();
    assert_eq!(values.relation_types, vec!["ساکن است در"]);
    let results = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                relation_type: Some("ساکن است در".to_string()),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    assert_eq!(hit_paths(&results), vec!["a.md"]);
    assert_eq!(results.hits[0].relations.len(), 1);
    assert_eq!(results.hits[0].relations[0].subject, "ایرج");
    assert_eq!(results.hits[0].relations[0].predicate, "ساکن است در");
    assert_eq!(results.hits[0].relations[0].object, "تهران");
    assert!(results.hits[0].relations[0].evidence_count >= 1);
    // The pre-edit predicate no longer names an accepted relation type.
    assert!(matches!(
        fx.ws.search_filtered_by(
            "کتاب",
            &SearchFilters {
                relation_type: Some("زندگی می‌کند در".to_string()),
                ..SearchFilters::default()
            },
        ),
        Err(WorkspaceError::App(AppError::Store(
            StoreError::UnknownRelationType(_)
        )))
    ));

    // Edit the evidence away: stale evidence neither includes nor annotates.
    fs::write(vault.join("a.md"), "کتاب ایرج رفت.\n").unwrap();
    fx.ingest();
    let results = fx
        .ws
        .search_filtered_by(
            "کتاب",
            &SearchFilters {
                relation_type: Some("ساکن است در".to_string()),
                ..SearchFilters::default()
            },
        )
        .unwrap();
    assert!(results.hits.is_empty());
    let all = fx.ws.search("کتاب").unwrap();
    let a = all.hits.iter().find(|hit| hit.path == "a.md").unwrap();
    assert!(a.relations.is_empty());
}
