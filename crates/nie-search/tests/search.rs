//! Lexical search invariants (ARCHITECTURE §2.7, DEC-017): ZWNJ forms find each other,
//! Arabic-script variants and digits match through normalization, and every match carries
//! the exact original fragment as evidence (contract M2/M6).

use std::ops::Range;

use nie_domain::{DecodedSource, DocumentId, Fidelity, RawSource, RevisionId};
use nie_search::{InvertedIndex, SearchBackend, SearchDocument, SearchResults};

const ZWNJ: char = '\u{200c}';

fn document(path: &str, text: &str) -> SearchDocument {
    SearchDocument {
        document_id: DocumentId::from_uuid(uuid::Uuid::new_v4()),
        revision_id: RevisionId::from_uuid(uuid::Uuid::new_v4()),
        path: path.to_string(),
        title: None,
        source: DecodedSource::decode(RawSource::new(text.as_bytes().to_vec())).unwrap(),
        heading_ranges: Vec::new(),
    }
}

fn index(documents: Vec<SearchDocument>) -> InvertedIndex {
    InvertedIndex::build(documents).unwrap()
}

fn paths(results: &SearchResults) -> Vec<&str> {
    results.hits.iter().map(|hit| hit.path.as_str()).collect()
}

#[test]
fn zwnj_space_and_joined_forms_all_find_each_other() {
    let zwnj = format!("او می{ZWNJ}رود خانه");
    let index = index(vec![
        document("zwnj.md", &zwnj),
        document("space.md", "او می رود خانه"),
        document("joined.md", "او میرود خانه"),
        document("other.md", "او می‌ماند خانه"),
    ]);
    for query in [
        format!("می{ZWNJ}رود"),
        "می رود".to_string(),
        "میرود".to_string(),
    ] {
        let results = index.search(&query);
        let mut found = paths(&results);
        found.sort_unstable();
        assert_eq!(
            found,
            vec!["joined.md", "space.md", "zwnj.md"],
            "query {query:?} must find all three spellings"
        );
    }
}

#[test]
fn arabic_variants_and_digits_match_across_scripts() {
    // Document side: Persian letters, ASCII digits. Query side: Arabic ي/ك, Persian digits.
    let index = index(vec![
        document("a.md", "یک کتاب و 123 صفحه"),
        document("b.md", "يك كتاب و ۱۲۳ صفحه"), // Arabic Yeh/Kaf, Persian digits
        document("c.md", "چیزی دیگر"),
    ]);
    for query in ["يك كتاب", "یک کتاب", "۱۲۳", "123", "١٢٣"] {
        let results = index.search(query);
        let mut found = paths(&results);
        found.sort_unstable();
        assert_eq!(found, vec!["a.md", "b.md"], "query {query:?}");
    }
}

#[test]
fn a_match_carries_the_exact_original_fragment() {
    // كِتــاب: Arabic Kaf, kasra, tatweel — the fragment must keep all of it.
    let original = "او ك\u{650}ت\u{640}\u{640}اب را خواند";
    let index = index(vec![document("a.md", original)]);
    let results = index.search("کتاب");
    assert_eq!(results.hits.len(), 1);
    let hit = &results.hits[0];
    assert_eq!(hit.matches.len(), 1);
    let m = &hit.matches[0];
    assert_eq!(m.fragment, "ك\u{650}ت\u{640}\u{640}اب");
    assert_eq!(m.fidelity, Fidelity::Collapsed);
    // The fragment is exactly the source text at the decoded ranges, and the context
    // highlights that same fragment.
    let decoded: String = m
        .decoded_ranges
        .iter()
        .map(|range: &Range<u64>| &original[range.start as usize..range.end as usize])
        .collect();
    assert_eq!(decoded, m.fragment);
    assert_eq!(
        &m.context[m.fragment_start as usize..m.fragment_end as usize],
        m.fragment
    );
    assert!(
        m.context.contains("خواند"),
        "context shows the surroundings"
    );
    assert!(!m.raw_ranges.is_empty(), "raw evidence ranges are present");
}

