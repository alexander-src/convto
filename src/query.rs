use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use crate::data::{
    emit_env_with_options, emit_json_with_options, emit_jsonl_with_options, emit_toml_with_options,
    emit_xml_with_options, emit_yaml_with_options, parse_data, parse_json, DataFormatOptions,
    Value,
};
use crate::format::{detect_format, Family};

const MAX_QUERY_SEGMENTS: usize = 256;

/// A single step in a structured-data query expression.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathSegment {
    Key(String),
    Index(isize),
    Wildcard,
}

/// Parsed structured-data query path (e.g. `package.version`, `$.items[0].name`, `items[*].id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryPath {
    pub segments: Vec<PathSegment>,
}

/// Output format for `convto query`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryOutputFormat {
    Json,
    Yaml,
    Toml,
    Jsonl,
    Env,
    Xml,
    Raw,
}

impl QueryOutputFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            "env" | "dotenv" => Some(Self::Env),
            "xml" => Some(Self::Xml),
            "raw" => Some(Self::Raw),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Jsonl => "jsonl",
            Self::Env => "env",
            Self::Xml => "xml",
            Self::Raw => "raw",
        }
    }
}

/// Outcome error for `query_file`, distinguishing missing paths (exit 1) from invalid inputs (exit 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueryError {
    NotFound(String),
    Invalid(String),
}

fn parse_double_quoted_key(input: &str, pos: &mut usize) -> Result<String, String> {
    let bytes = input.as_bytes();
    let start = *pos;
    let mut i = start + 1;
    let mut escaped = false;
    while i < bytes.len() {
        let b = bytes[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if b == b'"' {
            let slice = &input[start..=i];
            let Value::Str(decoded) =
                parse_json(slice).map_err(|e| format!("invalid quoted key in query: {e}"))?
            else {
                return Err("invalid quoted key in query".to_string());
            };
            *pos = i + 1;
            return Ok(decoded);
        }
        i += 1;
    }
    Err("unterminated double-quoted key in query".to_string())
}

fn parse_single_quoted_key(input: &str, pos: &mut usize) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut i = *pos + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i += 1;
            let esc = *bytes
                .get(i)
                .ok_or_else(|| "unterminated escape in single-quoted key".to_string())?;
            match esc {
                b'\'' => out.push('\''),
                b'\\' => out.push('\\'),
                b'n' => out.push('\n'),
                b'r' => out.push('\r'),
                b't' => out.push('\t'),
                _ => {
                    out.push('\\');
                    let ch = input[i..].chars().next().unwrap();
                    out.push(ch);
                    i += ch.len_utf8();
                    continue;
                }
            }
            i += 1;
            continue;
        }
        if b == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                out.push('\'');
                i += 2;
                continue;
            }
            *pos = i + 1;
            return Ok(out);
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    Err("unterminated single-quoted key in query".to_string())
}

fn parse_bracket_segment(input: &str, pos: &mut usize) -> Result<PathSegment, String> {
    let bytes = input.as_bytes();
    debug_assert_eq!(bytes.get(*pos), Some(&b'['));
    *pos += 1;

    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    if *pos >= bytes.len() {
        return Err("unterminated '[' in query".to_string());
    }

    let seg = match bytes[*pos] {
        b'*' => {
            *pos += 1;
            PathSegment::Wildcard
        }
        b'"' => PathSegment::Key(parse_double_quoted_key(input, pos)?),
        b'\'' => PathSegment::Key(parse_single_quoted_key(input, pos)?),
        b'-' | b'0'..=b'9' => {
            let start = *pos;
            if bytes[*pos] == b'-' {
                *pos += 1;
            }
            let digits_start = *pos;
            while *pos < bytes.len() && bytes[*pos].is_ascii_digit() {
                *pos += 1;
            }
            if *pos == digits_start {
                return Err(format!("invalid array index in query at offset {start}"));
            }
            let raw_num = &input[start..*pos];
            let idx = raw_num
                .parse::<isize>()
                .map_err(|_| format!("array index out of range '{raw_num}'"))?;
            PathSegment::Index(idx)
        }
        b']' => return Err("empty bracket selector '[]' in query".to_string()),
        _ => {
            return Err(format!(
                "invalid bracket selector in query at offset {} (expected index, '*', or quoted key)",
                *pos
            ));
        }
    };

    while *pos < bytes.len() && bytes[*pos].is_ascii_whitespace() {
        *pos += 1;
    }
    if bytes.get(*pos) != Some(&b']') {
        return Err(format!("expected ']' in query at offset {}", *pos));
    }
    *pos += 1;
    Ok(seg)
}

