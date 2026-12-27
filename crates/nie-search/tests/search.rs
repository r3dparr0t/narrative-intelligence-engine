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
