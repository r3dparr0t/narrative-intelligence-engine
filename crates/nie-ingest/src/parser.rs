use std::collections::HashSet;

use nie_domain::{
    Block, BlockKind, BlockTree, DecodedSource, Diagnostic, DiagnosticKind, FrontmatterField,
    FrontmatterValue, ParsedDocument, RawSpan, UnparsedReason, WikiTarget,
};

/// Parse a decoded source into a loss-aware, validated block tree (SOURCE_CONTRACT §6).
///
/// A pure function of `(source, config)` (B6). Every byte of the file lands in exactly one
/// top-level block (B2); content that cannot be parsed becomes an explicit `Unparsed` block
/// with a diagnostic (B4); nothing inside code, frontmatter or an unparsed region is
/// interpreted (B5). The result is built through `BlockTree::build`, so a tree that violates
/// B2, B3 or B5 cannot be returned.
///
/// Supported subset (Milestone 0): frontmatter, ATX headings, paragraphs, list items (one block
/// per item, continuation lines included, nested items are part of the parent), block quotes,
/// fenced code, thematic breaks, blank runs; inline wikilinks, embeds, tags and block
/// references. Not supported yet, and read as plain text: setext headings, indented code,
/// tables, HTML blocks, blocks nested inside list items or quotes.
pub fn parse(source: &DecodedSource, config: &ParserConfig) -> Result<ParsedDocument, ParseError> {
    let mut parser = Parser::new(source);
    parser.run()?;
    let Parser {
        blocks,
        diagnostics,
        ..
    } = parser;
    let tree = BlockTree::build(source, blocks)?;
    Ok(ParsedDocument::new(
        tree,
        diagnostics,
        config.parser_version.to_string(),
    ))
}

/// The parser could not produce a valid tree. This is a bug in the parser, reported as a
/// typed error instead of a panic: the parser builds its tree by construction and the
/// validation in `BlockTree::build` is the safety net.
#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    /// A span the parser computed was not valid for the source.
    #[error("parser produced an invalid span: {0}")]
    Span(#[from] nie_domain::SpanError),
    /// The assembled tree violated a structural invariant.
    #[error("parser produced an invalid block tree: {0}")]
    Tree(#[from] nie_domain::BlockTreeError),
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

// ---- line model -----------------------------------------------------------------------

/// A line of the decoded text: `[start, content_end)` is the content, `[content_end, end)` the
/// terminator (`\n`, `\r\n`, a lone `\r`, or nothing at the end of the file).
struct Line {
    start: usize,
    content_end: usize,
    end: usize,
}

fn split_lines(text: &str) -> Vec<Line> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => {
                lines.push(Line {
                    start,
                    content_end: i,
                    end: i + 1,
                });
                i += 1;
                start = i;
            }
            b'\r' => {
                let end = if bytes.get(i + 1) == Some(&b'\n') {
                    i + 2
                } else {
                    i + 1
                };
                lines.push(Line {
                    start,
                    content_end: i,
                    end,
                });
                i = end;
                start = i;
            }
            _ => i += 1,
        }
    }
    if start < bytes.len() {
        lines.push(Line {
            start,
            content_end: bytes.len(),
            end: bytes.len(),
        });
    }
    lines
}

// ---- line classification --------------------------------------------------------------

fn is_blank(s: &str) -> bool {
    s.trim().is_empty()
}

/// Leading indentation as (width, bytes). A tab counts as four columns.
fn indent(s: &str) -> (usize, usize) {
    let mut width = 0;
    let mut bytes = 0;
    for b in s.bytes() {
        match b {
            b' ' => width += 1,
            b'\t' => width += 4,
            _ => break,
        }
        bytes += 1;
    }
    (width, bytes)
}

