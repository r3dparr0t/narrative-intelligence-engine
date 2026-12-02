use nie_domain::{DecodedSource, RawSpan};

/// Parse a decoded source into a loss-aware block tree (SOURCE_CONTRACT §6).
///
/// M0 implementation will be added in step B2.
pub fn parse(_source: &DecodedSource, _config: &ParserConfig) -> ParsedDocument {
    todo!("Milestone 0, step B2: Markdown/Obsidian parser")
}

#[derive(Debug, Clone)]
pub struct ParserConfig {
    /// `"m0.0"` for now.
    pub parser_version: &'static str,
}

impl Default for ParserConfig {
    fn default() -> Self {
        Self { parser_version: "m0.0" }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ParsedDocument {
    pub blocks: Vec<ParsedBlock>,
    pub diagnostics: Vec<ParseDiagnostic>,
}

#[derive(Debug, Clone)]
pub struct ParsedBlock {
    pub kind: BlockKind,
    /// Authoritative (SOURCE_CONTRACT B1).
    pub raw_span: RawSpan,
    /// Index into `blocks`.
    pub parent: Option<usize>,
    pub ordinal: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// BOM (SOURCE_CONTRACT B2: its own span).
    Preamble,
    Frontmatter,
    Heading { level: u8 },
    Paragraph,
    ListItem,
    Quote,
    CodeBlock,
    ThematicBreak,
    Blank,
    /// B4: any byte not covered by another block.
    Unparsed,
}

#[derive(Debug, Clone)]
pub struct ParseDiagnostic {
    pub kind: DiagnosticKind,
    pub raw_span: RawSpan,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticKind {
    BrokenFrontmatter,
    UnterminatedFence,
    UnsupportedSyntax,
    Other,
}
