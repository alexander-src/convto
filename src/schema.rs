use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::data::{
    emit_json_with_options, emit_toml_with_options, emit_yaml_with_options, parse_data,
    DataFormatOptions, Value,
};
use crate::format::{detect_format, Family, Format};
use crate::merge::write_file_atomic;

/// JSON Schema Draft 2020-12 meta-schema URI.
pub const DRAFT_2020_12: &str = "https://json-schema.org/draft/2020-12/schema";

const MAX_SCHEMA_DEPTH: usize = 128;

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
    Bool,
    Int,
    Float,
    Str(&'a str),
}

fn infer_delimited_cell(raw: &str) -> CoercedCell<'_> {
    let t = raw.trim();
    if t.is_empty() {
        return CoercedCell::Null;
    }
    if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false") {
        return CoercedCell::Bool;
    }
    let unsigned = t
        .strip_prefix('-')
        .or_else(|| t.strip_prefix('+'))
        .unwrap_or(t);
    let has_leading_zero_int =
        unsigned.len() > 1 && unsigned.starts_with('0') && unsigned.as_bytes()[1].is_ascii_digit();
    if !has_leading_zero_int {
        if t.parse::<i64>().is_ok() {
            return CoercedCell::Int;
        }
        if (t.contains('.') || t.contains('e') || t.contains('E'))
            && !t.starts_with("0x")
            && !t.starts_with("0X")
        {
            if let Ok(f) = t.parse::<f64>() {
                if f.is_finite() {
                    return CoercedCell::Float;
                }
            }
        }
    }
    CoercedCell::Str(raw)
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
        if !s.is_empty() {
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
                        CoercedCell::Bool => self.saw_bool = true,
                        CoercedCell::Int => self.saw_int = true,
                        CoercedCell::Float => self.saw_num = true,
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
}
