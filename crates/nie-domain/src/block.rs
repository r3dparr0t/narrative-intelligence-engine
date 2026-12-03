use crate::{DecodedSource, RawSpan, SpanError};

/// One value of a frontmatter field, with the exact span of its (unquoted) text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterValue {
    /// The value text without surrounding quotes.
    pub text: String,
    /// Raw span of that text.
    pub span: RawSpan,
}

/// A frontmatter field: scalar, flow list, or block list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontmatterField {
    /// The key text.
    pub key: String,
    /// Raw span of the key.
    pub key_span: RawSpan,
    /// Zero or more values.
    pub values: Vec<FrontmatterValue>,
}

/// The parts of an Obsidian `[[target#heading^block|alias]]` link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiTarget {
    /// Note name (may be empty for a same-note heading link).
    pub target: String,
    /// `#heading` part.
    pub heading: Option<String>,
    /// `^block` part.
    pub block: Option<String>,
    /// `|alias` part.
    pub alias: Option<String>,
}

/// Why a region could not be parsed (contract B4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnparsedReason {
    /// Opening `---` without a closing fence.
    UnterminatedFrontmatter,
    /// Opening code fence without a closing fence.
    UnterminatedFence,
}

/// The kind of a parsed block. Inline kinds appear only as children of text blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// The BOM, as its own span (contract B2).
    Preamble,
    /// Frontmatter with its parsed fields.
    Frontmatter {
        /// Parsed fields.
        fields: Vec<FrontmatterField>,
    },
    /// An ATX heading.
    Heading {
        /// Level 1 to 6.
        level: u8,
        /// Span of the title text, inside the block.
        title: RawSpan,
    },
    /// A paragraph.
    Paragraph,
    /// A list item with its continuation lines.
    ListItem,
    /// A run of block-quote lines.
    Quote,
    /// A terminated fenced code block.
    CodeBlock {
        /// Info string after the opening fence.
        info: String,
    },
    /// A thematic break (`---`, `***`, `___`).
    ThematicBreak,
    /// A run of blank lines.
    Blank,
    /// A region that could not be parsed; carries a diagnostic (contract B4).
    Unparsed(UnparsedReason),
    /// Inline `[[...]]` link.
    Wikilink(WikiTarget),
    /// Inline `![[...]]` embed.
    Embed(WikiTarget),
    /// Inline `#tag`.
    Tag {
        /// Tag name without `#`.
        name: String,
    },
    /// Inline `^block-id` reference at the end of a line.
    BlockReference {
        /// The id without `^`.
        id: String,
    },
}

impl BlockKind {
    /// True for kinds that live inside text blocks.
    pub fn is_inline(&self) -> bool {
        matches!(
            self,
            BlockKind::Wikilink(_)
                | BlockKind::Embed(_)
                | BlockKind::Tag { .. }
                | BlockKind::BlockReference { .. }
        )
    }

    /// Only text blocks may have inline children. Code, unparsed regions, frontmatter and
    /// the preamble are never interpreted (contract B5).
    fn allows_children(&self) -> bool {
        matches!(
            self,
            BlockKind::Paragraph
                | BlockKind::Heading { .. }
                | BlockKind::ListItem
                | BlockKind::Quote
        )
    }
}

/// A block of a revision: a kind, an authoritative raw span, and inline children.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    kind: BlockKind,
    span: RawSpan,
    children: Vec<Block>,
}

impl Block {
    /// Assemble a block. Structural validity is checked when the whole tree is built
    /// ([`BlockTree::build`]).
    pub fn new(kind: BlockKind, span: RawSpan, children: Vec<Block>) -> Self {
        Self {
            kind,
            span,
            children,
        }
    }

    /// The kind.
    pub fn kind(&self) -> &BlockKind {
        &self.kind
    }
    /// The raw span.
    pub fn span(&self) -> RawSpan {
        self.span
    }
    /// Inline children, sorted and disjoint once the tree is built.
    pub fn children(&self) -> &[Block] {
        &self.children
    }
}

