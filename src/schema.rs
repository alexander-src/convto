use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{
    emit_json_with_options, emit_toml_with_options, emit_yaml_with_options, parse_data,
    DataFormatOptions, Value,
};
use crate::format::{detect_format, Family, Format};
use crate::merge::write_file_atomic;

/// JSON Schema Draft 2020-12 meta-schema URI.
pub const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

/// Maximum schema/instance nesting depth allowed during schema inference and validation.
pub const MAX_SCHEMA_DEPTH: usize = 128;

const MAX_VIOLATIONS_PER_VALUE: usize = 1_000;

/// A single JSON Schema validation violation at a canonical JSON path (e.g. `$.users[2].email`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaViolation {
    pub path: String,
    pub keyword: String,
    pub message: String,
}

const FMT_DATE_TIME: u8 = 1 << 0;
const FMT_DATE: u8 = 1 << 1;
const FMT_UUID: u8 = 1 << 2;
const FMT_URI: u8 = 1 << 3;
const FMT_EMAIL: u8 = 1 << 4;
const FMT_IPV4: u8 = 1 << 5;
const FMT_ALL: u8 = FMT_DATE_TIME | FMT_DATE | FMT_UUID | FMT_URI | FMT_EMAIL | FMT_IPV4;

/// Output serialization format for `convto schema`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SchemaOutputFormat {
    #[default]
    Json,
    Yaml,
    Toml,
}

impl SchemaOutputFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "json" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
        }
    }
}

/// Pure inference options controlling Draft 2020-12 JSON Schema generation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaInferOptions<'a> {
    pub title: Option<&'a str>,
    pub strict: bool,
    pub detect_formats: bool,
}

impl Default for SchemaInferOptions<'_> {
    fn default() -> Self {
        Self {
            title: None,
            strict: false,
            detect_formats: true,
        }
    }
}

/// Full execution options for `schema_file` and `schema_from_reader`.
#[derive(Debug, Clone)]
pub struct SchemaOptions<'a> {
    pub from_format: Option<Format>,
    pub title: Option<&'a str>,
    pub strict: bool,
    pub detect_formats: bool,
    pub output_format: SchemaOutputFormat,
    pub data_format: DataFormatOptions,
    pub out_path: Option<&'a Path>,
}

impl Default for SchemaOptions<'_> {
    fn default() -> Self {
        Self {
            from_format: None,
            title: None,
            strict: false,
            detect_formats: true,
            output_format: SchemaOutputFormat::Json,
            data_format: DataFormatOptions::default(),
            out_path: None,
        }
    }
}

/// Output produced by `schema_file` / `schema_from_reader`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaOutput {
    pub input_format: Format,
    pub output_format: SchemaOutputFormat,
    pub rendered: String,
    pub output_path: Option<PathBuf>,
    pub output_bytes: usize,
}

fn is_leap_year(year: u32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn parse_ascii_digits_u32(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() {
        return None;
    }
    let mut val = 0u32;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        val = val.checked_mul(10)?.checked_add((b - b'0') as u32)?;
    }
    Some(val)
}

fn is_valid_date_bytes(b: &[u8]) -> bool {
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let (Some(year), Some(month), Some(day)) = (
        parse_ascii_digits_u32(&b[0..4]),
        parse_ascii_digits_u32(&b[5..7]),
        parse_ascii_digits_u32(&b[8..10]),
    ) else {
        return false;
    };
    (1..=12).contains(&month) && day >= 1 && day <= days_in_month(year, month)
}

/// Pure-Rust RFC 3339 `full-date` validator (`YYYY-MM-DD`).
pub fn is_valid_date(s: &str) -> bool {
    is_valid_date_bytes(s.as_bytes())
}

/// Pure-Rust RFC 3339 `date-time` validator (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)`).
pub fn is_valid_date_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 20 {
        return false;
    }
    if !is_valid_date_bytes(&b[..10]) {
        return false;
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return false;
    }
    if b[13] != b':' || b[16] != b':' {
        return false;
    }
    let (Some(hour), Some(minute), Some(second)) = (
        parse_ascii_digits_u32(&b[11..13]),
        parse_ascii_digits_u32(&b[14..16]),
        parse_ascii_digits_u32(&b[17..19]),
    ) else {
        return false;
    };
    if hour > 23 || minute > 59 || second > 60 {
        return false;
    }
    let mut pos = 19usize;
    if b.get(pos) == Some(&b'.') {
        pos += 1;
        let frac_start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == frac_start {
            return false;
        }
    }
    match b.get(pos) {
        Some(b'Z' | b'z') => pos + 1 == b.len(),
        Some(b'+' | b'-') => {
            if pos + 6 != b.len() || b[pos + 3] != b':' {
                return false;
            }
            let (Some(tz_h), Some(tz_m)) = (
                parse_ascii_digits_u32(&b[pos + 1..pos + 3]),
                parse_ascii_digits_u32(&b[pos + 4..pos + 6]),
            ) else {
                return false;
            };
            tz_h <= 23 && tz_m <= 59
        }
        _ => false,
    }
}

/// Pure-Rust RFC 4122 / 9562 UUID validator (`8-4-4-4-12` hex digits).
pub fn is_valid_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (idx, &byte) in b.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if byte != b'-' {
                return false;
            }
        } else if !byte.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

/// Pure-Rust IPv4 dotted-quad validator (`0..=255` octets, rejecting leading zeros).
pub fn is_valid_ipv4(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 7 || b.len() > 15 {
        return false;
    }
    let mut parts = 0usize;
    for part in s.split('.') {
        parts += 1;
        if parts > 4 || part.is_empty() || part.len() > 3 {
            return false;
        }
        let pb = part.as_bytes();
        if pb.len() > 1 && pb[0] == b'0' {
            return false;
        }
        let Some(octet) = parse_ascii_digits_u32(pb) else {
            return false;
        };
        if octet > 255 {
            return false;
        }
    }
    parts == 4
}

fn is_valid_email_local_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'/'
                | b'='
                | b'?'
                | b'^'
                | b'_'
                | b'`'
                | b'{'
                | b'|'
                | b'}'
                | b'~'
                | b'.'
        )
}

/// Pure-Rust email address validator (standard `local@domain.tld` form).
pub fn is_valid_email(s: &str) -> bool {
    if s.len() < 5 || s.len() > 254 {
        return false;
    }
    if s.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if domain.contains('@') {
        return false;
    }
    if local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
    {
        return false;
    }
    if !local
        .bytes()
        .all(|b| is_valid_email_local_byte(b) || b >= 0x80)
    {
        return false;
    }
    if domain.len() < 3 || domain.len() > 253 || !domain.contains('.') {
        return false;
    }
    let mut last_label = "";
    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let lb = label.as_bytes();
        if !lb[0].is_ascii_alphanumeric() || !lb[lb.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !lb.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-') {
            return false;
        }
        last_label = label;
    }
    if last_label.len() < 2 {
        return false;
    }
    last_label.bytes().all(|b| b.is_ascii_alphabetic())
        || (last_label.len() > 4
            && last_label[..4].eq_ignore_ascii_case("xn--")
            && last_label[4..].bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn is_uri_forbidden_byte(b: u8) -> bool {
    b <= 0x20
        || b >= 0x7f
        || matches!(
            b,
            b'<' | b'>' | b'"' | b'{' | b'}' | b'|' | b'\\' | b'^' | b'`'
        )
}

/// Pure-Rust RFC 3986 URI validator covering authority URIs (`scheme://...`), `urn:...`,
/// and `mailto:...` while avoiding false positives on `key:value` strings.
pub fn is_valid_uri(s: &str) -> bool {
    if s.len() < 5 || s.bytes().any(is_uri_forbidden_byte) {
        return false;
    }
    if let Some((scheme, rest)) = s.split_once("://") {
        let sb = scheme.as_bytes();
        if sb.is_empty() || !sb[0].is_ascii_alphabetic() {
            return false;
        }
        if !sb
            .iter()
            .skip(1)
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            return false;
        }
        if rest.is_empty() {
            return false;
        }
        if scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("ws")
            || scheme.eq_ignore_ascii_case("wss")
        {
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            if authority.is_empty() {
                return false;
            }
        }
        return true;
    }
    if let Some(rest) = s.strip_prefix("urn:").or_else(|| s.strip_prefix("URN:")) {
        if let Some((nid, nss)) = rest.split_once(':') {
            let nb = nid.as_bytes();
            return !nb.is_empty()
                && !nss.is_empty()
                && nb[0].is_ascii_alphanumeric()
                && nb.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-');
        }
        return false;
    }
    if let Some(addr) = s
        .strip_prefix("mailto:")
        .or_else(|| s.strip_prefix("MAILTO:"))
    {
        let email = addr.split('?').next().unwrap_or("");
        return is_valid_email(email);
    }
    false
}

