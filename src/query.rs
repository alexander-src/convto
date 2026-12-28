use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::Path;

use crate::data::{
    emit_delimited_with_options, emit_env_with_options, emit_json_with_options,
    emit_jsonl_with_options, emit_toml_with_options, emit_xml_with_options, emit_yaml_with_options,
    parse_data, parse_json, DataFormatOptions, Value,
};
use crate::format::{detect_format, Family, Format};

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
    Csv,
    Tsv,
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
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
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
            Self::Csv => "csv",
            Self::Tsv => "tsv",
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

/// Comparison operator supported in `--where` filter predicates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    IContains,
    StartsWith,
    EndsWith,
}

/// Typed literal on the right-hand side of a `--where` predicate.
#[derive(Debug, Clone, PartialEq)]
pub enum WhereLiteral {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    QuotedStr(String),
}

impl WhereLiteral {
    fn as_contains_needle(&self) -> Option<String> {
        match self {
            Self::Null => None,
            Self::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
            Self::Int(i) => Some(i.to_string()),
            Self::Float(f) => Some(f.to_string()),
            Self::Str(s) | Self::QuotedStr(s) => Some(s.clone()),
        }
    }
}

/// Parsed `--where` filter predicate (`<field> <op> <literal>`).
#[derive(Debug, Clone, PartialEq)]
pub struct WhereClause {
    pub field: QueryPath,
    pub op: CompareOp,
    pub value: WhereLiteral,
}

/// Parsed `--select` field projection entry preserving output key name and source path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectField {
    pub key: String,
    pub path: QueryPath,
}

/// Composable row/array/object pipeline options for `convto query`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueryOptions {
    pub where_clauses: Vec<WhereClause>,
    pub select: Vec<SelectField>,
    pub sort_by: Option<QueryPath>,
    pub desc: bool,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
    pub count: bool,
    pub group_by: Option<QueryPath>,
    pub sum: Option<QueryPath>,
    pub avg: Option<QueryPath>,
    pub stddev: Option<QueryPath>,
    pub median: Option<QueryPath>,
    pub min: Option<QueryPath>,
    pub max: Option<QueryPath>,
    pub count_distinct: Option<QueryPath>,
    pub distinct: bool,
    pub distinct_by: Option<QueryPath>,
}

impl QueryOptions {
    pub fn is_empty(&self) -> bool {
        self.where_clauses.is_empty()
            && self.select.is_empty()
            && self.sort_by.is_none()
            && !self.desc
            && self.limit.is_none()
            && self.offset.is_none()
            && !self.count
            && self.group_by.is_none()
            && self.sum.is_none()
            && self.avg.is_none()
            && self.stddev.is_none()
            && self.median.is_none()
            && self.min.is_none()
            && self.max.is_none()
            && self.count_distinct.is_none()
            && !self.distinct
            && self.distinct_by.is_none()
    }