#[test]
fn ranking_is_deterministic_and_heading_matches_boost() {
    let mut headed = document("headed.md", "# کتاب\nمتن ساده\n");
    // The heading title range in decoded bytes: after "# ".
    let start = "# ".len() as u64;
    headed.heading_ranges.push(start..start + "کتاب".len() as u64);
    let index = index(vec![
        document("body.md", "کتاب کتاب"),
        headed,
        document("once.md", "یک کتاب"),
    ]);
    let first = index.search("کتاب");
    let second = index.search("کتاب");
    assert_eq!(paths(&first), paths(&second), "same query, same order");
    // Two body occurrences (2/3) saturate below one heading occurrence (weight 3: 3/4).
    assert_eq!(first.hits[0].path, "headed.md");
    let headed_hit = &first.hits[0];
    assert!(headed_hit.heading_boost > 0.0);
    assert!(headed_hit.matches[0].in_heading);
    for hit in &first.hits {
        assert!(
            (hit.score - (hit.lexical_score + hit.heading_boost)).abs() < 1e-9,
            "score is the transparent sum of its parts"
        );
    }
    // Scores descend; ties would break by path.
    assert!(first
        .hits
        .windows(2)
        .all(|pair| pair[0].score >= pair[1].score));
}

#[test]
fn empty_and_unmatched_queries_return_no_hits() {
    let index = index(vec![document("a.md", "یک کتاب")]);
    for query in ["", "   ", "؟؟؟", "نبود"] {
        let results = index.search(query);
        assert!(results.hits.is_empty(), "query {query:?}");
        assert_eq!(results.documents_searched, 1);
    }
    let empty = InvertedIndex::build(Vec::new()).unwrap();
    assert!(empty.search("کتاب").hits.is_empty());
    assert_eq!(empty.document_count(), 0);
}

#[test]
fn multi_word_queries_need_every_word() {
    let index = index(vec![
        document("both.md", "کتاب خوب است"),
        document("one.md", "کتاب بد است"),
    ]);
    let results = index.search("کتاب خوب");
    assert_eq!(paths(&results), vec!["both.md"]);
    // Arabic-script spelling of the same query finds it too.
    let results = index.search("كتاب خوب");
    assert_eq!(paths(&results), vec!["both.md"]);
}

#[test]
fn matches_per_document_are_capped_but_counted() {
    let text = "کتاب ".repeat(20);
    let index = index(vec![document("many.md", &text)]);
    let results = index.search("کتاب");
    let hit = &results.hits[0];
    assert_eq!(hit.match_count, 20);
    assert_eq!(hit.matches.len(), nie_search::MAX_MATCHES_PER_DOCUMENT);
}

#[test]
fn latin_case_is_folded_but_the_fragment_is_exact() {
    let index = index(vec![document("a.md", "The Ruriden Buddhas")]);
    let results = index.search("ruriden");
    assert_eq!(results.hits.len(), 1);
    assert_eq!(results.hits[0].matches[0].fragment, "Ruriden");
    assert_eq!(results.hits[0].matches[0].fidelity, Fidelity::Exact);
}

#[test]
fn filtered_search_applies_the_filter_before_the_hit_cap() {
    // 60 documents match; the only eligible one would rank past the cap
    // unfiltered, so a post-filter would starve it (DEC-021).
    let mut documents: Vec<SearchDocument> = (0..59)
        .map(|n| document(&format!("doc{n:02}.md"), "کتاب کتاب کتاب"))
        .collect();
    let eligible = document("eligible.md", "کتاب");
    let eligible_id = eligible.document_id;
    documents.push(eligible);
    let index = index(documents);
    assert_eq!(index.search("کتاب").hits.len(), nie_search::MAX_HITS);

    let only: std::collections::BTreeSet<DocumentId> = [eligible_id].into_iter().collect();
    let results = index.search_filtered("کتاب", Some(&only));
    assert_eq!(paths(&results), vec!["eligible.md"]);
    assert_eq!(results.documents_searched, 1);

    // No filter is the unfiltered search, unchanged.
    let unfiltered = index.search_filtered("کتاب", None);
    assert_eq!(unfiltered.hits.len(), nie_search::MAX_HITS);
    assert_eq!(unfiltered.documents_searched, 60);
}

// ---- semantic retrieval (DEC-025) -------------------------------------------------------

fn chunk(path: &str, fragment: &str, vector: Vec<f32>) -> nie_search::EmbeddedChunk {
    nie_search::EmbeddedChunk {
        document_id: DocumentId::from_uuid(uuid::Uuid::new_v4()),
        revision_id: RevisionId::from_uuid(uuid::Uuid::new_v4()),
        path: path.to_string(),
        title: None,
        fragment: fragment.to_string(),
        raw_start: 0,
        raw_end: fragment.len() as u64,
        decoded_start: 0,
        decoded_end: fragment.len() as u64,
        in_heading: false,
        vector,
    }
}