fn classify_string_formats(s: &str, active_mask: u8) -> u8 {
    let mut matched = 0u8;
    if (active_mask & FMT_DATE_TIME) != 0 && is_valid_date_time(s) {
        matched |= FMT_DATE_TIME;
    }
    if (active_mask & FMT_DATE) != 0 && is_valid_date(s) {
        matched |= FMT_DATE;
    }
    if (active_mask & FMT_UUID) != 0 && is_valid_uuid(s) {
        matched |= FMT_UUID;
    }
    if (active_mask & FMT_URI) != 0 && is_valid_uri(s) {
        matched |= FMT_URI;
    }
    if (active_mask & FMT_EMAIL) != 0 && is_valid_email(s) {
        matched |= FMT_EMAIL;
    }
    if (active_mask & FMT_IPV4) != 0 && is_valid_ipv4(s) {
        matched |= FMT_IPV4;
    }
    matched
}

fn select_format_name(mask: u8) -> Option<&'static str> {
    if (mask & FMT_UUID) != 0 {
        Some("uuid")
    } else if (mask & FMT_DATE_TIME) != 0 {
        Some("date-time")
    } else if (mask & FMT_DATE) != 0 {
        Some("date")
    } else if (mask & FMT_IPV4) != 0 {
        Some("ipv4")
    } else if (mask & FMT_EMAIL) != 0 {
        Some("email")
    } else if (mask & FMT_URI) != 0 {
        Some("uri")
    } else {
        None
    }
}

enum CoercedCell<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
}

fn infer_delimited_cell(raw: &str) -> CoercedCell<'_> {
    let t = raw.trim();
    if t.is_empty() {
        return CoercedCell::Null;
    }
    if t.eq_ignore_ascii_case("true") {
        return CoercedCell::Bool(true);
    }
    if t.eq_ignore_ascii_case("false") {
        return CoercedCell::Bool(false);
    }
    let unsigned = t
        .strip_prefix('-')
        .or_else(|| t.strip_prefix('+'))
        .unwrap_or(t);
    let has_leading_zero_int =
        unsigned.len() > 1 && unsigned.starts_with('0') && unsigned.as_bytes()[1].is_ascii_digit();
    if !has_leading_zero_int {
        if let Ok(n) = t.parse::<i64>() {
            return CoercedCell::Int(n);
        }
        if (t.contains('.') || t.contains('e') || t.contains('E'))
            && !t.starts_with("0x")
            && !t.starts_with("0X")
        {
            if let Ok(f) = t.parse::<f64>() {
                if f.is_finite() {
                    return CoercedCell::Float(f);
                }
            }
        }
    }
    CoercedCell::Str(raw)
}

fn coerce_delimited_tree(val: &Value, depth: usize) -> Value {
    if depth > MAX_SCHEMA_DEPTH {
        return val.clone();
    }
    match val {
        Value::Str(s) => match infer_delimited_cell(s) {
            CoercedCell::Null => Value::Null,
            CoercedCell::Bool(b) => Value::Bool(b),
            CoercedCell::Int(n) => Value::Int(n),
            CoercedCell::Float(f) => Value::Float(f),
            CoercedCell::Str(raw) => Value::Str(raw.to_string()),
        },
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| coerce_delimited_tree(item, depth + 1))
                .collect(),
        ),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), coerce_delimited_tree(v, depth + 1)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[derive(Debug)]
struct SchemaNode {
    saw_null: bool,
    saw_bool: bool,
    saw_int: bool,
    saw_num: bool,
    saw_str: bool,
    saw_arr: bool,
    saw_obj: bool,
    non_empty_str_count: usize,
    format_mask: u8,
    item_schema: Option<Box<SchemaNode>>,
    object_count: usize,
    prop_order: Vec<String>,
    prop_map: HashMap<String, usize>,
    prop_counts: Vec<usize>,
    prop_nodes: Vec<SchemaNode>,
}

impl SchemaNode {
    fn new(detect_formats: bool) -> Self {
        Self {
            saw_null: false,
            saw_bool: false,
            saw_int: false,
            saw_num: false,
            saw_str: false,
            saw_arr: false,
            saw_obj: false,
            non_empty_str_count: 0,
            format_mask: if detect_formats { FMT_ALL } else { 0 },
            item_schema: None,
            object_count: 0,
            prop_order: Vec::new(),
            prop_map: HashMap::new(),
            prop_counts: Vec::new(),
            prop_nodes: Vec::new(),
        }
    }

    fn observe_string(&mut self, s: &str) {
        self.saw_str = true;
        if s.is_empty() {
            self.format_mask = 0;
        } else {
            self.non_empty_str_count += 1;
            if self.format_mask != 0 {
                self.format_mask = classify_string_formats(s, self.format_mask);
            }
        }
    }

    fn observe(&mut self, val: &Value, depth: usize, detect_formats: bool, coerce_delimited: bool) {
        if depth > MAX_SCHEMA_DEPTH {
            return;
        }
        match val {
            Value::Null => {
                self.saw_null = true;
            }
            Value::Bool(_) => {
                self.saw_bool = true;
            }
            Value::Int(_) => {
                self.saw_int = true;
            }
            Value::Float(_) => {
                self.saw_num = true;
            }
            Value::Str(s) => {
                if coerce_delimited {
                    match infer_delimited_cell(s) {
                        CoercedCell::Null => self.saw_null = true,
                        CoercedCell::Bool(_) => self.saw_bool = true,
                        CoercedCell::Int(_) => self.saw_int = true,
                        CoercedCell::Float(_) => self.saw_num = true,
                        CoercedCell::Str(raw) => self.observe_string(raw),
                    }
                } else {
                    self.observe_string(s);
                }
            }
            Value::Array(items) => {
                self.saw_arr = true;
                if !items.is_empty() {
                    let item_node = self
                        .item_schema
                        .get_or_insert_with(|| Box::new(SchemaNode::new(detect_formats)));
                    for item in items {
                        item_node.observe(item, depth + 1, detect_formats, coerce_delimited);
                    }
                }
            }
            Value::Object(entries) => {
                self.saw_obj = true;
                self.object_count += 1;
                // Deduplicate within the same object so duplicate keys do not inflate presence counts.
                let mut seen_here: Vec<bool> = vec![false; self.prop_nodes.len()];
                for (k, v) in entries {
                    let idx = if let Some(&existing) = self.prop_map.get(k) {
                        existing
                    } else {
                        let new_idx = self.prop_nodes.len();
                        self.prop_map.insert(k.clone(), new_idx);
                        self.prop_order.push(k.clone());
                        self.prop_counts.push(0);
                        self.prop_nodes.push(SchemaNode::new(detect_formats));
                        seen_here.push(false);
                        new_idx
                    };
                    if !seen_here[idx] {
                        seen_here[idx] = true;
                        self.prop_counts[idx] += 1;
                    }
                    self.prop_nodes[idx].observe(v, depth + 1, detect_formats, coerce_delimited);
                }
            }
        }
    }

    fn to_value(&self, is_root: bool, opts: &SchemaInferOptions<'_>, depth: usize) -> Value {
        let mut out: Vec<(String, Value)> = Vec::new();
        if is_root {
            out.push(("$schema".to_string(), Value::Str(DRAFT_2020_12.to_string())));
            if let Some(title) = opts.title {
                out.push(("title".to_string(), Value::Str(title.to_string())));
            }
        }

        let mut types: Vec<&'static str> = Vec::new();
        if self.saw_obj {
            types.push("object");
        }
        if self.saw_arr {
            types.push("array");
        }
        if self.saw_str {
            types.push("string");
        }
        if self.saw_num {
            types.push("number");
        } else if self.saw_int {
            types.push("integer");
        }
        if self.saw_bool {
            types.push("boolean");
        }
        if self.saw_null {
            types.push("null");
        }

        match types.len() {
            0 => {}
            1 => {
                out.push(("type".to_string(), Value::Str(types[0].to_string())));
            }
            _ => {
                out.push((
                    "type".to_string(),
                    Value::Array(
                        types
                            .into_iter()
                            .map(|t| Value::Str(t.to_string()))
                            .collect(),
                    ),
                ));
            }
        }

        if opts.detect_formats && self.saw_str && self.non_empty_str_count > 0 {
            if let Some(fmt_name) = select_format_name(self.format_mask) {
                out.push(("format".to_string(), Value::Str(fmt_name.to_string())));
            }
        }

        if depth <= MAX_SCHEMA_DEPTH {
            if self.saw_arr {
                if let Some(ref item_node) = self.item_schema {
                    out.push((
                        "items".to_string(),
                        item_node.to_value(false, opts, depth + 1),
                    ));
                }
            }

            if self.saw_obj {
                let mut props: Vec<(String, Value)> = Vec::with_capacity(self.prop_order.len());
                let mut required: Vec<Value> = Vec::new();
                for (idx, key) in self.prop_order.iter().enumerate() {
                    props.push((
                        key.clone(),
                        self.prop_nodes[idx].to_value(false, opts, depth + 1),
                    ));
                    if self.object_count > 0 && self.prop_counts[idx] == self.object_count {
                        required.push(Value::Str(key.clone()));
                    }
                }
                out.push(("properties".to_string(), Value::Object(props)));
                if !required.is_empty() {
                    out.push(("required".to_string(), Value::Array(required)));
                }
                if opts.strict {
                    out.push(("additionalProperties".to_string(), Value::Bool(false)));
                }
            }
        }

        Value::Object(out)
    }
}

/// Infer a Draft 2020-12 JSON Schema `Value` from a parsed structured-data `Value`.
pub fn infer_schema_value(val: &Value, opts: &SchemaInferOptions<'_>) -> Value {
    infer_schema_value_with_coercion(val, opts, false)
}