fn is_thematic(s: &str) -> bool {
    let (width, bytes) = indent(s);
    if width > 3 {
        return false;
    }
    let mut marker = None;
    let mut count = 0;
    for c in s[bytes..].chars() {
        match c {
            ' ' | '\t' => {}
            '-' | '*' | '_' => {
                match marker {
                    None => marker = Some(c),
                    Some(m) if m != c => return false,
                    _ => {}
                }
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

/// ATX heading: `(level, byte offset just after the hashes)`.
fn atx(s: &str) -> Option<(u8, usize)> {
    let (width, bytes) = indent(s);
    if width > 3 {
        return None;
    }
    let rest = &s[bytes..];
    let hashes = rest.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let after = &rest[hashes..];
    if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
        Some((hashes as u8, bytes + hashes))
    } else {
        None
    }
}

/// Opening code fence: `(fence character, run length, info string)`.
fn fence_open(s: &str) -> Option<(u8, usize, String)> {
    let (width, bytes) = indent(s);
    if width > 3 {
        return None;
    }
    let rest = &s[bytes..];
    let ch = *rest.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = rest.bytes().take_while(|&b| b == ch).count();
    if len < 3 {
        return None;
    }
    let info = rest[len..].trim();
    if ch == b'`' && info.contains('`') {
        return None;
    }
    Some((ch, len, info.to_string()))
}

fn fence_close(s: &str, ch: u8, len: usize) -> bool {
    let (width, bytes) = indent(s);
    if width > 3 {
        return false;
    }
    let rest = s[bytes..].trim_end();
    !rest.is_empty() && rest.len() >= len && rest.bytes().all(|b| b == ch)
}

fn is_quote(s: &str) -> bool {
    let (width, bytes) = indent(s);
    width <= 3 && s[bytes..].starts_with('>')
}

fn is_list_marker(s: &str) -> bool {
    let (width, bytes) = indent(s);
    if width > 3 {
        return false;
    }
    let rest = &s[bytes..];
    let rb = rest.as_bytes();
    let spaced = |after: usize| rb.len() == after || rb[after] == b' ' || rb[after] == b'\t';
    if matches!(rb.first(), Some(b'-' | b'+' | b'*')) {
        return spaced(1);
    }
    let digits = rb.iter().take_while(|b| b.is_ascii_digit()).count();
    (1..=9).contains(&digits) && matches!(rb.get(digits), Some(b'.' | b')')) && spaced(digits + 1)
}

fn interrupts_paragraph(s: &str) -> bool {
    is_thematic(s) || atx(s).is_some() || fence_open(s).is_some() || is_quote(s) || is_list_marker(s)
}

fn is_dash_fence(s: &str) -> bool {
    s.trim_end() == "---"
}

fn is_frontmatter_close(s: &str) -> bool {
    matches!(s.trim_end(), "---" | "...")
}

// ---- the parser -----------------------------------------------------------------------

struct Parser<'a> {
    source: &'a DecodedSource,
    text: &'a str,
    lines: Vec<Line>,
    blocks: Vec<Block>,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn new(source: &'a DecodedSource) -> Self {
        let text = source.text();
        Self {
            source,
            text,
            lines: split_lines(text),
            blocks: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn content(&self, line: usize) -> &'a str {
        let l = &self.lines[line];
        &self.text[l.start..l.content_end]
    }

    /// A raw span for decoded offsets `[start, end)`.
    fn raw(&self, start: usize, end: usize) -> Result<RawSpan, ParseError> {
        let decoded = self.source.decoded_span(start as u64, end as u64)?;
        Ok(self.source.decoded_to_raw(decoded)?)
    }

    /// A raw span covering lines `first..=last`, terminators included.
    fn lines_span(&self, first: usize, last: usize) -> Result<RawSpan, ParseError> {
        self.raw(self.lines[first].start, self.lines[last].end)
    }

    fn push(&mut self, kind: BlockKind, first: usize, last: usize, inline: bool) -> Result<(), ParseError> {
        let span = self.lines_span(first, last)?;
        let children = if inline {
            self.scan_inline(self.lines[first].start, self.lines[last].end)?
        } else {
            Vec::new()
        };
        self.blocks.push(Block::new(kind, span, children));
        Ok(())
    }

    fn run(&mut self) -> Result<(), ParseError> {
        let bom_len = self.source.bom_len();
        if bom_len > 0 {
            let span = self.source.raw_span(0, bom_len)?;
            self.blocks.push(Block::new(BlockKind::Preamble, span, Vec::new()));
        }
        let n = self.lines.len();
        let mut i = 0;

        if n > 0 && is_dash_fence(self.content(0)) {
            match (1..n).find(|&j| is_frontmatter_close(self.content(j))) {
                Some(close) => {
                    let fields = self.frontmatter_fields(1, close)?;
                    self.push(BlockKind::Frontmatter { fields }, 0, close, false)?;
                    i = close + 1;
                }
                None => {
                    // Opened but never closed: the contiguous non-blank run is the broken region.
                    let mut end = 1;
                    while end < n && !is_blank(self.content(end)) {
                        end += 1;
                    }
                    self.unparsed(UnparsedReason::UnterminatedFrontmatter, 0, end - 1)?;
                    i = end;
                }
            }
        }

        while i < n {
            let s = self.content(i);
            if is_blank(s) {
                let mut j = i;
                while j < n && is_blank(self.content(j)) {
                    j += 1;
                }
                self.push(BlockKind::Blank, i, j - 1, false)?;
                i = j;
            } else if is_thematic(s) {
                self.push(BlockKind::ThematicBreak, i, i, false)?;
                i += 1;
            } else if let Some((level, offset)) = atx(s) {
                let title = self.heading_title(i, offset)?;
                self.push(BlockKind::Heading { level, title }, i, i, true)?;
                i += 1;
            } else if let Some((ch, len, info)) = fence_open(s) {
                match (i + 1..n).find(|&j| fence_close(self.content(j), ch, len)) {
                    Some(close) => {
                        self.push(BlockKind::CodeBlock { info }, i, close, false)?;
                        i = close + 1;
                    }
                    None => {
                        self.unparsed(UnparsedReason::UnterminatedFence, i, n - 1)?;
                        i = n;
                    }
                }
            } else if is_quote(s) {
                let mut j = i;
                while j < n && is_quote(self.content(j)) {
                    j += 1;
                }
                self.push(BlockKind::Quote, i, j - 1, true)?;
                i = j;
            } else if is_list_marker(s) {
                let mut j = i + 1;
                while j < n {
                    let t = self.content(j);
                    if is_blank(t) || indent(t).0 < 2 {
                        break;
                    }
                    j += 1;
                }
                self.push(BlockKind::ListItem, i, j - 1, true)?;
                i = j;
            } else {
                let mut j = i + 1;
                while j < n && !is_blank(self.content(j)) && !interrupts_paragraph(self.content(j)) {
                    j += 1;
                }
                self.push(BlockKind::Paragraph, i, j - 1, true)?;
                i = j;
            }
        }
        Ok(())
    }

    fn unparsed(&mut self, reason: UnparsedReason, first: usize, last: usize) -> Result<(), ParseError> {
        self.push(BlockKind::Unparsed(reason), first, last, false)?;
        let span = self.lines_span(first, last)?;
        let (kind, message) = match reason {
            UnparsedReason::UnterminatedFrontmatter => (
                DiagnosticKind::UnterminatedFrontmatter,
                "frontmatter opened with `---` but never closed",
            ),
            UnparsedReason::UnterminatedFence => (
                DiagnosticKind::UnterminatedFence,
                "code fence opened but never closed",
            ),
        };
        self.diagnostics.push(Diagnostic {
            kind,
            span,
            message: message.to_string(),
        });
        Ok(())
    }

    /// Span of a heading's title: after the hashes and spaces, without a closing `#` run.
    fn heading_title(&self, line: usize, after_hashes: usize) -> Result<RawSpan, ParseError> {
        let content = self.content(line);
        let after = &content[after_hashes..];
        let lead = after.len() - after.trim_start().len();
        let trimmed = after.trim();
        let mut title = trimmed;
        let stripped = trimmed.trim_end_matches('#');
        if stripped.len() != trimmed.len()
            && (stripped.is_empty() || stripped.ends_with(' ') || stripped.ends_with('\t'))
        {
            title = stripped.trim_end();
        }
        let start = self.lines[line].start + after_hashes + lead;
        self.raw(start, start + title.len())
    }

    // ---- frontmatter fields -----------------------------------------------------------

    /// Fields between the fences (lines `first..close`): scalars, flow lists and block lists.
    fn frontmatter_fields(&self, first: usize, close: usize) -> Result<Vec<FrontmatterField>, ParseError> {
        let mut fields: Vec<FrontmatterField> = Vec::new();
        for line in first..close {
            let content = self.content(line);
            let base = self.lines[line].start;
            let trimmed = content.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let lead = content.len() - trimmed.len();

            if trimmed == "-" || trimmed.starts_with("- ") {
                if let Some(field) = fields.last_mut() {
                    let range = unquote(self.text, trim_range(self.text, base + lead + 1, base + content.len()));
                    if let Some(value) = self.value(range)? {
                        field.values.push(value);
                    }
                }
                continue;
            }
            if lead != 0 {
                continue;
            }
            let Some(colon) = content.find(':') else {
                continue;
            };
            let key = content[..colon].trim_end();
            if key.is_empty() {
                continue;
            }
            let key_span = self.raw(base, base + key.len())?;
            let rest = trim_range(self.text, base + colon + 1, base + content.len());
            let mut values = Vec::new();
            let rest_text = &self.text[rest.0..rest.1];
            if rest_text.starts_with('[') && rest_text.ends_with(']') && rest_text.len() >= 2 {
                let mut position = rest.0 + 1;
                for piece in self.text[rest.0 + 1..rest.1 - 1].split(',') {
                    let piece_range = (position, position + piece.len());
                    position += piece.len() + 1;
                    let range = unquote(self.text, trim_range(self.text, piece_range.0, piece_range.1));
                    if let Some(value) = self.value(range)? {
                        values.push(value);
                    }
                }
            } else if let Some(value) = self.value(unquote(self.text, rest))? {
                values.push(value);
            }
            fields.push(FrontmatterField {
                key: key.to_string(),
                key_span,
                values,
            });
        }
        Ok(fields)
    }

    fn value(&self, range: (usize, usize)) -> Result<Option<FrontmatterValue>, ParseError> {
        if range.0 >= range.1 {
            return Ok(None);
        }
        Ok(Some(FrontmatterValue {
            text: self.text[range.0..range.1].to_string(),
            span: self.raw(range.0, range.1)?,
        }))
    }

    // ---- inline constructs ------------------------------------------------------------

    /// Wikilinks, embeds, tags and block references in `[start, end)` of the decoded text.
    /// Linear: every attempt stops at the next bracket, newline or non-tag character, and
    /// backtick runs are indexed once per block.
    fn scan_inline(&self, start: usize, end: usize) -> Result<Vec<Block>, ParseError> {
        let t = self.text;
        let b = t.as_bytes();
        let mut out = Vec::new();
        let mut runs: Option<Vec<(usize, usize)>> = None;
        let mut failed_lengths: HashSet<usize> = HashSet::new();
        let mut i = start;

        while i < end {
            match b[i] {
                b'\\' => {
                    i += 1;
                    if i < end {
                        i += utf8_len(b[i]);
                    }
                }
                b'`' => {
                    let mut n = 0;
                    while i + n < end && b[i + n] == b'`' {
                        n += 1;
                    }
                    let after = i + n;
                    i = after;
                    if failed_lengths.contains(&n) {
                        continue;
                    }
                    let all = runs.get_or_insert_with(|| backtick_runs(b, start, end));
                    let from = all.partition_point(|&(position, _)| position < after);
                    match all[from..].iter().find(|&&(_, len)| len == n) {
                        Some(&(position, len)) => i = position + len,
                        None => {
                            failed_lengths.insert(n);
                        }
                    }
                }
                b'!' if b[i..end].starts_with(b"![[") => match self.wikilink_at(i + 1, end) {
                    Some((target, close)) => {
                        out.push(Block::new(BlockKind::Embed(target), self.raw(i, close)?, Vec::new()));
                        i = close;
                    }
                    None => i += 1,
                },
                b'[' if b[i..end].starts_with(b"[[") => match self.wikilink_at(i, end) {
                    Some((target, close)) => {
                        out.push(Block::new(BlockKind::Wikilink(target), self.raw(i, close)?, Vec::new()));
                        i = close;
                    }
                    None => i += 1,
                },
                b'#' => match self.tag_at(i, start, end) {
                    Some((name, close)) => {
                        out.push(Block::new(BlockKind::Tag { name }, self.raw(i, close)?, Vec::new()));
                        i = close;
                    }
                    None => i += 1,
                },
                b'^' => match self.reference_at(i, start, end) {
                    Some((id, close)) => {
                        out.push(Block::new(BlockKind::BlockReference { id }, self.raw(i, close)?, Vec::new()));
                        i = close;
                    }
                    None => i += 1,
                },
                byte => i += utf8_len(byte),
            }
        }
        Ok(out)
    }

    /// `pos` is at `[[`. A link closes with `]]` on the same line and holds no brackets.
    fn wikilink_at(&self, pos: usize, end: usize) -> Option<(WikiTarget, usize)> {
        let b = self.text.as_bytes();
        let inner_start = pos + 2;
        let mut j = inner_start;
        while j < end {
            match b[j] {
                b'\n' | b'\r' | b'[' => return None,
                b']' => {
                    if j + 1 < end && b[j + 1] == b']' {
                        let target = parse_wiki(&self.text[inner_start..j])?;
                        return Some((target, j + 2));
                    }
                    return None;
                }
                _ => j += 1,
            }
        }
        None
    }

    fn tag_at(&self, i: usize, start: usize, end: usize) -> Option<(String, usize)> {
        let t = self.text;
        if i > start {
            let previous = t[start..i].chars().next_back()?;
            if !(previous.is_whitespace() || "([{\"'".contains(previous)) {
                return None;
            }
        }
        let body_start = i + 1;
        let mut j = body_start;
        for c in t[body_start..end].chars() {
            if is_tag_char(c) {
                j += c.len_utf8();
            } else {
                break;
            }
        }
        if j == body_start {
            return None;
        }
        let body = &t[body_start..j];
        if !body.chars().any(|c| !c.is_numeric()) {
            return None;
        }
        Some((body.to_string(), j))
    }

    fn reference_at(&self, i: usize, start: usize, end: usize) -> Option<(String, usize)> {
        let t = self.text;
        let b = t.as_bytes();
        if i > start && !t[start..i].chars().next_back()?.is_whitespace() {
            return None;
        }
        let mut j = i + 1;
        while j < end && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
            j += 1;
        }
        if j == i + 1 {
            return None;
        }
        if j < end && b[j] != b'\n' && b[j] != b'\r' {
            return None;
        }
        Some((t[i + 1..j].to_string(), j))
    }
}

// ---- helpers --------------------------------------------------------------------------

fn utf8_len(first_byte: u8) -> usize {
    match first_byte {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

fn is_tag_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '\u{200C}')
}

/// Position and length of every run of backticks in `[start, end)`.
fn backtick_runs(b: &[u8], start: usize, end: usize) -> Vec<(usize, usize)> {
    let mut runs = Vec::new();
    let mut i = start;
    while i < end {
        if b[i] == b'`' {
            let mut n = 0;
            while i + n < end && b[i + n] == b'`' {
                n += 1;
            }
            runs.push((i, n));
            i += n;
        } else {
            i += 1;
        }
    }
    runs
}

/// `[[target#heading#^block|alias]]` without the brackets. `None` when nothing identifies a
/// target.
fn parse_wiki(inner: &str) -> Option<WikiTarget> {
    let (left, alias) = match inner.split_once('|') {
        Some((left, alias)) => (left, Some(alias.trim())),
        None => (inner, None),
    };
    let (target, fragment) = match left.split_once('#') {
        Some((target, fragment)) => (target.trim(), Some(fragment.trim())),
        None => (left.trim(), None),
    };
    let (heading, block) = match fragment {
        None => (None, None),
        Some(f) => {
            if let Some(block) = f.strip_prefix('^') {
                (None, Some(block.trim()))
            } else if let Some((heading, block)) = f.split_once("#^") {
                (Some(heading.trim()), Some(block.trim()))
            } else {
                (Some(f), None)
            }
        }
    };
    let keep = |s: &str| (!s.is_empty()).then(|| s.to_string());
    let (heading, block) = (heading.and_then(keep), block.and_then(keep));
    if target.is_empty() && heading.is_none() && block.is_none() {
        return None;
    }
    Some(WikiTarget {
        target: target.to_string(),
        heading,
        block,
        alias: alias.and_then(keep),
    })
}

/// The range of `text[start..end]` without surrounding whitespace.
fn trim_range(text: &str, start: usize, end: usize) -> (usize, usize) {
    let slice = &text[start..end];
    let lead = slice.len() - slice.trim_start().len();
    let trimmed = slice.trim();
    (start + lead, start + lead + trimmed.len())
}

/// The range without one pair of matching surrounding quotes.
fn unquote(text: &str, (start, end): (usize, usize)) -> (usize, usize) {
    let bytes = text[start..end].as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'"' | b'\'') && bytes[bytes.len() - 1] == bytes[0] {
        (start + 1, end - 1)
    } else {
        (start, end)
    }
}
