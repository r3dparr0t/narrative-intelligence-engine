//! Parser contract tests: B2 (total coverage), B3 (well-formed tree), B4 (malformed input is
//! reported, nothing dropped), B5 (no Obsidian syntax inside code), B6 (deterministic).

use std::time::{Duration, Instant};

use nie_domain::{
    Block, BlockKind as K, DecodedSource, DiagnosticKind, ParsedDocument, RawSource, UnparsedReason,
};
use nie_ingest::{parse, ParserConfig};
use proptest::prelude::*;

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

// ---- harness --------------------------------------------------------------------------

fn parse_bytes(bytes: &[u8]) -> (DecodedSource, ParsedDocument) {
    let source = DecodedSource::decode(RawSource::new(bytes.to_vec())).expect("decodable fixture");
    let doc = parse(&source, &ParserConfig::default()).expect("parser must not fail");
    (source, doc)
}

fn parse_text(text: &str) -> (DecodedSource, ParsedDocument) {
    parse_bytes(text.as_bytes())
}

fn kind_name(kind: &K) -> String {
    match kind {
        K::Preamble => "Preamble".into(),
        K::Frontmatter { .. } => "Frontmatter".into(),
        K::Heading { level, .. } => format!("Heading{level}"),
        K::Paragraph => "Paragraph".into(),
        K::ListItem => "ListItem".into(),
        K::Quote => "Quote".into(),
        K::CodeBlock { info } => format!("Code({info})"),
        K::ThematicBreak => "Thematic".into(),
        K::Blank => "Blank".into(),
        K::Unparsed(UnparsedReason::UnterminatedFrontmatter) => "Unparsed(Frontmatter)".into(),
        K::Unparsed(UnparsedReason::UnterminatedFence) => "Unparsed(Fence)".into(),
        K::Wikilink(w) => format!(
            "link:{}|{}|{}|{}",
            w.target,
            w.heading.as_deref().unwrap_or(""),
            w.block.as_deref().unwrap_or(""),
            w.alias.as_deref().unwrap_or("")
        ),
        K::Embed(w) => format!(
            "embed:{}|{}|{}|{}",
            w.target,
            w.heading.as_deref().unwrap_or(""),
            w.block.as_deref().unwrap_or(""),
            w.alias.as_deref().unwrap_or("")
        ),
        K::Tag { name } => format!("tag:{name}"),
        K::BlockReference { id } => format!("ref:{id}"),
    }
}

/// (kind, exact text of the span) for each top-level block. The preamble has no text form.
fn outline(source: &DecodedSource, doc: &ParsedDocument) -> Vec<(String, String)> {
    doc.tree()
        .blocks()
        .iter()
        .map(|b| {
            let text = if matches!(b.kind(), K::Preamble) {
                "<BOM>".to_string()
            } else {
                source.text_of_raw(b.span()).unwrap().to_string()
            };
            (kind_name(b.kind()), text)
        })
        .collect()
}

fn o(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items.iter().map(|(k, t)| (k.to_string(), t.to_string())).collect()
}

/// (kind, span text) of the inline children of the block at `index`.
fn inline(source: &DecodedSource, doc: &ParsedDocument, index: usize) -> Vec<(String, String)> {
    doc.tree().blocks()[index]
        .children()
        .iter()
        .map(|c| (kind_name(c.kind()), source.text_of_raw(c.span()).unwrap().to_string()))
        .collect()
}

fn block_text<'a>(source: &'a DecodedSource, block: &Block) -> &'a str {
    source.text_of_raw(block.span()).unwrap()
}

fn concat_top_level(source: &DecodedSource, doc: &ParsedDocument) -> Vec<u8> {
    let mut out = Vec::new();
    for b in doc.tree().blocks() {
        out.extend_from_slice(source.bytes_of_raw(b.span()).unwrap());
    }
    out
}

// ---- block structure ------------------------------------------------------------------

