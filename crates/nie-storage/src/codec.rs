use nie_domain::{
    BlockKind, DecodedSource, FrontmatterField, FrontmatterValue, RawSpan, UnparsedReason,
    WikiTarget,
};
use serde_json::{json, Value};

use crate::error::StoreError;

fn corrupt(message: impl Into<String>) -> StoreError {
    StoreError::CorruptRow(message.into())
}

fn span_json(span: RawSpan) -> Value {
    json!([span.start(), span.end()])
}

fn wiki_json(w: &WikiTarget) -> Value {
    json!({ "target": w.target, "heading": w.heading, "block": w.block, "alias": w.alias })
}

/// A block kind as stored: a type name and an optional JSON payload. Payload spans are raw
/// byte offsets, like every stored span.
pub(crate) fn encode_kind(kind: &BlockKind) -> (&'static str, Option<String>) {
    let (name, payload): (&'static str, Option<Value>) = match kind {
        BlockKind::Preamble => ("preamble", None),
        BlockKind::Frontmatter { fields } => {
            let fields: Vec<Value> = fields
                .iter()
                .map(|f| {
                    json!({
                        "key": f.key,
                        "key_span": span_json(f.key_span),
                        "values": f.values.iter()
                            .map(|v| json!({ "text": v.text, "span": span_json(v.span) }))
                            .collect::<Vec<_>>(),
                    })
                })
                .collect();
            ("frontmatter", Some(json!({ "fields": fields })))
        }
        BlockKind::Heading { level, title } => (
            "heading",
            Some(json!({ "level": level, "title": span_json(*title) })),
        ),
        BlockKind::Paragraph => ("paragraph", None),
        BlockKind::ListItem => ("list_item", None),
        BlockKind::Quote => ("quote", None),
        BlockKind::CodeBlock { info } => ("code", Some(json!({ "info": info }))),
        BlockKind::ThematicBreak => ("thematic_break", None),
        BlockKind::Blank => ("blank", None),
        BlockKind::Unparsed(reason) => {
            let reason = match reason {
                UnparsedReason::UnterminatedFrontmatter => "unterminated_frontmatter",
                UnparsedReason::UnterminatedFence => "unterminated_fence",
            };
            ("unparsed", Some(json!({ "reason": reason })))
        }
        BlockKind::Wikilink(w) => ("wikilink", Some(wiki_json(w))),
        BlockKind::Embed(w) => ("embed", Some(wiki_json(w))),
        BlockKind::Tag { name } => ("tag", Some(json!({ "name": name }))),
        BlockKind::BlockReference { id } => ("block_reference", Some(json!({ "id": id }))),
    };
    (name, payload.map(|p| p.to_string()))
}

fn read_span(value: &Value, source: &DecodedSource) -> Result<RawSpan, StoreError> {
    let pair = value.as_array().ok_or_else(|| corrupt("span is not an array"))?;
    let (Some(start), Some(end)) = (
        pair.first().and_then(Value::as_u64),
        pair.get(1).and_then(Value::as_u64),
    ) else {
        return Err(corrupt("span is not two unsigned numbers"));
    };
    source
        .raw_span(start, end)
        .map_err(|e| corrupt(format!("stored span {start}..{end} is invalid for its source: {e}")))
}

fn text(value: &Value, key: &str) -> Result<String, StoreError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| corrupt(format!("payload field `{key}` is missing or not text")))
}

fn optional_text(value: &Value, key: &str) -> Result<Option<String>, StoreError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(corrupt(format!("payload field `{key}` is not text"))),
    }
}

fn read_wiki(payload: &Value) -> Result<WikiTarget, StoreError> {
    Ok(WikiTarget {
        target: text(payload, "target")?,
        heading: optional_text(payload, "heading")?,
        block: optional_text(payload, "block")?,
        alias: optional_text(payload, "alias")?,
    })
}

/// Rebuild a block kind from its stored form, validating every span against `source`.
pub(crate) fn decode_kind(
    block_type: &str,
    payload: Option<&str>,
    source: &DecodedSource,
) -> Result<BlockKind, StoreError> {
    let payload: Value = match payload {
        Some(text) => serde_json::from_str(text).map_err(|e| corrupt(format!("payload is not JSON: {e}")))?,
        None => Value::Null,
    };
    let needs_payload = |what: &str| -> Result<(), StoreError> {
        if payload.is_null() {
            Err(corrupt(format!("{what} block has no payload")))
        } else {
            Ok(())
        }
    };
    Ok(match block_type {
        "preamble" => BlockKind::Preamble,
        "paragraph" => BlockKind::Paragraph,
        "list_item" => BlockKind::ListItem,
        "quote" => BlockKind::Quote,
        "thematic_break" => BlockKind::ThematicBreak,
        "blank" => BlockKind::Blank,
        "frontmatter" => {
            needs_payload("frontmatter")?;
            let mut fields = Vec::new();
            for field in payload
                .get("fields")
                .and_then(Value::as_array)
                .ok_or_else(|| corrupt("frontmatter payload has no fields"))?
            {
                let mut values = Vec::new();
                for value in field
                    .get("values")
                    .and_then(Value::as_array)
                    .ok_or_else(|| corrupt("frontmatter field has no values"))?
                {
                    values.push(FrontmatterValue {
                        text: text(value, "text")?,
                        span: read_span(value.get("span").unwrap_or(&Value::Null), source)?,
                    });
                }
                fields.push(FrontmatterField {
                    key: text(field, "key")?,
                    key_span: read_span(field.get("key_span").unwrap_or(&Value::Null), source)?,
                    values,
                });
            }
            BlockKind::Frontmatter { fields }
        }
        "heading" => {
            needs_payload("heading")?;
            let level = payload
                .get("level")
                .and_then(Value::as_u64)
                .and_then(|l| u8::try_from(l).ok())
                .filter(|l| (1..=6).contains(l))
                .ok_or_else(|| corrupt("heading level is not 1 to 6"))?;
            BlockKind::Heading {
                level,
                title: read_span(payload.get("title").unwrap_or(&Value::Null), source)?,
            }
        }
        "code" => {
            needs_payload("code")?;
            BlockKind::CodeBlock { info: text(&payload, "info")? }
        }
        "unparsed" => {
            needs_payload("unparsed")?;
            match text(&payload, "reason")?.as_str() {
                "unterminated_frontmatter" => BlockKind::Unparsed(UnparsedReason::UnterminatedFrontmatter),
                "unterminated_fence" => BlockKind::Unparsed(UnparsedReason::UnterminatedFence),
                other => return Err(corrupt(format!("unknown unparsed reason `{other}`"))),
            }
        }
        "wikilink" => {
            needs_payload("wikilink")?;
            BlockKind::Wikilink(read_wiki(&payload)?)
        }
        "embed" => {
            needs_payload("embed")?;
            BlockKind::Embed(read_wiki(&payload)?)
        }
        "tag" => {
            needs_payload("tag")?;
            BlockKind::Tag { name: text(&payload, "name")? }
        }
        "block_reference" => {
            needs_payload("block reference")?;
            BlockKind::BlockReference { id: text(&payload, "id")? }
        }
        other => return Err(corrupt(format!("unknown block type `{other}`"))),
    })
}