    /// Validate flag combinations (`--desc` requires `--sort-by`, numeric aggregations
    /// require `--group-by`, `--distinct` and `--distinct-by` are mutually exclusive, and
    /// `--group-by` cannot be combined with `--count`, `--select`, `--distinct`, or `--distinct-by`).
    pub fn validate(&self) -> Result<(), String> {
        if self.desc && self.sort_by.is_none() {
            return Err("'--desc' requires '--sort-by <field>'".to_string());
        }
        if self.distinct && self.distinct_by.is_some() {
            return Err("conflicting options '--distinct' and '--distinct-by'".to_string());
        }
        if self.group_by.is_none() {
            for (flag, opt) in [
                ("--sum", &self.sum),
                ("--avg", &self.avg),
                ("--stddev", &self.stddev),
                ("--median", &self.median),
                ("--min", &self.min),
                ("--max", &self.max),
                ("--count-distinct", &self.count_distinct),
            ] {
                if opt.is_some() {
                    return Err(format!("'{flag}' requires '--group-by <field>'"));
                }
            }
        } else {
            if self.count {
                return Err(
                    "conflicting options '--group-by' and '--count' (grouped rows already include 'count')"
                        .to_string(),
                );
            }
            if !self.select.is_empty() {
                return Err("conflicting options '--group-by' and '--select'".to_string());
            }
            if self.distinct {
                return Err(
                    "conflicting options '--group-by' and '--distinct' (grouped rows already have distinct keys)"
                        .to_string(),
                );
            }
            if self.distinct_by.is_some() {
                return Err("conflicting options '--group-by' and '--distinct-by'".to_string());
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
enum NumVal {
    Int(i64),
    Float(f64),
}

fn parse_strict_number(raw: &str) -> Option<NumVal> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let start = if bytes[0] == b'-' { 1 } else { 0 };
    if start >= bytes.len() || !bytes[start].is_ascii_digit() {
        return None;
    }
    let is_int_syntax = if bytes[start] == b'0' {
        start + 1 == bytes.len()
    } else {
        bytes[start..].iter().all(|b| b.is_ascii_digit())
    };
    if is_int_syntax {
        if let Ok(i) = s.parse::<i64>() {
            return Some(NumVal::Int(i));
        }
    }
    // Reject leading-zero non-fractional strings such as "00123" so IDs/ZIPs stay strings.
    if bytes[start] == b'0'
        && start + 1 < bytes.len()
        && !matches!(bytes[start + 1], b'.' | b'e' | b'E')
    {
        return None;
    }
    if !bytes[start..]
        .iter()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return None;
    }
    let f = s.parse::<f64>().ok()?;
    if f.is_finite() {
        Some(NumVal::Float(f))
    } else {
        None
    }
}

fn cmp_i64_f64(i: i64, f: f64) -> Ordering {
    // 2^63 is exactly representable in IEEE-754 f64; i64::MAX is 2^63 - 1.
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if f < (i64::MIN as f64) {
        return Ordering::Greater;
    }
    if f >= TWO_POW_63 {
        return Ordering::Less;
    }
    let trunc = f.trunc();
    let trunc_i = trunc as i64;
    match i.cmp(&trunc_i) {
        Ordering::Equal => {
            if f == trunc {
                Ordering::Equal
            } else if f > trunc {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        ord => ord,
    }
}

fn cmp_numbers(a: NumVal, b: NumVal) -> Ordering {
    match (a, b) {
        (NumVal::Int(x), NumVal::Int(y)) => x.cmp(&y),
        (NumVal::Float(x), NumVal::Float(y)) => {
            if x == y {
                Ordering::Equal
            } else if x < y {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        (NumVal::Int(x), NumVal::Float(y)) => cmp_i64_f64(x, y),
        (NumVal::Float(x), NumVal::Int(y)) => cmp_i64_f64(y, x).reverse(),
    }
}

fn parse_where_literal(rhs: &str) -> Result<WhereLiteral, String> {
    let s = rhs.trim();
    if s.is_empty() {
        return Err("missing value after operator in --where expression".to_string());
    }
    let bytes = s.as_bytes();
    if bytes[0] == b'"' {
        let mut pos = 0usize;
        let decoded = parse_double_quoted_key(s, &mut pos)
            .map_err(|e| format!("invalid double-quoted value in --where: {e}"))?;
        if !s[pos..].trim().is_empty() {
            return Err(format!(
                "unexpected trailing characters after quoted value in --where: '{}'",
                s[pos..].trim()
            ));
        }
        return Ok(WhereLiteral::QuotedStr(decoded));
    }
    if bytes[0] == b'\'' {
        let mut pos = 0usize;
        let decoded = parse_single_quoted_key(s, &mut pos)
            .map_err(|e| format!("invalid single-quoted value in --where: {e}"))?;
        if !s[pos..].trim().is_empty() {
            return Err(format!(
                "unexpected trailing characters after quoted value in --where: '{}'",
                s[pos..].trim()
            ));
        }
        return Ok(WhereLiteral::QuotedStr(decoded));
    }
    match s {
        "null" => Ok(WhereLiteral::Null),
        "true" => Ok(WhereLiteral::Bool(true)),
        "false" => Ok(WhereLiteral::Bool(false)),
        _ => match parse_strict_number(s) {
            Some(NumVal::Int(i)) => Ok(WhereLiteral::Int(i)),
            Some(NumVal::Float(f)) => Ok(WhereLiteral::Float(f)),
            None => Ok(WhereLiteral::Str(s.to_string())),
        },
    }
}

/// Parse a `--where` filter expression such as `status==200`, `latency_ms>=50`,
/// `user.role!=guest`, or `path~=/api`.
pub fn parse_where_clause(raw: &str) -> Result<WhereClause, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("empty --where expression".to_string());
    }
    let bytes = s.as_bytes();
    let mut bracket_depth: usize = 0;
    let mut quote: Option<u8> = None;
    let mut escaped = false;
    let mut found: Option<(CompareOp, usize, usize)> = None;

    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                if q == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
            i += 1;
            continue;
        }
        if b == b'[' {
            bracket_depth += 1;
            i += 1;
            continue;
        }
        if b == b']' {
            bracket_depth = bracket_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if bracket_depth == 0 {
            let next = bytes.get(i + 1).copied();
            let next2 = bytes.get(i + 2).copied();
            match b {
                b'=' => {
                    if next == Some(b'=') {
                        if next2 == Some(b'=') {
                            return Err("invalid operator '===' in --where expression (use '==')"
                                .to_string());
                        }
                        found = Some((CompareOp::Eq, i, i + 2));
                        break;
                    }
                    if next == Some(b'~') {
                        return Err(
                            "invalid operator '=~' in --where expression (use '~=' for substring/contains match)"
                                .to_string(),
                        );
                    }
                    return Err(
                        "invalid operator '=' in --where expression (use '==' for equality)"
                            .to_string(),
                    );
                }
                b'!' => {
                    if next == Some(b'=') {
                        if next2 == Some(b'=') {
                            return Err("invalid operator '!==' in --where expression (use '!=')"
                                .to_string());
                        }
                        found = Some((CompareOp::Ne, i, i + 2));
                        break;
                    }
                    return Err(
                        "invalid operator '!' in --where expression (use '!=' for inequality)"
                            .to_string(),
                    );
                }
                b'~' => {
                    if next == Some(b'=') {
                        found = Some((CompareOp::Contains, i, i + 2));
                        break;
                    }
                    if next == Some(b'*') {
                        if next2 == Some(b'=') {
                            found = Some((CompareOp::IContains, i, i + 3));
                            break;
                        }
                        return Err(
                            "invalid operator '~*' in --where expression (use '~*=' for case-insensitive contains match)"
                                .to_string(),
                        );
                    }
                    return Err(
                        "invalid operator '~' in --where expression (use '~=' or '~*=' for contains match)"
                            .to_string(),
                    );
                }
                b'^' => {
                    if next == Some(b'=') {
                        found = Some((CompareOp::StartsWith, i, i + 2));
                        break;
                    }
                    return Err(
                        "invalid operator '^' in --where expression (use '^=' for prefix match)"
                            .to_string(),
                    );
                }
                b'$' if i > 0 && next == Some(b'=') => {
                    found = Some((CompareOp::EndsWith, i, i + 2));
                    break;
                }
                b'<' => {
                    if next == Some(b'=') {
                        found = Some((CompareOp::Le, i, i + 2));
                        break;
                    }
                    if matches!(next, Some(b'<' | b'>')) {
                        return Err(format!(
                            "invalid operator '{}' in --where expression (supported: ==, !=, <, <=, >, >=, ~=, ~*=, ^=, $=)",
                            &s[i..i + 2]
                        ));
                    }
                    found = Some((CompareOp::Lt, i, i + 1));
                    break;
                }
                b'>' => {
                    if next == Some(b'=') {
                        found = Some((CompareOp::Ge, i, i + 2));
                        break;
                    }
                    if next == Some(b'>') {
                        return Err(
                            "invalid operator '>>' in --where expression (supported: ==, !=, <, <=, >, >=, ~=, ~*=, ^=, $=)"
                                .to_string(),
                        );
                    }
                    found = Some((CompareOp::Gt, i, i + 1));
                    break;
                }
                _ => {}
            }
        }
        i += 1;
    }

    let Some((op, op_start, op_end)) = found else {
        return Err(format!(
            "invalid --where expression '{s}': expected operator (==, !=, <, <=, >, >=, ~=, ~*=, ^=, or $=)"
        ));
    };
    let lhs = s[..op_start].trim();
    if lhs.is_empty() {
        return Err(format!(
            "missing field path before operator in --where expression '{s}'"
        ));
    }
    let rhs = s[op_end..].trim();
    if rhs.is_empty() {
        return Err(format!(
            "missing value after operator in --where expression '{s}'"
        ));
    }
    let field =
        parse_query_path(lhs).map_err(|e| format!("invalid field path in --where '{s}': {e}"))?;
    let value = parse_where_literal(rhs)?;
    Ok(WhereClause { field, op, value })
}

/// Parse a comma-separated `--select` field list (preserving user-specified field order).
pub fn parse_select_fields(raw: &str) -> Result<Vec<SelectField>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("--select requires one or more comma-separated field paths".to_string());
    }
    let bytes = s.as_bytes();
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let mut bracket_depth: usize = 0;
    let mut quote: Option<u8> = None;
    let mut escaped = false;

    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                if q == b'\'' && bytes.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'[' {
            bracket_depth += 1;
        } else if b == b']' {
            bracket_depth = bracket_depth.saturating_sub(1);
        } else if b == b',' && bracket_depth == 0 {
            parts.push(&s[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    parts.push(&s[start..]);

    let mut fields = Vec::with_capacity(parts.len());
    for piece in parts {
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            return Err(format!("empty field name in --select '{raw}'"));
        }
        let path = parse_query_path(trimmed)
            .map_err(|e| format!("invalid field '{trimmed}' in --select: {e}"))?;
        if path.segments.is_empty() {
            return Err(format!(
                "invalid field '{trimmed}' in --select: root selector cannot be projected as a key"
            ));
        }
        let key = if path.segments.len() == 1 {
            if let PathSegment::Key(ref k) = path.segments[0] {
                k.clone()
            } else {
                normalize_select_key(trimmed)
            }
        } else {
            normalize_select_key(trimmed)
        };
        if !fields.iter().any(|f: &SelectField| f.key == key) {
            fields.push(SelectField { key, path });
        }
    }
    Ok(fields)
}

fn normalize_select_key(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("$.") {
        rest.to_string()
    } else if let Some(rest) = raw.strip_prefix('.') {
        rest.to_string()
    } else if let Some(rest) = raw.strip_prefix("$[") {
        format!("[{rest}")
    } else {
        raw.to_string()
    }
}

fn value_kind_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn resolve_non_wildcard_ref<'a>(root: &'a Value, path: &QueryPath) -> Option<&'a Value> {
    let mut cur = root;
    for seg in &path.segments {
        cur = step_single(cur, seg)?;
    }
    Some(cur)
}

fn has_wildcard(path: &QueryPath) -> bool {
    path.segments
        .iter()
        .any(|seg| matches!(seg, PathSegment::Wildcard))
}

fn value_as_num(val: &Value, coerce_strings: bool) -> Option<NumVal> {
    match val {
        Value::Int(i) => Some(NumVal::Int(*i)),
        Value::Float(f) if f.is_finite() => Some(NumVal::Float(*f)),
        Value::Str(s) if coerce_strings => parse_strict_number(s),
        _ => None,
    }
}

fn literal_as_num(lit: &WhereLiteral) -> Option<NumVal> {
    match lit {
        WhereLiteral::Int(i) => Some(NumVal::Int(*i)),
        WhereLiteral::Float(f) if f.is_finite() => Some(NumVal::Float(*f)),
        _ => None,
    }
}

fn value_eq_literal(lhs: &Value, rhs: &WhereLiteral, coerce_strings: bool) -> bool {
    match (lhs, rhs) {
        (Value::Null, WhereLiteral::Null) => true,
        (Value::Str(s), WhereLiteral::Null) if coerce_strings && s.is_empty() => true,
        (Value::Bool(a), WhereLiteral::Bool(b)) => a == b,
        (Value::Str(s), WhereLiteral::Bool(b)) if coerce_strings => {
            matches!(
                (s.trim(), *b),
                ("true" | "TRUE" | "True", true) | ("false" | "FALSE" | "False", false)
            )
        }
        (Value::Str(a), WhereLiteral::Str(b) | WhereLiteral::QuotedStr(b)) => a == b,
        _ => {
            if let (Some(a), Some(b)) = (value_as_num(lhs, coerce_strings), literal_as_num(rhs)) {
                cmp_numbers(a, b) == Ordering::Equal
            } else {
                false
            }
        }
    }
}

fn eval_where_on_value(
    lhs: &Value,
    op: CompareOp,
    rhs: &WhereLiteral,
    coerce_strings: bool,
) -> bool {
    match op {
        CompareOp::Eq => value_eq_literal(lhs, rhs, coerce_strings),
        CompareOp::Ne => !value_eq_literal(lhs, rhs, coerce_strings),
        CompareOp::Contains => match lhs {
            Value::Str(s) => match rhs.as_contains_needle() {
                Some(needle) => s.contains(&needle),
                None => false,
            },
            Value::Array(items) => items
                .iter()
                .any(|item| value_eq_literal(item, rhs, coerce_strings)),
            _ => false,
        },
        CompareOp::IContains => match rhs.as_contains_needle() {
            Some(needle) => {
                let needle_lower = needle.to_lowercase();
                match lhs {
                    Value::Str(s) => s.to_lowercase().contains(&needle_lower),
                    Value::Array(items) => items.iter().any(|item| match item {
                        Value::Str(s) => s.to_lowercase().contains(&needle_lower),
                        _ => value_eq_literal(item, rhs, coerce_strings),
                    }),
                    _ => false,
                }
            }
            None => false,
        },
        CompareOp::StartsWith => match lhs {
            Value::Str(s) => rhs
                .as_contains_needle()
                .is_some_and(|needle| s.starts_with(&needle)),
            _ => false,
        },
        CompareOp::EndsWith => match lhs {
            Value::Str(s) => rhs
                .as_contains_needle()
                .is_some_and(|needle| s.ends_with(&needle)),
            _ => false,
        },
        CompareOp::Lt | CompareOp::Le | CompareOp::Gt | CompareOp::Ge => {
            if matches!(lhs, Value::Null) || matches!(rhs, WhereLiteral::Null) {
                return false;
            }
            let ord = if let (Some(a), Some(b)) =
                (value_as_num(lhs, coerce_strings), literal_as_num(rhs))
            {
                cmp_numbers(a, b)
            } else if let (Value::Str(a), WhereLiteral::Str(b) | WhereLiteral::QuotedStr(b)) =
                (lhs, rhs)
            {
                a.cmp(b)
            } else if let (Value::Bool(a), WhereLiteral::Bool(b)) = (lhs, rhs) {
                a.cmp(b)
            } else {
                return false;
            };
            match op {
                CompareOp::Lt => ord == Ordering::Less,
                CompareOp::Le => ord != Ordering::Greater,
                CompareOp::Gt => ord == Ordering::Greater,
                CompareOp::Ge => ord != Ordering::Less,
                _ => unreachable!(),
            }
        }
    }
}

fn matches_where_clause(item: &Value, clause: &WhereClause, coerce_strings: bool) -> bool {
    if has_wildcard(&clause.field) {
        let owned = eval_query(item, &clause.field);
        let lhs = owned.as_ref().unwrap_or(&Value::Null);
        eval_where_on_value(lhs, clause.op, &clause.value, coerce_strings)
    } else {
        let lhs = resolve_non_wildcard_ref(item, &clause.field).unwrap_or(&Value::Null);
        eval_where_on_value(lhs, clause.op, &clause.value, coerce_strings)
    }
}

#[derive(Debug)]
enum SortKey {
    Bool(bool),
    Number(NumVal),
    Str(String),
    Complex(String),
    Null,
}

impl SortKey {
    fn from_value(val: Option<&Value>, coerce_strings: bool) -> Self {
        let Some(v) = val else {
            return Self::Null;
        };
        match v {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Int(i) => Self::Number(NumVal::Int(*i)),
            Value::Float(f) if f.is_finite() => Self::Number(NumVal::Float(*f)),
            Value::Float(_) => Self::Null,
            Value::Str(s) => {
                if coerce_strings {
                    if s.is_empty() {
                        return Self::Null;
                    }
                    if let Some(n) = parse_strict_number(s) {
                        return Self::Number(n);
                    }
                }
                Self::Str(s.clone())
            }
            Value::Array(_) | Value::Object(_) => Self::Complex(emit_json_with_options(
                v,
                &DataFormatOptions {
                    compact: true,
                    sort_keys: true,
                    indent: None,
                },
            )),
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Bool(_) => 0,
            Self::Number(_) => 1,
            Self::Str(_) => 2,
            Self::Complex(_) => 3,
            Self::Null => 4,
        }
    }