/// Infer a Draft 2020-12 JSON Schema `Value` with optional CSV/TSV cell scalar inference.
pub fn infer_schema_value_with_coercion(
    val: &Value,
    opts: &SchemaInferOptions<'_>,
    coerce_delimited: bool,
) -> Value {
    let mut root = SchemaNode::new(opts.detect_formats);
    root.observe(val, 0, opts.detect_formats, coerce_delimited);
    root.to_value(true, opts, 0)
}

fn render_schema(
    schema: &Value,
    output_format: SchemaOutputFormat,
    data_format: &DataFormatOptions,
) -> Result<String, String> {
    match output_format {
        SchemaOutputFormat::Json => Ok(emit_json_with_options(schema, data_format)),
        SchemaOutputFormat::Yaml => Ok(emit_yaml_with_options(schema, data_format)),
        SchemaOutputFormat::Toml => emit_toml_with_options(schema, data_format),
    }
}

/// Infer a Draft 2020-12 JSON Schema from an already-read text payload in format `fmt`.
pub fn schema_from_str(
    input: &str,
    fmt: Format,
    opts: &SchemaOptions<'_>,
) -> Result<SchemaOutput, String> {
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid format '{fmt}' ({}): schema supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let parsed =
        parse_data(input, fmt).map_err(|e| format!("Failed to parse input as {fmt}: {e}"))?;
    let infer_opts = SchemaInferOptions {
        title: opts.title,
        strict: opts.strict,
        detect_formats: opts.detect_formats,
    };
    let coerce_delimited = matches!(fmt, Format::Csv | Format::Tsv);
    let schema = infer_schema_value_with_coercion(&parsed, &infer_opts, coerce_delimited);
    let rendered = render_schema(&schema, opts.output_format, &opts.data_format)?;
    let output_bytes = rendered.len();
    let output_path = if let Some(dest) = opts.out_path {
        write_file_atomic(dest, &rendered)?;
        Some(dest.to_path_buf())
    } else {
        None
    };
    Ok(SchemaOutput {
        input_format: fmt,
        output_format: opts.output_format,
        rendered,
        output_path,
        output_bytes,
    })
}

/// Read structured data from `reader` (e.g. stdin) and infer a Draft 2020-12 JSON Schema.
pub fn schema_from_reader<R: Read>(
    mut reader: R,
    opts: &SchemaOptions<'_>,
) -> Result<SchemaOutput, String> {
    let fmt = opts.from_format.unwrap_or(Format::Json);
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid --from format '{fmt}' ({}): schema supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| format!("Failed to read stdin: {e}"))?;
    schema_from_str(&text, fmt, opts)
}

/// Read a structured data file on disk (or stdin when `path == "-"`) and infer a Draft 2020-12 JSON Schema.
pub fn schema_file(path: &Path, opts: &SchemaOptions<'_>) -> Result<SchemaOutput, String> {
    if path == Path::new("-") {
        return schema_from_reader(std::io::stdin().lock(), opts);
    }
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!(
            "Cannot infer schema for directory: {}",
            path.display()
        ));
    }
    let fmt = match opts.from_format {
        Some(f) => f,
        None => detect_format(path).ok_or_else(|| {
            format!(
                "Unrecognized file format for {} (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv; or pass --from <fmt>)",
                path.display()
            )
        })?,
    };
    if fmt.family() != Family::Data {
        return Err(format!(
            "{} is {} ({}), not a structured data file (expected json, jsonl/ndjson, yaml, toml, ini, env, xml, csv, or tsv)",
            path.display(),
            fmt,
            fmt.family()
        ));
    }
    let text =
        fs::read_to_string(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    schema_from_str(&text, fmt, opts).map_err(|e| {
        if let Some(rest) = e.strip_prefix("Failed to parse input as ") {
            format!("Failed to parse {} as {rest}", path.display())
        } else {
            e
        }
    })
}

fn is_valid_schema_type_name(name: &str) -> bool {
    matches!(
        name,
        "null" | "boolean" | "object" | "array" | "number" | "string" | "integer"
    )
}

fn is_finite_number(val: &Value) -> bool {
    match val {
        Value::Int(_) => true,
        Value::Float(f) => f.is_finite(),
        _ => false,
    }
}

fn parse_nonneg_usize_keyword(val: &Value, keyword: &str) -> Result<usize, String> {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    match val {
        Value::Int(n) if *n >= 0 => {
            usize::try_from(*n).map_err(|_| format!("schema keyword '{keyword}' is out of range"))
        }
        Value::Float(f) if f.is_finite() && *f >= 0.0 && f.fract() == 0.0 && *f < TWO_POW_63 => {
            usize::try_from(*f as u64)
                .map_err(|_| format!("schema keyword '{keyword}' is out of range"))
        }
        _ => Err(format!(
            "schema keyword '{keyword}' must be a non-negative integer"
        )),
    }
}

fn effective_object_entries(entries: &[(String, Value)]) -> Vec<(&str, &Value)> {
    if entries.len() <= 1 {
        return entries.iter().map(|(k, v)| (k.as_str(), v)).collect();
    }
    let mut out: Vec<(&str, &Value)> = Vec::with_capacity(entries.len());
    let mut positions: HashMap<&str, usize> = HashMap::with_capacity(entries.len());
    for (k, v) in entries {
        if let Some(&idx) = positions.get(k.as_str()) {
            out[idx].1 = v;
        } else {
            positions.insert(k.as_str(), out.len());
            out.push((k.as_str(), v));
        }
    }
    out
}

fn get_keyword<'a>(entries: &'a [(String, Value)], key: &str) -> Option<&'a Value> {
    entries
        .iter()
        .rev()
        .find_map(|(k, v)| if k == key { Some(v) } else { None })
}

fn format_child_key(parent: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && !key.as_bytes()[0].is_ascii_digit()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if simple {
        format!("{parent}.{key}")
    } else {
        let mut out = String::with_capacity(parent.len() + key.len() + 4);
        out.push_str(parent);
        out.push('[');
        write_json_quoted(key, &mut out);
        out.push(']');
        out
    }
}

fn int_eq_float(i: i64, f: f64) -> bool {
    if !f.is_finite() || f.fract() != 0.0 {
        return false;
    }
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if f < (i64::MIN as f64) || f >= TWO_POW_63 {
        return false;
    }
    let fi = f as i64;
    fi == i && (i as f64) == f
}

fn compare_numbers(val: &Value, bound: &Value) -> Option<Ordering> {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    match (val, bound) {
        (Value::Int(a), Value::Int(b)) => Some(a.cmp(b)),
        (Value::Int(i), Value::Float(f)) => {
            if f.is_nan() {
                return None;
            }
            if f.is_infinite() {
                return Some(if f.is_sign_positive() {
                    Ordering::Less
                } else {
                    Ordering::Greater
                });
            }
            if *f >= TWO_POW_63 {
                return Some(Ordering::Less);
            }
            if *f < (i64::MIN as f64) {
                return Some(Ordering::Greater);
            }
            let f_trunc = f.trunc() as i64;
            match i.cmp(&f_trunc) {
                Ordering::Equal => 0.0_f64.partial_cmp(&f.fract()),
                ord => Some(ord),
            }
        }
        (Value::Float(f), Value::Int(i)) => {
            compare_numbers(&Value::Int(*i), &Value::Float(*f)).map(Ordering::reverse)
        }
        (Value::Float(a), Value::Float(b)) => a.partial_cmp(b),
        _ => None,
    }
}

fn is_multiple_of(val: &Value, divisor: &Value) -> bool {
    match (val, divisor) {
        (Value::Int(v), Value::Int(m)) if *m > 0 => v.rem_euclid(*m) == 0,
        _ => {
            let vf = match val {
                Value::Int(i) => *i as f64,
                Value::Float(f) => *f,
                _ => return false,
            };
            let mf = match divisor {
                Value::Int(i) => *i as f64,
                Value::Float(f) => *f,
                _ => return false,
            };
            if !vf.is_finite() || !mf.is_finite() || mf <= 0.0 {
                return false;
            }
            let q = vf / mf;
            if !q.is_finite() {
                return false;
            }
            (q - q.round()).abs() <= 1e-9 * q.abs().max(1.0)
        }
    }
}

fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn mix_u64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51_afd7_ed55_8ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    x ^= x >> 33;
    x
}