/// A validated block tree for one decodable revision (contract B2, B3, B5).
///
/// Built only through [`BlockTree::build`]:
/// * the top level covers `[0, raw_len)` exactly, with no gap and no overlap;
/// * a BOM is its own first `Preamble` block, and `Preamble` appears nowhere else;
/// * children lie inside their parent, sorted and disjoint, and are inline kinds;
/// * code, unparsed, frontmatter, preamble, blank and thematic-break blocks have no children;
/// * every span belongs to the given source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockTree {
    blocks: Vec<Block>,
}

/// Why a block tree is not valid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BlockTreeError {
    /// The source has a BOM but the first block is not a preamble over exactly the BOM.
    #[error("a BOM requires a first Preamble block covering exactly the BOM")]
    MissingPreamble,
    /// A preamble block that is not the first block, or exists without a BOM.
    #[error("unexpected Preamble block at {start}")]
    UnexpectedPreamble {
        /// Start of the offending block.
        start: u64,
    },
    /// A block with zero length.
    #[error("empty block at {start}")]
    EmptyBlock {
        /// Start of the offending block.
        start: u64,
    },
    /// A gap or overlap at the top level (contract B2).
    #[error("top-level block starts at {found} but {expected} was expected (gap or overlap)")]
    NotContiguous {
        /// Expected start.
        expected: u64,
        /// Actual start.
        found: u64,
    },
    /// The top level does not reach the end of the file (contract B2).
    #[error("blocks end at {end} but the file has {raw_len} bytes")]
    DoesNotCoverFile {
        /// End of the last block.
        end: u64,
        /// File length.
        raw_len: u64,
    },
    /// An inline kind at the top level.
    #[error("inline block at the top level at {start}")]
    InlineAtTopLevel {
        /// Start of the offending block.
        start: u64,
    },
    /// A child that is not an inline kind.
    #[error("non-inline child at {start}")]
    NonInlineChild {
        /// Start of the offending child.
        start: u64,
    },
    /// A child outside its parent's span (contract B3).
    #[error("child {child_start}..{child_end} lies outside its parent {parent_start}..{parent_end}")]
    ChildOutsideParent {
        /// Child start.
        child_start: u64,
        /// Child end.
        child_end: u64,
        /// Parent start.
        parent_start: u64,
        /// Parent end.
        parent_end: u64,
    },
    /// Children unsorted or overlapping (contract B3).
    #[error("children of the block at {parent_start} are unsorted or overlap at {at}")]
    ChildrenOverlap {
        /// Parent start.
        parent_start: u64,
        /// Offending child start.
        at: u64,
    },
    /// A block kind that must not have children has some (contract B5).
    #[error("block at {start} must not have children")]
    ChildrenNotAllowed {
        /// Start of the offending block.
        start: u64,
    },
    /// An inline block with children of its own.
    #[error("inline block at {start} must not have children")]
    InlineWithChildren {
        /// Start of the offending block.
        start: u64,
    },
    /// A span stored inside a block's payload lies outside the block.
    #[error("payload span {start}..{end} of the block at {block_start} lies outside the block")]
    PayloadSpanOutsideBlock {
        /// Block start.
        block_start: u64,
        /// Payload span start.
        start: u64,
        /// Payload span end.
        end: u64,
    },
    /// A span is not valid for the given source.
    #[error("invalid span: {0}")]
    InvalidSpan(#[from] SpanError),
}