#[test]
fn blocks_split_a_plain_document_and_keep_their_terminators() {
    let text = "# Title\n\nFirst para line1\nline2\n\n- item one\n  cont\n- item two\n\n> quote\n> more\n\n---\n";
    let (s, d) = parse_text(text);
    assert_eq!(
        outline(&s, &d),
        o(&[
            ("Heading1", "# Title\n"),
            ("Blank", "\n"),
            ("Paragraph", "First para line1\nline2\n"),
            ("Blank", "\n"),
            ("ListItem", "- item one\n  cont\n"),
            ("ListItem", "- item two\n"),
            ("Blank", "\n"),
            ("Quote", "> quote\n> more\n"),
            ("Blank", "\n"),
            ("Thematic", "---\n"),
        ])
    );
    if let K::Heading { title, .. } = d.tree().blocks()[0].kind() {
        assert_eq!(s.text_of_raw(*title).unwrap(), "Title");
    } else {
        panic!("first block must be a heading");
    }
}

#[test]
fn headings_follow_atx_rules() {
    let (s, d) = parse_text("####### seven\n\n#tag line\n\n## Closed ##\n\n#\n\n### Persian عنوان\n");
    let kinds: Vec<String> = outline(&s, &d).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        kinds,
        vec!["Paragraph", "Blank", "Paragraph", "Blank", "Heading2", "Blank", "Heading1", "Blank", "Heading3"]
    );
    // "#tag" has no space after the hash: a paragraph with a tag, not a heading.
    assert_eq!(inline(&s, &d, 2), vec![("tag:tag".to_string(), "#tag".to_string())]);

    let title = |i: usize| match d.tree().blocks()[i].kind() {
        K::Heading { title, .. } => s.text_of_raw(*title).unwrap().to_string(),
        other => panic!("not a heading: {other:?}"),
    };
    assert_eq!(title(4), "Closed", "closing hashes are not part of the title");
    assert_eq!(title(6), "", "an empty heading has an empty title");
    assert_eq!(title(8), "Persian عنوان");
}

#[test]
fn setext_underlines_are_not_headings_a_dash_line_is_a_thematic_break() {
    let (s, d) = parse_text("Title\n---\nafter\n");
    assert_eq!(
        outline(&s, &d),
        o(&[("Paragraph", "Title\n"), ("Thematic", "---\n"), ("Paragraph", "after\n")])
    );
}

#[test]
fn thematic_breaks_and_blank_runs() {
    let (s, d) = parse_text("a\n\n\n   \n***\n___\n- - -\nb\n");
    assert_eq!(
        outline(&s, &d),
        o(&[
            ("Paragraph", "a\n"),
            ("Blank", "\n\n   \n"),
            ("Thematic", "***\n"),
            ("Thematic", "___\n"),
            ("Thematic", "- - -\n"),
            ("Paragraph", "b\n"),
        ])
    );
}

#[test]
fn list_items_with_continuations() {
    let (s, d) = parse_text("* a\n+ b\n1. c\n2) d\n- e\n  - nested\n- f\n-notalist\n");
    assert_eq!(
        outline(&s, &d),
        o(&[
            ("ListItem", "* a\n"),
            ("ListItem", "+ b\n"),
            ("ListItem", "1. c\n"),
            ("ListItem", "2) d\n"),
            ("ListItem", "- e\n  - nested\n"),
            ("ListItem", "- f\n"),
            ("Paragraph", "-notalist\n"),
        ])
    );
    let (s, d) = parse_text("- \n");
    assert_eq!(outline(&s, &d), o(&[("ListItem", "- \n")]));
}

#[test]
fn a_new_block_interrupts_a_paragraph() {
    let (s, d) = parse_text("text\n# H\nmore\n> q\n- i\n```\nc\n```\nend\n");
    let kinds: Vec<String> = outline(&s, &d).into_iter().map(|(k, _)| k).collect();
    assert_eq!(kinds, vec!["Paragraph", "Heading1", "Paragraph", "Quote", "ListItem", "Code()", "Paragraph"]);
}