fn value_hash(val: &Value, depth: usize) -> u64 {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if depth > MAX_SCHEMA_DEPTH {
        return 0xdead_beef_cafe_babe;
    }
    match val {
        Value::Null => 0x1111_2222_3333_4444,
        Value::Bool(false) => 0x2222_3333_4444_5555,
        Value::Bool(true) => 0x3333_4444_5555_6666,
        Value::Int(i) => mix_u64(0x4444_5555_6666_7777 ^ (*i as u64)),
        Value::Float(f) => {
            if f.is_finite() && f.fract() == 0.0 && *f >= (i64::MIN as f64) && *f < TWO_POW_63 {
                let fi = *f as i64;
                if (fi as f64) == *f {
                    return mix_u64(0x4444_5555_6666_7777 ^ (fi as u64));
                }
            }
            let bits = if *f == 0.0 {
                0.0_f64.to_bits()
            } else {
                f.to_bits()
            };
            mix_u64(0x5555_6666_7777_8888 ^ bits)
        }
        Value::Str(s) => mix_u64(0x6666_7777_8888_9999 ^ fnv1a_bytes(s.as_bytes())),
        Value::Array(items) => {
            let mut h = mix_u64(0x7777_8888_9999_aaaa ^ (items.len() as u64));
            for item in items {
                h = mix_u64(h.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ value_hash(item, depth + 1));
            }
            h
        }
        Value::Object(entries) => {
            let eff = effective_object_entries(entries);
            let mut acc = 0u64;
            for (k, v) in &eff {
                let pair = mix_u64(fnv1a_bytes(k.as_bytes()) ^ value_hash(v, depth + 1));
                acc = acc.wrapping_add(pair);
            }
            mix_u64(0x8888_9999_aaaa_bbbb ^ (eff.len() as u64) ^ acc)
        }
    }
}

fn values_equal(a: &Value, b: &Value, depth: usize) -> bool {
    if depth > MAX_SCHEMA_DEPTH {
        return false;
    }
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Int(i), Value::Float(f)) | (Value::Float(f), Value::Int(i)) => int_eq_float(*i, *f),
        (Value::Float(x), Value::Float(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::Array(xs), Value::Array(ys)) => {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys.iter())
                    .all(|(x, y)| values_equal(x, y, depth + 1))
        }
        (Value::Object(xs), Value::Object(ys)) => {
            let ex = effective_object_entries(xs);
            let ey = effective_object_entries(ys);
            if ex.len() != ey.len() {
                return false;
            }
            let my: HashMap<&str, &Value> = ey.into_iter().collect();
            ex.into_iter()
                .all(|(k, vx)| my.get(k).is_some_and(|vy| values_equal(vx, vy, depth + 1)))
        }
        _ => false,
    }
}

fn value_matches_type(val: &Value, expected: &str) -> bool {
    match expected {
        "null" => matches!(val, Value::Null),
        "boolean" => matches!(val, Value::Bool(_)),
        "object" => matches!(val, Value::Object(_)),
        "array" => matches!(val, Value::Array(_)),
        "string" => matches!(val, Value::Str(_)),
        "number" => matches!(val, Value::Int(_) | Value::Float(_)),
        "integer" => match val {
            Value::Int(_) => true,
            Value::Float(f) => f.is_finite() && f.fract() == 0.0,
            _ => false,
        },
        _ => false,
    }
}

fn value_type_label(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Int(_) => "integer",
        Value::Float(_) => "number",
        Value::Str(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn format_number_display(val: &Value) -> String {
    match val {
        Value::Int(i) => i.to_string(),
        Value::Float(f) => f.to_string(),
        other => emit_json_with_options(
            other,
            &DataFormatOptions {
                compact: true,
                sort_keys: false,
                indent: None,
            },
        )
        .trim_end()
        .to_string(),
    }
}

fn compact_value_preview(val: &Value) -> String {
    let mut rendered = emit_json_with_options(
        val,
        &DataFormatOptions {
            compact: true,
            sort_keys: false,
            indent: None,
        },
    );
    while rendered.ends_with('\n') || rendered.ends_with('\r') {
        rendered.pop();
    }
    if rendered.chars().count() > 80 {
        let mut short: String = rendered.chars().take(77).collect();
        short.push_str("...");
        short
    } else {
        rendered
    }
}

fn validate_schema_definition_inner(schema: &Value, depth: usize) -> Result<(), String> {
    if depth > MAX_SCHEMA_DEPTH {
        return Err(format!(
            "schema exceeds maximum nesting depth of {MAX_SCHEMA_DEPTH}"
        ));
    }
    match schema {
        Value::Bool(_) => Ok(()),
        Value::Object(entries) => {
            if let Some(ty) = get_keyword(entries, "type") {
                match ty {
                    Value::Str(s) => {
                        if !is_valid_schema_type_name(s) {
                            return Err(format!(
                                "invalid schema 'type' value '{s}' (expected null, boolean, object, array, number, string, or integer)"
                            ));
                        }
                    }
                    Value::Array(arr) => {
                        if arr.is_empty() {
                            return Err(
                                "schema keyword 'type' array must contain at least one type name"
                                    .to_string(),
                            );
                        }
                        for item in arr {
                            let Value::Str(s) = item else {
                                return Err(
                                    "schema keyword 'type' array must contain only strings"
                                        .to_string(),
                                );
                            };
                            if !is_valid_schema_type_name(s) {
                                return Err(format!(
                                    "invalid schema 'type' value '{s}' (expected null, boolean, object, array, number, string, or integer)"
                                ));
                            }
                        }
                    }
                    _ => {
                        return Err("schema keyword 'type' must be a string or array of strings"
                            .to_string());
                    }
                }
            }
            if let Some(req) = get_keyword(entries, "required") {
                let Value::Array(arr) = req else {
                    return Err("schema keyword 'required' must be an array of strings".to_string());
                };
                for item in arr {
                    if !matches!(item, Value::Str(_)) {
                        return Err(
                            "schema keyword 'required' must be an array of strings".to_string()
                        );
                    }
                }
            }
            if let Some(props) = get_keyword(entries, "properties") {
                let Value::Object(prop_entries) = props else {
                    return Err("schema keyword 'properties' must be an object".to_string());
                };
                for (_, sub) in effective_object_entries(prop_entries) {
                    validate_schema_definition_inner(sub, depth + 1)?;
                }
            }
            if let Some(ap) = get_keyword(entries, "additionalProperties") {
                validate_schema_definition_inner(ap, depth + 1)?;
            }
            if let Some(items) = get_keyword(entries, "items") {
                validate_schema_definition_inner(items, depth + 1)?;
            }
            if let Some(en) = get_keyword(entries, "enum") {
                if !matches!(en, Value::Array(_)) {
                    return Err("schema keyword 'enum' must be an array".to_string());
                }
            }
            for kw in ["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum"] {
                if let Some(v) = get_keyword(entries, kw) {
                    if !is_finite_number(v) {
                        return Err(format!("schema keyword '{kw}' must be a finite number"));
                    }
                }
            }
            if let Some(m) = get_keyword(entries, "multipleOf") {
                let positive = match m {
                    Value::Int(i) => *i > 0,
                    Value::Float(f) => f.is_finite() && *f > 0.0,
                    _ => false,
                };
                if !positive {
                    return Err(
                        "schema keyword 'multipleOf' must be a finite number greater than 0"
                            .to_string(),
                    );
                }
            }
            for kw in [
                "minLength",
                "maxLength",
                "minItems",
                "maxItems",
                "minProperties",
                "maxProperties",
            ] {
                if let Some(v) = get_keyword(entries, kw) {
                    let _ = parse_nonneg_usize_keyword(v, kw)?;
                }
            }
            if let Some(u) = get_keyword(entries, "uniqueItems") {
                if !matches!(u, Value::Bool(_)) {
                    return Err("schema keyword 'uniqueItems' must be a boolean".to_string());
                }
            }
            if let Some(f) = get_keyword(entries, "format") {
                if !matches!(f, Value::Str(_)) {
                    return Err("schema keyword 'format' must be a string".to_string());
                }
            }
            for kw in ["allOf", "anyOf", "oneOf"] {
                if let Some(v) = get_keyword(entries, kw) {
                    let Value::Array(arr) = v else {
                        return Err(format!(
                            "schema keyword '{kw}' must be a non-empty array of schemas"
                        ));
                    };
                    if arr.is_empty() {
                        return Err(format!(
                            "schema keyword '{kw}' must be a non-empty array of schemas"
                        ));
                    }
                    for sub in arr {
                        validate_schema_definition_inner(sub, depth + 1)?;
                    }
                }
            }
            if let Some(not_schema) = get_keyword(entries, "not") {
                validate_schema_definition_inner(not_schema, depth + 1)?;
            }
            Ok(())
        }
        other => Err(format!(
            "JSON Schema must be an object or boolean, got {}",
            value_type_label(other)
        )),
    }
}

/// Validate that `schema` is a structurally well-formed Draft 2020-12 JSON Schema
/// within `MAX_SCHEMA_DEPTH`.
pub fn validate_schema_definition(schema: &Value) -> Result<(), String> {
    validate_schema_definition_inner(schema, 0)
}

/// Load and pre-validate a JSON Schema file in JSON, YAML, or TOML format.
pub fn load_schema_file(path: &Path) -> Result<Value, String> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("Schema file not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat schema {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!(
            "Schema path is a directory, not a file: {}",
            path.display()
        ));
    }
    let fmt = match detect_format(path) {
        Some(f @ (Format::Json | Format::Yaml | Format::Toml)) => f,
        Some(other) => {
            return Err(format!(
                "Unsupported schema file format '{other}' for {} (expected json, yaml, or toml)",
                path.display()
            ));
        }
        None => {
            return Err(format!(
                "Unrecognized schema file format for {} (expected .json, .yaml/.yml, or .toml)",
                path.display()
            ));
        }
    };
    let text = fs::read_to_string(path)
        .map_err(|e| format!("Failed to read schema {}: {e}", path.display()))?;
    let parsed = parse_data(&text, fmt)
        .map_err(|e| format!("Failed to parse schema {} as {fmt}: {e}", path.display()))?;
    validate_schema_definition(&parsed)
        .map_err(|e| format!("Invalid schema {}: {e}", path.display()))?;
    Ok(parsed)
}

