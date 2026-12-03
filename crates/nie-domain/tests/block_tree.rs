//! BlockTree validation: contract B2, B3, B5 (and C3: invalid trees cannot be built).

#![allow(clippy::single_range_in_vec_init)]

mod fixtures;

use fixtures::*;
use nie_domain::{
    Block, BlockKind as K, BlockTree, BlockTreeError as E, DecodedSource, FrontmatterField,
    FrontmatterValue, RawSpan, UnparsedReason, WikiTarget,
};

fn span(source: &DecodedSource, a: u64, b: u64) -> RawSpan {
    source.raw_span(a, b).unwrap()
}
fn leaf(source: &DecodedSource, kind: K, a: u64, b: u64) -> Block {
    Block::new(kind, span(source, a, b), vec![])
}
fn link() -> K {
    K::Wikilink(WikiTarget { target: "x".into(), heading: None, block: None, alias: None })
}

#[test]
fn empty_file_and_bom_only_file_are_valid() {
    let empty = decode(b"");
    assert!(BlockTree::build(&empty, vec![]).unwrap().blocks().is_empty());

    let bom_only = decode(&BOM);
    let tree = BlockTree::build(&bom_only, vec![leaf(&bom_only, K::Preamble, 0, 3)]).unwrap();
    assert_eq!(tree.blocks().len(), 1);
    assert_eq!(
        BlockTree::build(&bom_only, vec![]).unwrap_err(),
        E::MissingPreamble
    );
}

#[test]
fn a_covering_tree_with_inline_children_is_valid() {
    // BOM | "# T\n" | "see [[x]]\n"
    let bytes = with_bom("# T\nsee [[x]]\n");
    let s = decode(&bytes);
    let heading = Block::new(K::Heading { level: 1, title: span(&s, 5, 6) }, span(&s, 3, 7), vec![]);
    let para = Block::new(
        K::Paragraph,
        span(&s, 7, 17),
        vec![Block::new(link(), span(&s, 11, 16), vec![])],
    );
    let tree = BlockTree::build(&s, vec![leaf(&s, K::Preamble, 0, 3), heading, para]).unwrap();
    assert_eq!(tree.blocks().len(), 3);
    assert_eq!(tree.blocks()[2].children().len(), 1);
}

#[test]
fn top_level_must_cover_every_byte() {
    let s = decode(b"aaaa\nbbbb\n");
    let ok = vec![leaf(&s, K::Paragraph, 0, 5), leaf(&s, K::Paragraph, 5, 10)];
    assert!(BlockTree::build(&s, ok).is_ok());

    let gap = vec![leaf(&s, K::Paragraph, 0, 4), leaf(&s, K::Paragraph, 5, 10)];
    assert_eq!(
        BlockTree::build(&s, gap).unwrap_err(),
        E::NotContiguous { expected: 4, found: 5 }
    );
    let overlap = vec![leaf(&s, K::Paragraph, 0, 6), leaf(&s, K::Paragraph, 5, 10)];
    assert_eq!(
        BlockTree::build(&s, overlap).unwrap_err(),
        E::NotContiguous { expected: 6, found: 5 }
    );
    let short = vec![leaf(&s, K::Paragraph, 0, 5)];
    assert_eq!(
        BlockTree::build(&s, short).unwrap_err(),
        E::DoesNotCoverFile { end: 5, raw_len: 10 }
    );
    let late_start = vec![leaf(&s, K::Paragraph, 1, 10)];
    assert_eq!(
        BlockTree::build(&s, late_start).unwrap_err(),
        E::NotContiguous { expected: 0, found: 1 }
    );
    let empty_block = vec![leaf(&s, K::Blank, 0, 0), leaf(&s, K::Paragraph, 0, 10)];
    assert_eq!(BlockTree::build(&s, empty_block).unwrap_err(), E::EmptyBlock { start: 0 });
}

#[test]
fn preamble_rules() {
    let with = decode(&with_bom("abc"));
    // Missing preamble.
    assert_eq!(
        BlockTree::build(&with, vec![leaf(&with, K::Paragraph, 0, 6)]).unwrap_err(),
        E::MissingPreamble
    );
    // A preamble that does not end exactly at the end of the BOM.
    assert_eq!(
        BlockTree::build(
            &with,
            vec![leaf(&with, K::Preamble, 0, 4), leaf(&with, K::Paragraph, 4, 6)]
        )
        .unwrap_err(),
        E::MissingPreamble
    );
    // A second preamble.
    assert_eq!(
        BlockTree::build(
            &with,
            vec![leaf(&with, K::Preamble, 0, 3), leaf(&with, K::Preamble, 3, 6)]
        )
        .unwrap_err(),
        E::UnexpectedPreamble { start: 3 }
    );
    // A preamble in a file without a BOM.
    let plain = decode(b"abc");
    assert_eq!(
        BlockTree::build(&plain, vec![leaf(&plain, K::Preamble, 0, 3)]).unwrap_err(),
        E::UnexpectedPreamble { start: 0 }
    );
}

