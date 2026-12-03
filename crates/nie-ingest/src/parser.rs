use nie_domain::{DecodedSource, ParsedDocument};

/// Parse a decoded source into a loss-aware, validated block tree (SOURCE_CONTRACT §6).
///
/// A pure function of `(source, config)` (B6). The result is built through
/// `BlockTree::build`, so a tree that violates B2/B3/B5 cannot be returned.
///
/// M0 implementation will be added in step B2.
pub fn parse(_source: &DecodedSource, _config: &ParserConfig) -> ParsedDocument {
    todo!("Milestone 0, step B2: Markdown/Obsidian parser")
}

/// Parser configuration.
#[derive(Debug, Clone)]
pub struct ParserConfig {
    /// Recorded on every parsed document.
    pub parser_version: &'static str,
}

impl Default for ParserConfig {
    fn default() -> Self {
        Self {
            parser_version: "m0.0",
        }
    }
}