struct ValidatorCtx<'a> {
    violations: &'a mut Vec<SchemaViolation>,
    max_violations: usize,
}

impl ValidatorCtx<'_> {
    fn is_full(&self) -> bool {
        self.violations.len() >= self.max_violations
    }

    fn push(&mut self, path: impl Into<String>, keyword: &'static str, message: String) {
        if !self.is_full() {
            self.violations.push(SchemaViolation {
                path: path.into(),
                keyword: keyword.to_string(),
                message,
            });
        }
    }
}

fn check_subschema_matches(
    val: &Value,
    schema: &Value,
    path: &str,
    depth: usize,
) -> Result<bool, String> {
    let mut scratch = Vec::with_capacity(1);
    let mut ctx = ValidatorCtx {
        violations: &mut scratch,
        max_violations: 1,
    };
    validate_node(val, schema, path, depth, &mut ctx)?;
    Ok(scratch.is_empty())
}

fn validate_string_format(s: &str, fmt_name: &str) -> bool {
    match fmt_name {
        "date-time" => is_valid_date_time(s),
        "date" => is_valid_date(s),
        "uuid" => is_valid_uuid(s),
        "uri" => is_valid_uri(s),
        "email" => is_valid_email(s),
        "ipv4" => is_valid_ipv4(s),
        _ => true,
    }
}

fn validate_node(
    val: &Value,
    schema: &Value,
    path: &str,
    depth: usize,
    ctx: &mut ValidatorCtx<'_>,
) -> Result<(), String> {
    if ctx.is_full() {
        return Ok(());
    }
    if depth > MAX_SCHEMA_DEPTH {
        return Err(format!(
            "validation exceeded maximum nesting depth of {MAX_SCHEMA_DEPTH} at {path}"
        ));
    }

    match schema {
        Value::Bool(true) => Ok(()),
        Value::Bool(false) => {
            ctx.push(
                path,
                "false",
                "value is disallowed by boolean schema 'false'".to_string(),
            );
            Ok(())
        }
        Value::Object(entries) => {
            // 1. type
            if let Some(ty) = get_keyword(entries, "type") {
                match ty {
                    Value::Str(expected) => {
                        if !value_matches_type(val, expected) {
                            ctx.push(
                                path,
                                "type",
                                format!(
                                    "expected type '{expected}', got '{}'",
                                    value_type_label(val)
                                ),
                            );
                        }
                    }
                    Value::Array(types) => {
                        let matched = types.iter().any(|t| {
                            matches!(t, Value::Str(expected) if value_matches_type(val, expected))
                        });
                        if !matched {
                            let names: Vec<&str> = types
                                .iter()
                                .filter_map(|t| match t {
                                    Value::Str(s) => Some(s.as_str()),
                                    _ => None,
                                })
                                .collect();
                            ctx.push(
                                path,
                                "type",
                                format!(
                                    "expected type in [{}], got '{}'",
                                    names.join(", "),
                                    value_type_label(val)
                                ),
                            );
                        }
                    }
                    _ => {}
                }
            }

            // 2. const
            if let Some(expected_const) = get_keyword(entries, "const") {
                if !values_equal(val, expected_const, 0) {
                    ctx.push(
                        path,
                        "const",
                        format!(
                            "value does not match const {}",
                            compact_value_preview(expected_const)
                        ),
                    );
                }
            }

            // 3. enum
            if let Some(Value::Array(allowed)) = get_keyword(entries, "enum") {
                if !allowed.iter().any(|cand| values_equal(val, cand, 0)) {
                    ctx.push(
                        path,
                        "enum",
                        format!(
                            "value {} is not one of the {} allowed enum values",
                            compact_value_preview(val),
                            allowed.len()
                        ),
                    );
                }
            }

            // 4. Numeric bounds (numbers only)
            if matches!(val, Value::Int(_) | Value::Float(_)) {
                if let Some(min_v) = get_keyword(entries, "minimum") {
                    if !matches!(
                        compare_numbers(val, min_v),
                        Some(Ordering::Greater | Ordering::Equal)
                    ) {
                        ctx.push(
                            path,
                            "minimum",
                            format!(
                                "value {} is less than minimum {}",
                                format_number_display(val),
                                format_number_display(min_v)
                            ),
                        );
                    }
                }
                if let Some(max_v) = get_keyword(entries, "maximum") {
                    if !matches!(
                        compare_numbers(val, max_v),
                        Some(Ordering::Less | Ordering::Equal)
                    ) {
                        ctx.push(
                            path,
                            "maximum",
                            format!(
                                "value {} exceeds maximum {}",
                                format_number_display(val),
                                format_number_display(max_v)
                            ),
                        );
                    }
                }
                if let Some(emin_v) = get_keyword(entries, "exclusiveMinimum") {
                    if !matches!(compare_numbers(val, emin_v), Some(Ordering::Greater)) {
                        ctx.push(
                            path,
                            "exclusiveMinimum",
                            format!(
                                "value {} must be strictly greater than {}",
                                format_number_display(val),
                                format_number_display(emin_v)
                            ),
                        );
                    }
                }
                if let Some(emax_v) = get_keyword(entries, "exclusiveMaximum") {
                    if !matches!(compare_numbers(val, emax_v), Some(Ordering::Less)) {
                        ctx.push(
                            path,
                            "exclusiveMaximum",
                            format!(
                                "value {} must be strictly less than {}",
                                format_number_display(val),
                                format_number_display(emax_v)
                            ),
                        );
                    }
                }
                if let Some(mult_v) = get_keyword(entries, "multipleOf") {
                    if !is_multiple_of(val, mult_v) {
                        ctx.push(
                            path,
                            "multipleOf",
                            format!(
                                "value {} is not a multiple of {}",
                                format_number_display(val),
                                format_number_display(mult_v)
                            ),
                        );
                    }
                }
            }

            // 5. String bounds & format (strings only)
            if let Value::Str(s) = val {
                let min_len = get_keyword(entries, "minLength")
                    .and_then(|v| parse_nonneg_usize_keyword(v, "minLength").ok());
                let max_len = get_keyword(entries, "maxLength")
                    .and_then(|v| parse_nonneg_usize_keyword(v, "maxLength").ok());
                if min_len.is_some() || max_len.is_some() {
                    let char_len = s.chars().count();
                    if let Some(min_l) = min_len {
                        if char_len < min_l {
                            ctx.push(
                                path,
                                "minLength",
                                format!("string length {char_len} is less than minLength {min_l}"),
                            );
                        }
                    }
                    if let Some(max_l) = max_len {
                        if char_len > max_l {
                            ctx.push(
                                path,
                                "maxLength",
                                format!("string length {char_len} exceeds maxLength {max_l}"),
                            );
                        }
                    }
                }
                if let Some(Value::Str(fmt_name)) = get_keyword(entries, "format") {
                    if !validate_string_format(s, fmt_name) {
                        ctx.push(
                            path,
                            "format",
                            format!("string does not match format '{fmt_name}'"),
                        );
                    }
                }
            }

            // 6. Array bounds & items (arrays only)
            if let Value::Array(items) = val {
                if let Some(min_i) = get_keyword(entries, "minItems")
                    .and_then(|v| parse_nonneg_usize_keyword(v, "minItems").ok())
                {
                    if items.len() < min_i {
                        ctx.push(
                            path,
                            "minItems",
                            format!("array length {} is less than minItems {min_i}", items.len()),
                        );
                    }
                }
                if let Some(max_i) = get_keyword(entries, "maxItems")
                    .and_then(|v| parse_nonneg_usize_keyword(v, "maxItems").ok())
                {
                    if items.len() > max_i {
                        ctx.push(
                            path,
                            "maxItems",
                            format!("array length {} exceeds maxItems {max_i}", items.len()),
                        );
                    }
                }
                if matches!(get_keyword(entries, "uniqueItems"), Some(Value::Bool(true)))
                    && items.len() > 1
                {
                    let mut buckets: HashMap<u64, Vec<usize>> = HashMap::with_capacity(items.len());
                    'unique_check: for (idx, item) in items.iter().enumerate() {
                        let h = value_hash(item, 0);
                        let bucket = buckets.entry(h).or_default();
                        for &prev_idx in bucket.iter() {
                            if values_equal(&items[prev_idx], item, 0) {
                                ctx.push(
                                    path,
                                    "uniqueItems",
                                    format!(
                                        "array contains duplicate item at index {idx} (matches index {prev_idx})"
                                    ),
                                );
                                break 'unique_check;
                            }
                        }
                        bucket.push(idx);
                    }
                }
                if let Some(item_schema) = get_keyword(entries, "items") {
                    for (idx, item) in items.iter().enumerate() {
                        if ctx.is_full() {
                            break;
                        }
                        let item_path = format!("{path}[{idx}]");
                        validate_node(item, item_schema, &item_path, depth + 1, ctx)?;
                    }
                }
            }

            // 7. Object bounds, required, properties, additionalProperties (objects only)
            if let Value::Object(raw_entries) = val {
                let eff = effective_object_entries(raw_entries);
                if let Some(min_p) = get_keyword(entries, "minProperties")
                    .and_then(|v| parse_nonneg_usize_keyword(v, "minProperties").ok())
                {
                    if eff.len() < min_p {
                        ctx.push(
                            path,
                            "minProperties",
                            format!(
                                "object has {} properties, fewer than minProperties {min_p}",
                                eff.len()
                            ),
                        );
                    }
                }
                if let Some(max_p) = get_keyword(entries, "maxProperties")
                    .and_then(|v| parse_nonneg_usize_keyword(v, "maxProperties").ok())
                {
                    if eff.len() > max_p {
                        ctx.push(
                            path,
                            "maxProperties",
                            format!(
                                "object has {} properties, exceeding maxProperties {max_p}",
                                eff.len()
                            ),
                        );
                    }
                }

                let present_keys: HashSet<&str> = eff.iter().map(|(k, _)| *k).collect();
                if let Some(Value::Array(req_keys)) = get_keyword(entries, "required") {
                    let mut checked_req: HashSet<&str> = HashSet::with_capacity(req_keys.len());
                    for req in req_keys {
                        if let Value::Str(req_name) = req {
                            if checked_req.insert(req_name.as_str())
                                && !present_keys.contains(req_name.as_str())
                            {
                                ctx.push(
                                    format_child_key(path, req_name),
                                    "required",
                                    format!("missing required property '{req_name}'"),
                                );
                            }
                        }
                    }
                }

                let prop_map: HashMap<&str, &Value> = match get_keyword(entries, "properties") {
                    Some(Value::Object(prop_entries)) => {
                        effective_object_entries(prop_entries).into_iter().collect()
                    }
                    _ => HashMap::new(),
                };
                let add_props = get_keyword(entries, "additionalProperties");

                for (key, prop_val) in eff {
                    if ctx.is_full() {
                        break;
                    }
                    let child_path = format_child_key(path, key);
                    if let Some(prop_schema) = prop_map.get(key) {
                        validate_node(prop_val, prop_schema, &child_path, depth + 1, ctx)?;
                    } else if let Some(ap_schema) = add_props {
                        match ap_schema {
                            Value::Bool(true) => {}
                            Value::Bool(false) => {
                                ctx.push(
                                    child_path,
                                    "additionalProperties",
                                    format!("additional property '{key}' is not allowed"),
                                );
                            }
                            other => {
                                validate_node(prop_val, other, &child_path, depth + 1, ctx)?;
                            }
                        }
                    }
                }
            }

            // 8. Boolean combinators: allOf, anyOf, oneOf, not
            if let Some(Value::Array(subs)) = get_keyword(entries, "allOf") {
                for sub in subs {
                    if ctx.is_full() {
                        break;
                    }
                    validate_node(val, sub, path, depth + 1, ctx)?;
                }
            }
            if let Some(Value::Array(subs)) = get_keyword(entries, "anyOf") {
                let mut matched = false;
                for sub in subs {
                    if check_subschema_matches(val, sub, path, depth + 1)? {
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    ctx.push(
                        path,
                        "anyOf",
                        format!(
                            "value does not match any of the {} 'anyOf' schemas",
                            subs.len()
                        ),
                    );
                }
            }
            if let Some(Value::Array(subs)) = get_keyword(entries, "oneOf") {
                let mut matched_count = 0usize;
                for sub in subs {
                    if check_subschema_matches(val, sub, path, depth + 1)? {
                        matched_count += 1;
                    }
                }
                if matched_count != 1 {
                    ctx.push(
                        path,
                        "oneOf",
                        format!(
                            "value matched {matched_count} of {} 'oneOf' schemas (expected exactly 1)",
                            subs.len()
                        ),
                    );
                }
            }
            if let Some(not_schema) = get_keyword(entries, "not") {
                if check_subschema_matches(val, not_schema, path, depth + 1)? {
                    ctx.push(
                        path,
                        "not",
                        "value must not match the 'not' schema".to_string(),
                    );
                }
            }

            Ok(())
        }
        other => Err(format!(
            "JSON Schema must be an object or boolean, got {}",
            value_type_label(other)
        )),
    }
}