fn parse_bare_key_segment(input: &str, pos: &mut usize) -> Result<PathSegment, String> {
    let bytes = input.as_bytes();
    let start = *pos;
    while *pos < bytes.len() {
        let b = bytes[*pos];
        if b == b'.' || b == b'[' {
            break;
        }
        if b == b']' {
            return Err(format!("unexpected ']' in query at offset {}", *pos));
        }
        if b.is_ascii_whitespace() {
            return Err(format!(
                "unexpected whitespace in bare key at offset {} (use [\"key with spaces\"])",
                *pos
            ));
        }
        *pos += 1;
    }
    let key = &input[start..*pos];
    if key.is_empty() {
        return Err(format!("empty path segment in query at offset {start}"));
    }
    if key == "*" {
        Ok(PathSegment::Wildcard)
    } else {
        Ok(PathSegment::Key(key.to_string()))
    }
}

/// Parse a structured-data query expression into a sequence of `PathSegment` steps.
///
/// Supported syntax:
/// - Root identity: `$` or `.`
/// - Dotted keys (with optional leading `$` or `.`): `package.version`, `$.server.port`, `.a.b`
/// - Quoted bracket keys: `$["weird.key"]`, `meta['first name']`
/// - Array indexing (including negative indices from the end): `items[0].name`, `items[-1]`
/// - Wildcard projection across arrays or object values: `items[*].name`, `services.*.port`
pub fn parse_query_path(expr: &str) -> Result<QueryPath, String> {
    let s = expr.trim();
    if s.is_empty() {
        return Err("empty query expression".to_string());
    }
    if s == "$" || s == "." {
        return Ok(QueryPath {
            segments: Vec::new(),
        });
    }

    let bytes = s.as_bytes();
    let mut pos = 0usize;
    let mut segments = Vec::new();

    if bytes[0] == b'$' {
        pos = 1;
        match bytes.get(pos) {
            Some(b'.') => {
                pos += 1;
                if pos >= bytes.len() {
                    return Err("trailing '.' in query expression".to_string());
                }
                if bytes[pos] == b'[' {
                    segments.push(parse_bracket_segment(s, &mut pos)?);
                } else {
                    segments.push(parse_bare_key_segment(s, &mut pos)?);
                }
            }
            Some(b'[') => {
                segments.push(parse_bracket_segment(s, &mut pos)?);
            }
            Some(_) => {
                return Err("invalid query: expected '.' or '[' after '$'".to_string());
            }
            None => {}
        }
    } else if bytes[0] == b'.' {
        pos = 1;
        if bytes[pos] == b'[' {
            segments.push(parse_bracket_segment(s, &mut pos)?);
        } else {
            segments.push(parse_bare_key_segment(s, &mut pos)?);
        }
    } else if bytes[0] == b'[' {
        segments.push(parse_bracket_segment(s, &mut pos)?);
    } else {
        segments.push(parse_bare_key_segment(s, &mut pos)?);
    }

    while pos < bytes.len() {
        if segments.len() >= MAX_QUERY_SEGMENTS {
            return Err(format!(
                "query path exceeds maximum depth ({MAX_QUERY_SEGMENTS} segments)"
            ));
        }
        match bytes[pos] {
            b'.' => {
                pos += 1;
                if pos >= bytes.len() {
                    return Err("trailing '.' in query expression".to_string());
                }
                if bytes[pos] == b'[' {
                    return Err(format!(
                        "unexpected '[' after '.' at offset {pos} (use '[...]' directly)"
                    ));
                }
                segments.push(parse_bare_key_segment(s, &mut pos)?);
            }
            b'[' => {
                segments.push(parse_bracket_segment(s, &mut pos)?);
            }
            _ => {
                return Err(format!(
                    "expected '.' or '[' in query at offset {pos} near '{}'",
                    &s[pos..]
                ));
            }
        }
    }

    Ok(QueryPath { segments })
}