#[test]
fn cosine_ranking_orders_by_similarity_and_shows_exact_fragments() {
    let near = chunk("سایه.md", "سایهٔ خط‌خطی روی دیوار افتاد.", vec![1.0, 0.0]);
    let middle = chunk("میانه.md", "نیمه‌روشن بود.", vec![1.0, 1.0]);
    let far = chunk("دریا.md", "دریا آرام بود.", vec![0.0, 1.0]);
    let opposite = chunk("وارونه.md", "برعکس.", vec![-1.0, 0.0]);
    let chunks = vec![far, opposite, middle, near];
    let hits = nie_search::semantic_hits(&[1.0, 0.0], &chunks, None);
    let order: Vec<&str> = hits.iter().map(|hit| hit.path.as_str()).collect();
    // Orthogonal and opposite chunks are not hits at all; the score is the cosine.
    assert_eq!(order, vec!["سایه.md", "میانه.md"]);
    assert!((hits[0].score - 1.0).abs() < 1e-9);
    assert_eq!(hits[0].semantic_score, Some(hits[0].score));
    assert_eq!(hits[0].lexical_score, 0.0);
    assert_eq!(hits[0].matches[0].fragment, "سایهٔ خط‌خطی روی دیوار افتاد.");
    assert_eq!(hits[0].matches[0].context, hits[0].matches[0].fragment);
    // A zero query vector and a dimension mismatch rank nothing, never guess.
    assert!(nie_search::semantic_hits(&[0.0, 0.0], &chunks, None).is_empty());
    assert!(nie_search::semantic_hits(&[1.0, 0.0, 0.0], &chunks, None).is_empty());
    assert_eq!(
        nie_search::cosine_similarity(&[1.0, 0.0], &[0.0, 0.0]),
        None
    );
}

#[test]
fn semantic_hits_group_chunks_by_document_and_respect_the_eligible_set() {
    let document_id = DocumentId::from_uuid(uuid::Uuid::new_v4());
    let mut first = chunk("الف.md", "بخش یک", vec![1.0, 0.1]);
    first.document_id = document_id;
    let mut second = chunk("الف.md", "بخش دو", vec![0.9, 0.2]);
    second.document_id = document_id;
    second.raw_start = 100;
    second.raw_end = 100 + second.fragment.len() as u64;
    second.decoded_start = second.raw_start;
    second.decoded_end = second.raw_end;
    let other = chunk("ب.md", "سند دیگر", vec![1.0, 0.0]);
    let chunks = vec![first, second, other];
    let hits = nie_search::semantic_hits(&[1.0, 0.0], &chunks, None);
    assert_eq!(hits.len(), 2);
    let grouped = hits.iter().find(|hit| hit.path == "الف.md").unwrap();
    assert_eq!(grouped.match_count, 2);
    assert_eq!(grouped.matches.len(), 2);
    // The eligible set filters before the cap, like lexical story filtering.
    let eligible: std::collections::BTreeSet<DocumentId> = [document_id].into_iter().collect();
    let hits = nie_search::semantic_hits(&[1.0, 0.0], &chunks, Some(&eligible));
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "الف.md");
}

#[test]
fn hybrid_fusion_ranks_a_document_in_both_lists_first_and_keeps_score_parts() {
    let lexical = index(vec![
        document("both.md", "کتاب و سایه"),
        document("lexical.md", "کتاب کتاب کتاب"),
        document("semantic.md", "چیزی دیگر"),
    ])
    .search("کتاب");
    let both_id = lexical
        .hits
        .iter()
        .find(|hit| hit.path == "both.md")
        .unwrap()
        .document_id;
    let semantic_id = DocumentId::from_uuid(uuid::Uuid::new_v4());
    let mut both_chunk = chunk("both.md", "کتاب و سایه", vec![1.0, 0.0]);
    both_chunk.document_id = both_id;
    let mut semantic_chunk = chunk("semantic.md", "چیزی دیگر", vec![0.8, 0.6]);
    semantic_chunk.document_id = semantic_id;
    let semantic = nie_search::semantic_hits(&[1.0, 0.0], &[both_chunk, semantic_chunk], None);
    let fused = nie_search::fuse_hybrid(lexical, semantic);
    assert_eq!(fused.hits[0].path, "both.md", "in both lists, fused first");
    assert!(fused.hits[0].lexical_score > 0.0);
    assert_eq!(fused.hits[0].semantic_score, Some(1.0));
    // The fused score is reciprocal-rank, not a merge of the two score scales.
    assert!(fused.hits[0].score < 0.1, "{}", fused.hits[0].score);
    let semantic_only = fused
        .hits
        .iter()
        .find(|hit| hit.path == "semantic.md")
        .unwrap();
    assert_eq!(semantic_only.lexical_score, 0.0);
    assert!(semantic_only.semantic_score.is_some());
    assert_eq!(fused.documents_searched, 3);
}