/// Validate a parsed `Value` against a Draft 2020-12 JSON Schema `Value`.
///
/// Returns `Ok(violations)` (empty when valid), or `Err(msg)` when the schema
/// itself is malformed or exceeds `MAX_SCHEMA_DEPTH`.
pub fn validate_value_against_schema(
    val: &Value,
    schema: &Value,
) -> Result<Vec<SchemaViolation>, String> {
    validate_value_against_schema_with_coercion(val, schema, false)
}

/// Validate a parsed `Value` against a Draft 2020-12 JSON Schema `Value`,
/// optionally coercing CSV/TSV string cells with the same scalar rules used by
/// `infer_schema_value_with_coercion`.
pub fn validate_value_against_schema_with_coercion(
    val: &Value,
    schema: &Value,
    coerce_delimited: bool,
) -> Result<Vec<SchemaViolation>, String> {
    validate_schema_definition(schema)?;
    let coerced;
    let target = if coerce_delimited {
        coerced = coerce_delimited_tree(val, 0);
        &coerced
    } else {
        val
    };
    let mut violations = Vec::new();
    let mut ctx = ValidatorCtx {
        violations: &mut violations,
        max_violations: MAX_VIOLATIONS_PER_VALUE,
    };
    validate_node(target, schema, "$", 0, &mut ctx)?;
    Ok(violations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{parse_json, parse_toml, parse_yaml};

    #[test]
    fn validates_string_formats_strictly_without_false_positives() {
        assert!(is_valid_date("2026-11-30"));
        assert!(is_valid_date("2024-02-29")); // leap year
        assert!(!is_valid_date("2026-02-29")); // non-leap year
        assert!(!is_valid_date("2026-13-01"));
        assert!(!is_valid_date("2026-00-10"));
        assert!(!is_valid_date("2026-1-1"));

        assert!(is_valid_date_time("2026-11-30T14:25:00Z"));
        assert!(is_valid_date_time("2026-11-30T14:25:00.123456+02:00"));
        assert!(is_valid_date_time("2026-11-30 23:59:60-05:00"));
        assert!(!is_valid_date_time("2026-11-30T14:25:00")); // missing timezone
        assert!(!is_valid_date_time("2026-11-30T24:00:00Z"));
        assert!(!is_valid_date_time("2026-11-30T12:00:00.Z"));

        assert!(is_valid_uuid("550e8400-e29b-41d4-a716-446655440000"));
        assert!(is_valid_uuid("550E8400-E29B-41D4-A716-446655440000"));
        assert!(!is_valid_uuid("550e8400e29b41d4a716446655440000"));
        assert!(!is_valid_uuid("550e8400-e29b-41d4-a716-44665544000g"));

        assert!(is_valid_ipv4("127.0.0.1"));
        assert!(is_valid_ipv4("0.0.0.0"));
        assert!(is_valid_ipv4("255.255.255.255"));
        assert!(!is_valid_ipv4("256.0.0.1"));
        assert!(!is_valid_ipv4("01.2.3.4"));
        assert!(!is_valid_ipv4("1.2.3"));
        assert!(!is_valid_ipv4("1.2.3.4:80"));

        assert!(is_valid_email("alice+dev@sub.example.com"));
        assert!(!is_valid_email("alice@localhost"));
        assert!(!is_valid_email(".alice@example.com"));
        assert!(!is_valid_email("alice..bob@example.com"));
        assert!(!is_valid_email("not-an-email"));

        assert!(is_valid_uri("https://example.com/api/v1?ok=1"));
        assert!(is_valid_uri("s3://my-bucket/path/file.parquet"));
        assert!(is_valid_uri("urn:isbn:0451450523"));
        assert!(is_valid_uri("mailto:ops@example.com"));
        assert!(!is_valid_uri("host:8080"));
        assert!(!is_valid_uri("https://"));
        assert!(!is_valid_uri("https://example.com/has space"));
    }

    #[test]
    fn infers_heterogeneous_records_required_nullable_widening_formats_and_strict() {
        let input = r#"[
          {
            "id": "550e8400-e29b-41d4-a716-446655440000",
            "score": 10,
            "email": "alice@example.com",
            "homepage": "https://alice.example.com",
            "ip": "10.0.0.1",
            "created_at": "2026-11-30T10:00:00Z",
            "birthday": "1995-04-12",
            "note": "first",
            "meta": {"active": true}
          },
          {
            "id": "6ba7b810-9dad-11d1-80b4-00c04fd430c8",
            "score": 12.5,
            "email": "bob@example.org",
            "homepage": "https://bob.example.org/bio",
            "ip": "192.168.1.42",
            "created_at": "2026-11-30T11:30:00+02:00",
            "birthday": null,
            "meta": {"active": false, "tier": 2}
          }
        ]"#;
        let doc = parse_json(input).unwrap();
        let schema = infer_schema_value(
            &doc,
            &SchemaInferOptions {
                title: Some("Users"),
                strict: true,
                detect_formats: true,
            },
        );
        let expected = parse_json(
            r#"{
              "$schema": "https://json-schema.org/draft/2020-12/schema",
              "title": "Users",
              "type": "array",
              "items": {
                "type": "object",
                "properties": {
                  "id": {"type": "string", "format": "uuid"},
                  "score": {"type": "number"},
                  "email": {"type": "string", "format": "email"},
                  "homepage": {"type": "string", "format": "uri"},
                  "ip": {"type": "string", "format": "ipv4"},
                  "created_at": {"type": "string", "format": "date-time"},
                  "birthday": {"type": ["string", "null"], "format": "date"},
                  "note": {"type": "string"},
                  "meta": {
                    "type": "object",
                    "properties": {
                      "active": {"type": "boolean"},
                      "tier": {"type": "integer"}
                    },
                    "required": ["active"],
                    "additionalProperties": false
                  }
                },
                "required": ["id", "score", "email", "homepage", "ip", "created_at", "birthday", "meta"],
                "additionalProperties": false
              }
            }"#,
        )
        .unwrap();
        assert_eq!(schema, expected);

        // --no-formats suppresses all format hints cleanly.
        let no_fmt = infer_schema_value(
            &doc,
            &SchemaInferOptions {
                title: None,
                strict: false,
                detect_formats: false,
            },
        );
        let rendered = emit_json_with_options(&no_fmt, &DataFormatOptions::default());
        assert!(!rendered.contains("\"format\""));
        assert!(!rendered.contains("additionalProperties"));
    }

    #[test]
    fn supports_empty_array_csv_coercion_and_yaml_toml_outputs() {
        // Empty array produces clean `{"$schema": ..., "type": "array"}`.
        let empty = schema_from_str("[]", Format::Json, &SchemaOptions::default()).unwrap();
        assert_eq!(
            parse_json(&empty.rendered).unwrap(),
            parse_json(
                r#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"array"}"#
            )
            .unwrap()
        );

        // CSV cell coercion: int + float -> number, empty cell -> nullable, date format inferred.
        let csv = "id,score,joined\n1,10,2026-01-01\n2,9.5,\n";
        let yaml_out = schema_from_str(
            csv,
            Format::Csv,
            &SchemaOptions {
                title: Some("Metrics"),
                output_format: SchemaOutputFormat::Yaml,
                ..Default::default()
            },
        )
        .unwrap();
        let yaml_parsed = parse_yaml(&yaml_out.rendered).unwrap();
        let toml_out = schema_from_str(
            csv,
            Format::Csv,
            &SchemaOptions {
                title: Some("Metrics"),
                output_format: SchemaOutputFormat::Toml,
                ..Default::default()
            },
        )
        .unwrap();
        let toml_parsed = parse_toml(&toml_out.rendered).unwrap();
        assert!(crate::diff::diff_values(&yaml_parsed, &toml_parsed, None).equal);
        assert!(toml_out.rendered.contains("format = \"date\""));
        assert!(toml_out.rendered.contains("type = \"number\""));
        assert!(toml_out.rendered.contains("type = [\"string\", \"null\"]"));
    }

    #[test]
    fn validates_all_core_json_schema_keywords_positive_and_negative() {
        // 1. Boolean schemas
        assert!(
            validate_value_against_schema(&Value::Int(1), &Value::Bool(true))
                .unwrap()
                .is_empty()
        );
        let v_false = validate_value_against_schema(&Value::Int(1), &Value::Bool(false)).unwrap();
        assert_eq!(v_false.len(), 1);
        assert_eq!(v_false[0].path, "$");
        assert_eq!(v_false[0].keyword, "false");

        // 2. type (single + union + integer vs number)
        let int_schema = parse_json(r#"{"type": "integer"}"#).unwrap();
        assert!(validate_value_against_schema(&Value::Int(7), &int_schema)
            .unwrap()
            .is_empty());
        assert!(
            validate_value_against_schema(&Value::Float(7.0), &int_schema)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            validate_value_against_schema(&Value::Float(7.5), &int_schema).unwrap()[0].keyword,
            "type"
        );
        assert_eq!(
            validate_value_against_schema(&Value::Bool(true), &int_schema).unwrap()[0].keyword,
            "type"
        );

        let union_schema =
            parse_json(r#"{"type": ["string", "null"], "format": "email"}"#).unwrap();
        assert!(validate_value_against_schema(&Value::Null, &union_schema)
            .unwrap()
            .is_empty());
        assert!(
            validate_value_against_schema(&Value::Str("a@example.com".into()), &union_schema)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            validate_value_against_schema(&Value::Str("nope".into()), &union_schema).unwrap()[0]
                .keyword,
            "format"
        );
        assert_eq!(
            validate_value_against_schema(&Value::Int(1), &union_schema).unwrap()[0].keyword,
            "type"
        );

        // 3. const & enum (numeric 1 == 1.0 and key-order-independent object equality)
        let const_enum = parse_json(
            r#"{
              "type": "object",
              "properties": {
                "ver": {"const": 1},
                "cfg": {"const": {"a": 1, "b": 2}},
                "role": {"enum": ["admin", "user", 2]}
              }
            }"#,
        )
        .unwrap();
        let ok_ce = parse_json(r#"{"ver": 1.0, "cfg": {"b": 2, "a": 1.0}, "role": 2.0}"#).unwrap();
        assert!(validate_value_against_schema(&ok_ce, &const_enum)
            .unwrap()
            .is_empty());
        let bad_ce = parse_json(r#"{"ver": 2, "cfg": {"a": 1}, "role": "guest"}"#).unwrap();
        let ce_v = validate_value_against_schema(&bad_ce, &const_enum).unwrap();
        assert_eq!(ce_v.len(), 3);
        assert_eq!(ce_v[0].path, "$.ver");
        assert_eq!(ce_v[0].keyword, "const");
        assert_eq!(ce_v[1].path, "$.cfg");
        assert_eq!(ce_v[1].keyword, "const");
        assert_eq!(ce_v[2].path, "$.role");
        assert_eq!(ce_v[2].keyword, "enum");

        // 4. Numeric bounds: minimum, maximum, exclusiveMinimum, exclusiveMaximum, multipleOf
        let num_schema = parse_json(
            r#"{
              "type": "object",
              "properties": {
                "a": {"minimum": 0, "maximum": 10},
                "b": {"exclusiveMinimum": 0, "exclusiveMaximum": 10},
                "c": {"multipleOf": 0.1},
                "d": {"multipleOf": 3}
              }
            }"#,
        )
        .unwrap();
        let ok_num = parse_json(r#"{"a": 0, "b": 0.5, "c": 0.3, "d": -9}"#).unwrap();
        assert!(validate_value_against_schema(&ok_num, &num_schema)
            .unwrap()
            .is_empty());
        let bad_num = parse_json(r#"{"a": 10.1, "b": 0, "c": 0.35, "d": -7}"#).unwrap();
        let num_v = validate_value_against_schema(&bad_num, &num_schema).unwrap();
        let num_kws: Vec<(&str, &str)> = num_v
            .iter()
            .map(|v| (v.path.as_str(), v.keyword.as_str()))
            .collect();
        assert_eq!(
            num_kws,
            vec![
                ("$.a", "maximum"),
                ("$.b", "exclusiveMinimum"),
                ("$.c", "multipleOf"),
                ("$.d", "multipleOf"),
            ]
        );
        let bad_num2 = parse_json(r#"{"a": -1, "b": 10}"#).unwrap();
        let num_v2 = validate_value_against_schema(&bad_num2, &num_schema).unwrap();
        assert_eq!(num_v2[0].keyword, "minimum");
        assert_eq!(num_v2[1].keyword, "exclusiveMaximum");

        // 5. String minLength/maxLength using Unicode scalar count (.chars().count()) + all 6 formats
        let str_schema = parse_json(
            r#"{
              "type": "object",
              "properties": {
                "tag": {"type": "string", "minLength": 2, "maxLength": 2},
                "dt": {"format": "date-time"},
                "d": {"format": "date"},
                "u": {"format": "uuid"},
                "url": {"format": "uri"},
                "em": {"format": "email"},
                "ip": {"format": "ipv4"},
                "custom": {"format": "unknown-future-format"}
              }
            }"#,
        )
        .unwrap();
        // "é😀" is 6 UTF-8 bytes, 3 UTF-16 code units, and exactly 2 Unicode scalar values.
        let ok_str = parse_json(
            r#"{
              "tag": "é😀",
              "dt": "2026-11-30T10:00:00Z",
              "d": "2026-11-30",
              "u": "550e8400-e29b-41d4-a716-446655440000",
              "url": "https://example.com/a",
              "em": "dev@example.com",
              "ip": "10.0.0.1",
              "custom": "anything"
            }"#,
        )
        .unwrap();
        assert!(validate_value_against_schema(&ok_str, &str_schema)
            .unwrap()
            .is_empty());
        let bad_str = parse_json(
            r#"{
              "tag": "é😀!",
              "dt": "2026-11-30",
              "d": "2026-02-29",
              "u": "not-a-uuid",
              "url": "host:8080",
              "em": "no-at",
              "ip": "999.0.0.1"
            }"#,
        )
        .unwrap();
        let str_v = validate_value_against_schema(&bad_str, &str_schema).unwrap();
        assert_eq!(str_v.len(), 7);
        assert_eq!(str_v[0].path, "$.tag");
        assert_eq!(str_v[0].keyword, "maxLength");
        for item in &str_v[1..] {
            assert_eq!(item.keyword, "format");
        }
        let short_str = parse_json(r#"{"tag": "é"}"#).unwrap();
        assert_eq!(
            validate_value_against_schema(&short_str, &str_schema).unwrap()[0].keyword,
            "minLength"
        );

        // 6. Array bounds + uniqueItems + items + exact nested path $.users[2].email
        let arr_schema = parse_json(
            r#"{
              "type": "object",
              "properties": {
                "nums": {"type": "array", "minItems": 2, "maxItems": 3, "uniqueItems": true},
                "users": {
                  "type": "array",
                  "items": {
                    "type": "object",
                    "required": ["email"],
                    "properties": {
                      "email": {"type": "string", "format": "email"}
                    },
                    "additionalProperties": {"type": "integer"}
                  }
                }
              }
            }"#,
        )
        .unwrap();
        let ok_arr = parse_json(
            r#"{
              "nums": [1, true],
              "users": [
                {"email": "a@example.com", "score": 10},
                {"email": "b@example.com"}
              ]
            }"#,
        )
        .unwrap();
        assert!(validate_value_against_schema(&ok_arr, &arr_schema)
            .unwrap()
            .is_empty());

        let bad_arr = parse_json(
            r#"{
              "nums": [1, 1.0, 2, 3],
              "users": [
                {"email": "a@example.com"},
                {"score": "not-int"},
                {"email": "bad-email"}
              ]
            }"#,
        )
        .unwrap();
        let arr_v = validate_value_against_schema(&bad_arr, &arr_schema).unwrap();
        let arr_pairs: Vec<(&str, &str)> = arr_v
            .iter()
            .map(|v| (v.path.as_str(), v.keyword.as_str()))
            .collect();
        assert_eq!(
            arr_pairs,
            vec![
                ("$.nums", "maxItems"),
                ("$.nums", "uniqueItems"),
                ("$.users[1].email", "required"),
                ("$.users[1].score", "type"),
                ("$.users[2].email", "format"),
            ]
        );

        // Object uniqueItems deduplication ignores key order.
        let obj_uniq = parse_json(r#"{"uniqueItems": true}"#).unwrap();
        let dup_objs = parse_json(r#"[{"a": 1, "b": 2}, {"b": 2, "a": 1.0}]"#).unwrap();
        assert_eq!(
            validate_value_against_schema(&dup_objs, &obj_uniq).unwrap()[0].keyword,
            "uniqueItems"
        );

        // 7. Object bounds (minProperties, maxProperties, additionalProperties: false, weird keys)
        let obj_schema = parse_json(
            r#"{
              "type": "object",
              "minProperties": 1,
              "maxProperties": 2,
              "properties": {"ok": {"type": "boolean"}},
              "additionalProperties": false
            }"#,
        )
        .unwrap();
        let empty_obj = parse_json("{}").unwrap();
        assert_eq!(
            validate_value_against_schema(&empty_obj, &obj_schema).unwrap()[0].keyword,
            "minProperties"
        );
        let extra_obj = parse_json(r#"{"ok": true, "bad.key": 1, "c": 2}"#).unwrap();
        let extra_v = validate_value_against_schema(&extra_obj, &obj_schema).unwrap();
        assert_eq!(extra_v[0].keyword, "maxProperties");
        assert_eq!(extra_v[1].path, "$[\"bad.key\"]");
        assert_eq!(extra_v[1].keyword, "additionalProperties");

        // 8. Boolean combinators: allOf, anyOf, oneOf, not
        let combo_schema = parse_json(
            r#"{
              "type": "object",
              "properties": {
                "all": {"allOf": [{"type": "integer"}, {"minimum": 5}, {"maximum": 10}]},
                "any": {"anyOf": [{"type": "string", "minLength": 3}, {"type": "integer", "minimum": 10}]},
                "one": {"oneOf": [{"multipleOf": 3}, {"multipleOf": 5}]},
                "neg": {"not": {"const": "forbidden"}}
              }
            }"#,
        )
        .unwrap();
        let ok_combo = parse_json(r#"{"all": 7, "any": "abc", "one": 9, "neg": "ok"}"#).unwrap();
        assert!(validate_value_against_schema(&ok_combo, &combo_schema)
            .unwrap()
            .is_empty());
        let bad_combo =
            parse_json(r#"{"all": 12, "any": "hi", "one": 15, "neg": "forbidden"}"#).unwrap();
        let combo_v = validate_value_against_schema(&bad_combo, &combo_schema).unwrap();
        let combo_pairs: Vec<(&str, &str)> = combo_v
            .iter()
            .map(|v| (v.path.as_str(), v.keyword.as_str()))
            .collect();
        assert_eq!(
            combo_pairs,
            vec![
                ("$.all", "maximum"),
                ("$.any", "anyOf"),
                ("$.one", "oneOf"),
                ("$.neg", "not"),
            ]
        );
        // oneOf with 0 matches also fails cleanly.
        let one_zero = parse_json(r#"{"one": 7}"#).unwrap();
        assert_eq!(
            validate_value_against_schema(&one_zero, &combo_schema).unwrap()[0].keyword,
            "oneOf"
        );
    }

    #[test]
    fn rejects_malformed_and_overly_deep_schemas() {
        for bad_json in [
            "123",
            "\"str\"",
            "null",
            "[]",
            r#"{"type": 42}"#,
            r#"{"type": "bogus"}"#,
            r#"{"type": []}"#,
            r#"{"type": ["string", 123]}"#,
            r#"{"required": "id"}"#,
            r#"{"required": [123]}"#,
            r#"{"properties": []}"#,
            r#"{"properties": {"a": 123}}"#,
            r#"{"additionalProperties": "no"}"#,
            r#"{"items": 123}"#,
            r#"{"enum": "not-array"}"#,
            r#"{"minimum": "5"}"#,
            r#"{"maximum": true}"#,
            r#"{"exclusiveMinimum": null}"#,
            r#"{"exclusiveMaximum": []}"#,
            r#"{"multipleOf": 0}"#,
            r#"{"multipleOf": -2}"#,
            r#"{"multipleOf": "2"}"#,
            r#"{"minLength": -1}"#,
            r#"{"maxLength": 1.5}"#,
            r#"{"minItems": "2"}"#,
            r#"{"uniqueItems": "yes"}"#,
            r#"{"minProperties": -1}"#,
            r#"{"format": 123}"#,
            r#"{"allOf": []}"#,
            r#"{"anyOf": "bad"}"#,
            r#"{"oneOf": [123]}"#,
            r#"{"not": "bad"}"#,
        ] {
            let schema = parse_json(bad_json).unwrap();
            assert!(
                validate_schema_definition(&schema).is_err(),
                "expected malformed schema error for {bad_json}"
            );
            assert!(
                validate_value_against_schema(&Value::Null, &schema).is_err(),
                "expected validation error for malformed schema {bad_json}"
            );
        }

        // Adversarial nesting depth > MAX_SCHEMA_DEPTH (128) is rejected without stack overflow.
        let mut deep = Value::Bool(true);
        for _ in 0..=MAX_SCHEMA_DEPTH {
            deep = Value::Object(vec![("not".to_string(), deep)]);
        }
        let err = validate_schema_definition(&deep).unwrap_err();
        assert!(
            err.contains("maximum nesting depth"),
            "unexpected err: {err}"
        );
    }

    #[test]
    fn round_trip_inferred_strict_schemas_validate_original_inputs_across_formats() {
        let cases: &[(&str, Format)] = &[
            (
                r#"[{"email":"a@example.com","note":""},{"email":"","note":"hi"}]"#,
                Format::Json,
            ),
            (
                "{\"id\":1,\"ts\":\"2026-11-30T10:00:00Z\"}\n{\"id\":2,\"ts\":null}\n",
                Format::Jsonl,
            ),
            (
                "host: 127.0.0.1\nport: 8080\ntags:\n  - prod\n  - web\n",
                Format::Yaml,
            ),
            ("name = \"convto\"\nversion = 7\n", Format::Toml),
            ("[server]\nhost = 127.0.0.1\nport = 8080\n", Format::Ini),
            ("APP_URL=https://example.com\nEMPTY_VAR=\n", Format::Env),
            (
                "<catalog><book id=\"1\"><site>https://rust-lang.org</site></book></catalog>",
                Format::Xml,
            ),
            ("id,score,joined\n1,10,2026-01-01\n2,9.5,\n", Format::Csv),
            (
                "id\tactive\tip\n1\ttrue\t10.0.0.1\n2\tfalse\t10.0.0.2\n",
                Format::Tsv,
            ),
        ];

        for &(payload, fmt) in cases {
            let val = parse_data(payload, fmt).unwrap();
            let coerce = matches!(fmt, Format::Csv | Format::Tsv);
            let schema = infer_schema_value_with_coercion(
                &val,
                &SchemaInferOptions {
                    title: Some("RoundTrip"),
                    strict: true,
                    detect_formats: true,
                },
                coerce,
            );
            let violations =
                validate_value_against_schema_with_coercion(&val, &schema, coerce).unwrap();
            assert!(
                violations.is_empty(),
                "round-trip violations for {fmt}: {violations:?}"
            );
        }
    }
}