fn step_single<'a>(cur: &'a Value, seg: &PathSegment) -> Option<&'a Value> {
    match seg {
        PathSegment::Key(key) => {
            let Value::Object(entries) = cur else {
                return None;
            };
            entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
        }
        PathSegment::Index(idx) => {
            let Value::Array(items) = cur else {
                return None;
            };
            let resolved = if *idx >= 0 {
                *idx as usize
            } else {
                items.len().checked_sub(idx.unsigned_abs())?
            };
            items.get(resolved)
        }
        PathSegment::Wildcard => None,
    }
}

fn eval_wildcard_collect(cur: &Value, rest: &[PathSegment], out: &mut Vec<Value>) {
    if rest.is_empty() {
        out.push(cur.clone());
        return;
    }
    match &rest[0] {
        PathSegment::Wildcard => match cur {
            Value::Array(items) => {
                for item in items {
                    eval_wildcard_collect(item, &rest[1..], out);
                }
            }
            Value::Object(entries) => {
                for (_, v) in entries {
                    eval_wildcard_collect(v, &rest[1..], out);
                }
            }
            _ => {}
        },
        seg => {
            if let Some(next) = step_single(cur, seg) {
                eval_wildcard_collect(next, &rest[1..], out);
            }
        }
    }
}

/// Evaluate a parsed `QueryPath` against a structured `Value`.
///
/// Wildcard queries (`*` / `[*]`) project matched elements into a `Value::Array`.
/// Returns `None` when the path cannot be resolved or yields zero matches after a wildcard filter.
pub fn eval_query(root: &Value, path: &QueryPath) -> Option<Value> {
    let first_wc = path
        .segments
        .iter()
        .position(|seg| matches!(seg, PathSegment::Wildcard));

    let Some(wc_idx) = first_wc else {
        let mut cur = root;
        for seg in &path.segments {
            cur = step_single(cur, seg)?;
        }
        return Some(cur.clone());
    };

    let mut cur = root;
    for seg in &path.segments[..wc_idx] {
        cur = step_single(cur, seg)?;
    }

    let is_container = matches!(cur, Value::Array(_) | Value::Object(_));
    if !is_container {
        return None;
    }

    let mut collected = Vec::new();
    eval_wildcard_collect(cur, &path.segments[wc_idx..], &mut collected);

    if collected.is_empty() {
        // An empty array/object with a terminal wildcard (`items[*]`) validly projects to `[]`,
        // while a non-empty container whose post-wildcard filter matched nothing is treated as missing.
        let container_empty = match cur {
            Value::Array(items) => items.is_empty(),
            Value::Object(entries) => entries.is_empty(),
            _ => false,
        };
        if container_empty && wc_idx + 1 == path.segments.len() {
            Some(Value::Array(Vec::new()))
        } else {
            None
        }
    } else {
        Some(Value::Array(collected))
    }
}