impl BlockTree {
    /// Validate and build the tree.
    pub fn build(source: &DecodedSource, blocks: Vec<Block>) -> Result<Self, BlockTreeError> {
        let raw_len = source.raw_len();
        let bom_len = source.bom_len();
        let mut cursor = 0u64;

        for (index, block) in blocks.iter().enumerate() {
            let (start, end) = (block.span.start(), block.span.end());
            source.raw_span(start, end)?;
            if start == end {
                return Err(BlockTreeError::EmptyBlock { start });
            }
            if start != cursor {
                return Err(BlockTreeError::NotContiguous {
                    expected: cursor,
                    found: start,
                });
            }
            if block.kind.is_inline() {
                return Err(BlockTreeError::InlineAtTopLevel { start });
            }
            let is_preamble = matches!(block.kind, BlockKind::Preamble);
            if index == 0 && bom_len > 0 {
                if !is_preamble || end != bom_len {
                    return Err(BlockTreeError::MissingPreamble);
                }
            } else if is_preamble {
                return Err(BlockTreeError::UnexpectedPreamble { start });
            }
            Self::check_block(source, block)?;
            cursor = end;
        }

        if bom_len > 0 && blocks.is_empty() {
            return Err(BlockTreeError::MissingPreamble);
        }
        if cursor != raw_len {
            return Err(BlockTreeError::DoesNotCoverFile {
                end: cursor,
                raw_len,
            });
        }
        Ok(Self { blocks })
    }

    fn check_block(source: &DecodedSource, block: &Block) -> Result<(), BlockTreeError> {
        let (start, end) = (block.span.start(), block.span.end());
        let inside = |s: u64, e: u64| s >= start && e <= end;

        match &block.kind {
            BlockKind::Heading { title, .. } => {
                source.raw_span(title.start(), title.end())?;
                if !inside(title.start(), title.end()) {
                    return Err(BlockTreeError::PayloadSpanOutsideBlock {
                        block_start: start,
                        start: title.start(),
                        end: title.end(),
                    });
                }
            }
            BlockKind::Frontmatter { fields } => {
                for field in fields {
                    let spans = std::iter::once(field.key_span)
                        .chain(field.values.iter().map(|v| v.span));
                    for span in spans {
                        source.raw_span(span.start(), span.end())?;
                        if !inside(span.start(), span.end()) {
                            return Err(BlockTreeError::PayloadSpanOutsideBlock {
                                block_start: start,
                                start: span.start(),
                                end: span.end(),
                            });
                        }
                    }
                }
            }
            _ => {}
        }

        if !block.kind.allows_children() && !block.children.is_empty() {
            return Err(BlockTreeError::ChildrenNotAllowed { start });
        }
        let mut child_cursor = start;
        for child in &block.children {
            let (cs, ce) = (child.span.start(), child.span.end());
            source.raw_span(cs, ce)?;
            if !child.kind.is_inline() {
                return Err(BlockTreeError::NonInlineChild { start: cs });
            }
            if !inside(cs, ce) {
                return Err(BlockTreeError::ChildOutsideParent {
                    child_start: cs,
                    child_end: ce,
                    parent_start: start,
                    parent_end: end,
                });
            }
            if cs < child_cursor {
                return Err(BlockTreeError::ChildrenOverlap {
                    parent_start: start,
                    at: cs,
                });
            }
            if !child.children.is_empty() {
                return Err(BlockTreeError::InlineWithChildren { start: cs });
            }
            child_cursor = ce;
        }
        Ok(())
    }

    /// Top-level blocks in file order. Together they cover the whole file.
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }
}

/// What kind of problem a parse diagnostic reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// Frontmatter opened but never closed.
    UnterminatedFrontmatter,
    /// A code fence opened but never closed.
    UnterminatedFence,
}

/// A parse problem with the exact span it concerns (contract B4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// The kind of problem.
    pub kind: DiagnosticKind,
    /// The affected region.
    pub span: RawSpan,
    /// Human-readable explanation.
    pub message: String,
}

/// The result of parsing one decodable revision: a validated tree plus diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDocument {
    tree: BlockTree,
    diagnostics: Vec<Diagnostic>,
    parser_version: String,
}

impl ParsedDocument {
    /// Assemble a parsed document from a validated tree.
    pub fn new(tree: BlockTree, diagnostics: Vec<Diagnostic>, parser_version: String) -> Self {
        Self {
            tree,
            diagnostics,
            parser_version,
        }
    }

    /// The validated block tree.
    pub fn tree(&self) -> &BlockTree {
        &self.tree
    }
    /// Parse diagnostics.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }
    /// The parser version that produced this result.
    pub fn parser_version(&self) -> &str {
        &self.parser_version
    }
}