// ---- code fences (B5) -----------------------------------------------------------------

#[test]
fn fenced_code_is_opaque() {
    let text = "```rust\nlet x = [[y]]; #tag ^ref\n---\n```\nafter\n";
    let (s, d) = parse_text(text);
    assert_eq!(
        outline(&s, &d),
        o(&[("Code(rust)", "```rust\nlet x = [[y]]; #tag ^ref\n---\n```\n"), ("Paragraph", "after\n")])
    );
    assert!(d.tree().blocks()[0].children().is_empty(), "nothing inside code is interpreted");
}

#[test]
fn wikilink_in_code_block_not_a_link() {
    for text in ["```\n[[x]]\n```\n", "~~~\n[[x]]\n~~~\n", "```\n[[x]]\n"] {
        let (_, d) = parse_text(text);
        for b in d.tree().blocks() {
            assert!(b.children().is_empty(), "children found in {text:?}");
        }
    }
}

#[test]
fn fence_closing_rules() {
    // A shorter run does not close; a longer or equal run does; trailing spaces are fine.
    let (s, d) = parse_text("````\n```\nstill code\n````  \nafter\n");
    assert_eq!(
        outline(&s, &d),
        o(&[("Code()", "````\n```\nstill code\n````  \n"), ("Paragraph", "after\n")])
    );
    // Tilde fences, and a backtick fence whose info contains a backtick is not a fence.
    let (s, d) = parse_text("~~~ txt\nx\n~~~\n``` a`b\n");
    assert_eq!(outline(&s, &d), o(&[("Code(txt)", "~~~ txt\nx\n~~~\n"), ("Paragraph", "``` a`b\n")]));
    // Up to three spaces of indentation are allowed, four are not.
    let (s, d) = parse_text("   ```\n   x\n   ```\n");
    assert_eq!(outline(&s, &d)[0].0, "Code()");
    let (s, d) = parse_text("    ```\n");
    assert_eq!(outline(&s, &d)[0].0, "Paragraph");
}

// ---- frontmatter ----------------------------------------------------------------------

#[test]
fn alias_frontmatter_fields_have_exact_value_spans() {
    let text = "---\ntitle: \"Old Story\"\naliases:\n  - علی\n  - 'می\u{200C}رود'\ntags: [داستانک, fiction]\ndraft: true\n---\nbody\n";
    let (s, d) = parse_text(text);
    let tops = d.tree().blocks();
    assert_eq!(kind_name(tops[0].kind()), "Frontmatter");
    assert_eq!(block_text(&s, &tops[0]), &text[..text.len() - "body\n".len()]);
    assert_eq!(outline(&s, &d)[1], ("Paragraph".to_string(), "body\n".to_string()));

    let K::Frontmatter { fields } = tops[0].kind() else { panic!("frontmatter expected") };
    let got: Vec<(String, Vec<String>)> = fields
        .iter()
        .map(|f| (f.key.clone(), f.values.iter().map(|v| v.text.clone()).collect()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("title".to_string(), vec!["Old Story".to_string()]),
            ("aliases".to_string(), vec!["علی".to_string(), "می\u{200C}رود".to_string()]),
            ("tags".to_string(), vec!["داستانک".to_string(), "fiction".to_string()]),
            ("draft".to_string(), vec!["true".to_string()]),
        ]
    );
    for f in fields {
        assert_eq!(s.text_of_raw(f.key_span).unwrap(), f.key);
        for v in &f.values {
            assert_eq!(s.text_of_raw(v.span).unwrap(), v.text, "value span must hold exactly the value text");
        }
    }
}