/// Parse `path` as a `Family::Data` file and evaluate query `expr` against it.
pub fn query_file(expr: &str, path: &Path) -> Result<Value, QueryError> {
    let parsed_path = parse_query_path(expr).map_err(QueryError::Invalid)?;

    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(QueryError::Invalid(format!(
                "File not found: {}",
                path.display()
            )));
        }
        Err(e) => {
            return Err(QueryError::Invalid(format!(
                "Failed to stat {}: {e}",
                path.display()
            )));
        }
    };
    if meta.is_dir() {
        return Err(QueryError::Invalid(format!(
            "Cannot query directory: {}",
            path.display()
        )));
    }
    let fmt = detect_format(path).ok_or_else(|| {
        QueryError::Invalid(format!(
            "Unrecognized file format for {} (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
            path.display()
        ))
    })?;
    if fmt.family() != Family::Data {
        return Err(QueryError::Invalid(format!(
            "{} is {} ({}), not a structured data file (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
            path.display(),
            fmt,
            fmt.family()
        )));
    }
    let text = fs::read_to_string(path)
        .map_err(|e| QueryError::Invalid(format!("Failed to read {}: {e}", path.display())))?;
    let root = parse_data(&text, fmt).map_err(|e| {
        QueryError::Invalid(format!("Failed to parse {} as {fmt}: {e}", path.display()))
    })?;

    eval_query(&root, &parsed_path)
        .ok_or_else(|| QueryError::NotFound(format!("path not found: {expr}")))
}

fn push_raw_scalar(val: &Value, out: &mut String) -> bool {
    match val {
        Value::Null => {
            out.push_str("null");
            true
        }
        Value::Bool(b) => {
            out.push_str(if *b { "true" } else { "false" });
            true
        }
        Value::Int(i) => {
            let _ = write!(out, "{i}");
            true
        }
        Value::Float(f) => {
            if f.is_finite() {
                let _ = write!(out, "{f}");
            } else {
                out.push_str("null");
            }
            true
        }
        Value::Str(s) => {
            out.push_str(s);
            true
        }
        Value::Array(_) | Value::Object(_) => false,
    }
}