#[test]
fn inline_blocks_only_inside_text_blocks() {
    let s = decode(b"see [[x]]\n");
    let top = vec![leaf(&s, link(), 0, 10)];
    assert_eq!(BlockTree::build(&s, top).unwrap_err(), E::InlineAtTopLevel { start: 0 });

    let bad_child = Block::new(K::Paragraph, span(&s, 0, 10), vec![leaf(&s, K::Blank, 4, 9)]);
    assert_eq!(BlockTree::build(&s, vec![bad_child]).unwrap_err(), E::NonInlineChild { start: 4 });

    let nested = Block::new(
        K::Paragraph,
        span(&s, 0, 10),
        vec![Block::new(link(), span(&s, 4, 9), vec![leaf(&s, link(), 5, 8)])],
    );
    assert_eq!(BlockTree::build(&s, vec![nested]).unwrap_err(), E::InlineWithChildren { start: 4 });
}

#[test]
fn children_stay_inside_sorted_and_disjoint() {
    let s = decode(b"[[a]] [[b]] tail\n");
    let child = |a, b| Block::new(link(), span(&s, a, b), vec![]);
    let ok = Block::new(K::Paragraph, span(&s, 0, 17), vec![child(0, 5), child(6, 11)]);
    assert!(BlockTree::build(&s, vec![ok]).is_ok());

    let unsorted = Block::new(K::Paragraph, span(&s, 0, 17), vec![child(6, 11), child(0, 5)]);
    assert_eq!(
        BlockTree::build(&s, vec![unsorted]).unwrap_err(),
        E::ChildrenOverlap { parent_start: 0, at: 0 }
    );
    let overlap = Block::new(K::Paragraph, span(&s, 0, 17), vec![child(0, 7), child(6, 11)]);
    assert_eq!(
        BlockTree::build(&s, vec![overlap]).unwrap_err(),
        E::ChildrenOverlap { parent_start: 0, at: 6 }
    );
    // Child outside the parent.
    let outside = Block::new(K::Paragraph, span(&s, 0, 8), vec![child(6, 11)]);
    assert!(matches!(
        BlockTree::build(&s, vec![outside, leaf(&s, K::Paragraph, 8, 17)]).unwrap_err(),
        E::ChildOutsideParent { child_start: 6, child_end: 11, parent_start: 0, parent_end: 8 }
    ));
}

#[test]
fn code_unparsed_frontmatter_and_friends_never_have_children() {
    // Contract B5, structurally: Obsidian syntax in code is not interpreted.
    let s = decode(b"```\n[[x]]\n```\n");
    let child = Block::new(link(), span(&s, 4, 9), vec![]);
    for kind in [
        K::CodeBlock { info: String::new() },
        K::Unparsed(UnparsedReason::UnterminatedFence),
        K::Frontmatter { fields: vec![] },
        K::Blank,
        K::ThematicBreak,
    ] {
        let block = Block::new(kind, span(&s, 0, 14), vec![child.clone()]);
        assert_eq!(
            BlockTree::build(&s, vec![block]).unwrap_err(),
            E::ChildrenNotAllowed { start: 0 },
        );
    }
}

#[test]
fn payload_spans_must_lie_inside_their_block() {
    let s = decode(b"# Title\nbody\n");
    // Heading title outside the heading block.
    let heading = Block::new(K::Heading { level: 1, title: span(&s, 8, 12) }, span(&s, 0, 8), vec![]);
    assert!(matches!(
        BlockTree::build(&s, vec![heading, leaf(&s, K::Paragraph, 8, 13)]).unwrap_err(),
        E::PayloadSpanOutsideBlock { block_start: 0, start: 8, end: 12 }
    ));

    // Frontmatter value outside the frontmatter block.
    let s = decode(b"---\na: b\n---\nbody\n");
    let field = FrontmatterField {
        key: "a".into(),
        key_span: span(&s, 4, 5),
        values: vec![FrontmatterValue { text: "body".into(), span: span(&s, 13, 17) }],
    };
    let fm = Block::new(K::Frontmatter { fields: vec![field] }, span(&s, 0, 13), vec![]);
    assert!(matches!(
        BlockTree::build(&s, vec![fm, leaf(&s, K::Paragraph, 13, 18)]).unwrap_err(),
        E::PayloadSpanOutsideBlock { block_start: 0, start: 13, end: 17 }
    ));
}

#[test]
fn spans_from_another_source_are_rejected() {
    let long = decode(b"abcdefghij");
    let short = decode(b"abc");
    let foreign = Block::new(K::Paragraph, long.raw_span(0, 10).unwrap(), vec![]);
    assert!(matches!(
        BlockTree::build(&short, vec![foreign]).unwrap_err(),
        E::InvalidSpan(nie_domain::SpanError::OutOfBounds { .. })
    ));
}

#[test]
fn persian_text_tree_covers_multibyte_text() {
    let s = decode(PERSIAN_BASIC.as_bytes());
    let len = s.raw_len();
    let tree = BlockTree::build(&s, vec![leaf(&s, K::Paragraph, 0, len)]).unwrap();
    assert_eq!(tree.blocks()[0].span().len(), len);
}