#[test]
fn frontmatter_only_at_the_start_and_other_shapes() {
    let (s, d) = parse_text("\n---\na: b\n---\n");
    assert_eq!(
        outline(&s, &d),
        o(&[("Blank", "\n"), ("Thematic", "---\n"), ("Paragraph", "a: b\n"), ("Thematic", "---\n")])
    );
    let (s, d) = parse_text("---\n---\nbody\n");
    assert_eq!(outline(&s, &d), o(&[("Frontmatter", "---\n---\n"), ("Paragraph", "body\n")]));
    let (s, d) = parse_text("---\naliases:\n- a\n- b\n...\nbody\n");
    let K::Frontmatter { fields } = d.tree().blocks()[0].kind() else { panic!() };
    assert_eq!(fields[0].values.iter().map(|v| v.text.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
    assert_eq!(outline(&s, &d)[1].0, "Paragraph");
}

#[test]
fn broken_frontmatter_is_unparsed_with_diagnostic() {
    let text = "---\ntitle: x\n#comment\n\nRest of the story with [[link]]\n";
    let (s, d) = parse_text(text);
    assert_eq!(
        outline(&s, &d),
        o(&[
            ("Unparsed(Frontmatter)", "---\ntitle: x\n#comment\n"),
            ("Blank", "\n"),
            ("Paragraph", "Rest of the story with [[link]]\n"),
        ])
    );
    assert_eq!(inline(&s, &d, 2).len(), 1, "the rest of the document is still parsed");
    assert!(d.tree().blocks()[0].children().is_empty());
    assert_eq!(d.diagnostics().len(), 1);
    assert_eq!(d.diagnostics()[0].kind, DiagnosticKind::UnterminatedFrontmatter);
    assert_eq!(d.diagnostics()[0].span, d.tree().blocks()[0].span());

    // Without a blank line the whole file is the broken region.
    let (s, d) = parse_text("---\nonly\n");
    assert_eq!(outline(&s, &d), o(&[("Unparsed(Frontmatter)", "---\nonly\n")]));
}

#[test]
fn unterminated_fence_is_unparsed_with_diagnostic() {
    let (s, d) = parse_text("intro\n\n```py\ncode [[x]]\n\nmore #tag");
    assert_eq!(
        outline(&s, &d),
        o(&[
            ("Paragraph", "intro\n"),
            ("Blank", "\n"),
            ("Unparsed(Fence)", "```py\ncode [[x]]\n\nmore #tag"),
        ])
    );
    assert!(d.tree().blocks()[2].children().is_empty());
    assert_eq!(d.diagnostics().len(), 1);
    assert_eq!(d.diagnostics()[0].kind, DiagnosticKind::UnterminatedFence);
    assert_eq!(d.diagnostics()[0].span, d.tree().blocks()[2].span());
}

// ---- inline constructs ----------------------------------------------------------------

#[test]
fn wikilinks_and_embeds_are_parsed_with_their_parts() {
    let text = "See [[Note]] and [[Note|alias]] and [[Note#Head]] and [[Note#^blk]] and [[Note#Head#^blk|al]] and ![[img.png]] and [[#Same]].\n";
    let (s, d) = parse_text(text);
    assert_eq!(
        inline(&s, &d, 0),
        vec![
            ("link:Note|||".to_string(), "[[Note]]".to_string()),
            ("link:Note|||alias".to_string(), "[[Note|alias]]".to_string()),
            ("link:Note|Head||".to_string(), "[[Note#Head]]".to_string()),
            ("link:Note||blk|".to_string(), "[[Note#^blk]]".to_string()),
            ("link:Note|Head|blk|al".to_string(), "[[Note#Head#^blk|al]]".to_string()),
            ("embed:img.png|||".to_string(), "![[img.png]]".to_string()),
            ("link:|Same||".to_string(), "[[#Same]]".to_string()),
        ]
    );
}

#[test]
fn persian_link_targets_keep_zwnj() {
    let (s, d) = parse_text("[[روزهای\u{200C}زمینی|زمین]]\n");
    assert_eq!(
        inline(&s, &d, 0),
        vec![("link:روزهای\u{200C}زمینی|||زمین".to_string(), "[[روزهای\u{200C}زمینی|زمین]]".to_string())]
    );
}

#[test]
fn malformed_or_escaped_links_are_literal_text() {
    let text = "\\[[no]] [[unclosed and [[ ]] [[a\nb]] `[[code]]` [[]] [[ | ]] [[x]\n";
    let (_, d) = parse_text(text);
    assert!(d.tree().blocks()[0].children().is_empty(), "nothing here is a link: {:?}", d.tree().blocks()[0].children());

    // A stray closing bracket after a link does not break it.
    let (s, d) = parse_text("[[a]]] tail\n");
    assert_eq!(inline(&s, &d, 0), vec![("link:a|||".to_string(), "[[a]]".to_string())]);
}

#[test]
fn inline_code_hides_links_only_with_matching_backtick_runs() {
    let (s, d) = parse_text("`[[x]]` `` `[[y]]` `` [[z]]\n");
    assert_eq!(inline(&s, &d, 0), vec![("link:z|||".to_string(), "[[z]]".to_string())]);
    // An unmatched double-backtick run is literal text, so the link after it counts.
    let (s, d) = parse_text("``[[x]]`\n");
    assert_eq!(inline(&s, &d, 0), vec![("link:x|||".to_string(), "[[x]]".to_string())]);
    // A code span closes only on a run of exactly its own length: the double run inside the
    // single-backtick span does not end it, so [[x]] stays hidden and only [[z]] is a link.
    let (s, d) = parse_text("`a ``[[x]]`` b` [[z]]\n");
    assert_eq!(inline(&s, &d, 0), vec![("link:z|||".to_string(), "[[z]]".to_string())]);
}

#[test]
fn tags_follow_obsidian_rules_including_persian() {
    let text = "#tag #روزهای_زمینی #می\u{200C}رود (#paren) #a/b/c #1234 #۱۲۳ word#no http://x/#frag \\#esc #tag2. #a1\n";
    let (_, d) = parse_text(text);
    let names: Vec<String> = d.tree().blocks()[0]
        .children()
        .iter()
        .filter_map(|c| match c.kind() {
            K::Tag { name } => Some(name.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        names,
        vec!["tag", "روزهای_زمینی", "می\u{200C}رود", "paren", "a/b/c", "tag2", "a1"]
    );
}

#[test]
fn block_references_only_at_the_end_of_a_line() {
    let (s, d) = parse_text("Some text ^abc-1\nAnother ^notend more\nlast line ^end");
    assert_eq!(
        inline(&s, &d, 0),
        vec![("ref:abc-1".to_string(), "^abc-1".to_string()), ("ref:end".to_string(), "^end".to_string())]
    );
    let (s, d) = parse_text("Some text ^abc-1\r\nnext\r\n");
    assert_eq!(inline(&s, &d, 0), vec![("ref:abc-1".to_string(), "^abc-1".to_string())]);
    let (_, d) = parse_text("a ^ b\n");
    assert!(d.tree().blocks()[0].children().is_empty());
}

#[test]
fn inline_constructs_inside_quotes_headings_and_list_items() {
    let (s, d) = parse_text("> see [[q]] #t\n\n## H [[h]]\n\n- item [[i]] ^r\n");
    assert_eq!(inline(&s, &d, 0).len(), 2);
    assert_eq!(inline(&s, &d, 2), vec![("link:h|||".to_string(), "[[h]]".to_string())]);
    assert_eq!(inline(&s, &d, 4).len(), 2);
}

// ---- line endings, BOM, emptiness -----------------------------------------------------

#[test]
fn line_endings_do_not_change_the_structure_only_the_spans() {
    let base = "# T\n\nPara [[a]] #t\nmore ^id\n\n- x\n  y\n\n> q\n\n```\n[[no]]\n```\n";
    let kinds = |text: &str| -> Vec<String> {
        let (s, d) = parse_text(text);
        outline(&s, &d).into_iter().map(|(k, _)| k).collect()
    };
    let lf = kinds(base);
    assert_eq!(kinds(&base.replace('\n', "\r\n")), lf);
    assert_eq!(kinds(&base.replace('\n', "\r")), lf);

    // Terminators belong to the block and survive exactly.
    let (s, d) = parse_text("a\r\nb\r\n");
    assert_eq!(outline(&s, &d), o(&[("Paragraph", "a\r\nb\r\n")]));
    let (s, d) = parse_text("a\rb\r");
    assert_eq!(outline(&s, &d), o(&[("Paragraph", "a\rb\r")]));
}

#[test]
fn bom_is_a_preamble_and_shifts_every_raw_span() {
    let mut bytes = BOM.to_vec();
    bytes.extend_from_slice("# T\nbody\n".as_bytes());
    let (s, d) = parse_bytes(&bytes);
    let tops = d.tree().blocks();
    assert_eq!(kind_name(tops[0].kind()), "Preamble");
    assert_eq!((tops[0].span().start(), tops[0].span().end()), (0, 3));
    assert_eq!(s.bytes_of_raw(tops[0].span()).unwrap(), BOM);
    assert_eq!((tops[1].span().start(), tops[1].span().end()), (3, 7));
    assert_eq!(block_text(&s, &tops[1]), "# T\n");
    assert_eq!(concat_top_level(&s, &d), bytes);
}

#[test]
fn empty_inputs() {
    let (s, d) = parse_bytes(b"");
    assert!(d.tree().blocks().is_empty());
    assert!(s.raw_len() == 0);

    let (_, d) = parse_bytes(&BOM);
    assert_eq!(d.tree().blocks().len(), 1);
    assert!(matches!(d.tree().blocks()[0].kind(), K::Preamble));

    let (s, d) = parse_text("\n");
    assert_eq!(outline(&s, &d), o(&[("Blank", "\n")]));
    let (s, d) = parse_text("   \n  \n");
    assert_eq!(outline(&s, &d), o(&[("Blank", "   \n  \n")]));
    let (s, d) = parse_text("\r\n");
    assert_eq!(outline(&s, &d), o(&[("Blank", "\r\n")]));
}

#[test]
fn the_parser_version_is_recorded() {
    let source = DecodedSource::decode(RawSource::new(b"x".to_vec())).unwrap();
    let doc = parse(&source, &ParserConfig { parser_version: "test-9" }).unwrap();
    assert_eq!(doc.parser_version(), "test-9");
    assert_eq!(parse(&source, &ParserConfig::default()).unwrap().parser_version(), "m0.0");
}

#[test]
fn a_persian_story_parses_with_exact_spans() {
    let story = "---\naliases: [روزهای زمینی]\n---\n# فصل ۱: سلام 😀\n\nعلی به خانه رفت و می\u{200C}رود [[مریم]] را دید #داستانک\n\n> «نه»\n\n```\n[[نه]]\n```\n";
    let (s, d) = parse_text(story);
    let kinds: Vec<String> = outline(&s, &d).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        kinds,
        vec!["Frontmatter", "Heading1", "Blank", "Paragraph", "Blank", "Quote", "Blank", "Code()"]
    );
    assert_eq!(inline(&s, &d, 3).len(), 2);
    assert_eq!(concat_top_level(&s, &d), story.as_bytes());
}

// ---- properties (B2, B3, B5, B6) ------------------------------------------------------

const TOKENS: &[&str] = &[
    "#", "## ", "# ", " ", "  ", "\n", "\n\n", "\r\n", "\r", "[[", "]]", "![[", "|", "^", "^id", "`", "``",
    "```", "~~~", "---", "***", "- ", "1. ", "> ", "x", "ی", "علی", "\u{200C}", "😀", "\\", "#tag", "[", "]",
    "...", "title: a", "- a", "[[a]]", "#روز", "\t", ":",
];

fn token_doc() -> impl Strategy<Value = String> {
    proptest::collection::vec(proptest::sample::select(TOKENS), 0..60).prop_map(|v| v.concat())
}

fn flat_kinds(source: &DecodedSource, doc: &ParsedDocument) -> Vec<String> {
    let _ = source;
    let mut out = Vec::new();
    for b in doc.tree().blocks() {
        out.push(kind_name(b.kind()));
        for c in b.children() {
            out.push(kind_name(c.kind()));
        }
    }
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// B2 + B3 + B5: any text yields a valid tree whose top-level blocks reproduce the file
    /// byte for byte, and inline spans read as the construct they claim to be.
    #[test]
    fn blocks_cover_whole_file(text in prop_oneof![token_doc(), any::<String>()], bom in any::<bool>()) {
        let mut bytes = if bom { BOM.to_vec() } else { Vec::new() };
        bytes.extend_from_slice(text.as_bytes());
        let (s, d) = parse_bytes(&bytes);
        prop_assert_eq!(concat_top_level(&s, &d), bytes);
        for b in d.tree().blocks() {
            let opaque = matches!(b.kind(), K::CodeBlock{..} | K::Unparsed(_) | K::Frontmatter{..} | K::Blank | K::ThematicBreak | K::Preamble);
            if opaque {
                prop_assert!(b.children().is_empty());
            }
            for c in b.children() {
                let t = s.text_of_raw(c.span()).unwrap();
                match c.kind() {
                    K::Wikilink(_) => prop_assert!(t.starts_with("[[") && t.ends_with("]]")),
                    K::Embed(_) => prop_assert!(t.starts_with("![[") && t.ends_with("]]")),
                    K::Tag{name} => prop_assert_eq!(t, format!("#{name}")),
                    K::BlockReference{id} => prop_assert_eq!(t, format!("^{id}")),
                    other => prop_assert!(false, "unexpected inline kind {:?}", other),
                }
            }
        }
    }

    /// B6: parsing is a pure function of the input.
    #[test]
    fn parse_twice_identical(text in prop_oneof![token_doc(), any::<String>()]) {
        let (s, first) = parse_text(&text);
        let second = parse(&s, &ParserConfig::default()).unwrap();
        prop_assert_eq!(first, second);
    }

    /// The line-ending convention never changes what the parser finds, only the spans.
    #[test]
    fn line_ending_convention_does_not_change_structure(text in token_doc()) {
        let text = text.replace('\r', "");
        let (s1, d1) = parse_text(&text);
        let (s2, d2) = parse_text(&text.replace('\n', "\r\n"));
        let (s3, d3) = parse_text(&text.replace('\n', "\r"));
        let base = flat_kinds(&s1, &d1);
        prop_assert_eq!(&flat_kinds(&s2, &d2), &base);
        prop_assert_eq!(&flat_kinds(&s3, &d3), &base);
    }
}

// ---- hostile input stays linear -------------------------------------------------------

#[test]
fn pathological_input_does_not_blow_up() {
    let cases: Vec<(&str, String)> = vec![
        ("unclosed wikilinks", "[[".repeat(1_000_000)),
        ("unclosed embeds", "![[".repeat(700_000)),
        ("many nested openers", "[[a".repeat(700_000)),
        ("backtick runs", "` `` ``` ```` ".repeat(150_000)),
        ("hashes", "#".repeat(2_000_000)),
        ("tags", "#a ".repeat(700_000)),
        ("carets", "^a ".repeat(700_000)),
        ("many lines", "- x\n".repeat(400_000)),
    ];
    for (name, text) in cases {
        let expected_len = text.len();
        let started = Instant::now();
        // Parse on a worker thread so a quadratic regression fails fast instead of hanging.
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (s, d) = parse_text(&text);
            let _ = sender.send(concat_top_level(&s, &d).len());
        });
        let covered = receiver
            .recv_timeout(Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("{name}: parsing did not finish in 20s (quadratic behaviour?)"));
        assert_eq!(covered, expected_len, "{name}");
        assert!(started.elapsed() < Duration::from_secs(8), "{name} took {:?}", started.elapsed());
    }
}