/// Format an extracted `Value` according to `--format` / `--raw` and `DataFormatOptions`.
pub fn format_query_value(
    val: &Value,
    format: QueryOutputFormat,
    opts: &DataFormatOptions,
) -> Result<String, String> {
    match format {
        QueryOutputFormat::Json => Ok(emit_json_with_options(val, opts)),
        QueryOutputFormat::Yaml => Ok(emit_yaml_with_options(val, opts)),
        QueryOutputFormat::Toml => emit_toml_with_options(val, opts),
        QueryOutputFormat::Jsonl => Ok(emit_jsonl_with_options(val, opts)),
        QueryOutputFormat::Env => emit_env_with_options(val, opts),
        QueryOutputFormat::Xml => emit_xml_with_options(val, opts),
        QueryOutputFormat::Raw => {
            let mut out = String::new();
            if push_raw_scalar(val, &mut out) {
                out.push('\n');
                return Ok(out);
            }
            if let Value::Array(items) = val {
                if items
                    .iter()
                    .all(|v| !matches!(v, Value::Array(_) | Value::Object(_)))
                {
                    for item in items {
                        push_raw_scalar(item, &mut out);
                        out.push('\n');
                    }
                    return Ok(out);
                }
                return Ok(emit_jsonl_with_options(val, opts));
            }
            Ok(emit_json_with_options(val, opts))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::parse_json;

    #[test]
    fn parses_all_query_path_syntaxes_and_rejects_malformed() {
        assert_eq!(parse_query_path("$").unwrap().segments, vec![]);
        assert_eq!(parse_query_path(".").unwrap().segments, vec![]);
        assert_eq!(
            parse_query_path("package.version").unwrap().segments,
            vec![
                PathSegment::Key("package".into()),
                PathSegment::Key("version".into()),
            ]
        );
        assert_eq!(
            parse_query_path("$.server.port").unwrap().segments,
            vec![
                PathSegment::Key("server".into()),
                PathSegment::Key("port".into()),
            ]
        );
        assert_eq!(
            parse_query_path(".server.port").unwrap().segments,
            vec![
                PathSegment::Key("server".into()),
                PathSegment::Key("port".into()),
            ]
        );
        assert_eq!(
            parse_query_path(r#"$["weird.key"][0].name"#)
                .unwrap()
                .segments,
            vec![
                PathSegment::Key("weird.key".into()),
                PathSegment::Index(0),
                PathSegment::Key("name".into()),
            ]
        );
        assert_eq!(
            parse_query_path("items[-1]").unwrap().segments,
            vec![PathSegment::Key("items".into()), PathSegment::Index(-1)]
        );
        assert_eq!(
            parse_query_path("items[*].name").unwrap().segments,
            vec![
                PathSegment::Key("items".into()),
                PathSegment::Wildcard,
                PathSegment::Key("name".into()),
            ]
        );
        assert_eq!(
            parse_query_path("meta['first name'][*]").unwrap().segments,
            vec![
                PathSegment::Key("meta".into()),
                PathSegment::Key("first name".into()),
                PathSegment::Wildcard,
            ]
        );

        for bad in [
            "",
            "   ",
            "$foo",
            "$.",
            "a..b",
            "a.",
            "items[]",
            "items[abc]",
            "items[0",
            "items[0]foo",
            "a]b",
            "a b.c",
            "items.[0]",
            r#"$["unterminated]"#,
            "$['unterminated]",
        ] {
            assert!(
                parse_query_path(bad).is_err(),
                "expected syntax error for '{bad}'"
            );
        }
    }

    #[test]
    fn evaluates_keys_indices_negative_indices_wildcards_and_formats() {
        let doc = parse_json(
            r#"{
              "package": {"name": "convto", "version": "0.4.0"},
              "weird.key": {"nested": true},
              "items": [
                {"id": 1, "name": "alpha", "tags": ["a", "b"]},
                {"id": 2, "name": "beta", "tags": ["c"]},
                {"id": 3, "other": 99}
              ],
              "empty": []
            }"#,
        )
        .unwrap();

        let q = |expr: &str| eval_query(&doc, &parse_query_path(expr).unwrap());

        assert_eq!(q("package.version"), Some(Value::Str("0.4.0".into())));
        assert_eq!(q("$.package.name"), Some(Value::Str("convto".into())));
        assert_eq!(q(r#"$["weird.key"].nested"#), Some(Value::Bool(true)));
        assert_eq!(q("items[0].name"), Some(Value::Str("alpha".into())));
        assert_eq!(q("items[-1].id"), Some(Value::Int(3)));
        assert_eq!(q("items[-3].name"), Some(Value::Str("alpha".into())));
        assert_eq!(q("items[-4]"), None);
        assert_eq!(q("items[99]"), None);
        assert_eq!(q("package.missing"), None);

        // Wildcard projection across array and nested wildcards.
        assert_eq!(
            q("items[*].name"),
            Some(Value::Array(vec![
                Value::Str("alpha".into()),
                Value::Str("beta".into()),
            ]))
        );
        assert_eq!(
            q("items[*].tags[*]"),
            Some(Value::Array(vec![
                Value::Str("a".into()),
                Value::Str("b".into()),
                Value::Str("c".into()),
            ]))
        );
        assert_eq!(q("items[*].missing"), None);
        assert_eq!(q("empty[*]"), Some(Value::Array(Vec::new())));
        assert_eq!(q("missing[*].name"), None);
        assert_eq!(q("package.version[*]"), None);

        // Output formatting: raw, json, compact+sorted, yaml, jsonl.
        let opts = DataFormatOptions {
            compact: true,
            sort_keys: true,
            indent: None,
        };
        assert_eq!(
            format_query_value(
                &q("package.version").unwrap(),
                QueryOutputFormat::Raw,
                &DataFormatOptions::default()
            )
            .unwrap(),
            "0.4.0\n"
        );
        assert_eq!(
            format_query_value(
                &q("items[*].name").unwrap(),
                QueryOutputFormat::Raw,
                &DataFormatOptions::default()
            )
            .unwrap(),
            "alpha\nbeta\n"
        );
        assert_eq!(
            format_query_value(&q("package").unwrap(), QueryOutputFormat::Json, &opts).unwrap(),
            "{\"name\":\"convto\",\"version\":\"0.4.0\"}\n"
        );
        assert_eq!(
            format_query_value(
                &q("items[*].name").unwrap(),
                QueryOutputFormat::Jsonl,
                &DataFormatOptions::default()
            )
            .unwrap(),
            "\"alpha\"\n\"beta\"\n"
        );
    }
}