    fn cmp_nulls_last(&self, other: &Self, desc: bool) -> Ordering {
        match (self, other) {
            (Self::Null, Self::Null) => Ordering::Equal,
            (Self::Null, _) => Ordering::Greater,
            (_, Self::Null) => Ordering::Less,
            _ => {
                let ord = match (self, other) {
                    (Self::Bool(a), Self::Bool(b)) => a.cmp(b),
                    (Self::Number(a), Self::Number(b)) => cmp_numbers(*a, *b),
                    (Self::Str(a), Self::Str(b)) => a.cmp(b),
                    (Self::Complex(a), Self::Complex(b)) => a.cmp(b),
                    _ => self.rank().cmp(&other.rank()),
                };
                if desc {
                    ord.reverse()
                } else {
                    ord
                }
            }
        }
    }
}

fn project_object(obj: &Value, fields: &[SelectField]) -> Value {
    let mut out = Vec::with_capacity(fields.len());
    for field in fields {
        let val = if has_wildcard(&field.path) {
            eval_query(obj, &field.path).unwrap_or(Value::Null)
        } else {
            resolve_non_wildcard_ref(obj, &field.path)
                .cloned()
                .unwrap_or(Value::Null)
        };
        out.push((field.key.clone(), val));
    }
    Value::Object(out)
}

fn clean_zero(f: f64) -> f64 {
    if f == 0.0 {
        0.0
    } else {
        f
    }
}

fn num_to_value(n: NumVal) -> Value {
    match n {
        NumVal::Int(i) => Value::Int(i),
        NumVal::Float(f) => Value::Float(clean_zero(f)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum GroupKey {
    Null,
    Bool(bool),
    Int(i64),
    Float(u64),
    Str(String),
    Complex(String),
}

impl GroupKey {
    fn key_of(val: &Value, coerce_strings: bool) -> Self {
        const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
        match val {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Int(i) => Self::Int(*i),
            Value::Float(f) => {
                if !f.is_finite() {
                    return Self::Null;
                }
                if f.fract() == 0.0 && *f >= (i64::MIN as f64) && *f < TWO_POW_63 {
                    let fi = *f as i64;
                    if (fi as f64) == *f {
                        return Self::Int(fi);
                    }
                }
                Self::Float(clean_zero(*f).to_bits())
            }
            Value::Str(s) => {
                if coerce_strings && s.is_empty() {
                    Self::Null
                } else {
                    Self::Str(s.clone())
                }
            }
            other @ (Value::Array(_) | Value::Object(_)) => {
                let canon = emit_json_with_options(
                    other,
                    &DataFormatOptions {
                        compact: true,
                        sort_keys: true,
                        indent: None,
                    },
                );
                Self::Complex(canon)
            }
        }
    }

    fn from_value(val: Value, coerce_strings: bool) -> (Self, Value) {
        const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
        match val {
            Value::Null => (Self::Null, Value::Null),
            Value::Bool(b) => (Self::Bool(b), Value::Bool(b)),
            Value::Int(i) => (Self::Int(i), Value::Int(i)),
            Value::Float(f) => {
                if !f.is_finite() {
                    return (Self::Null, Value::Null);
                }
                if f.fract() == 0.0 && f >= (i64::MIN as f64) && f < TWO_POW_63 {
                    let fi = f as i64;
                    if (fi as f64) == f {
                        return (Self::Int(fi), Value::Int(fi));
                    }
                }
                let cleaned = clean_zero(f);
                (Self::Float(cleaned.to_bits()), Value::Float(cleaned))
            }
            Value::Str(s) => {
                if coerce_strings && s.is_empty() {
                    (Self::Null, Value::Null)
                } else {
                    (Self::Str(s.clone()), Value::Str(s))
                }
            }
            other @ (Value::Array(_) | Value::Object(_)) => {
                let canon = emit_json_with_options(
                    &other,
                    &DataFormatOptions {
                        compact: true,
                        sort_keys: true,
                        indent: None,
                    },
                );
                (Self::Complex(canon), other)
            }
        }
    }
}

#[derive(Debug, Clone)]
struct KahanAcc {
    count: u64,
    sum: f64,
    comp: f64,
    all_ints: bool,
    int_sum: Option<i64>,
}

impl KahanAcc {
    fn new() -> Self {
        Self {
            count: 0,
            sum: 0.0,
            comp: 0.0,
            all_ints: true,
            int_sum: Some(0),
        }
    }

    fn add(&mut self, num: NumVal) {
        self.count += 1;
        let x = match num {
            NumVal::Int(i) => {
                if self.all_ints {
                    self.int_sum = self.int_sum.and_then(|acc| acc.checked_add(i));
                }
                i as f64
            }
            NumVal::Float(f) => {
                self.all_ints = false;
                self.int_sum = None;
                f
            }
        };
        // Neumaier improved Kahan-Babuska compensated summation.
        let t = self.sum + x;
        if self.sum.abs() >= x.abs() {
            self.comp += (self.sum - t) + x;
        } else {
            self.comp += (x - t) + self.sum;
        }
        self.sum = t;
    }

    fn sum_value(&self) -> Value {
        if self.count == 0 {
            return Value::Null;
        }
        if self.all_ints {
            if let Some(i) = self.int_sum {
                return Value::Int(i);
            }
        }
        Value::Float(clean_zero(self.sum + self.comp))
    }

    fn avg_value(&self) -> Value {
        if self.count == 0 {
            return Value::Null;
        }
        if self.all_ints {
            if let Some(i) = self.int_sum {
                return Value::Float(clean_zero((i as f64) / (self.count as f64)));
            }
        }
        Value::Float(clean_zero((self.sum + self.comp) / (self.count as f64)))
    }
}

struct WelfordAcc {
    count: u64,
    mean: f64,
    m2: f64,
}

impl WelfordAcc {
    fn new() -> Self {
        Self {
            count: 0,
            mean: 0.0,
            m2: 0.0,
        }
    }

    fn add(&mut self, num: NumVal) {
        let x = match num {
            NumVal::Int(i) => i as f64,
            NumVal::Float(f) => f,
        };
        if !x.is_finite() {
            return;
        }
        self.count += 1;
        let delta = x - self.mean;
        self.mean += delta / (self.count as f64);
        let delta2 = x - self.mean;
        self.m2 += delta * delta2;
    }

    /// Sample standard deviation (`n - 1` denominator; `null` when fewer than 2 numeric values).
    fn stddev_value(&self) -> Value {
        if self.count < 2 {
            return Value::Null;
        }
        let var = (self.m2 / ((self.count - 1) as f64)).max(0.0);
        let sd = var.sqrt();
        if sd.is_finite() {
            Value::Float(clean_zero(sd))
        } else {
            Value::Null
        }
    }
}

struct GroupAcc {
    key: Value,
    count: u64,
    sum: Option<KahanAcc>,
    avg: Option<KahanAcc>,
    stddev: Option<WelfordAcc>,
    median: Option<Vec<NumVal>>,
    min: Option<Option<NumVal>>,
    max: Option<Option<NumVal>>,
    count_distinct: Option<HashSet<GroupKey>>,
}

fn compute_median(mut vals: Vec<NumVal>) -> Value {
    if vals.is_empty() {
        return Value::Null;
    }
    vals.sort_by(|a, b| cmp_numbers(*a, *b));
    let mid = vals.len() / 2;
    if vals.len() % 2 == 1 {
        return num_to_value(vals[mid]);
    }
    match (vals[mid - 1], vals[mid]) {
        (NumVal::Int(a), NumVal::Int(b)) => {
            let sum = i128::from(a) + i128::from(b);
            if sum % 2 == 0 {
                Value::Int((sum / 2) as i64)
            } else {
                Value::Float(clean_zero((sum as f64) * 0.5))
            }
        }
        (lo, hi) => {
            let a = match lo {
                NumVal::Int(i) => i as f64,
                NumVal::Float(f) => f,
            };
            let b = match hi {
                NumVal::Int(i) => i as f64,
                NumVal::Float(f) => f,
            };
            Value::Float(clean_zero(a * 0.5 + b * 0.5))
        }
    }
}

fn extract_field_value(item: &Value, path: &QueryPath) -> Value {
    if has_wildcard(path) {
        eval_query(item, path).unwrap_or(Value::Null)
    } else {
        resolve_non_wildcard_ref(item, path)
            .cloned()
            .unwrap_or(Value::Null)
    }
}

fn extract_field_num(item: &Value, path: &QueryPath, coerce_strings: bool) -> Option<NumVal> {
    if has_wildcard(path) {
        eval_query(item, path).and_then(|v| value_as_num(&v, coerce_strings))
    } else {
        resolve_non_wildcard_ref(item, path).and_then(|v| value_as_num(v, coerce_strings))
    }
}

fn aggregate_groups(
    items: Vec<Value>,
    group_path: &QueryPath,
    opts: &QueryOptions,
    coerce_strings: bool,
) -> Value {
    let mut groups: Vec<GroupAcc> = Vec::new();
    let mut index_map: HashMap<GroupKey, usize> = HashMap::new();

    for item in &items {
        let raw_key = extract_field_value(item, group_path);
        let (bucket_key, display_key) = GroupKey::from_value(raw_key, coerce_strings);
        let idx = if let Some(&existing) = index_map.get(&bucket_key) {
            existing
        } else {
            let new_idx = groups.len();
            index_map.insert(bucket_key, new_idx);
            groups.push(GroupAcc {
                key: display_key,
                count: 0,
                sum: opts.sum.as_ref().map(|_| KahanAcc::new()),
                avg: opts.avg.as_ref().map(|_| KahanAcc::new()),
                stddev: opts.stddev.as_ref().map(|_| WelfordAcc::new()),
                median: opts.median.as_ref().map(|_| Vec::new()),
                min: opts.min.as_ref().map(|_| None),
                max: opts.max.as_ref().map(|_| None),
                count_distinct: opts.count_distinct.as_ref().map(|_| HashSet::new()),
            });
            new_idx
        };

        let acc = &mut groups[idx];
        acc.count += 1;

        if let (Some(ref path), Some(ref mut sum_acc)) = (&opts.sum, &mut acc.sum) {
            if let Some(n) = extract_field_num(item, path, coerce_strings) {
                sum_acc.add(n);
            }
        }
        if let (Some(ref path), Some(ref mut avg_acc)) = (&opts.avg, &mut acc.avg) {
            if let Some(n) = extract_field_num(item, path, coerce_strings) {
                avg_acc.add(n);
            }
        }
        if let (Some(ref path), Some(ref mut sd_acc)) = (&opts.stddev, &mut acc.stddev) {
            if let Some(n) = extract_field_num(item, path, coerce_strings) {
                sd_acc.add(n);
            }
        }
        if let (Some(ref path), Some(ref mut med_vals)) = (&opts.median, &mut acc.median) {
            if let Some(n) = extract_field_num(item, path, coerce_strings) {
                med_vals.push(n);
            }
        }
        if let (Some(ref path), Some(ref mut min_slot)) = (&opts.min, &mut acc.min) {
            if let Some(n) = extract_field_num(item, path, coerce_strings) {
                match min_slot {
                    Some(cur) => {
                        if cmp_numbers(n, *cur) == Ordering::Less {
                            *cur = n;
                        }
                    }
                    None => *min_slot = Some(n),
                }
            }
        }
        if let (Some(ref path), Some(ref mut max_slot)) = (&opts.max, &mut acc.max) {
            if let Some(n) = extract_field_num(item, path, coerce_strings) {
                match max_slot {
                    Some(cur) => {
                        if cmp_numbers(n, *cur) == Ordering::Greater {
                            *cur = n;
                        }
                    }
                    None => *max_slot = Some(n),
                }
            }
        }
        if let (Some(ref path), Some(ref mut seen)) =
            (&opts.count_distinct, &mut acc.count_distinct)
        {
            let v = extract_field_value(item, path);
            if !matches!(v, Value::Null) {
                let key = GroupKey::key_of(&v, coerce_strings);
                if key != GroupKey::Null {
                    seen.insert(key);
                }
            }
        }
    }

    let out = groups
        .into_iter()
        .map(|g| {
            let mut entries = Vec::with_capacity(9);
            entries.push(("key".to_string(), g.key));
            entries.push(("count".to_string(), Value::Int(g.count as i64)));
            if let Some(sum_acc) = g.sum {
                entries.push(("sum".to_string(), sum_acc.sum_value()));
            }
            if let Some(avg_acc) = g.avg {
                entries.push(("avg".to_string(), avg_acc.avg_value()));
            }
            if let Some(sd_acc) = g.stddev {
                entries.push(("stddev".to_string(), sd_acc.stddev_value()));
            }
            if let Some(med_vals) = g.median {
                entries.push(("median".to_string(), compute_median(med_vals)));
            }
            if let Some(min_slot) = g.min {
                entries.push((
                    "min".to_string(),
                    min_slot.map(num_to_value).unwrap_or(Value::Null),
                ));
            }
            if let Some(max_slot) = g.max {
                entries.push((
                    "max".to_string(),
                    max_slot.map(num_to_value).unwrap_or(Value::Null),
                ));
            }
            if let Some(seen) = g.count_distinct {
                entries.push(("count_distinct".to_string(), Value::Int(seen.len() as i64)));
            }
            Value::Object(entries)
        })
        .collect();

    Value::Array(out)
}

/// Apply composable `QueryOptions` (`--where`, `--group-by`/`--sum`/`--avg`/`--min`/`--max`,
/// `--sort-by`/`--desc`, `--offset`/`--limit`, `--select`, `--count`) to an extracted `Value`
/// with strict JSON-style scalar typing.
pub fn apply_query_options(val: Value, opts: &QueryOptions) -> Result<Value, String> {
    apply_query_options_with_coercion(val, opts, false)
}

/// Apply composable `QueryOptions` with optional string-to-scalar coercion for string-only
/// formats such as CSV, TSV, XML, and ENV.
pub fn apply_query_options_with_coercion(
    mut val: Value,
    opts: &QueryOptions,
    coerce_strings: bool,
) -> Result<Value, String> {
    opts.validate()?;
    if opts.is_empty() {
        return Ok(val);
    }

    if !opts.where_clauses.is_empty() {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--where' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        let filtered: Vec<Value> = items
            .into_iter()
            .filter(|item| {
                opts.where_clauses
                    .iter()
                    .all(|clause| matches_where_clause(item, clause, coerce_strings))
            })
            .collect();
        val = Value::Array(filtered);
    }

    if let Some(ref group_path) = opts.group_by {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--group-by' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        val = aggregate_groups(items, group_path, opts, coerce_strings);
    }

    if let Some(ref sort_path) = opts.sort_by {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--sort-by' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        let wildcard = has_wildcard(sort_path);
        let mut keyed: Vec<(SortKey, Value)> = items
            .into_iter()
            .map(|item| {
                let key = if wildcard {
                    let owned = eval_query(&item, sort_path);
                    SortKey::from_value(owned.as_ref(), coerce_strings)
                } else {
                    SortKey::from_value(resolve_non_wildcard_ref(&item, sort_path), coerce_strings)
                };
                (key, item)
            })
            .collect();
        keyed.sort_by(|(a, _), (b, _)| a.cmp_nulls_last(b, opts.desc));
        val = Value::Array(keyed.into_iter().map(|(_, item)| item).collect());
    }

    if opts.distinct {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--distinct' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        let mut seen: HashSet<GroupKey> = HashSet::with_capacity(items.len());
        let mut unique = Vec::with_capacity(items.len());
        for item in items {
            if seen.insert(GroupKey::key_of(&item, coerce_strings)) {
                unique.push(item);
            }
        }
        val = Value::Array(unique);
    } else if let Some(ref distinct_path) = opts.distinct_by {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--distinct-by' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        let mut seen: HashSet<GroupKey> = HashSet::with_capacity(items.len());
        let mut unique = Vec::with_capacity(items.len());
        for item in items {
            let field_val = extract_field_value(&item, distinct_path);
            if seen.insert(GroupKey::key_of(&field_val, coerce_strings)) {
                unique.push(item);
            }
        }
        val = Value::Array(unique);
    }

    if let Some(offset) = opts.offset {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--offset' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        val = Value::Array(items.into_iter().skip(offset).collect());
    }

    if let Some(limit) = opts.limit {
        let Value::Array(items) = val else {
            return Err(format!(
                "'--limit' requires an array result (got {})",
                value_kind_name(&val)
            ));
        };
        val = Value::Array(items.into_iter().take(limit).collect());
    }

    if !opts.select.is_empty() {
        val = match val {
            Value::Array(items) => {
                let mut projected = Vec::with_capacity(items.len());
                for (idx, item) in items.iter().enumerate() {
                    if !matches!(item, Value::Object(_)) {
                        return Err(format!(
                            "'--select' requires an object or array of objects (got {} at index {idx})",
                            value_kind_name(item)
                        ));
                    }
                    projected.push(project_object(item, &opts.select));
                }
                Value::Array(projected)
            }
            obj @ Value::Object(_) => project_object(&obj, &opts.select),
            other => {
                return Err(format!(
                    "'--select' requires an object or array of objects (got {})",
                    value_kind_name(&other)
                ));
            }
        };
    }

    if opts.count {
        let n = match &val {
            Value::Array(items) => items.len(),
            Value::Object(entries) => entries.len(),
            Value::Null => 0,
            _ => 1,
        };
        val = Value::Int(n as i64);
    }

    Ok(val)
}

/// Parse `path` as a `Family::Data` file and evaluate query `expr` against it.
pub fn query_file(expr: &str, path: &Path) -> Result<Value, QueryError> {
    query_file_with_options(expr, path, &QueryOptions::default())
}

/// Parse `path` as a `Family::Data` file, evaluate query `expr`, and apply composable
/// `--where`, `--group-by`/`--sum`/`--avg`/`--min`/`--max`, `--sort-by`/`--desc`,
/// `--offset`/`--limit`, `--select`, and `--count` stages.
pub fn query_file_with_options(
    expr: &str,
    path: &Path,
    opts: &QueryOptions,
) -> Result<Value, QueryError> {
    query_file_with_options_and_from(expr, path, None, opts)
}

/// Parse structured data from `reader` (e.g. stdin `-`, defaulting to JSON when `from_format`
/// is `None`), evaluate `expr`, and apply `opts`.
pub fn query_reader_with_options<R: Read>(
    expr: &str,
    mut reader: R,
    from_format: Option<Format>,
    opts: &QueryOptions,
) -> Result<Value, QueryError> {
    opts.validate().map_err(QueryError::Invalid)?;
    let parsed_path = parse_query_path(expr).map_err(QueryError::Invalid)?;
    let fmt = from_format.unwrap_or(Format::Json);
    if fmt.family() != Family::Data {
        return Err(QueryError::Invalid(format!(
            "invalid --from format '{fmt}' ({}): query supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        )));
    }
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| QueryError::Invalid(format!("Failed to read stdin: {e}")))?;
    let root = parse_data(&text, fmt)
        .map_err(|e| QueryError::Invalid(format!("Failed to parse stdin as {fmt}: {e}")))?;
    let extracted = eval_query(&root, &parsed_path)
        .ok_or_else(|| QueryError::NotFound(format!("path not found: {expr}")))?;
    let coerce_strings = matches!(fmt, Format::Csv | Format::Tsv | Format::Xml | Format::Env);
    apply_query_options_with_coercion(extracted, opts, coerce_strings).map_err(QueryError::Invalid)
}

/// Parse `path` (or stdin when `path == "-"`) using `from_format` or extension auto-detection,
/// evaluate `expr`, and apply `opts`.
pub fn query_file_with_options_and_from(
    expr: &str,
    path: &Path,
    from_format: Option<Format>,
    opts: &QueryOptions,
) -> Result<Value, QueryError> {
    if path == Path::new("-") {
        return query_reader_with_options(expr, std::io::stdin().lock(), from_format, opts);
    }
    opts.validate().map_err(QueryError::Invalid)?;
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
    let fmt = match from_format {
        Some(f) => f,
        None => detect_format(path).ok_or_else(|| {
            QueryError::Invalid(format!(
                "Unrecognized file format for {} (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv; or pass --from <fmt>)",
                path.display()
            ))
        })?,
    };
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

    let extracted = eval_query(&root, &parsed_path)
        .ok_or_else(|| QueryError::NotFound(format!("path not found: {expr}")))?;
    let coerce_strings = matches!(fmt, Format::Csv | Format::Tsv | Format::Xml | Format::Env);
    apply_query_options_with_coercion(extracted, opts, coerce_strings).map_err(QueryError::Invalid)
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
        QueryOutputFormat::Csv => emit_delimited_with_options(val, ',', opts),
        QueryOutputFormat::Tsv => emit_delimited_with_options(val, '\t', opts),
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

    #[test]
    fn parses_where_clauses_all_operators_and_rejects_malformed() {
        let eq = parse_where_clause("status==200").unwrap();
        assert_eq!(eq.op, CompareOp::Eq);
        assert_eq!(eq.value, WhereLiteral::Int(200));

        let ne = parse_where_clause("user.role != guest").unwrap();
        assert_eq!(ne.op, CompareOp::Ne);
        assert_eq!(ne.value, WhereLiteral::Str("guest".into()));

        let lt = parse_where_clause("score < -3.5").unwrap();
        assert_eq!(lt.op, CompareOp::Lt);
        assert_eq!(lt.value, WhereLiteral::Float(-3.5));

        let le = parse_where_clause("count<=0").unwrap();
        assert_eq!(le.op, CompareOp::Le);
        assert_eq!(le.value, WhereLiteral::Int(0));

        let gt = parse_where_clause("date>2026-01-01").unwrap();
        assert_eq!(gt.op, CompareOp::Gt);
        assert_eq!(gt.value, WhereLiteral::Str("2026-01-01".into()));

        let ge = parse_where_clause("latency_ms>=50").unwrap();
        assert_eq!(ge.op, CompareOp::Ge);
        assert_eq!(ge.value, WhereLiteral::Int(50));

        let contains = parse_where_clause("path~=/api/v2").unwrap();
        assert_eq!(contains.op, CompareOp::Contains);
        assert_eq!(contains.value, WhereLiteral::Str("/api/v2".into()));

        let icontains = parse_where_clause("path ~*= /API/v2").unwrap();
        assert_eq!(icontains.op, CompareOp::IContains);
        assert_eq!(icontains.value, WhereLiteral::Str("/API/v2".into()));

        let starts = parse_where_clause("path ^= /api/").unwrap();
        assert_eq!(starts.op, CompareOp::StartsWith);
        assert_eq!(starts.value, WhereLiteral::Str("/api/".into()));

        let ends = parse_where_clause("file $= '.rs'").unwrap();
        assert_eq!(ends.op, CompareOp::EndsWith);
        assert_eq!(ends.value, WhereLiteral::QuotedStr(".rs".into()));

        // Leading '$' stays a valid root path when followed by '=='.
        let root_eq = parse_where_clause("$==foo").unwrap();
        assert_eq!(root_eq.op, CompareOp::Eq);
        assert_eq!(root_eq.value, WhereLiteral::Str("foo".into()));

        let quoted = parse_where_clause(r#"msg == "a>=b == c""#).unwrap();
        assert_eq!(quoted.op, CompareOp::Eq);
        assert_eq!(quoted.value, WhereLiteral::QuotedStr("a>=b == c".into()));

        let squoted = parse_where_clause("code == '200'").unwrap();
        assert_eq!(squoted.value, WhereLiteral::QuotedStr("200".into()));

        let bool_lit = parse_where_clause("active==true").unwrap();
        assert_eq!(bool_lit.value, WhereLiteral::Bool(true));

        let null_lit = parse_where_clause("deleted_at==null").unwrap();
        assert_eq!(null_lit.value, WhereLiteral::Null);

        let bracket_lhs = parse_where_clause(r#"$["a==b"] >= 10"#).unwrap();
        assert_eq!(
            bracket_lhs.field.segments,
            vec![PathSegment::Key("a==b".into())]
        );
        assert_eq!(bracket_lhs.op, CompareOp::Ge);
        assert_eq!(bracket_lhs.value, WhereLiteral::Int(10));

        // Leading-zero codes stay strings, not ints.
        let zip = parse_where_clause("zip==00123").unwrap();
        assert_eq!(zip.value, WhereLiteral::Str("00123".into()));

        // Base64 / URL values containing '=' after the first '==' stay intact.
        let tok = parse_where_clause("token==abc==").unwrap();
        assert_eq!(tok.value, WhereLiteral::Str("abc==".into()));

        for bad in [
            "",
            "   ",
            "status",
            "status=200",
            "status===200",
            "status!==200",
            "status=~foo",
            "status~foo",
            "status~*foo",
            "status^foo",
            "$=foo",
            "status!200",
            "status<<2",
            "status>>2",
            "status<>2",
            "==200",
            "status==",
            "bad..path==1",
            "status==\"unterminated",
            "status=='unterminated",
            "status==\"ok\"extra",
        ] {
            assert!(
                parse_where_clause(bad).is_err(),
                "expected --where error for '{bad}'"
            );
        }
    }

    #[test]
    fn evaluates_where_select_sort_slice_and_count_pipelines() {
        let rows = parse_json(
            r#"[
              {"id": 1, "status": 200, "latency_ms": 120.5, "path": "/api/users", "user": {"name": "carol", "role": "admin"}, "tags": ["prod", "v2"]},
              {"id": 2, "status": 200, "latency_ms": 45,    "path": "/health",    "user": {"name": "bob",   "role": "guest"}, "tags": ["internal"]},
              {"id": 3, "status": 500, "latency_ms": 90,    "path": "/api/orders","user": {"name": "alice", "role": "admin"}, "tags": ["prod"]},
              {"id": 4, "status": 200, "latency_ms": 50,    "path": "/api/items", "user": {"name": "dave",  "role": "editor"},"tags": ["v2"]},
              {"id": 5, "status": 200, "latency_ms": null,  "path": "/api/null",  "user": {"name": "erin",  "role": "admin"}},
              {"id": 6, "status": 200,                      "path": "/api/miss",  "user": {"name": "frank", "role": "admin"}}
            ]"#,
        )
        .unwrap();

        // Repeated AND --where + --sort-by + --desc + --select (preserving field order).
        let opts = QueryOptions {
            where_clauses: vec![
                parse_where_clause("status==200").unwrap(),
                parse_where_clause("latency_ms>=50").unwrap(),
                parse_where_clause("user.role!=guest").unwrap(),
                parse_where_clause("path~=/api/").unwrap(),
            ],
            select: parse_select_fields("user.name,id,latency_ms").unwrap(),
            sort_by: Some(parse_query_path("latency_ms").unwrap()),
            desc: true,
            ..Default::default()
        };
        let res = apply_query_options(rows.clone(), &opts).unwrap();
        let expected = parse_json(
            r#"[
              {"user.name": "carol", "id": 1, "latency_ms": 120.5},
              {"user.name": "dave",  "id": 4, "latency_ms": 50}
            ]"#,
        )
        .unwrap();
        assert_eq!(res, expected);

        // Verify exact key order preservation in projected objects.
        let Value::Array(ref items) = res else {
            panic!("expected array");
        };
        let Value::Object(ref first) = items[0] else {
            panic!("expected object");
        };
        let keys: Vec<&str> = first.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, vec!["user.name", "id", "latency_ms"]);

        // Nulls and missing fields sort LAST in both ascending and descending order,
        // and ties remain stably ordered (id 5 before id 6).
        for desc in [false, true] {
            let sorted = apply_query_options(
                rows.clone(),
                &QueryOptions {
                    sort_by: Some(parse_query_path("latency_ms").unwrap()),
                    desc,
                    ..Default::default()
                },
            )
            .unwrap();
            let ids: Vec<i64> = match sorted {
                Value::Array(arr) => arr
                    .into_iter()
                    .map(
                        |row| match eval_query(&row, &parse_query_path("id").unwrap()).unwrap() {
                            Value::Int(i) => i,
                            _ => panic!("expected int id"),
                        },
                    )
                    .collect(),
                _ => panic!("expected array"),
            };
            if desc {
                assert_eq!(ids, vec![1, 3, 4, 2, 5, 6]);
            } else {
                assert_eq!(ids, vec![2, 4, 3, 1, 5, 6]);
            }
        }

        // Offset + limit slicing after sort.
        let sliced = apply_query_options(
            rows.clone(),
            &QueryOptions {
                sort_by: Some(parse_query_path("user.name").unwrap()),
                offset: Some(1),
                limit: Some(2),
                select: parse_select_fields("user.name").unwrap(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            sliced,
            parse_json(r#"[{"user.name":"bob"},{"user.name":"carol"}]"#).unwrap()
        );

        // --where on missing/null + array contains ~= + --count.
        let null_count = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("latency_ms==null").unwrap()],
                count: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(null_count, Value::Int(2));

        let tag_count = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("tags~=prod").unwrap()],
                count: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(tag_count, Value::Int(2));

        // --where ^= prefix, $= suffix, ~*= case-insensitive contains, and $== scalar root equality.
        let prefix_count = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("path^=/api/").unwrap()],
                count: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(prefix_count, Value::Int(5));

        let suffix_count = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("path$=orders").unwrap()],
                count: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(suffix_count, Value::Int(1));

        let icontains_count = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("tags~*=PROD").unwrap()],
                count: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(icontains_count, Value::Int(2));

        let scalar_root = apply_query_options(
            parse_json(r#"["alpha","beta","alpha"]"#).unwrap(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("$==alpha").unwrap()],
                count: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(scalar_root, Value::Int(2));

        // Empty filter match yields [] (and count 0), not an error.
        let empty = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("status==418").unwrap()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(empty, Value::Array(Vec::new()));

        // Single-object projection with --select (including missing field -> null).
        let single_obj =
            parse_json(r#"{"z": 1, "meta": {"env": "prod", "region": "eu"}, "a": 2}"#).unwrap();
        let projected = apply_query_options(
            single_obj.clone(),
            &QueryOptions {
                select: parse_select_fields("meta.env,a,missing_key").unwrap(),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            projected,
            parse_json(r#"{"meta.env":"prod","a":2,"missing_key":null}"#).unwrap()
        );

        // Exact i64 vs f64 boundary comparison near 2^53.
        let big = (1i64 << 53) + 1;
        assert_eq!(cmp_i64_f64(big, (1i64 << 53) as f64), Ordering::Greater);
        assert_eq!(cmp_i64_f64(0, -0.0), Ordering::Equal);
        assert_eq!(
            cmp_i64_f64(i64::MAX, 9_223_372_036_854_775_808.0),
            Ordering::Less
        );

        // String-coercion mode (CSV/TSV/XML/ENV): numeric filtering & sorting on string cells.
        let csv_rows = parse_json(
            r#"[
              {"svc": "api", "status": "200", "ms": "9"},
              {"svc": "auth", "status": "200", "ms": "120"},
              {"svc": "edge", "status": "200", "ms": "45"},
              {"svc": "cron", "status": "500", "ms": ""}
            ]"#,
        )
        .unwrap();
        let csv_filtered = apply_query_options_with_coercion(
            csv_rows,
            &QueryOptions {
                where_clauses: vec![
                    parse_where_clause("status==200").unwrap(),
                    parse_where_clause("ms>=45").unwrap(),
                ],
                sort_by: Some(parse_query_path("ms").unwrap()),
                desc: true,
                select: parse_select_fields("svc,ms").unwrap(),
                ..Default::default()
            },
            true,
        )
        .unwrap();
        assert_eq!(
            csv_filtered,
            parse_json(r#"[{"svc":"auth","ms":"120"},{"svc":"edge","ms":"45"}]"#).unwrap()
        );

        // Pipeline type-mismatch errors.
        assert!(apply_query_options(
            single_obj.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("a==2").unwrap()],
                ..Default::default()
            }
        )
        .is_err());
        assert!(apply_query_options(
            single_obj.clone(),
            &QueryOptions {
                desc: true,
                ..Default::default()
            }
        )
        .is_err());
        assert!(apply_query_options(
            Value::Array(vec![Value::Int(1)]),
            &QueryOptions {
                select: parse_select_fields("a").unwrap(),
                ..Default::default()
            }
        )
        .is_err());
    }

    #[test]
    fn groups_and_aggregates_with_kahan_precision_null_buckets_csv_coercion_and_errors() {
        let rows = parse_json(
            r#"[
              {"env": {"arch": "x86_64"},  "ok": true,  "wall_ms": 10.5, "bytes": 100},
              {"env": {"arch": "aarch64"}, "ok": true,  "wall_ms": 20.0, "bytes": 250},
              {"env": {"arch": "x86_64"},  "ok": true,  "wall_ms": 15.5, "bytes": 300},
              {"env": {"arch": "x86_64"},  "ok": false, "wall_ms": 999,  "bytes": 999},
              {"env": {"arch": null},      "ok": true,  "wall_ms": null, "bytes": 50},
              {"env": {},                  "ok": true,  "wall_ms": null, "bytes": 75}
            ]"#,
        )
        .unwrap();

        // 1. --where + --group-by dotted path + --sum/--avg/--min/--max + deterministic first-seen order.
        let grouped = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("ok==true").unwrap()],
                group_by: Some(parse_query_path("env.arch").unwrap()),
                sum: Some(parse_query_path("bytes").unwrap()),
                avg: Some(parse_query_path("wall_ms").unwrap()),
                min: Some(parse_query_path("wall_ms").unwrap()),
                max: Some(parse_query_path("wall_ms").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let expected = parse_json(
            r#"[
              {"key": "x86_64",  "count": 2, "sum": 400, "avg": 13.0, "min": 10.5, "max": 15.5},
              {"key": "aarch64", "count": 1, "sum": 250, "avg": 20.0, "min": 20.0, "max": 20.0},
              {"key": null,      "count": 2, "sum": 125, "avg": null, "min": null, "max": null}
            ]"#,
        )
        .unwrap();
        assert_eq!(grouped, expected);

        // 2. --sort-by avg --desc + --limit keeps null-avg groups last.
        let top_avg = apply_query_options(
            rows.clone(),
            &QueryOptions {
                where_clauses: vec![parse_where_clause("ok==true").unwrap()],
                group_by: Some(parse_query_path("env.arch").unwrap()),
                avg: Some(parse_query_path("wall_ms").unwrap()),
                sort_by: Some(parse_query_path("avg").unwrap()),
                desc: true,
                limit: Some(2),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            top_avg,
            parse_json(
                r#"[
                  {"key": "aarch64", "count": 1, "avg": 20.0},
                  {"key": "x86_64",  "count": 2, "avg": 13.0}
                ]"#
            )
            .unwrap()
        );

        // 3. Kahan/Neumaier compensated summation accuracy:
        //    (a) 100,000 copies of 0.1 -> exact 10000.0 (vs naive 10000.000000018848)
        let mut tenth_rows = Vec::with_capacity(100_000);
        for _ in 0..100_000 {
            tenth_rows.push(Value::Object(vec![
                ("g".into(), Value::Str("a".into())),
                ("v".into(), Value::Float(0.1)),
            ]));
        }
        let kahan_tenth = apply_query_options(
            Value::Array(tenth_rows),
            &QueryOptions {
                group_by: Some(parse_query_path("g").unwrap()),
                sum: Some(parse_query_path("v").unwrap()),
                avg: Some(parse_query_path("v").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let Value::Array(ref k_items) = kahan_tenth else {
            panic!("expected grouped array");
        };
        assert_eq!(
            eval_query(&k_items[0], &parse_query_path("sum").unwrap()),
            Some(Value::Float(10_000.0))
        );
        assert_eq!(
            eval_query(&k_items[0], &parse_query_path("avg").unwrap()),
            Some(Value::Float(0.1))
        );

        //    (b) Neumaier cancellation: [1.0, 1e16, 1.0, -1e16] -> exact sum 2.0, avg 0.5
        let cancel_rows = Value::Array(
            [1.0, 1e16, 1.0, -1e16]
                .into_iter()
                .map(|v| {
                    Value::Object(vec![
                        ("g".into(), Value::Str("c".into())),
                        ("v".into(), Value::Float(v)),
                    ])
                })
                .collect(),
        );
        let kahan_cancel = apply_query_options(
            cancel_rows,
            &QueryOptions {
                group_by: Some(parse_query_path("g").unwrap()),
                sum: Some(parse_query_path("v").unwrap()),
                avg: Some(parse_query_path("v").unwrap()),
                min: Some(parse_query_path("v").unwrap()),
                max: Some(parse_query_path("v").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            kahan_cancel,
            parse_json(r#"[{"key":"c","count":4,"sum":2.0,"avg":0.5,"min":-1e16,"max":1e16}]"#)
                .unwrap()
        );

        //    (c) Exact i64 min/max precision above 2^53 + numeric int/float key equivalence (1 == 1.0).
        let big_lo = (1i64 << 53) + 1;
        let big_hi = (1i64 << 53) + 3;
        let big_rows = Value::Array(vec![
            Value::Object(vec![
                ("k".into(), Value::Int(1)),
                ("v".into(), Value::Int(big_hi)),
            ]),
            Value::Object(vec![
                ("k".into(), Value::Float(1.0)),
                ("v".into(), Value::Int(big_lo)),
            ]),
        ]);
        let big_grouped = apply_query_options(
            big_rows,
            &QueryOptions {
                group_by: Some(parse_query_path("k").unwrap()),
                min: Some(parse_query_path("v").unwrap()),
                max: Some(parse_query_path("v").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            big_grouped,
            Value::Array(vec![Value::Object(vec![
                ("key".into(), Value::Int(1)),
                ("count".into(), Value::Int(2)),
                ("min".into(), Value::Int(big_lo)),
                ("max".into(), Value::Int(big_hi)),
            ])])
        );

        // 4. CSV string-to-number coercion + empty cell -> null bucket + CSV/YAML/TOML/JSONL output.
        let csv_rows = parse_json(
            r#"[
              {"region": "us", "rev": "10.5"},
              {"region": "eu", "rev": "40"},
              {"region": "us", "rev": "19.5"},
              {"region": "us", "rev": "N/A"},
              {"region": "",   "rev": "5"}
            ]"#,
        )
        .unwrap();
        let csv_grouped = apply_query_options_with_coercion(
            csv_rows,
            &QueryOptions {
                group_by: Some(parse_query_path("region").unwrap()),
                sum: Some(parse_query_path("rev").unwrap()),
                avg: Some(parse_query_path("rev").unwrap()),
                min: Some(parse_query_path("rev").unwrap()),
                max: Some(parse_query_path("rev").unwrap()),
                sort_by: Some(parse_query_path("sum").unwrap()),
                desc: true,
                ..Default::default()
            },
            true,
        )
        .unwrap();
        assert_eq!(
            csv_grouped,
            parse_json(
                r#"[
                  {"key": "eu", "count": 1, "sum": 40,   "avg": 40.0, "min": 40,   "max": 40},
                  {"key": "us", "count": 3, "sum": 30.0, "avg": 15.0, "min": 10.5, "max": 19.5},
                  {"key": null, "count": 1, "sum": 5,    "avg": 5.0,  "min": 5,    "max": 5}
                ]"#
            )
            .unwrap()
        );
        let csv_rendered = format_query_value(
            &csv_grouped,
            QueryOutputFormat::Csv,
            &DataFormatOptions::default(),
        )
        .unwrap();
        assert_eq!(
            csv_rendered,
            "key,count,sum,avg,min,max\neu,1,40,40,40,40\nus,3,30,15,10.5,19.5\n,1,5,5,5,5\n"
        );

        // 5. Validation guards & incompatible flags.
        let sample = Value::Array(vec![Value::Object(vec![("a".into(), Value::Int(1))])]);
        for bad_opts in [
            QueryOptions {
                sum: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            },
            QueryOptions {
                avg: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            },
            QueryOptions {
                min: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            },
            QueryOptions {
                max: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            },
            QueryOptions {
                group_by: Some(parse_query_path("a").unwrap()),
                count: true,
                ..Default::default()
            },
            QueryOptions {
                group_by: Some(parse_query_path("a").unwrap()),
                select: parse_select_fields("a").unwrap(),
                ..Default::default()
            },
        ] {
            assert!(
                apply_query_options(sample.clone(), &bad_opts).is_err(),
                "expected error for {bad_opts:?}"
            );
        }
        // --group-by on non-array value fails cleanly.
        assert!(apply_query_options(
            Value::Object(vec![("a".into(), Value::Int(1))]),
            &QueryOptions {
                group_by: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            }
        )
        .is_err());

        // 6. Reader / stdin helper supports --from and --group-by.
        let from_reader = query_reader_with_options(
            "$",
            "{\"k\":\"a\",\"v\":2}\n{\"k\":\"a\",\"v\":4}\n".as_bytes(),
            Some(Format::Jsonl),
            &QueryOptions {
                group_by: Some(parse_query_path("k").unwrap()),
                avg: Some(parse_query_path("v").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            from_reader,
            parse_json(r#"[{"key":"a","count":2,"avg":3.0}]"#).unwrap()
        );

        // 7. --stddev (sample n-1) and --count-distinct per group, plus validation errors.
        let stats_res = query_reader_with_options(
            "$",
            concat!(
                "{\"g\":\"x\",\"v\":2,\"u\":\"alice\"}\n",
                "{\"g\":\"x\",\"v\":4,\"u\":\"bob\"}\n",
                "{\"g\":\"x\",\"v\":4,\"u\":\"alice\"}\n",
                "{\"g\":\"y\",\"v\":10,\"u\":null}\n",
                "{\"g\":\"y\",\"u\":\"carol\"}\n",
            )
            .as_bytes(),
            Some(Format::Jsonl),
            &QueryOptions {
                group_by: Some(parse_query_path("g").unwrap()),
                stddev: Some(parse_query_path("v").unwrap()),
                count_distinct: Some(parse_query_path("u").unwrap()),
                ..Default::default()
            },
        )
        .unwrap();
        let Value::Array(groups) = stats_res else {
            panic!("expected grouped array");
        };
        assert_eq!(groups.len(), 2);
        let Value::Object(ref gx) = groups[0] else {
            panic!("expected group object");
        };
        let sd_x = gx
            .iter()
            .find(|(k, _)| k == "stddev")
            .and_then(|(_, v)| match v {
                Value::Float(f) => Some(*f),
                _ => None,
            })
            .unwrap();
        assert!((sd_x - (4.0_f64 / 3.0).sqrt()).abs() < 1e-12);
        assert!(gx.contains(&("count_distinct".to_string(), Value::Int(2))));
        let Value::Object(ref gy) = groups[1] else {
            panic!("expected group object");
        };
        assert!(gy.contains(&("stddev".to_string(), Value::Null)));
        assert!(gy.contains(&("count_distinct".to_string(), Value::Int(1))));

        for bad_agg in [
            QueryOptions {
                stddev: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            },
            QueryOptions {
                count_distinct: Some(parse_query_path("a").unwrap()),
                ..Default::default()
            },
        ] {
            assert!(apply_query_options(sample.clone(), &bad_agg).is_err());
        }
    }
}
