use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io;

use crate::format::Format;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

pub const DEFAULT_INDENT: u8 = 2;
pub const MIN_INDENT: u8 = 1;
pub const MAX_INDENT: u8 = 8;

/// Formatting options for structured data emission (`--compact`, `--sort-keys`, `--indent`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DataFormatOptions {
    pub compact: bool,
    pub sort_keys: bool,
    pub indent: Option<u8>,
}

impl DataFormatOptions {
    /// Indentation width in spaces, clamped to `MIN_INDENT..=MAX_INDENT` (defaults to `2`).
    pub fn effective_indent(self) -> usize {
        self.indent
            .unwrap_or(DEFAULT_INDENT)
            .clamp(MIN_INDENT, MAX_INDENT) as usize
    }

    /// Returns true when any explicit structured-data formatting flag was requested.
    pub fn has_explicit_formatting(self) -> bool {
        self.compact || self.sort_keys || self.indent.is_some()
    }
}

/// Validate an `--indent` space width (`1..=8`).
pub fn parse_indent(raw: &str) -> Result<u8, String> {
    match raw.trim().parse::<u8>() {
        Ok(n) if (MIN_INDENT..=MAX_INDENT).contains(&n) => Ok(n),
        _ => Err(format!(
            "invalid --indent '{raw}' (expected integer {MIN_INDENT}..={MAX_INDENT})"
        )),
    }
}

/// Recursively sort all object keys lexicographically in place.
pub fn sort_value_keys(val: &mut Value) {
    match val {
        Value::Array(items) => {
            for item in items {
                sort_value_keys(item);
            }
        }
        Value::Object(entries) => {
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, v) in entries {
                sort_value_keys(v);
            }
        }
        _ => {}
    }
}

/// Parse structured data text in any `Family::Data` format
/// (`json`, `jsonl`, `yaml`, `toml`, `ini`, `env`, `xml`, `csv`, `tsv`).
pub fn parse_data(input: &str, from: Format) -> Result<Value, String> {
    match from {
        Format::Json => parse_json(input),
        Format::Jsonl => parse_jsonl(input),
        Format::Yaml => parse_yaml(input),
        Format::Toml => parse_toml(input),
        Format::Ini => parse_ini(input),
        Format::Env => parse_env(input),
        Format::Xml => parse_xml(input),
        Format::Csv => parse_delimited(input, ','),
        Format::Tsv => parse_delimited(input, '\t'),
        _ => Err(format!("Unsupported structured data input format: {from}")),
    }
}

pub fn convert_data(input: &str, from: Format, to: Format) -> Result<String, String> {
    convert_data_with_options(input, from, to, &DataFormatOptions::default())
}

/// Emit a parsed `Value` in any `Family::Data` format while applying `--compact`, `--sort-keys`,
/// and `--indent`.
pub fn emit_data_with_options(
    val: &Value,
    to: Format,
    opts: &DataFormatOptions,
) -> Result<String, String> {
    let mut out = OutBuf::in_memory();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_value_for_format(&sorted, to, opts, &mut out)?;
    } else {
        write_value_for_format(val, to, opts, &mut out)?;
    }
    Ok(out.into_string())
}

/// Convert structured data in memory while applying `--compact`, `--sort-keys`, and `--indent`.
pub fn convert_data_with_options(
    input: &str,
    from: Format,
    to: Format,
    opts: &DataFormatOptions,
) -> Result<String, String> {
    if matches!(from, Format::Csv | Format::Tsv) && matches!(to, Format::Json | Format::Jsonl) {
        let delim = if from == Format::Csv { ',' } else { '\t' };
        let mut out = OutBuf::in_memory();
        if to == Format::Json {
            stream_delimited_to_json(input, delim, opts, &mut out)?;
        } else {
            stream_delimited_to_jsonl(input, delim, opts, &mut out)?;
        }
        return Ok(out.into_string());
    }
    if from == Format::Jsonl && matches!(to, Format::Json | Format::Jsonl) {
        let mut out = OutBuf::in_memory();
        if to == Format::Json {
            stream_jsonl_to_json(input, opts, &mut out)?;
        } else {
            stream_jsonl_to_jsonl(input, opts, &mut out)?;
        }
        return Ok(out.into_string());
    }
    let mut val = parse_data(input, from)?;
    if opts.sort_keys {
        sort_value_keys(&mut val);
    }
    let mut out = OutBuf::in_memory();
    write_value_for_format(&val, to, opts, &mut out)?;
    Ok(out.into_string())
}

/// Convert structured data while streaming output directly to `writer` and dropping
/// the input buffer immediately after parsing to minimize peak memory usage.
pub fn convert_data_to_writer<W: io::Write>(
    input: String,
    from: Format,
    to: Format,
    writer: &mut W,
) -> Result<(), String> {
    convert_data_to_writer_with_options(input, from, to, &DataFormatOptions::default(), writer)
}

/// Convert structured data with formatting options while streaming output directly to `writer`
/// and dropping the input buffer immediately after parsing to minimize peak memory usage.
pub fn convert_data_to_writer_with_options<W: io::Write>(
    input: String,
    from: Format,
    to: Format,
    opts: &DataFormatOptions,
    writer: &mut W,
) -> Result<(), String> {
    if matches!(from, Format::Csv | Format::Tsv) && matches!(to, Format::Json | Format::Jsonl) {
        let delim = if from == Format::Csv { ',' } else { '\t' };
        let mut out = OutBuf::streaming(writer);
        if to == Format::Json {
            stream_delimited_to_json(&input, delim, opts, &mut out)?;
        } else {
            stream_delimited_to_jsonl(&input, delim, opts, &mut out)?;
        }
        return out.finish_writer();
    }
    if from == Format::Jsonl && matches!(to, Format::Json | Format::Jsonl) {
        let mut out = OutBuf::streaming(writer);
        if to == Format::Json {
            stream_jsonl_to_json(&input, opts, &mut out)?;
        } else {
            stream_jsonl_to_jsonl(&input, opts, &mut out)?;
        }
        return out.finish_writer();
    }
    let mut val = parse_data(&input, from)?;
    drop(input);
    if opts.sort_keys {
        sort_value_keys(&mut val);
    }
    let mut out = OutBuf::streaming(writer);
    write_value_for_format(&val, to, opts, &mut out)?;
    out.finish_writer()
}

fn write_value_for_format(
    val: &Value,
    to: Format,
    opts: &DataFormatOptions,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    let step = opts.effective_indent();
    match to {
        Format::Json => {
            write_json_out(val, 0, step, !opts.compact, out);
            out.buf_mut().push('\n');
            Ok(())
        }
        Format::Jsonl => {
            write_jsonl_out(val, out);
            Ok(())
        }
        Format::Yaml => {
            if opts.compact {
                write_json_out(val, 0, step, false, out);
            } else {
                write_yaml_out(val, 0, step, out);
            }
            if !out.ends_with_byte(b'\n') {
                out.buf_mut().push('\n');
            }
            Ok(())
        }
        Format::Toml => {
            write_toml_root(val, opts.compact, out)?;
            if !out.ends_with_byte(b'\n') {
                out.buf_mut().push('\n');
            }
            Ok(())
        }
        Format::Ini => {
            write_ini_root(val, opts.compact, out)?;
            if !out.ends_with_byte(b'\n') {
                out.buf_mut().push('\n');
            }
            Ok(())
        }
        Format::Env => {
            write_env_root(val, opts.sort_keys, out)?;
            if !out.is_empty() && !out.ends_with_byte(b'\n') {
                out.buf_mut().push('\n');
            }
            Ok(())
        }
        Format::Xml => {
            write_xml_root(val, step, opts.compact, out)?;
            if !out.ends_with_byte(b'\n') {
                out.buf_mut().push('\n');
            }
            Ok(())
        }
        Format::Csv => write_delimited_out(val, ',', opts.sort_keys, out),
        Format::Tsv => write_delimited_out(val, '\t', opts.sort_keys, out),
        _ => Err(format!("Unsupported structured data output format: {to}")),
    }
}

// ============================================================================
// JSON (RFC 8259)
// ============================================================================

const MAX_NESTING_DEPTH: usize = 128;

struct JsonParser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        let bytes = input.as_bytes();
        let pos = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        };
        Self {
            input,
            bytes,
            pos,
            depth: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'n') => self.expect_lit(b"null", Value::Null),
            Some(b't') => self.expect_lit(b"true", Value::Bool(true)),
            Some(b'f') => self.expect_lit(b"false", Value::Bool(false)),
            Some(b'"') => self.parse_string().map(Value::Str),
            Some(b'[') => self.parse_array(),
            Some(b'{') => self.parse_object(),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(format!(
                "JSON: unexpected byte 0x{b:02x} at offset {}",
                self.pos
            )),
            None => Err("JSON: unexpected end of input".to_string()),
        }
    }

    fn expect_lit(&mut self, lit: &[u8], val: Value) -> Result<Value, String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("JSON: invalid literal at offset {}", self.pos))
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(format!("JSON: expected '\"' at offset {}", self.pos));
        }
        self.pos += 1;
        let mut chunk_start = self.pos;
        let mut out: Option<String> = None;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                let tail = &self.input[chunk_start..self.pos];
                self.pos += 1;
                return match out {
                    None => Ok(tail.to_string()),
                    Some(mut buf) => {
                        buf.push_str(tail);
                        Ok(buf)
                    }
                };
            }
            if b == b'\\' {
                let buf =
                    out.get_or_insert_with(|| String::with_capacity(self.pos - chunk_start + 16));
                buf.push_str(&self.input[chunk_start..self.pos]);
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "JSON: unterminated escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => buf.push('"'),
                    b'\\' => buf.push('\\'),
                    b'/' => buf.push('/'),
                    b'b' => buf.push('\u{0008}'),
                    b'f' => buf.push('\u{000c}'),
                    b'n' => buf.push('\n'),
                    b'r' => buf.push('\r'),
                    b't' => buf.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xd800..=0xdbff).contains(&code) {
                            let next2 = self
                                .pos
                                .checked_add(2)
                                .and_then(|end| self.bytes.get(self.pos..end));
                            if next2 != Some(b"\\u") {
                                return Err("JSON: missing low surrogate".to_string());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xdc00..=0xdfff).contains(&low) {
                                return Err("JSON: invalid low surrogate".to_string());
                            }
                            let cp =
                                0x10000 + (((code as u32 - 0xd800) << 10) | (low as u32 - 0xdc00));
                            let ch = char::from_u32(cp)
                                .ok_or_else(|| "JSON: invalid unicode scalar".to_string())?;
                            buf.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| "JSON: invalid unicode escape".to_string())?;
                            buf.push(ch);
                        }
                    }
                    _ => return Err(format!("JSON: invalid escape \\{}", esc as char)),
                }
                chunk_start = self.pos;
            } else if b < 0x20 {
                return Err(format!(
                    "JSON: unescaped control character at offset {}",
                    self.pos
                ));
            } else {
                // `self.input` is already valid UTF-8, and `"`, `\`, and `0x00..=0x1f`
                // are ASCII (< 0x80) so they never occur inside multi-byte UTF-8 sequences.
                self.pos += 1;
            }
        }
        Err("JSON: unterminated string".to_string())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let end = self
            .pos
            .checked_add(4)
            .ok_or_else(|| "JSON: truncated \\u escape".to_string())?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| "JSON: truncated \\u escape".to_string())?;
        let text = std::str::from_utf8(slice).map_err(|_| "JSON: invalid hex".to_string())?;
        let v = u16::from_str_radix(text, 16)
            .map_err(|_| format!("JSON: invalid hex escape {text}"))?;
        self.pos = end;
        Ok(v)
    }

    fn parse_number(&mut self) -> Result<Value, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("JSON: invalid number at offset {start}")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!(
                    "JSON: expected digit after '.' at offset {}",
                    self.pos
                ));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!(
                    "JSON: expected exponent digit at offset {}",
                    self.pos
                ));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let text = &self.input[start..self.pos];
        if !is_float {
            if let Ok(i) = text.parse::<i64>() {
                return Ok(Value::Int(i));
            }
        }
        let f = text
            .parse::<f64>()
            .map_err(|_| format!("JSON: invalid float {text}"))?;
        if !f.is_finite() {
            return Err(format!("JSON: non-finite number {text}"));
        }
        Ok(Value::Float(f))
    }

    fn parse_array(&mut self) -> Result<Value, String> {
        if self.depth >= MAX_NESTING_DEPTH {
            return Err(format!(
                "JSON: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded at offset {}",
                self.pos
            ));
        }
        self.depth += 1;
        let res = self.parse_array_inner();
        self.depth -= 1;
        res
    }

    fn parse_array_inner(&mut self) -> Result<Value, String> {
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(format!("JSON: expected ',' or ']' at offset {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self) -> Result<Value, String> {
        if self.depth >= MAX_NESTING_DEPTH {
            return Err(format!(
                "JSON: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded at offset {}",
                self.pos
            ));
        }
        self.depth += 1;
        let res = self.parse_object_inner();
        self.depth -= 1;
        res
    }

    fn parse_object_inner(&mut self) -> Result<Value, String> {
        self.pos += 1;
        let mut entries = ObjectBuilder::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Object(entries.finish()));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("JSON: expected ':' at offset {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Object(entries.finish()));
                }
                _ => return Err(format!("JSON: expected ',' or '}}' at offset {}", self.pos)),
            }
        }
    }
}

pub fn parse_json(input: &str) -> Result<Value, String> {
    let mut p = JsonParser::new(input);
    let val = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(format!("JSON: trailing data at offset {}", p.pos));
    }
    Ok(val)
}

pub fn emit_json(val: &Value) -> String {
    emit_json_with_options(val, &DataFormatOptions::default())
}

pub fn emit_json_with_options(val: &Value, opts: &DataFormatOptions) -> String {
    let mut out = OutBuf::in_memory();
    let step = opts.effective_indent();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_json_out(&sorted, 0, step, !opts.compact, &mut out);
    } else {
        write_json_out(val, 0, step, !opts.compact, &mut out);
    }
    out.buf_mut().push('\n');
    out.into_string()
}

fn emit_json_compact(val: &Value) -> String {
    let mut out = String::with_capacity(64);
    write_json_str_buf(val, 0, 2, false, &mut out);
    out
}

fn write_json_out(val: &Value, indent: usize, step: usize, pretty: bool, out: &mut OutBuf<'_>) {
    match val {
        Value::Array(items) if !items.is_empty() => {
            out.buf_mut().push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.buf_mut().push(',');
                }
                if pretty {
                    out.buf_mut().push('\n');
                    push_spaces(out.buf_mut(), indent + step);
                }
                write_json_out(item, indent + step, step, pretty, out);
                out.maybe_flush();
            }
            if pretty {
                out.buf_mut().push('\n');
                push_spaces(out.buf_mut(), indent);
            }
            out.buf_mut().push(']');
        }
        Value::Object(entries) if !entries.is_empty() => {
            out.buf_mut().push('{');
            for (idx, (k, v)) in entries.iter().enumerate() {
                if idx > 0 {
                    out.buf_mut().push(',');
                }
                if pretty {
                    out.buf_mut().push('\n');
                    push_spaces(out.buf_mut(), indent + step);
                }
                write_json_str(k, out.buf_mut());
                out.buf_mut().push_str(if pretty { ": " } else { ":" });
                write_json_out(v, indent + step, step, pretty, out);
                out.maybe_flush();
            }
            if pretty {
                out.buf_mut().push('\n');
                push_spaces(out.buf_mut(), indent);
            }
            out.buf_mut().push('}');
        }
        _ => write_json_str_buf(val, indent, step, pretty, out.buf_mut()),
    }
}

fn write_json_str_buf(val: &Value, indent: usize, step: usize, pretty: bool, out: &mut String) {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => push_i64(out, *i),
        Value::Float(f) => {
            if f.is_finite() {
                push_f64_with_decimal(out, *f);
            } else {
                out.push_str("null");
            }
        }
        Value::Str(s) => write_json_str(s, out),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                    push_spaces(out, indent + step);
                }
                write_json_str_buf(item, indent + step, step, pretty, out);
            }
            if pretty {
                out.push('\n');
                push_spaces(out, indent);
            }
            out.push(']');
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (idx, (k, v)) in entries.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                    push_spaces(out, indent + step);
                }
                write_json_str(k, out);
                out.push_str(if pretty { ": " } else { ":" });
                write_json_str_buf(v, indent + step, step, pretty, out);
            }
            if pretty {
                out.push('\n');
                push_spaces(out, indent);
            }
            out.push('}');
        }
    }
}

// ============================================================================
// JSONL / NDJSON (Newline-Delimited JSON)
// ============================================================================

/// Visit every non-empty JSONL / NDJSON line in order, skipping blank lines and
/// returning 1-based line-numbered errors on malformed lines.
pub fn for_each_jsonl_value<F>(input: &str, mut on_value: F) -> Result<(), String>
where
    F: FnMut(usize, Value) -> Result<(), String>,
{
    let text = input.trim_start_matches('\u{feff}');
    for (idx, raw_line) in text.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let lineno = idx + 1;
        let val = parse_json(trimmed).map_err(|e| {
            let detail = e.strip_prefix("JSON: ").unwrap_or(&e);
            format!("JSONL line {lineno}: {detail}")
        })?;
        on_value(lineno, val)?;
    }
    Ok(())
}

/// Parse newline-delimited JSON (`.jsonl` / `.ndjson`) into a `Value::Array`.
/// Blank and whitespace-only lines are skipped; invalid lines return line-numbered errors.
pub fn parse_jsonl(input: &str) -> Result<Value, String> {
    let mut items = Vec::new();
    for_each_jsonl_value(input, |_, val| {
        items.push(val);
        Ok(())
    })?;
    Ok(Value::Array(items))
}

/// Emit a `Value` as newline-delimited JSON (one compact JSON value per line).
pub fn emit_jsonl(val: &Value) -> String {
    emit_jsonl_with_options(val, &DataFormatOptions::default())
}

/// Emit a `Value` as newline-delimited JSON while honoring `--sort-keys`.
pub fn emit_jsonl_with_options(val: &Value, opts: &DataFormatOptions) -> String {
    let mut out = OutBuf::in_memory();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_jsonl_out(&sorted, &mut out);
    } else {
        write_jsonl_out(val, &mut out);
    }
    out.into_string()
}

fn write_jsonl_out(val: &Value, out: &mut OutBuf<'_>) {
    match val {
        Value::Array(items) => {
            for item in items {
                write_json_out(item, 0, 2, false, out);
                out.buf_mut().push('\n');
                out.maybe_flush();
            }
        }
        other => {
            write_json_out(other, 0, 2, false, out);
            out.buf_mut().push('\n');
            out.maybe_flush();
        }
    }
}

/// Stream JSONL directly to JSON without buffering the full array AST in memory.
fn stream_jsonl_to_json(
    input: &str,
    opts: &DataFormatOptions,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    let pretty = !opts.compact;
    let step = opts.effective_indent();
    let mut count = 0usize;
    for_each_jsonl_value(input, |_, mut val| {
        if opts.sort_keys {
            sort_value_keys(&mut val);
        }
        if count == 0 {
            out.buf_mut().push('[');
        } else {
            out.buf_mut().push(',');
        }
        if pretty {
            out.buf_mut().push('\n');
            push_spaces(out.buf_mut(), step);
        }
        write_json_out(&val, step, step, pretty, out);
        out.maybe_flush();
        count += 1;
        Ok(())
    })?;
    if count == 0 {
        out.buf_mut().push_str("[]\n");
    } else {
        if pretty {
            out.buf_mut().push('\n');
        }
        out.buf_mut().push_str("]\n");
    }
    Ok(())
}

/// Stream JSONL directly to normalized/sorted JSONL one record at a time.
fn stream_jsonl_to_jsonl(
    input: &str,
    opts: &DataFormatOptions,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    for_each_jsonl_value(input, |_, mut val| {
        if opts.sort_keys {
            sort_value_keys(&mut val);
        }
        write_json_out(&val, 0, 2, false, out);
        out.buf_mut().push('\n');
        out.maybe_flush();
        Ok(())
    })
}

fn write_json_str(s: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push('"');
    let bytes = s.as_bytes();
    let mut last = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        if b < 0x20 || b == b'"' || b == b'\\' || b == 0x7f {
            if i > last {
                out.push_str(&s[last..i]);
            }
            match b {
                b'"' => out.push_str("\\\""),
                b'\\' => out.push_str("\\\\"),
                0x08 => out.push_str("\\b"),
                0x0c => out.push_str("\\f"),
                b'\n' => out.push_str("\\n"),
                b'\r' => out.push_str("\\r"),
                b'\t' => out.push_str("\\t"),
                _ => {
                    let buf = [
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        HEX[(b >> 4) as usize],
                        HEX[(b & 0x0f) as usize],
                    ];
                    out.push_str(std::str::from_utf8(&buf).unwrap());
                }
            }
            last = i + 1;
        }
    }
    if last < s.len() {
        out.push_str(&s[last..]);
    }
    out.push('"');
}

// ============================================================================
// YAML (clean block + flow subset)
// ============================================================================

#[derive(Debug, Clone, Copy)]
struct YamlLine<'a> {
    indent: usize,
    text: &'a str,
    lineno: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockScalarStyle {
    Literal,
    Folded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChompMode {
    Clip,
    Strip,
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlockScalarHeader {
    style: BlockScalarStyle,
    chomp: ChompMode,
    explicit_indent: Option<usize>,
}

fn parse_block_scalar_header(raw: &str) -> Option<BlockScalarHeader> {
    let t = raw.trim();
    let mut chars = t.chars();
    let style = match chars.next()? {
        '|' => BlockScalarStyle::Literal,
        '>' => BlockScalarStyle::Folded,
        _ => return None,
    };
    let mut chomp: Option<ChompMode> = None;
    let mut explicit_indent: Option<usize> = None;
    for ch in chars {
        match ch {
            '-' => {
                if chomp.is_some() {
                    return None;
                }
                chomp = Some(ChompMode::Strip);
            }
            '+' => {
                if chomp.is_some() {
                    return None;
                }
                chomp = Some(ChompMode::Keep);
            }
            '1'..='9' => {
                if explicit_indent.is_some() {
                    return None;
                }
                explicit_indent = Some((ch as u8 - b'0') as usize);
            }
            _ => return None,
        }
    }
    Some(BlockScalarHeader {
        style,
        chomp: chomp.unwrap_or(ChompMode::Clip),
        explicit_indent,
    })
}

struct YamlStream<'a> {
    raw: Vec<&'a str>,
    pos: usize,
    cached: Option<(usize, YamlLine<'a>)>,
}

impl<'a> YamlStream<'a> {
    fn new(raw_text: &'a str) -> Self {
        Self {
            raw: raw_text.lines().collect(),
            pos: 0,
            cached: None,
        }
    }

    fn skip_ignored(&mut self) {
        while self.pos < self.raw.len() {
            let stripped = strip_yaml_comment(self.raw[self.pos]);
            let trimmed = stripped.trim();
            if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek_line(&mut self) -> Result<Option<YamlLine<'a>>, String> {
        if let Some((cached_pos, line)) = self.cached {
            if cached_pos == self.pos {
                return Ok(Some(line));
            }
        }
        self.skip_ignored();
        if self.pos >= self.raw.len() {
            self.cached = None;
            return Ok(None);
        }
        let stripped = strip_yaml_comment(self.raw[self.pos]);
        let t = stripped.trim_end();
        let indent = t.bytes().take_while(|&b| b == b' ').count();
        if t[indent..].starts_with('\t') {
            return Err(format!(
                "YAML line {}: tabs are not allowed for indentation",
                self.pos + 1
            ));
        }
        let line = YamlLine {
            indent,
            text: &t[indent..],
            lineno: self.pos + 1,
        };
        self.cached = Some((self.pos, line));
        Ok(Some(line))
    }

    fn advance(&mut self) {
        self.pos += 1;
        self.cached = None;
    }

    fn read_block_scalar(
        &mut self,
        header: BlockScalarHeader,
        parent_indent: usize,
    ) -> Result<Value, String> {
        let mut content_indent = header.explicit_indent.map(|n| parent_indent + n);
        let mut scan = self.pos;
        let mut collected: Vec<(bool, &'a str)> = Vec::new();

        while scan < self.raw.len() {
            let line = self.raw[scan];
            let lead = line.bytes().take_while(|&b| b == b' ').count();
            if lead == line.len() {
                collected.push((true, line));
                scan += 1;
                continue;
            }
            let ci = match content_indent {
                Some(ci) => ci,
                None => {
                    if lead <= parent_indent {
                        break;
                    }
                    content_indent = Some(lead);
                    lead
                }
            };
            if lead < ci {
                break;
            }
            collected.push((false, line));
            scan += 1;
        }
        self.pos = scan;
        self.cached = None;

        let last_non_blank = collected.iter().rposition(|&(is_blank, _)| !is_blank);
        let Some(last_idx) = last_non_blank else {
            let text = match header.chomp {
                ChompMode::Keep => "\n".repeat(collected.len()),
                ChompMode::Clip | ChompMode::Strip => String::new(),
            };
            return Ok(Value::Str(text));
        };

        let trailing_blanks = collected.len() - 1 - last_idx;
        let ci = content_indent.unwrap_or(parent_indent + 1);
        let stripped_body: Vec<&str> = collected[..=last_idx]
            .iter()
            .map(|&(is_blank, line)| {
                if is_blank {
                    if line.len() > ci {
                        &line[ci..]
                    } else {
                        ""
                    }
                } else {
                    &line[ci..]
                }
            })
            .collect();

        let mut result = match header.style {
            BlockScalarStyle::Literal => stripped_body.join("\n"),
            BlockScalarStyle::Folded => fold_yaml_block_lines(&stripped_body),
        };

        match header.chomp {
            ChompMode::Strip => {}
            ChompMode::Clip => result.push('\n'),
            ChompMode::Keep => {
                result.push('\n');
                for _ in 0..trailing_blanks {
                    result.push('\n');
                }
            }
        }
        Ok(Value::Str(result))
    }
}

fn fold_yaml_block_lines(lines: &[&str]) -> String {
    let mut result = String::new();
    let is_more_indented = |s: &str| s.starts_with(' ') || s.starts_with('\t');
    let mut idx = 0;
    while idx < lines.len() {
        let line = lines[idx];
        if line.is_empty() {
            result.push('\n');
            idx += 1;
            continue;
        }
        result.push_str(line);
        let cur_more = is_more_indented(line);
        idx += 1;
        if idx >= lines.len() {
            break;
        }
        let mut blanks = 0;
        while idx < lines.len() && lines[idx].is_empty() {
            blanks += 1;
            idx += 1;
        }
        if idx >= lines.len() {
            break;
        }
        let next_more = is_more_indented(lines[idx]);
        if cur_more || next_more {
            for _ in 0..(blanks + 1) {
                result.push('\n');
            }
        } else if blanks == 0 {
            result.push(' ');
        } else {
            for _ in 0..blanks {
                result.push('\n');
            }
        }
    }
    result
}

pub fn parse_yaml(input: &str) -> Result<Value, String> {
    let raw_text = input.trim_start_matches('\u{feff}');
    if raw_text.trim().is_empty() {
        return Ok(Value::Object(Vec::new()));
    }

    let mut stream = YamlStream::new(raw_text);
    stream.skip_ignored();
    if stream.pos >= stream.raw.len() {
        return Ok(Value::Object(Vec::new()));
    }

    let first_trimmed = strip_yaml_comment(stream.raw[stream.pos]).trim();
    if first_trimmed.starts_with('{') || first_trimmed.starts_with('[') {
        let mut flow_lines = Vec::new();
        for raw in &stream.raw[stream.pos..] {
            let trimmed = strip_yaml_comment(raw).trim();
            if trimmed.is_empty() || trimmed == "---" || trimmed == "..." {
                continue;
            }
            flow_lines.push(trimmed);
        }
        let joined = flow_lines.join("\n");
        return parse_yaml_flow(&joined);
    }

    let Some(first) = stream.peek_line()? else {
        return Ok(Value::Object(Vec::new()));
    };
    parse_yaml_block(&mut stream, first.indent, 0)
}

fn strip_yaml_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if b == b'#'
            && !in_single
            && !in_double
            && (i == 0 || matches!(bytes[i - 1], b' ' | b'\t'))
        {
            return &line[..i];
        }
    }
    line
}

fn parse_yaml_block(
    stream: &mut YamlStream<'_>,
    indent: usize,
    depth: usize,
) -> Result<Value, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err(format!(
            "YAML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
        ));
    }
    let Some(first) = stream.peek_line()? else {
        return Ok(Value::Null);
    };
    if first.text == "-" || first.text.starts_with("- ") {
        parse_yaml_seq(stream, indent, depth)
    } else if split_yaml_kv(first.text).is_some() {
        parse_yaml_map(stream, indent, depth)
    } else if let Some(hdr) = parse_block_scalar_header(first.text) {
        stream.advance();
        stream.read_block_scalar(hdr, first.indent)
    } else {
        stream.advance();
        parse_yaml_scalar(first.text)
    }
}

fn parse_yaml_seq(
    stream: &mut YamlStream<'_>,
    indent: usize,
    depth: usize,
) -> Result<Value, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err(format!(
            "YAML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
        ));
    }
    let mut out = Vec::new();
    while let Some(line) = stream.peek_line()? {
        if line.indent < indent {
            break;
        }
        if line.indent > indent {
            return Err(format!(
                "YAML line {}: unexpected indentation in sequence",
                line.lineno
            ));
        }
        if !(line.text == "-" || line.text.starts_with("- ")) {
            break;
        }
        let (rest, item_indent) = if line.text == "-" {
            ("", line.indent + 2)
        } else {
            let after_dash = &line.text[1..];
            let trimmed_rest = after_dash.trim_start();
            let offset = line.text.len() - trimmed_rest.len();
            (trimmed_rest, line.indent + offset)
        };
        stream.advance();
        if rest.is_empty() {
            if let Some(next) = stream.peek_line()? {
                if next.indent > indent {
                    out.push(parse_yaml_block(stream, next.indent, depth + 1)?);
                    continue;
                }
            }
            out.push(Value::Null);
        } else if let Some(hdr) = parse_block_scalar_header(rest) {
            out.push(stream.read_block_scalar(hdr, line.indent)?);
        } else if let Some((k, v)) = split_yaml_kv(rest) {
            if depth + 1 >= MAX_NESTING_DEPTH {
                return Err(format!(
                    "YAML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
                ));
            }
            let mut entries = Vec::new();
            let first_val = if v.is_empty() {
                if let Some(next) = stream.peek_line()? {
                    if next.indent > item_indent {
                        parse_yaml_block(stream, next.indent, depth + 2)?
                    } else {
                        Value::Null
                    }
                } else {
                    Value::Null
                }
            } else if let Some(hdr) = parse_block_scalar_header(v) {
                stream.read_block_scalar(hdr, item_indent)?
            } else {
                parse_yaml_inline_value_depth(v, depth + 2)?
            };
            set_key(&mut entries, k, first_val);
            while let Some(next_line) = stream.peek_line()? {
                if next_line.indent < item_indent {
                    break;
                }
                if next_line.indent > item_indent {
                    return Err(format!(
                        "YAML line {}: unexpected indentation in sequence map",
                        next_line.lineno
                    ));
                }
                if next_line.text == "-" || next_line.text.starts_with("- ") {
                    break;
                }
                let (nk, nv) = split_yaml_kv(next_line.text).ok_or_else(|| {
                    format!("YAML line {}: expected key: value", next_line.lineno)
                })?;
                stream.advance();
                let nval = if nv.is_empty() {
                    if let Some(child) = stream.peek_line()? {
                        if child.indent > item_indent {
                            parse_yaml_block(stream, child.indent, depth + 2)?
                        } else {
                            Value::Null
                        }
                    } else {
                        Value::Null
                    }
                } else if let Some(hdr) = parse_block_scalar_header(nv) {
                    stream.read_block_scalar(hdr, item_indent)?
                } else {
                    parse_yaml_inline_value_depth(nv, depth + 2)?
                };
                set_key(&mut entries, nk, nval);
            }
            out.push(Value::Object(entries));
        } else {
            out.push(parse_yaml_inline_value_depth(rest, depth + 1)?);
        }
    }
    Ok(Value::Array(out))
}

fn parse_yaml_map(
    stream: &mut YamlStream<'_>,
    indent: usize,
    depth: usize,
) -> Result<Value, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err(format!(
            "YAML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
        ));
    }
    let mut entries = ObjectBuilder::new();
    while let Some(line) = stream.peek_line()? {
        if line.indent < indent {
            break;
        }
        if line.indent > indent {
            return Err(format!(
                "YAML line {}: unexpected indentation in mapping",
                line.lineno
            ));
        }
        if line.text == "-" || line.text.starts_with("- ") {
            break;
        }
        let (key, rest) = split_yaml_kv(line.text)
            .ok_or_else(|| format!("YAML line {}: expected 'key: value'", line.lineno))?;
        stream.advance();
        let val = if rest.is_empty() {
            if let Some(next) = stream.peek_line()? {
                if next.indent > indent
                    || (next.indent == indent && (next.text == "-" || next.text.starts_with("- ")))
                {
                    parse_yaml_block(stream, next.indent, depth + 1)?
                } else {
                    Value::Null
                }
            } else {
                Value::Null
            }
        } else if let Some(hdr) = parse_block_scalar_header(rest) {
            stream.read_block_scalar(hdr, line.indent)?
        } else {
            parse_yaml_inline_value_depth(rest, depth + 1)?
        };
        entries.insert(key, val);
    }
    Ok(Value::Object(entries.finish()))
}

fn split_yaml_kv(text: &str) -> Option<(String, &str)> {
    let bytes = text.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if b == b':' && !in_single && !in_double {
            let at_end = i + 1 == bytes.len();
            let followed_by_ws = matches!(bytes.get(i + 1), Some(b' ' | b'\t'));
            let raw_key = text[..i].trim();
            let quoted_key =
                (raw_key.starts_with('"') && raw_key.ends_with('"') && raw_key.len() >= 2)
                    || (raw_key.starts_with('\'') && raw_key.ends_with('\'') && raw_key.len() >= 2);
            if at_end || followed_by_ws || quoted_key {
                let key = unquote_yaml_key(raw_key)?;
                let rest = if at_end { "" } else { text[i + 1..].trim() };
                return Some((key, rest));
            }
        }
    }
    None
}

fn unquote_yaml_key(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    if raw.starts_with('"') && raw.ends_with('"') && raw.len() >= 2 {
        return parse_json(raw).ok().and_then(|v| match v {
            Value::Str(s) => Some(s),
            _ => None,
        });
    }
    if raw.starts_with('\'') && raw.ends_with('\'') && raw.len() >= 2 {
        return Some(raw[1..raw.len() - 1].replace("''", "'"));
    }
    Some(raw.to_string())
}

fn parse_yaml_inline_value_depth(text: &str, depth: usize) -> Result<Value, String> {
    let t = text.trim();
    if t.starts_with('[') || t.starts_with('{') {
        parse_yaml_flow_depth(t, depth)
    } else {
        parse_yaml_scalar(t)
    }
}

fn parse_yaml_flow(text: &str) -> Result<Value, String> {
    parse_yaml_flow_depth(text, 0)
}

fn parse_yaml_flow_depth(text: &str, depth: usize) -> Result<Value, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err(format!(
            "YAML: maximum flow nesting depth ({MAX_NESTING_DEPTH}) exceeded"
        ));
    }
    // Valid JSON flow collections work directly; also support unquoted YAML flow values.
    if depth == 0 {
        if let Ok(v) = parse_json(text) {
            return Ok(v);
        }
    }
    let t = text.trim();
    if t.starts_with('[') && t.ends_with(']') {
        let inner = t[1..t.len() - 1].trim();
        if inner.is_empty() {
            return Ok(Value::Array(Vec::new()));
        }
        let parts = split_top_level(inner, ',');
        let mut items = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            let p = part.trim();
            if p.is_empty() {
                if i + 1 == parts.len() {
                    break;
                }
                return Err("YAML: empty entry in flow sequence".to_string());
            }
            items.push(parse_yaml_inline_value_depth(p, depth + 1)?);
        }
        return Ok(Value::Array(items));
    }
    if t.starts_with('{') && t.ends_with('}') {
        let inner = t[1..t.len() - 1].trim();
        if inner.is_empty() {
            return Ok(Value::Object(Vec::new()));
        }
        let parts = split_top_level(inner, ',');
        let mut entries = ObjectBuilder::new();
        for (i, part) in parts.iter().enumerate() {
            let p = part.trim();
            if p.is_empty() {
                if i + 1 == parts.len() {
                    break;
                }
                return Err("YAML: empty entry in flow mapping".to_string());
            }
            let (k, v) = split_yaml_kv(p)
                .ok_or_else(|| format!("YAML: invalid flow mapping entry '{p}'"))?;
            let val = if v.is_empty() {
                Value::Null
            } else {
                parse_yaml_inline_value_depth(v, depth + 1)?
            };
            entries.insert(k, val);
        }
        return Ok(Value::Object(entries.finish()));
    }
    parse_yaml_scalar(t)
}

fn parse_yaml_scalar(text: &str) -> Result<Value, String> {
    let t = text.trim();
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        return parse_json(t);
    }
    if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        return Ok(Value::Str(t[1..t.len() - 1].replace("''", "'")));
    }
    match t {
        "null" | "Null" | "NULL" | "~" => Ok(Value::Null),
        "true" | "True" | "TRUE" => Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => Ok(Value::Bool(false)),
        _ => {
            if let Some(&first) = t.as_bytes().first() {
                if matches!(first, b'0'..=b'9' | b'+' | b'-' | b'.') {
                    if let Ok(i) = t.parse::<i64>() {
                        return Ok(Value::Int(i));
                    }
                    if (t.contains('.') || t.contains('e') || t.contains('E'))
                        && !t.starts_with("0x")
                        && !t.starts_with("0X")
                    {
                        if let Ok(f) = t.parse::<f64>() {
                            if f.is_finite() {
                                return Ok(Value::Float(f));
                            }
                        }
                    }
                }
            }
            Ok(Value::Str(t.to_string()))
        }
    }
}

pub fn emit_yaml(val: &Value) -> String {
    emit_yaml_with_options(val, &DataFormatOptions::default())
}

pub fn emit_yaml_with_options(val: &Value, opts: &DataFormatOptions) -> String {
    let mut out = OutBuf::in_memory();
    let step = opts.effective_indent();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        if opts.compact {
            write_json_out(&sorted, 0, step, false, &mut out);
        } else {
            write_yaml_out(&sorted, 0, step, &mut out);
        }
    } else if opts.compact {
        write_json_out(val, 0, step, false, &mut out);
    } else {
        write_yaml_out(val, 0, step, &mut out);
    }
    if !out.ends_with_byte(b'\n') {
        out.buf_mut().push('\n');
    }
    out.into_string()
}

fn write_yaml_out(val: &Value, indent: usize, step: usize, out: &mut OutBuf<'_>) {
    match val {
        Value::Null => out.buf_mut().push_str("null"),
        Value::Bool(b) => out.buf_mut().push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => push_i64(out.buf_mut(), *i),
        Value::Float(f) => {
            if f.is_finite() {
                push_f64_with_decimal(out.buf_mut(), *f);
            } else {
                out.buf_mut().push_str("null");
            }
        }
        Value::Str(s) => write_yaml_str(s, out.buf_mut()),
        Value::Array(items) => {
            if items.is_empty() {
                out.buf_mut().push_str("[]");
                return;
            }
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.buf_mut().push('\n');
                    push_spaces(out.buf_mut(), indent);
                }
                match item {
                    Value::Object(entries) if !entries.is_empty() => {
                        out.buf_mut().push_str("- ");
                        write_yaml_map_out(entries, indent + 2, step, true, out);
                    }
                    Value::Array(sub) if !sub.is_empty() => {
                        out.buf_mut().push_str("-\n");
                        push_spaces(out.buf_mut(), indent + step);
                        write_yaml_out(item, indent + step, step, out);
                    }
                    _ => {
                        out.buf_mut().push_str("- ");
                        write_yaml_out(item, indent + 2, step, out);
                    }
                }
                out.maybe_flush();
            }
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.buf_mut().push_str("{}");
                return;
            }
            write_yaml_map_out(entries, indent, step, false, out);
        }
    }
}

fn write_yaml_map_out(
    entries: &[(String, Value)],
    indent: usize,
    step: usize,
    inline_first: bool,
    out: &mut OutBuf<'_>,
) {
    for (idx, (k, v)) in entries.iter().enumerate() {
        if idx > 0 {
            out.buf_mut().push('\n');
            push_spaces(out.buf_mut(), indent);
        } else if !inline_first {
            // caller already indented
        }
        write_yaml_key(k, out.buf_mut());
        out.buf_mut().push(':');
        match v {
            Value::Array(items) if !items.is_empty() => {
                out.buf_mut().push('\n');
                push_spaces(out.buf_mut(), indent + step);
                write_yaml_out(v, indent + step, step, out);
            }
            Value::Object(sub) if !sub.is_empty() => {
                out.buf_mut().push('\n');
                push_spaces(out.buf_mut(), indent + step);
                write_yaml_out(v, indent + step, step, out);
            }
            _ => {
                out.buf_mut().push(' ');
                write_yaml_out(v, indent + step, step, out);
            }
        }
        out.maybe_flush();
    }
}

fn might_parse_as_number(s: &str) -> bool {
    matches!(
        s.as_bytes().first(),
        Some(b'0'..=b'9' | b'+' | b'-' | b'.' | b'i' | b'I' | b'n' | b'N')
    )
}

fn write_yaml_key(k: &str, out: &mut String) {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        && !matches!(
            k,
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "True" | "False" | "Null"
        )
        && (!might_parse_as_number(k) || k.parse::<f64>().is_err())
    {
        out.push_str(k);
    } else {
        write_json_str(k, out);
    }
}

fn write_yaml_str(s: &str, out: &mut String) {
    let needs_quote = s.is_empty()
        || s.starts_with(' ')
        || s.ends_with(' ')
        || s.bytes().any(|b| b < 0x20 || b == 0x7f)
        || s.contains(": ")
        || s.contains(" #")
        || s.ends_with(':')
        || matches!(
            s.as_bytes()[0],
            b'#' | b'-'
                | b'?'
                | b':'
                | b'['
                | b']'
                | b'{'
                | b'}'
                | b','
                | b'&'
                | b'*'
                | b'!'
                | b'|'
                | b'>'
                | b'\''
                | b'"'
                | b'%'
                | b'@'
                | b'`'
        )
        || matches!(
            s,
            "true"
                | "false"
                | "null"
                | "True"
                | "False"
                | "Null"
                | "TRUE"
                | "FALSE"
                | "NULL"
                | "~"
                | "yes"
                | "no"
                | "on"
                | "off"
                | "..."
        )
        || (might_parse_as_number(s) && (s.parse::<i64>().is_ok() || s.parse::<f64>().is_ok()));
    if needs_quote {
        write_json_str(s, out);
    } else {
        out.push_str(s);
    }
}

// ============================================================================
// TOML
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TomlQuoteState {
    Normal,
    Single,
    Double,
    MultiSingle,
    MultiDouble,
}

pub fn parse_toml(input: &str) -> Result<Value, String> {
    let mut root: Vec<(String, Value)> = Vec::new();
    let mut current_path: Vec<String> = Vec::new();
    let mut current_is_array = false;
    let raw_lines: Vec<&str> = input.trim_start_matches('\u{feff}').lines().collect();
    let mut idx = 0;

    while idx < raw_lines.len() {
        let lineno = idx + 1;
        let line_no_comment = strip_toml_comment(raw_lines[idx]);
        let trimmed = line_no_comment.trim();
        idx += 1;
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with("[[") && trimmed.ends_with("]]") {
            let header = &trimmed[2..trimmed.len() - 2];
            let path = parse_toml_key_path(header)?;
            ensure_array_table(&mut root, &path)?;
            current_path = path;
            current_is_array = true;
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            let header = &trimmed[1..trimmed.len() - 1];
            let path = parse_toml_key_path(header)?;
            ensure_table(&mut root, &path)?;
            current_path = path;
            current_is_array = false;
            continue;
        }
        let trimmed_start = line_no_comment.trim_start();
        let eq = find_toml_eq(trimmed_start)
            .ok_or_else(|| format!("TOML line {lineno}: expected 'key = value'"))?;
        let key_path = parse_toml_key_path(&trimmed_start[..eq])?;
        let rhs = trimmed_start[eq + 1..].trim_start();
        let mut state = TomlQuoteState::Normal;
        let mut depth = 0i32;
        advance_toml_state(&mut state, &mut depth, rhs);
        let mut val_text = rhs.to_string();

        // Join multiline strings ("""...""" / '''...''') and multiline arrays.
        while (matches!(
            state,
            TomlQuoteState::MultiDouble | TomlQuoteState::MultiSingle
        ) || depth > 0)
            && idx < raw_lines.len()
        {
            let next_raw = raw_lines[idx];
            idx += 1;
            match state {
                TomlQuoteState::MultiDouble | TomlQuoteState::MultiSingle => {
                    let (quote, allow_escapes) = if state == TomlQuoteState::MultiDouble {
                        (b'"', true)
                    } else {
                        (b'\'', false)
                    };
                    val_text.push('\n');
                    if let Some(close_end) = find_multiline_close(next_raw, quote, allow_escapes) {
                        val_text.push_str(&next_raw[..close_end]);
                        state = TomlQuoteState::Normal;
                        let rem = strip_toml_comment(&next_raw[close_end..]);
                        advance_toml_state(&mut state, &mut depth, rem);
                        val_text.push_str(rem);
                    } else {
                        val_text.push_str(next_raw);
                    }
                }
                _ => {
                    let next_part = strip_toml_comment(next_raw);
                    val_text.push('\n');
                    val_text.push_str(next_part);
                    advance_toml_state(&mut state, &mut depth, next_part);
                }
            }
        }
        let value = parse_toml_value(val_text.trim_end())
            .map_err(|e| format!("TOML line {lineno}: {e}"))?;
        let target = resolve_current_table(&mut root, &current_path, current_is_array)?;
        insert_dotted(target, &key_path, value)?;
    }

    Ok(Value::Object(root))
}

fn find_multiline_close(line: &str, quote: u8, allow_escapes: bool) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if allow_escapes && bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            let mut run = 0;
            while i + run < bytes.len() && bytes[i + run] == quote {
                run += 1;
            }
            if run >= 3 {
                return Some(i + run);
            }
            i += run;
            continue;
        }
        i += 1;
    }
    None
}

fn strip_toml_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut state = TomlQuoteState::Normal;
    let mut i = 0;
    while i < bytes.len() {
        match state {
            TomlQuoteState::Normal => {
                if bytes[i] == b'#' {
                    return &line[..i];
                } else if bytes[i..].starts_with(b"\"\"\"") {
                    state = TomlQuoteState::MultiDouble;
                    i += 3;
                } else if bytes[i..].starts_with(b"'''") {
                    state = TomlQuoteState::MultiSingle;
                    i += 3;
                } else if bytes[i] == b'"' {
                    state = TomlQuoteState::Double;
                    i += 1;
                } else if bytes[i] == b'\'' {
                    state = TomlQuoteState::Single;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            TomlQuoteState::Double => {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] == b'"' {
                    state = TomlQuoteState::Normal;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            TomlQuoteState::Single => {
                if bytes[i] == b'\'' {
                    state = TomlQuoteState::Normal;
                }
                i += 1;
            }
            TomlQuoteState::MultiDouble => {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] == b'"' {
                    let mut run = 0;
                    while i + run < bytes.len() && bytes[i + run] == b'"' {
                        run += 1;
                    }
                    if run >= 3 {
                        state = TomlQuoteState::Normal;
                    }
                    i += run;
                } else {
                    i += 1;
                }
            }
            TomlQuoteState::MultiSingle => {
                if bytes[i] == b'\'' {
                    let mut run = 0;
                    while i + run < bytes.len() && bytes[i + run] == b'\'' {
                        run += 1;
                    }
                    if run >= 3 {
                        state = TomlQuoteState::Normal;
                    }
                    i += run;
                } else {
                    i += 1;
                }
            }
        }
    }
    line
}

fn advance_toml_state(state: &mut TomlQuoteState, bracket_depth: &mut i32, s: &str) {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match *state {
            TomlQuoteState::Normal => {
                if bytes[i..].starts_with(b"\"\"\"") {
                    *state = TomlQuoteState::MultiDouble;
                    i += 3;
                } else if bytes[i..].starts_with(b"'''") {
                    *state = TomlQuoteState::MultiSingle;
                    i += 3;
                } else if bytes[i] == b'"' {
                    *state = TomlQuoteState::Double;
                    i += 1;
                } else if bytes[i] == b'\'' {
                    *state = TomlQuoteState::Single;
                    i += 1;
                } else {
                    match bytes[i] {
                        b'[' => *bracket_depth += 1,
                        b']' => *bracket_depth -= 1,
                        _ => {}
                    }
                    i += 1;
                }
            }
            TomlQuoteState::Double => {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] == b'"' {
                    *state = TomlQuoteState::Normal;
                    i += 1;
                } else {
                    i += 1;
                }
            }
            TomlQuoteState::Single => {
                if bytes[i] == b'\'' {
                    *state = TomlQuoteState::Normal;
                }
                i += 1;
            }
            TomlQuoteState::MultiDouble => {
                if bytes[i] == b'\\' {
                    i += 2;
                } else if bytes[i] == b'"' {
                    let mut run = 0;
                    while i + run < bytes.len() && bytes[i + run] == b'"' {
                        run += 1;
                    }
                    if run >= 3 {
                        *state = TomlQuoteState::Normal;
                    }
                    i += run;
                } else {
                    i += 1;
                }
            }
            TomlQuoteState::MultiSingle => {
                if bytes[i] == b'\'' {
                    let mut run = 0;
                    while i + run < bytes.len() && bytes[i + run] == b'\'' {
                        run += 1;
                    }
                    if run >= 3 {
                        *state = TomlQuoteState::Normal;
                    }
                    i += run;
                } else {
                    i += 1;
                }
            }
        }
    }
}

fn find_toml_eq(line: &str) -> Option<usize> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, b) in line.bytes().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if b == b'=' && !in_single && !in_double {
            return Some(i);
        }
    }
    None
}

fn parse_toml_key_path(raw: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    for seg in split_top_level(raw.trim(), '.') {
        let t = seg.trim();
        if t.is_empty() {
            return Err("empty key segment".to_string());
        }
        if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
            let Value::Str(s) = parse_json(t)? else {
                return Err("invalid quoted key".to_string());
            };
            parts.push(s);
        } else if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
            let inner = &t[1..t.len() - 1];
            if inner.contains('\'') {
                return Err("invalid literal quoted key".to_string());
            }
            parts.push(inner.to_string());
        } else {
            parts.push(t.to_string());
        }
    }
    if parts.is_empty() {
        return Err("empty key".to_string());
    }
    Ok(parts)
}

fn parse_toml_unicode_escape(bytes: &[u8], len: usize) -> Result<char, String> {
    let slice = bytes
        .get(..len)
        .ok_or_else(|| "truncated unicode escape in multiline string".to_string())?;
    let text =
        std::str::from_utf8(slice).map_err(|_| "invalid UTF-8 in unicode escape".to_string())?;
    let cp = u32::from_str_radix(text, 16)
        .map_err(|_| format!("invalid hex escape '{text}' in multiline string"))?;
    char::from_u32(cp).ok_or_else(|| format!("invalid unicode scalar U+{cp:04X}"))
}

fn parse_toml_multiline_basic(t: &str) -> Result<String, String> {
    let bytes = t.as_bytes();
    let mut i = 3;
    if bytes[i..].starts_with(b"\r\n") {
        i += 2;
    } else if bytes.get(i) == Some(&b'\n') {
        i += 1;
    }
    let mut out = String::new();
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let mut run = 0;
            while i + run < bytes.len() && bytes[i + run] == b'"' {
                run += 1;
            }
            if run < 3 {
                for _ in 0..run {
                    out.push('"');
                }
                i += run;
                continue;
            }
            if run <= 5 {
                for _ in 0..(run - 3) {
                    out.push('"');
                }
                i += run;
                if i == bytes.len() {
                    return Ok(out);
                }
                return Err("trailing characters after closing \"\"\"".to_string());
            }
            return Err("invalid quote sequence in multiline basic string".to_string());
        } else if bytes[i] == b'\\' {
            i += 1;
            let esc = *bytes
                .get(i)
                .ok_or_else(|| "unterminated escape in multiline basic string".to_string())?;
            match esc {
                b'"' => {
                    out.push('"');
                    i += 1;
                }
                b'\\' => {
                    out.push('\\');
                    i += 1;
                }
                b'b' => {
                    out.push('\u{0008}');
                    i += 1;
                }
                b'f' => {
                    out.push('\u{000c}');
                    i += 1;
                }
                b'n' => {
                    out.push('\n');
                    i += 1;
                }
                b'r' => {
                    out.push('\r');
                    i += 1;
                }
                b't' => {
                    out.push('\t');
                    i += 1;
                }
                b'u' => {
                    let ch = parse_toml_unicode_escape(&bytes[i + 1..], 4)?;
                    out.push(ch);
                    i += 5;
                }
                b'U' => {
                    let ch = parse_toml_unicode_escape(&bytes[i + 1..], 8)?;
                    out.push(ch);
                    i += 9;
                }
                b' ' | b'\t' | b'\r' | b'\n' => {
                    let mut j = i;
                    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
                        j += 1;
                    }
                    if j < bytes.len() && matches!(bytes[j], b'\r' | b'\n') {
                        while j < bytes.len() && matches!(bytes[j], b' ' | b'\t' | b'\r' | b'\n') {
                            j += 1;
                        }
                        i = j;
                    } else {
                        return Err(
                            "invalid line-ending backslash escape in multiline basic string"
                                .to_string(),
                        );
                    }
                }
                _ => {
                    return Err(format!(
                        "invalid escape \\{} in multiline basic string",
                        esc as char
                    ));
                }
            }
        } else if bytes[i] == b'\r' {
            if bytes.get(i + 1) == Some(&b'\n') {
                out.push('\n');
                i += 2;
            } else {
                return Err("bare CR not allowed in multiline basic string".to_string());
            }
        } else if (bytes[i] < 0x20 && !matches!(bytes[i], b'\t' | b'\n')) || bytes[i] == 0x7f {
            return Err(format!(
                "unescaped control character 0x{:02x} in multiline basic string",
                bytes[i]
            ));
        } else {
            let ch = t[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err("unterminated multiline basic string".to_string())
}

fn parse_toml_multiline_literal(t: &str) -> Result<String, String> {
    let bytes = t.as_bytes();
    let mut i = 3;
    if bytes[i..].starts_with(b"\r\n") {
        i += 2;
    } else if bytes.get(i) == Some(&b'\n') {
        i += 1;
    }
    let mut out = String::new();
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            let mut run = 0;
            while i + run < bytes.len() && bytes[i + run] == b'\'' {
                run += 1;
            }
            if run < 3 {
                for _ in 0..run {
                    out.push('\'');
                }
                i += run;
                continue;
            }
            if run <= 5 {
                for _ in 0..(run - 3) {
                    out.push('\'');
                }
                i += run;
                if i == bytes.len() {
                    return Ok(out);
                }
                return Err("trailing characters after closing '''".to_string());
            }
            return Err("invalid quote sequence in multiline literal string".to_string());
        } else if bytes[i] == b'\r' {
            if bytes.get(i + 1) == Some(&b'\n') {
                out.push('\n');
                i += 2;
            } else {
                return Err("bare CR not allowed in multiline literal string".to_string());
            }
        } else if (bytes[i] < 0x20 && !matches!(bytes[i], b'\t' | b'\n')) || bytes[i] == 0x7f {
            return Err(format!(
                "unescaped control character 0x{:02x} in multiline literal string",
                bytes[i]
            ));
        } else {
            let ch = t[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    Err("unterminated multiline literal string".to_string())
}

fn parse_toml_value(raw: &str) -> Result<Value, String> {
    parse_toml_value_depth(raw, 0)
}

fn parse_toml_value_depth(raw: &str, depth: usize) -> Result<Value, String> {
    if depth >= MAX_NESTING_DEPTH {
        return Err(format!(
            "TOML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
        ));
    }
    let t = raw.trim();
    if t.starts_with("\"\"\"") {
        return parse_toml_multiline_basic(t).map(Value::Str);
    }
    if t.starts_with("'''") {
        return parse_toml_multiline_literal(t).map(Value::Str);
    }
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        return parse_json(t);
    }
    if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        let inner = &t[1..t.len() - 1];
        if inner.contains('\'') || inner.contains('\n') || inner.contains('\r') {
            return Err(format!("invalid literal string '{t}'"));
        }
        return Ok(Value::Str(inner.to_string()));
    }
    if t == "true" {
        return Ok(Value::Bool(true));
    }
    if t == "false" {
        return Ok(Value::Bool(false));
    }
    if t.starts_with('[') && t.ends_with(']') {
        let inner = t[1..t.len() - 1].trim();
        let mut items = Vec::new();
        if !inner.is_empty() {
            for part in split_top_level_with(inner, ',', true) {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                items.push(parse_toml_value_depth(p, depth + 1)?);
            }
        }
        return Ok(Value::Array(items));
    }
    if t.starts_with('{') && t.ends_with('}') {
        let inner = t[1..t.len() - 1].trim();
        let mut entries = Vec::new();
        if !inner.is_empty() {
            for part in split_top_level_with(inner, ',', true) {
                let p = part.trim();
                if p.is_empty() {
                    continue;
                }
                let eq =
                    find_toml_eq(p).ok_or_else(|| format!("invalid inline table entry '{p}'"))?;
                let kp = parse_toml_key_path(&p[..eq])?;
                let v = parse_toml_value_depth(&p[eq + 1..], depth + 1)?;
                insert_dotted(&mut entries, &kp, v)?;
            }
        }
        return Ok(Value::Object(entries));
    }
    let clean_num = t.replace('_', "");
    if let Some(hex) = clean_num.strip_prefix("0x") {
        if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            if let Ok(i) = i64::from_str_radix(hex, 16) {
                return Ok(Value::Int(i));
            }
        }
    }
    if let Some(oct) = clean_num.strip_prefix("0o") {
        if !oct.is_empty() && oct.bytes().all(|b| matches!(b, b'0'..=b'7')) {
            if let Ok(i) = i64::from_str_radix(oct, 8) {
                return Ok(Value::Int(i));
            }
        }
    }
    if let Some(bin) = clean_num.strip_prefix("0b") {
        if !bin.is_empty() && bin.bytes().all(|b| matches!(b, b'0' | b'1')) {
            if let Ok(i) = i64::from_str_radix(bin, 2) {
                return Ok(Value::Int(i));
            }
        }
    }
    if let Ok(i) = clean_num.parse::<i64>() {
        return Ok(Value::Int(i));
    }
    if let Ok(f) = clean_num.parse::<f64>() {
        if f.is_finite() {
            return Ok(Value::Float(f));
        }
    }
    // Preserve ISO dates/times as strings so conversion to JSON/YAML stays lossless.
    if looks_like_toml_datetime(t) {
        return Ok(Value::Str(t.to_string()));
    }
    Err(format!("unsupported TOML value '{t}'"))
}

fn looks_like_toml_time(b: &[u8], allow_offset: bool) -> bool {
    if b.len() < 8
        || b[2] != b':'
        || b[5] != b':'
        || !b[0..2].iter().all(u8::is_ascii_digit)
        || !b[3..5].iter().all(u8::is_ascii_digit)
        || !b[6..8].iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    let hh = (b[0] - b'0') * 10 + (b[1] - b'0');
    let mm = (b[3] - b'0') * 10 + (b[4] - b'0');
    let ss = (b[6] - b'0') * 10 + (b[7] - b'0');
    if hh > 23 || mm > 59 || ss > 60 {
        return false;
    }
    let mut rest = &b[8..];
    if let Some(after_dot) = rest.strip_prefix(b".") {
        let frac_len = after_dot.iter().take_while(|c| c.is_ascii_digit()).count();
        if frac_len == 0 {
            return false;
        }
        rest = &after_dot[frac_len..];
    }
    if rest.is_empty() {
        return true;
    }
    if !allow_offset {
        return false;
    }
    if rest == b"Z" || rest == b"z" {
        return true;
    }
    rest.len() == 6
        && matches!(rest[0], b'+' | b'-')
        && rest[3] == b':'
        && rest[1..3].iter().all(u8::is_ascii_digit)
        && rest[4..6].iter().all(u8::is_ascii_digit)
}

fn looks_like_toml_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() >= 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
    {
        if b.len() == 10 {
            return true;
        }
        return matches!(b[10], b'T' | b't' | b' ') && looks_like_toml_time(&b[11..], true);
    }
    looks_like_toml_time(b, false)
}

fn ensure_table(root: &mut Vec<(String, Value)>, path: &[String]) -> Result<(), String> {
    let mut cur = root;
    for seg in path {
        let idx = match cur.iter().position(|(k, _)| k == seg) {
            Some(i) => i,
            None => {
                cur.push((seg.clone(), Value::Object(Vec::new())));
                cur.len() - 1
            }
        };
        cur = match &mut cur[idx].1 {
            Value::Object(map) => map,
            Value::Array(arr) => match arr.last_mut() {
                Some(Value::Object(map)) => map,
                _ => return Err(format!("TOML: '{seg}' is not a table")),
            },
            _ => return Err(format!("TOML: '{seg}' is not a table")),
        };
    }
    Ok(())
}

fn ensure_array_table(root: &mut Vec<(String, Value)>, path: &[String]) -> Result<(), String> {
    let (last, parents) = path
        .split_last()
        .ok_or_else(|| "TOML: empty header".to_string())?;
    let mut cur = root;
    for seg in parents {
        let idx = match cur.iter().position(|(k, _)| k == seg) {
            Some(i) => i,
            None => {
                cur.push((seg.clone(), Value::Object(Vec::new())));
                cur.len() - 1
            }
        };
        cur = match &mut cur[idx].1 {
            Value::Object(map) => map,
            Value::Array(arr) => match arr.last_mut() {
                Some(Value::Object(map)) => map,
                _ => return Err(format!("TOML: '{seg}' is not a table")),
            },
            _ => return Err(format!("TOML: '{seg}' is not a table")),
        };
    }
    match cur.iter_mut().find(|(k, _)| k == last) {
        Some((_, Value::Array(arr))) => {
            arr.push(Value::Object(Vec::new()));
            Ok(())
        }
        Some(_) => Err(format!("TOML: '{last}' is not an array of tables")),
        None => {
            cur.push((last.clone(), Value::Array(vec![Value::Object(Vec::new())])));
            Ok(())
        }
    }
}

fn resolve_current_table<'a>(
    root: &'a mut Vec<(String, Value)>,
    path: &[String],
    is_array: bool,
) -> Result<&'a mut Vec<(String, Value)>, String> {
    let mut cur = root;
    for (i, seg) in path.iter().enumerate() {
        let is_last = i + 1 == path.len();
        let idx = cur
            .iter()
            .position(|(k, _)| k == seg)
            .ok_or_else(|| format!("TOML: missing table '{seg}'"))?;
        cur = match &mut cur[idx].1 {
            Value::Object(map) if !(is_last && is_array) => map,
            Value::Array(arr) => match arr.last_mut() {
                Some(Value::Object(map)) => map,
                _ => return Err(format!("TOML: '{seg}' has no active table element")),
            },
            _ => return Err(format!("TOML: '{seg}' is not a table")),
        };
    }
    Ok(cur)
}

fn insert_dotted(
    table: &mut Vec<(String, Value)>,
    path: &[String],
    val: Value,
) -> Result<(), String> {
    if path.len() > MAX_NESTING_DEPTH {
        return Err(format!(
            "TOML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
        ));
    }
    let (last, parents) = path.split_last().ok_or_else(|| "empty key".to_string())?;
    let mut cur = table;
    for seg in parents {
        let idx = match cur.iter().position(|(k, _)| k == seg) {
            Some(i) => i,
            None => {
                cur.push((seg.clone(), Value::Object(Vec::new())));
                cur.len() - 1
            }
        };
        cur = match &mut cur[idx].1 {
            Value::Object(map) => map,
            _ => return Err(format!("cannot index into non-table key '{seg}'")),
        };
    }
    set_key(cur, last.clone(), val);
    Ok(())
}

pub fn emit_toml(val: &Value) -> Result<String, String> {
    emit_toml_with_options(val, &DataFormatOptions::default())
}

pub fn emit_toml_with_options(val: &Value, opts: &DataFormatOptions) -> Result<String, String> {
    let mut out = OutBuf::in_memory();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_toml_root(&sorted, opts.compact, &mut out)?;
    } else {
        write_toml_root(val, opts.compact, &mut out)?;
    }
    if !out.ends_with_byte(b'\n') {
        out.buf_mut().push('\n');
    }
    Ok(out.into_string())
}

fn write_toml_root(val: &Value, compact: bool, out: &mut OutBuf<'_>) -> Result<(), String> {
    let mut path: Vec<&str> = Vec::new();
    match val {
        Value::Object(entries) => write_toml_table(&mut path, entries, compact, out),
        Value::Array(items) => {
            if !items.is_empty() && items.iter().all(|x| matches!(x, Value::Object(_))) {
                path.push("items");
                for item in items {
                    if let Value::Object(sub) = item {
                        if !compact && !out.is_empty() && !out.ends_with_double_newline() {
                            out.buf_mut().push('\n');
                        }
                        out.buf_mut().push_str("[[");
                        write_toml_path(&path, out.buf_mut());
                        out.buf_mut().push_str("]]\n");
                        write_toml_table(&mut path, sub, compact, out)?;
                        out.maybe_flush();
                    }
                }
                path.pop();
                Ok(())
            } else {
                out.buf_mut()
                    .push_str(if compact { "items=" } else { "items = " });
                write_toml_inline_val(val, compact, out.buf_mut())?;
                out.buf_mut().push('\n');
                Ok(())
            }
        }
        _ => Err("TOML requires an object/table root (or array of tables)".to_string()),
    }
}

fn write_toml_table<'a>(
    path: &mut Vec<&'a str>,
    entries: &'a [(String, Value)],
    compact: bool,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    // Pass 1: scalar & non-table-array fields first.
    for (k, v) in entries {
        match v {
            Value::Object(_) => continue,
            Value::Array(items)
                if !items.is_empty() && items.iter().all(|x| matches!(x, Value::Object(_))) =>
            {
                continue;
            }
            Value::Null => continue,
            _ => {
                write_toml_key(k, out.buf_mut());
                out.buf_mut().push_str(if compact { "=" } else { " = " });
                write_toml_inline_val(v, compact, out.buf_mut())?;
                out.buf_mut().push('\n');
                out.maybe_flush();
            }
        }
    }
    // Pass 2: nested tables and arrays of tables.
    for (k, v) in entries {
        match v {
            Value::Object(sub) => {
                path.push(k.as_str());
                if !compact && !out.is_empty() && !out.ends_with_double_newline() {
                    out.buf_mut().push('\n');
                }
                out.buf_mut().push('[');
                write_toml_path(path, out.buf_mut());
                out.buf_mut().push_str("]\n");
                write_toml_table(path, sub, compact, out)?;
                path.pop();
                out.maybe_flush();
            }
            Value::Array(items)
                if !items.is_empty() && items.iter().all(|x| matches!(x, Value::Object(_))) =>
            {
                path.push(k.as_str());
                for item in items {
                    if let Value::Object(sub) = item {
                        if !compact && !out.is_empty() && !out.ends_with_double_newline() {
                            out.buf_mut().push('\n');
                        }
                        out.buf_mut().push_str("[[");
                        write_toml_path(path, out.buf_mut());
                        out.buf_mut().push_str("]]\n");
                        write_toml_table(path, sub, compact, out)?;
                        out.maybe_flush();
                    }
                }
                path.pop();
            }
            _ => {}
        }
    }
    Ok(())
}

fn write_toml_path(path: &[&str], out: &mut String) {
    for (i, seg) in path.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        write_toml_key(seg, out);
    }
}

fn write_toml_key(k: &str, out: &mut String) {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        out.push_str(k);
    } else {
        write_json_str(k, out);
    }
}

fn write_toml_inline_val(val: &Value, compact: bool, out: &mut String) -> Result<(), String> {
    match val {
        Value::Null => return Err("TOML does not support null values inside arrays".to_string()),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => push_i64(out, *i),
        Value::Float(f) => {
            if !f.is_finite() {
                return Err("TOML does not support non-finite float values".to_string());
            }
            push_f64_with_decimal(out, *f);
        }
        Value::Str(s) => write_json_str(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(if compact { "," } else { ", " });
                }
                write_toml_inline_val(item, compact, out)?;
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push_str(if compact { "{" } else { "{ " });
            let mut first = true;
            for (k, v) in entries {
                if matches!(v, Value::Null) {
                    continue;
                }
                if !first {
                    out.push_str(if compact { "," } else { ", " });
                }
                first = false;
                write_toml_key(k, out);
                out.push_str(if compact { "=" } else { " = " });
                write_toml_inline_val(v, compact, out)?;
            }
            out.push_str(if compact { "}" } else { " }" });
        }
    }
    Ok(())
}

// ============================================================================
// INI
// ============================================================================

fn strip_ini_section_tail(line: &str) -> Result<&str, String> {
    let bytes = line.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if b == b']' && !in_single && !in_double {
            let rest = line[i + 1..].trim();
            if !rest.is_empty() && !rest.starts_with(';') && !rest.starts_with('#') {
                return Err(format!("unexpected trailing text '{rest}' after ']'"));
            }
            return Ok(&line[1..i]);
        }
    }
    Err("unterminated '[section]' header".to_string())
}

fn strip_ini_value_comment(raw: &str) -> &str {
    let trimmed = raw.trim_start();
    if trimmed.starts_with(';')
        || trimmed.starts_with("# ")
        || trimmed.starts_with("#\t")
        || trimmed == "#"
    {
        return "";
    }
    let bytes = trimmed.as_bytes();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (i, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'"' && !in_single {
            in_double = !in_double;
        } else if b == b'\'' && !in_double {
            in_single = !in_single;
        } else if (b == b';' || b == b'#')
            && !in_single
            && !in_double
            && i > 0
            && matches!(bytes[i - 1], b' ' | b'\t')
        {
            return trimmed[..i].trim_end();
        }
    }
    trimmed.trim_end()
}

fn parse_ini_number(t: &str) -> Option<Value> {
    let bytes = t.as_bytes();
    let &first = bytes.first()?;
    if !matches!(first, b'0'..=b'9' | b'+' | b'-' | b'.') {
        return None;
    }
    let unsigned = t
        .strip_prefix('-')
        .or_else(|| t.strip_prefix('+'))
        .unwrap_or(t);
    let has_leading_zero_int =
        unsigned.len() > 1 && unsigned.starts_with('0') && unsigned.as_bytes()[1].is_ascii_digit();
    if !has_leading_zero_int {
        if let Ok(i) = t.parse::<i64>() {
            return Some(Value::Int(i));
        }
    }
    if (t.contains('.') || t.contains('e') || t.contains('E'))
        && !t.starts_with("0x")
        && !t.starts_with("0X")
        && !has_leading_zero_int
    {
        if let Ok(f) = t.parse::<f64>() {
            if f.is_finite() {
                return Some(Value::Float(f));
            }
        }
    }
    None
}

fn parse_ini_key(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("empty key before '='".to_string());
    }
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        let Value::Str(s) = parse_json(t)? else {
            return Err("invalid quoted key".to_string());
        };
        return Ok(s);
    }
    if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        return Ok(t[1..t.len() - 1].replace("''", "'"));
    }
    Ok(t.to_string())
}

fn parse_ini_scalar(raw: &str) -> Result<Value, String> {
    let t = strip_ini_value_comment(raw);
    if t.is_empty() {
        return Ok(Value::Str(String::new()));
    }
    if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        return parse_json(t);
    }
    if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        return Ok(Value::Str(t[1..t.len() - 1].replace("''", "'")));
    }
    match t {
        "true" | "True" | "TRUE" => Ok(Value::Bool(true)),
        "false" | "False" | "FALSE" => Ok(Value::Bool(false)),
        "null" | "Null" | "NULL" => Ok(Value::Null),
        _ => {
            if let Some(num) = parse_ini_number(t) {
                return Ok(num);
            }
            Ok(Value::Str(t.to_string()))
        }
    }
}

/// Parse an INI document (`[section]`, nested `[a.b]` sections, root keys, `;`/`#` comments,
/// quoted values, and typed scalars) into a `Value::Object`.
pub fn parse_ini(input: &str) -> Result<Value, String> {
    let text = input.trim_start_matches('\u{feff}');
    let mut root: Vec<(String, Value)> = Vec::new();
    let mut current_path: Vec<String> = Vec::new();

    for (idx, raw_line) in text.lines().enumerate() {
        let lineno = idx + 1;
        let trimmed = raw_line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with(';') || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') {
            let header =
                strip_ini_section_tail(trimmed).map_err(|e| format!("INI line {lineno}: {e}"))?;
            let path = parse_toml_key_path(header)
                .map_err(|e| format!("INI line {lineno}: invalid section header ({e})"))?;
            if path.len() > MAX_NESTING_DEPTH {
                return Err(format!(
                    "INI line {lineno}: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded"
                ));
            }
            ensure_table(&mut root, &path).map_err(|e| format!("INI line {lineno}: {e}"))?;
            current_path = path;
            continue;
        }
        let eq = find_toml_eq(trimmed)
            .ok_or_else(|| format!("INI line {lineno}: expected 'key = value' or '[section]'"))?;
        let key = parse_ini_key(&trimmed[..eq]).map_err(|e| format!("INI line {lineno}: {e}"))?;
        let val =
            parse_ini_scalar(&trimmed[eq + 1..]).map_err(|e| format!("INI line {lineno}: {e}"))?;
        let target = resolve_current_table(&mut root, &current_path, false)
            .map_err(|e| format!("INI line {lineno}: {e}"))?;
        set_key(target, key, val);
    }

    Ok(Value::Object(root))
}

pub fn emit_ini(val: &Value) -> Result<String, String> {
    emit_ini_with_options(val, &DataFormatOptions::default())
}

pub fn emit_ini_with_options(val: &Value, opts: &DataFormatOptions) -> Result<String, String> {
    let mut out = OutBuf::in_memory();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_ini_root(&sorted, opts.compact, &mut out)?;
    } else {
        write_ini_root(val, opts.compact, &mut out)?;
    }
    if !out.ends_with_byte(b'\n') {
        out.buf_mut().push('\n');
    }
    Ok(out.into_string())
}

fn write_ini_root(val: &Value, compact: bool, out: &mut OutBuf<'_>) -> Result<(), String> {
    let Value::Object(entries) = val else {
        return Err("INI output requires an object/table root".to_string());
    };
    let mut path: Vec<&str> = Vec::new();
    write_ini_table(&mut path, entries, compact, out)
}

fn write_ini_table<'a>(
    path: &mut Vec<&'a str>,
    entries: &'a [(String, Value)],
    compact: bool,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    // Pass 1: non-object entries in the current section.
    for (k, v) in entries {
        if matches!(v, Value::Object(_)) {
            continue;
        }
        write_ini_key(k, out.buf_mut());
        out.buf_mut().push_str(if compact { "=" } else { " = " });
        write_ini_val(v, out.buf_mut())?;
        out.buf_mut().push('\n');
        out.maybe_flush();
    }
    // Pass 2: nested `[section]` tables.
    for (k, v) in entries {
        if let Value::Object(sub) = v {
            path.push(k.as_str());
            if !compact && !out.is_empty() && !out.ends_with_double_newline() {
                out.buf_mut().push('\n');
            }
            out.buf_mut().push('[');
            write_toml_path(path, out.buf_mut());
            out.buf_mut().push_str("]\n");
            write_ini_table(path, sub, compact, out)?;
            path.pop();
            out.maybe_flush();
        }
    }
    Ok(())
}

fn write_ini_key(k: &str, out: &mut String) {
    let safe_bare = !k.is_empty()
        && !k.starts_with([' ', '\t', '[', ';', '#', '"', '\''])
        && !k.ends_with([' ', '\t'])
        && !k.bytes().any(|b| b < 0x20 || b == 0x7f || b == b'=');
    if safe_bare {
        out.push_str(k);
    } else {
        write_json_str(k, out);
    }
}

fn write_ini_val(val: &Value, out: &mut String) -> Result<(), String> {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => push_i64(out, *i),
        Value::Float(f) => {
            if !f.is_finite() {
                out.push_str("null");
            } else {
                push_f64_with_decimal(out, *f);
            }
        }
        Value::Str(s) => write_ini_str(s, out),
        Value::Array(_) => {
            let compact = emit_json_compact(val);
            write_ini_str(&compact, out);
        }
        Value::Object(_) => {
            return Err("INI does not support inline nested objects as scalar values".to_string());
        }
    }
    Ok(())
}

fn write_ini_str(s: &str, out: &mut String) {
    let needs_quote = s.is_empty()
        || s.starts_with([' ', '\t', '"', '\'', ';', '#'])
        || s.ends_with([' ', '\t'])
        || s.bytes().any(|b| b < 0x20 || b == 0x7f)
        || s.contains(" ;")
        || s.contains("\t;")
        || s.contains(" #")
        || s.contains("\t#")
        || matches!(
            s,
            "true" | "True" | "TRUE" | "false" | "False" | "FALSE" | "null" | "Null" | "NULL"
        )
        || parse_ini_number(s).is_some();
    if needs_quote {
        write_json_str(s, out);
    } else {
        out.push_str(s);
    }
}

// ============================================================================
// ENV / dotenv (.env)
// ============================================================================

fn is_valid_env_key(key: &str) -> bool {
    !key.is_empty()
        && !key.bytes().any(|b| {
            b < 0x20 || b == 0x7f || matches!(b, b' ' | b'\t' | b'=' | b'#' | b'\'' | b'"')
        })
}

fn strip_env_unquoted_comment(raw: &str) -> &str {
    let trimmed = raw.trim_start_matches([' ', '\t']);
    if trimmed == "#" || trimmed.starts_with("# ") || trimmed.starts_with("#\t") {
        return "";
    }
    let bytes = trimmed.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'#' && i > 0 && matches!(bytes[i - 1], b' ' | b'\t') {
            return trimmed[..i].trim_end_matches([' ', '\t']);
        }
    }
    trimmed.trim_end_matches([' ', '\t'])
}

/// Parse a `.env` / dotenv document (`KEY=VALUE`, `export KEY=VALUE`, single-quoted literals,
/// double-quoted strings with standard escapes and multiline support, `#` comments, and blank
/// lines) into a `Value::Object` of string values.
pub fn parse_env(input: &str) -> Result<Value, String> {
    let text = input.trim_start_matches('\u{feff}');
    let bytes = text.as_bytes();
    let mut pos = 0usize;
    let mut lineno = 1usize;
    let mut obj = ObjectBuilder::new();

    while pos < bytes.len() {
        // Skip leading horizontal whitespace on the current line.
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        // Blank line.
        if bytes[pos] == b'\r' {
            pos += 1;
            if bytes.get(pos) == Some(&b'\n') {
                pos += 1;
            }
            lineno += 1;
            continue;
        }
        if bytes[pos] == b'\n' {
            pos += 1;
            lineno += 1;
            continue;
        }
        // Full-line comment.
        if bytes[pos] == b'#' {
            while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                pos += 1;
            }
            continue;
        }

        let entry_line = lineno;
        // Optional `export ` / `export\t` prefix.
        if text[pos..].starts_with("export") && matches!(bytes.get(pos + 6), Some(b' ' | b'\t')) {
            pos += 6;
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
        }

        // Scan key up to '=' on the same line.
        let key_start = pos;
        let mut eq_pos = None;
        while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
            if bytes[pos] == b'=' {
                eq_pos = Some(pos);
                break;
            }
            pos += 1;
        }
        let Some(eq) = eq_pos else {
            return Err(format!("ENV line {entry_line}: expected 'KEY=VALUE'"));
        };

        let raw_key = text[key_start..eq].trim_matches([' ', '\t']);
        if raw_key.is_empty() {
            return Err(format!("ENV line {entry_line}: empty key before '='"));
        }
        if !is_valid_env_key(raw_key) {
            return Err(format!("ENV line {entry_line}: invalid key '{raw_key}'"));
        }
        let key = raw_key.to_string();

        // Advance past '=' and skip horizontal spaces before value.
        pos = eq + 1;
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }

        let val_str = if pos >= bytes.len() || matches!(bytes[pos], b'\r' | b'\n') {
            String::new()
        } else if bytes[pos] == b'"' {
            // Double-quoted value with escapes and multiline support.
            pos += 1;
            let mut out = String::new();
            let mut closed = false;
            while pos < bytes.len() {
                let b = bytes[pos];
                if b == b'"' {
                    pos += 1;
                    closed = true;
                    break;
                }
                if b == b'\\' {
                    pos += 1;
                    if pos >= bytes.len() {
                        break;
                    }
                    match bytes[pos] {
                        b'n' => {
                            out.push('\n');
                            pos += 1;
                        }
                        b'r' => {
                            out.push('\r');
                            pos += 1;
                        }
                        b't' => {
                            out.push('\t');
                            pos += 1;
                        }
                        b'"' => {
                            out.push('"');
                            pos += 1;
                        }
                        b'\\' => {
                            out.push('\\');
                            pos += 1;
                        }
                        b'$' => {
                            out.push('$');
                            pos += 1;
                        }
                        b'0' => {
                            out.push('\0');
                            pos += 1;
                        }
                        b'\r' => {
                            // Escaped line break -> consume CRLF or CR.
                            pos += 1;
                            if bytes.get(pos) == Some(&b'\n') {
                                pos += 1;
                            }
                            lineno += 1;
                        }
                        b'\n' => {
                            pos += 1;
                            lineno += 1;
                        }
                        _ => {
                            out.push('\\');
                            let ch = text[pos..].chars().next().unwrap();
                            out.push(ch);
                            pos += ch.len_utf8();
                        }
                    }
                    continue;
                }
                if b == b'\r' {
                    pos += 1;
                    if bytes.get(pos) == Some(&b'\n') {
                        pos += 1;
                    }
                    out.push('\n');
                    lineno += 1;
                    continue;
                }
                if b == b'\n' {
                    pos += 1;
                    out.push('\n');
                    lineno += 1;
                    continue;
                }
                let start = pos;
                while pos < bytes.len() && !matches!(bytes[pos], b'"' | b'\\' | b'\r' | b'\n') {
                    pos += 1;
                }
                out.push_str(&text[start..pos]);
            }
            if !closed {
                return Err(format!(
                    "ENV line {entry_line}: unterminated double-quoted value"
                ));
            }
            // Allow only whitespace and optional `#` comment after closing quote.
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b'#' {
                while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                    pos += 1;
                }
            } else if pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                return Err(format!(
                    "ENV line {lineno}: unexpected trailing characters after closing quote"
                ));
            }
            out
        } else if bytes[pos] == b'\'' {
            // Single-quoted literal value (no escape expansion, multiline allowed).
            pos += 1;
            let mut out = String::new();
            let mut closed = false;
            while pos < bytes.len() {
                let b = bytes[pos];
                if b == b'\'' {
                    pos += 1;
                    closed = true;
                    break;
                }
                if b == b'\r' {
                    pos += 1;
                    if bytes.get(pos) == Some(&b'\n') {
                        pos += 1;
                    }
                    out.push('\n');
                    lineno += 1;
                    continue;
                }
                if b == b'\n' {
                    pos += 1;
                    out.push('\n');
                    lineno += 1;
                    continue;
                }
                let start = pos;
                while pos < bytes.len() && !matches!(bytes[pos], b'\'' | b'\r' | b'\n') {
                    pos += 1;
                }
                out.push_str(&text[start..pos]);
            }
            if !closed {
                return Err(format!(
                    "ENV line {entry_line}: unterminated single-quoted value"
                ));
            }
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
                pos += 1;
            }
            if pos < bytes.len() && bytes[pos] == b'#' {
                while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                    pos += 1;
                }
            } else if pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                return Err(format!(
                    "ENV line {lineno}: unexpected trailing characters after closing quote"
                ));
            }
            out
        } else {
            // Unquoted value to end of line, stripping inline `#` comment preceded by whitespace.
            let val_start = pos;
            while pos < bytes.len() && !matches!(bytes[pos], b'\r' | b'\n') {
                pos += 1;
            }
            strip_env_unquoted_comment(&text[val_start..pos]).to_string()
        };

        obj.insert(key, Value::Str(val_str));

        // Consume trailing line break if present.
        if pos < bytes.len() {
            if bytes[pos] == b'\r' {
                pos += 1;
                if bytes.get(pos) == Some(&b'\n') {
                    pos += 1;
                }
                lineno += 1;
            } else if bytes[pos] == b'\n' {
                pos += 1;
                lineno += 1;
            }
        }
    }

    Ok(Value::Object(obj.finish()))
}

pub fn emit_env(val: &Value) -> Result<String, String> {
    emit_env_with_options(val, &DataFormatOptions::default())
}

pub fn emit_env_with_options(val: &Value, opts: &DataFormatOptions) -> Result<String, String> {
    let mut out = OutBuf::in_memory();
    write_env_root(val, opts.sort_keys, &mut out)?;
    if !out.is_empty() && !out.ends_with_byte(b'\n') {
        out.buf_mut().push('\n');
    }
    Ok(out.into_string())
}

fn flatten_env_entries<'a>(
    prefix: &str,
    entries: &'a [(String, Value)],
    depth: usize,
    seen: &mut HashSet<Cow<'a, str>>,
    flat: &mut Vec<(Cow<'a, str>, &'a Value)>,
) -> Result<(), String> {
    if depth > MAX_NESTING_DEPTH {
        return Err(format!(
            "ENV: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded while flattening object"
        ));
    }
    for (k, v) in entries {
        let full_key: Cow<'a, str> = if prefix.is_empty() {
            Cow::Borrowed(k.as_str())
        } else {
            let mut s = String::with_capacity(prefix.len() + 1 + k.len());
            s.push_str(prefix);
            s.push('_');
            s.push_str(k);
            Cow::Owned(s)
        };
        if let Value::Object(sub) = v {
            if sub.is_empty() {
                if !is_valid_env_key(&full_key) {
                    return Err(format!("ENV key '{full_key}' contains invalid characters"));
                }
                if !seen.insert(full_key.clone()) {
                    return Err(format!(
                        "ENV output key collision on flattened key '{full_key}'"
                    ));
                }
                flat.push((full_key, v));
            } else {
                flatten_env_entries(&full_key, sub, depth + 1, seen, flat)?;
            }
        } else {
            if !is_valid_env_key(&full_key) {
                return Err(format!("ENV key '{full_key}' contains invalid characters"));
            }
            if !seen.insert(full_key.clone()) {
                return Err(format!(
                    "ENV output key collision on flattened key '{full_key}'"
                ));
            }
            flat.push((full_key, v));
        }
    }
    Ok(())
}

fn write_env_root(val: &Value, sort_keys: bool, out: &mut OutBuf<'_>) -> Result<(), String> {
    let Value::Object(entries) = val else {
        return Err("ENV output requires an object/map root".to_string());
    };
    let mut seen: HashSet<Cow<'_, str>> = HashSet::with_capacity(entries.len());
    let mut flat: Vec<(Cow<'_, str>, &Value)> = Vec::with_capacity(entries.len());
    flatten_env_entries("", entries, 0, &mut seen, &mut flat)?;
    if sort_keys {
        flat.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
    }
    for (k, v) in flat {
        let buf = out.buf_mut();
        buf.push_str(&k);
        buf.push('=');
        write_env_val(v, buf);
        buf.push('\n');
        out.maybe_flush();
    }
    Ok(())
}

fn write_env_val(val: &Value, out: &mut String) {
    match val {
        Value::Null | Value::Object(_) => {}
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => push_i64(out, *i),
        Value::Float(f) => {
            if f.is_finite() {
                push_f64_with_decimal(out, *f);
            }
        }
        Value::Str(s) => write_env_str(s, out),
        Value::Array(_) => {
            let compact = emit_json_compact(val);
            write_env_str(&compact, out);
        }
    }
}

fn write_env_str(s: &str, out: &mut String) {
    if s.is_empty() {
        return;
    }
    let bytes = s.as_bytes();
    let mut needs_quote = matches!(bytes[0], b' ' | b'\t' | b'"' | b'\'' | b'#')
        || matches!(bytes[bytes.len() - 1], b' ' | b'\t');
    if !needs_quote {
        let mut prev_ws = false;
        for &b in bytes {
            if b < 0x20 || b == 0x7f || matches!(b, b'"' | b'\'' | b'\\') || (prev_ws && b == b'#')
            {
                needs_quote = true;
                break;
            }
            prev_ws = b == b' ' || b == b'\t';
        }
    }
    if !needs_quote {
        out.push_str(s);
        return;
    }
    out.push('"');
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            b'\0' => "\\0",
            _ => continue,
        };
        if i > start {
            out.push_str(&s[start..i]);
        }
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&s[start..]);
    }
    out.push('"');
}

// ============================================================================
// XML 1.0 (Structured Elements, Attributes, CDATA, Entities)
// ============================================================================

#[inline]
fn is_ascii_xml_name_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b':'
}

#[inline]
fn is_ascii_xml_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-' | b'.')
}

fn is_xml_name_start(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || ch == '_'
        || ch == ':'
        || (!ch.is_ascii() && !ch.is_whitespace() && !ch.is_control())
}

fn is_xml_name_char(ch: char) -> bool {
    is_xml_name_start(ch) || ch.is_ascii_digit() || ch == '-' || ch == '.'
}

fn is_valid_xml_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    if first < 0x80 {
        if !is_ascii_xml_name_start(first) {
            return false;
        }
        let mut i = 1usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b < 0x80 {
                if !is_ascii_xml_name_char(b) {
                    return false;
                }
                i += 1;
            } else {
                return name[i..].chars().all(is_xml_name_char);
            }
        }
        return true;
    }
    let mut chars = name.chars();
    let Some(first_ch) = chars.next() else {
        return false;
    };
    is_xml_name_start(first_ch) && chars.all(is_xml_name_char)
}

fn is_valid_xml_char_code(cp: u32) -> bool {
    cp == 0x09
        || cp == 0x0a
        || cp == 0x0d
        || (0x20..=0xd7ff).contains(&cp)
        || (0xe000..=0xfffd).contains(&cp)
        || (0x10000..=0x10_ffff).contains(&cp)
}

struct XmlParser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> XmlParser<'a> {
    fn new(input: &'a str) -> Self {
        let bytes = input.as_bytes();
        let pos = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
            3
        } else {
            0
        };
        Self {
            input,
            bytes,
            pos,
            depth: 0,
        }
    }

    fn line_at(&self, offset: usize) -> usize {
        let end = offset.min(self.bytes.len());
        self.bytes[..end].iter().filter(|&&b| b == b'\n').count() + 1
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    #[inline]
    fn parse_name(&mut self) -> Result<&'a str, String> {
        let start = self.pos;
        let bytes = self.bytes;
        let Some(&first) = bytes.get(start) else {
            return Err(format!(
                "XML line {}: unexpected end of input where name expected",
                self.line_at(start)
            ));
        };
        if first < 0x80 {
            if !is_ascii_xml_name_start(first) {
                return Err(format!(
                    "XML line {}: invalid XML name starting with '{}'",
                    self.line_at(start),
                    first as char
                ));
            }
            let mut p = start + 1;
            while p < bytes.len() {
                let b = bytes[p];
                if b < 0x80 {
                    if is_ascii_xml_name_char(b) {
                        p += 1;
                    } else {
                        self.pos = p;
                        return Ok(&self.input[start..p]);
                    }
                } else {
                    for ch in self.input[p..].chars() {
                        if is_xml_name_char(ch) {
                            p += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    self.pos = p;
                    return Ok(&self.input[start..p]);
                }
            }
            self.pos = p;
            return Ok(&self.input[start..p]);
        }
        let mut chars = self.rest().chars();
        let first_ch = chars.next().unwrap();
        if !is_xml_name_start(first_ch) {
            return Err(format!(
                "XML line {}: invalid XML name starting with '{first_ch}'",
                self.line_at(start)
            ));
        }
        let mut len = first_ch.len_utf8();
        for ch in chars {
            if is_xml_name_char(ch) {
                len += ch.len_utf8();
            } else {
                break;
            }
        }
        self.pos = start + len;
        Ok(&self.input[start..self.pos])
    }

    fn skip_comment(&mut self) -> Result<(), String> {
        let start_pos = self.pos;
        debug_assert!(self.bytes[self.pos..].starts_with(b"<!--"));
        self.pos += 4;
        let body_start = self.pos;
        if let Some(rel_end) = self.rest().find("-->") {
            let body = &self.input[body_start..body_start + rel_end];
            if body.contains("--") || body.ends_with('-') {
                return Err(format!(
                    "XML line {}: '--' is not allowed inside XML comments",
                    self.line_at(start_pos)
                ));
            }
            self.pos = body_start + rel_end + 3;
            Ok(())
        } else {
            Err(format!(
                "XML line {}: unterminated comment '<!--'",
                self.line_at(start_pos)
            ))
        }
    }

    fn skip_pi(&mut self) -> Result<(), String> {
        let start_pos = self.pos;
        debug_assert!(self.bytes[self.pos..].starts_with(b"<?"));
        self.pos += 2;
        let _target = self.parse_name().map_err(|_| {
            format!(
                "XML line {}: invalid processing instruction target",
                self.line_at(start_pos)
            )
        })?;
        if let Some(rel_end) = self.rest().find("?>") {
            self.pos += rel_end + 2;
            Ok(())
        } else {
            Err(format!(
                "XML line {}: unterminated processing instruction '<?'",
                self.line_at(start_pos)
            ))
        }
    }

    fn skip_doctype(&mut self) -> Result<(), String> {
        let start_pos = self.pos;
        debug_assert!(self.bytes[self.pos..].starts_with(b"<!DOCTYPE"));
        self.pos += 9;
        let mut angle_depth = 1usize;
        let mut in_subset = false;
        while self.pos < self.bytes.len() && angle_depth > 0 {
            let b = self.bytes[self.pos];
            if b == b'"' || b == b'\'' {
                let q = b;
                self.pos += 1;
                while self.pos < self.bytes.len() && self.bytes[self.pos] != q {
                    self.pos += 1;
                }
                if self.pos >= self.bytes.len() {
                    return Err(format!(
                        "XML line {}: unterminated string in DOCTYPE",
                        self.line_at(start_pos)
                    ));
                }
                self.pos += 1;
            } else if self.bytes[self.pos..].starts_with(b"<!--") {
                self.skip_comment()?;
            } else if b == b'[' && !in_subset {
                in_subset = true;
                self.pos += 1;
            } else if b == b']' && in_subset {
                in_subset = false;
                self.pos += 1;
            } else if b == b'<' {
                angle_depth += 1;
                self.pos += 1;
            } else if b == b'>' {
                angle_depth -= 1;
                self.pos += 1;
            } else {
                self.pos += 1;
            }
        }
        if angle_depth != 0 || in_subset {
            return Err(format!(
                "XML line {}: unterminated DOCTYPE",
                self.line_at(start_pos)
            ));
        }
        Ok(())
    }

    fn decode_entities(
        &self,
        raw: &str,
        base_offset: usize,
        out: &mut String,
    ) -> Result<(), String> {
        let bytes = raw.as_bytes();
        let mut i = 0usize;
        let mut chunk_start = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\r' {
                if i > chunk_start {
                    out.push_str(&raw[chunk_start..i]);
                }
                out.push('\n');
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 2;
                } else {
                    i += 1;
                }
                chunk_start = i;
                continue;
            }
            if b != b'&' {
                i += 1;
                continue;
            }
            if i > chunk_start {
                out.push_str(&raw[chunk_start..i]);
            }
            let ent_start = i + 1;
            let Some(rel_semi) = raw[ent_start..].find(';') else {
                return Err(format!(
                    "XML line {}: unterminated entity reference '&'",
                    self.line_at(base_offset + i)
                ));
            };
            let ent = &raw[ent_start..ent_start + rel_semi];
            match ent {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if ent.starts_with('#') => {
                    let num_part = &ent[1..];
                    let cp = if let Some(hex) = num_part
                        .strip_prefix('x')
                        .or_else(|| num_part.strip_prefix('X'))
                    {
                        if hex.is_empty() || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                            return Err(format!(
                                "XML line {}: invalid hex character reference '&{ent};'",
                                self.line_at(base_offset + i)
                            ));
                        }
                        u32::from_str_radix(hex, 16).map_err(|_| {
                            format!(
                                "XML line {}: out-of-range hex character reference '&{ent};'",
                                self.line_at(base_offset + i)
                            )
                        })?
                    } else {
                        if num_part.is_empty() || !num_part.bytes().all(|c| c.is_ascii_digit()) {
                            return Err(format!(
                                "XML line {}: invalid numeric character reference '&{ent};'",
                                self.line_at(base_offset + i)
                            ));
                        }
                        num_part.parse::<u32>().map_err(|_| {
                            format!(
                                "XML line {}: out-of-range numeric character reference '&{ent};'",
                                self.line_at(base_offset + i)
                            )
                        })?
                    };
                    if !is_valid_xml_char_code(cp) {
                        return Err(format!(
                            "XML line {}: invalid XML Unicode scalar value '&{ent};'",
                            self.line_at(base_offset + i)
                        ));
                    }
                    let ch = char::from_u32(cp).ok_or_else(|| {
                        format!(
                            "XML line {}: invalid Unicode scalar value '&{ent};'",
                            self.line_at(base_offset + i)
                        )
                    })?;
                    out.push(ch);
                }
                _ => {
                    return Err(format!(
                        "XML line {}: unknown entity reference '&{ent};'",
                        self.line_at(base_offset + i)
                    ));
                }
            }
            i = ent_start + rel_semi + 1;
            chunk_start = i;
        }
        if chunk_start < bytes.len() {
            out.push_str(&raw[chunk_start..]);
        }
        Ok(())
    }

    fn parse_element(&mut self) -> Result<(&'a str, Value), String> {
        let open_pos = self.pos;
        self.depth += 1;
        if self.depth > MAX_NESTING_DEPTH {
            return Err(format!(
                "XML line {}: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded",
                self.line_at(open_pos)
            ));
        }

        debug_assert_eq!(self.bytes.get(self.pos), Some(&b'<'));
        self.pos += 1;
        let tag_name = self.parse_name()?;

        // Parse attributes until '>' or '/>'.
        let mut attrs: Vec<(&'a str, Value)> = Vec::new();
        let mut seen_attrs: Option<HashSet<&'a str>> = None;
        let self_closing;
        loop {
            let ws_before = self.pos;
            self.skip_ws();
            let had_ws = self.pos > ws_before;
            if self.pos >= self.bytes.len() {
                return Err(format!(
                    "XML line {}: unclosed opening tag '<{tag_name}>'",
                    self.line_at(open_pos)
                ));
            }
            if self.bytes[self.pos] == b'>' {
                self.pos += 1;
                self_closing = false;
                break;
            }
            if self.bytes[self.pos..].starts_with(b"/>") {
                self.pos += 2;
                self_closing = true;
                break;
            }
            if !had_ws {
                return Err(format!(
                    "XML line {}: expected whitespace before attribute in '<{tag_name}>'",
                    self.line_at(self.pos)
                ));
            }
            let attr_pos = self.pos;
            let attr_name = self.parse_name()?;
            let is_dup = if let Some(ref mut set) = seen_attrs {
                !set.insert(attr_name)
            } else {
                attrs.iter().any(|(existing, _)| *existing == attr_name)
            };
            if is_dup {
                return Err(format!(
                    "XML line {}: duplicate attribute '{attr_name}' on '<{tag_name}>'",
                    self.line_at(attr_pos)
                ));
            }
            self.skip_ws();
            if self.bytes.get(self.pos) != Some(&b'=') {
                return Err(format!(
                    "XML line {}: expected '=' after attribute '{attr_name}'",
                    self.line_at(attr_pos)
                ));
            }
            self.pos += 1;
            self.skip_ws();
            let quote = match self.bytes.get(self.pos) {
                Some(&b'"') => b'"',
                Some(&b'\'') => b'\'',
                _ => {
                    return Err(format!(
                        "XML line {}: expected quoted value for attribute '{attr_name}'",
                        self.line_at(attr_pos)
                    ));
                }
            };
            self.pos += 1;
            let val_start = self.pos;
            let mut has_entity_or_cr = false;
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                if b == quote {
                    break;
                }
                if b == b'<' {
                    return Err(format!(
                        "XML line {}: '<' is not allowed in attribute '{attr_name}'",
                        self.line_at(self.pos)
                    ));
                }
                if b == b'&' || b == b'\r' {
                    has_entity_or_cr = true;
                }
                self.pos += 1;
            }
            if self.pos >= self.bytes.len() {
                return Err(format!(
                    "XML line {}: unterminated value for attribute '{attr_name}'",
                    self.line_at(attr_pos)
                ));
            }
            let raw_attr = &self.input[val_start..self.pos];
            self.pos += 1;
            let decoded = if !has_entity_or_cr {
                raw_attr.to_string()
            } else {
                let mut s = String::with_capacity(raw_attr.len());
                self.decode_entities(raw_attr, val_start, &mut s)?;
                s
            };
            attrs.push((attr_name, Value::Str(decoded)));
            if seen_attrs.is_none() && attrs.len() == 16 {
                let mut set = HashSet::with_capacity(24);
                for (existing, _) in &attrs {
                    set.insert(*existing);
                }
                seen_attrs = Some(set);
            }
        }

        if self_closing {
            self.depth -= 1;
            let val = if attrs.is_empty() {
                Value::Str(String::new())
            } else {
                let mut entries = Vec::with_capacity(attrs.len());
                for (k, v) in attrs {
                    let mut key = String::with_capacity(1 + k.len());
                    key.push('@');
                    key.push_str(k);
                    entries.push((key, v));
                }
                Value::Object(entries)
            };
            return Ok((tag_name, val));
        }

        // Parse element children, text, CDATA, comments, and PIs until matching `</tag_name>`.
        let mut children: Vec<(&'a str, Value)> = Vec::new();
        let mut child_index: Option<HashMap<&'a str, usize>> = None;
        let mut single_text: Option<&'a str> = None;
        let mut text_buf = String::new();
        let mut saw_cdata = false;

        loop {
            if self.pos >= self.bytes.len() {
                return Err(format!(
                    "XML line {}: unclosed element '<{tag_name}>'",
                    self.line_at(open_pos)
                ));
            }
            if self.bytes[self.pos] == b'<' {
                let rem = &self.bytes[self.pos..];
                if rem.starts_with(b"</") {
                    let close_pos = self.pos;
                    self.pos += 2;
                    let close_name = self.parse_name()?;
                    self.skip_ws();
                    if self.bytes.get(self.pos) != Some(&b'>') {
                        return Err(format!(
                            "XML line {}: expected '>' to close '</{close_name}'",
                            self.line_at(close_pos)
                        ));
                    }
                    self.pos += 1;
                    if close_name != tag_name {
                        return Err(format!(
                            "XML line {}: mismatched closing tag '</{close_name}>', expected '</{tag_name}>'",
                            self.line_at(close_pos)
                        ));
                    }
                    break;
                } else if rem.starts_with(b"<!--") {
                    self.skip_comment()?;
                } else if rem.starts_with(b"<![CDATA[") {
                    let cdata_pos = self.pos;
                    self.pos += 9;
                    let cdata_start = self.pos;
                    let Some(rel_end) = self.rest().find("]]>") else {
                        return Err(format!(
                            "XML line {}: unterminated CDATA section",
                            self.line_at(cdata_pos)
                        ));
                    };
                    if let Some(prev) = single_text.take() {
                        text_buf.push_str(prev);
                    }
                    let raw_cdata = &self.input[cdata_start..cdata_start + rel_end];
                    // Normalize CRLF/CR per XML 1.0 section 2.11 without decoding entities.
                    let cb = raw_cdata.as_bytes();
                    let mut ci = 0usize;
                    let mut chunk = 0usize;
                    while ci < cb.len() {
                        if cb[ci] == b'\r' {
                            if ci > chunk {
                                text_buf.push_str(&raw_cdata[chunk..ci]);
                            }
                            text_buf.push('\n');
                            if cb.get(ci + 1) == Some(&b'\n') {
                                ci += 2;
                            } else {
                                ci += 1;
                            }
                            chunk = ci;
                        } else {
                            ci += 1;
                        }
                    }
                    if chunk < cb.len() {
                        text_buf.push_str(&raw_cdata[chunk..]);
                    }
                    saw_cdata = true;
                    self.pos = cdata_start + rel_end + 3;
                } else if rem.starts_with(b"<?") {
                    self.skip_pi()?;
                } else if rem.starts_with(b"<!") {
                    return Err(format!(
                        "XML line {}: unexpected declaration inside '<{tag_name}>'",
                        self.line_at(self.pos)
                    ));
                } else {
                    let (child_name, child_val) = self.parse_element()?;
                    let found_idx = if let Some(ref map) = child_index {
                        map.get(child_name).copied()
                    } else {
                        children.iter().position(|(k, _)| *k == child_name)
                    };
                    if let Some(idx) = found_idx {
                        let slot = &mut children[idx].1;
                        match slot {
                            Value::Array(items) => items.push(child_val),
                            prev => {
                                let first = std::mem::replace(prev, Value::Null);
                                *prev = Value::Array(vec![first, child_val]);
                            }
                        }
                    } else {
                        let idx = children.len();
                        children.push((child_name, child_val));
                        if let Some(ref mut map) = child_index {
                            map.insert(child_name, idx);
                        } else if children.len() == 16 {
                            let mut map = HashMap::with_capacity(24);
                            for (i, (k, _)) in children.iter().enumerate() {
                                map.insert(*k, i);
                            }
                            child_index = Some(map);
                        }
                    }
                }
            } else {
                let text_start = self.pos;
                let mut has_entity_or_cr = false;
                let mut has_non_ws = false;
                let mut brackets = 0u8;
                while self.pos < self.bytes.len() {
                    let b = self.bytes[self.pos];
                    if b == b'<' {
                        break;
                    }
                    if b == b']' {
                        brackets = brackets.saturating_add(1);
                        has_non_ws = true;
                    } else if b == b'>' && brackets >= 2 {
                        return Err(format!(
                            "XML line {}: ']]>' is not allowed in character data",
                            self.line_at(text_start)
                        ));
                    } else {
                        brackets = 0;
                        if b == b'&' || b == b'\r' {
                            has_entity_or_cr = true;
                            if b == b'&' {
                                has_non_ws = true;
                            }
                        } else if !matches!(b, b' ' | b'\t' | b'\n') {
                            has_non_ws = true;
                        }
                    }
                    self.pos += 1;
                }
                let raw_text = &self.input[text_start..self.pos];
                if !has_entity_or_cr {
                    // Fast path: skip pure indentation whitespace between sibling elements
                    // when no non-whitespace text has been accumulated.
                    if !children.is_empty()
                        && !has_non_ws
                        && !saw_cdata
                        && text_buf.is_empty()
                        && single_text.map_or(true, |s| s.trim().is_empty())
                    {
                        continue;
                    }
                    if text_buf.is_empty() && single_text.is_none() {
                        single_text = Some(raw_text);
                    } else {
                        if let Some(prev) = single_text.take() {
                            text_buf.push_str(prev);
                        }
                        text_buf.push_str(raw_text);
                    }
                } else {
                    if let Some(prev) = single_text.take() {
                        text_buf.push_str(prev);
                    }
                    self.decode_entities(raw_text, text_start, &mut text_buf)?;
                }
            }
        }

        self.depth -= 1;

        let val = if !children.is_empty() {
            let mut entries = Vec::with_capacity(attrs.len() + children.len() + 1);
            for (k, v) in attrs {
                let mut key = String::with_capacity(1 + k.len());
                key.push('@');
                key.push_str(k);
                entries.push((key, v));
            }
            for (k, v) in children {
                entries.push((k.to_string(), v));
            }
            if saw_cdata {
                if let Some(prev) = single_text {
                    text_buf.push_str(prev);
                }
                entries.push(("#text".to_string(), Value::Str(text_buf)));
            } else if let Some(s) = single_text {
                let trimmed = s.trim();
                if !trimmed.is_empty() {
                    entries.push(("#text".to_string(), Value::Str(trimmed.to_string())));
                }
            } else {
                let trimmed = text_buf.trim();
                if !trimmed.is_empty() {
                    entries.push(("#text".to_string(), Value::Str(trimmed.to_string())));
                }
            }
            Value::Object(entries)
        } else if !attrs.is_empty() {
            let text_str = if let Some(s) = single_text {
                if !s.is_empty() || saw_cdata {
                    Some(s.to_string())
                } else {
                    None
                }
            } else if !text_buf.is_empty() || saw_cdata {
                Some(text_buf)
            } else {
                None
            };
            let mut entries = Vec::with_capacity(attrs.len() + usize::from(text_str.is_some()));
            for (k, v) in attrs {
                let mut key = String::with_capacity(1 + k.len());
                key.push('@');
                key.push_str(k);
                entries.push((key, v));
            }
            if let Some(t) = text_str {
                entries.push(("#text".to_string(), Value::Str(t)));
            }
            Value::Object(entries)
        } else if let Some(s) = single_text {
            Value::Str(s.to_string())
        } else {
            Value::Str(text_buf)
        };

        Ok((tag_name, val))
    }

    fn parse_document(&mut self) -> Result<Value, String> {
        // Prolog: whitespace, XML declaration / PIs, comments, and optional DOCTYPE.
        let mut saw_doctype = false;
        loop {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                return Err("XML: empty document (expected root element)".to_string());
            }
            let rem = &self.bytes[self.pos..];
            if rem.starts_with(b"<?") {
                self.skip_pi()?;
            } else if rem.starts_with(b"<!--") {
                self.skip_comment()?;
            } else if rem.starts_with(b"<!DOCTYPE") {
                if saw_doctype {
                    return Err(format!(
                        "XML line {}: duplicate DOCTYPE declaration",
                        self.line_at(self.pos)
                    ));
                }
                saw_doctype = true;
                self.skip_doctype()?;
            } else if rem.starts_with(b"</") {
                return Err(format!(
                    "XML line {}: unexpected closing tag before root element",
                    self.line_at(self.pos)
                ));
            } else if self.bytes[self.pos] == b'<' {
                break;
            } else {
                return Err(format!(
                    "XML line {}: unexpected character data before root element",
                    self.line_at(self.pos)
                ));
            }
        }

        let (root_name, root_val) = self.parse_element()?;

        // Epilog: only whitespace, comments, and PIs are permitted after root element.
        loop {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                break;
            }
            let rem = &self.bytes[self.pos..];
            if rem.starts_with(b"<!--") {
                self.skip_comment()?;
            } else if rem.starts_with(b"<?") {
                self.skip_pi()?;
            } else {
                return Err(format!(
                    "XML line {}: unexpected content after root element '</{root_name}>'",
                    self.line_at(self.pos)
                ));
            }
        }

        Ok(Value::Object(vec![(root_name.to_string(), root_val)]))
    }
}

/// Parse an XML 1.0 document (elements, `@attr` attributes, `#text` mixed/attributed text,
/// repeated sibling tags as arrays, CDATA, comments, PIs, entity decoding, and strict 128-level
/// nesting depth limits) into a `Value::Object` keyed by the root element name.
pub fn parse_xml(input: &str) -> Result<Value, String> {
    XmlParser::new(input).parse_document()
}

pub fn emit_xml(val: &Value) -> Result<String, String> {
    emit_xml_with_options(val, &DataFormatOptions::default())
}

pub fn emit_xml_with_options(val: &Value, opts: &DataFormatOptions) -> Result<String, String> {
    let mut out = OutBuf::in_memory();
    let step = opts.effective_indent();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_xml_root(&sorted, step, opts.compact, &mut out)?;
    } else {
        write_xml_root(val, step, opts.compact, &mut out)?;
    }
    if !out.ends_with_byte(b'\n') {
        out.buf_mut().push('\n');
    }
    Ok(out.into_string())
}

fn write_xml_escaped_text(s: &str, out: &mut String) {
    let bytes = s.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'\r' => "&#13;",
            _ => continue,
        };
        if i > start {
            out.push_str(&s[start..i]);
        }
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&s[start..]);
    }
}

fn write_xml_escaped_attr(s: &str, out: &mut String) {
    let bytes = s.as_bytes();
    let mut start = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        let esc = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\n' => "&#10;",
            b'\r' => "&#13;",
            b'\t' => "&#9;",
            _ => continue,
        };
        if i > start {
            out.push_str(&s[start..i]);
        }
        out.push_str(esc);
        start = i + 1;
    }
    if start < bytes.len() {
        out.push_str(&s[start..]);
    }
}

fn write_xml_scalar(val: &Value, is_attr: bool, out: &mut String) -> Result<(), String> {
    match val {
        Value::Null => {}
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => push_i64(out, *i),
        Value::Float(f) => {
            if f.is_finite() {
                push_f64_with_decimal(out, *f);
            }
        }
        Value::Str(s) => {
            if is_attr {
                write_xml_escaped_attr(s, out);
            } else {
                write_xml_escaped_text(s, out);
            }
        }
        Value::Array(_) | Value::Object(_) => {
            return Err("XML attribute or #text value must be a scalar".to_string());
        }
    }
    Ok(())
}

fn write_xml_root(
    val: &Value,
    step: usize,
    compact: bool,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    out.buf_mut()
        .push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    if !compact {
        out.buf_mut().push('\n');
    }
    if let Value::Object(entries) = val {
        if entries.len() == 1 {
            let (root_key, root_val) = &entries[0];
            if !root_key.starts_with('@')
                && root_key != "#text"
                && is_valid_xml_name(root_key)
                && !matches!(root_val, Value::Array(_))
            {
                return write_xml_element(root_key, root_val, 0, step, compact, out);
            }
        }
    }
    write_xml_element("root", val, 0, step, compact, out)
}

fn write_xml_element(
    tag: &str,
    val: &Value,
    depth: usize,
    step: usize,
    compact: bool,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    if depth > MAX_NESTING_DEPTH {
        return Err(format!(
            "XML: maximum nesting depth ({MAX_NESTING_DEPTH}) exceeded during serialization"
        ));
    }
    if !is_valid_xml_name(tag) {
        return Err(format!(
            "XML element name '{tag}' is not a valid XML identifier"
        ));
    }

    match val {
        Value::Null => {
            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            out.buf_mut().push('<');
            out.buf_mut().push_str(tag);
            out.buf_mut().push_str("/>");
            if !compact {
                out.buf_mut().push('\n');
            }
            out.maybe_flush();
            Ok(())
        }
        Value::Str(s) if s.is_empty() => {
            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            out.buf_mut().push('<');
            out.buf_mut().push_str(tag);
            out.buf_mut().push_str("/>");
            if !compact {
                out.buf_mut().push('\n');
            }
            out.maybe_flush();
            Ok(())
        }
        Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Str(_) => {
            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            let buf = out.buf_mut();
            buf.push('<');
            buf.push_str(tag);
            buf.push('>');
            write_xml_scalar(val, false, buf)?;
            buf.push_str("</");
            buf.push_str(tag);
            buf.push('>');
            if !compact {
                buf.push('\n');
            }
            out.maybe_flush();
            Ok(())
        }
        Value::Array(items) => {
            if items.is_empty() {
                if !compact {
                    push_spaces(out.buf_mut(), depth * step);
                }
                let buf = out.buf_mut();
                buf.push('<');
                buf.push_str(tag);
                buf.push_str("/>");
                if !compact {
                    buf.push('\n');
                }
                out.maybe_flush();
                return Ok(());
            }
            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            {
                let buf = out.buf_mut();
                buf.push('<');
                buf.push_str(tag);
                buf.push('>');
                if !compact {
                    buf.push('\n');
                }
            }
            for item in items {
                write_xml_element("item", item, depth + 1, step, compact, out)?;
            }
            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            {
                let buf = out.buf_mut();
                buf.push_str("</");
                buf.push_str(tag);
                buf.push('>');
                if !compact {
                    buf.push('\n');
                }
            }
            out.maybe_flush();
            Ok(())
        }
        Value::Object(entries) => {
            // Fast path: pure element-only objects (no `@attr` or `#text` keys) avoid temporary Vecs.
            let has_special = entries
                .iter()
                .any(|(k, _)| k.starts_with('@') || k == "#text");
            if !has_special {
                for (k, _) in entries {
                    if !is_valid_xml_name(k) {
                        return Err(format!(
                            "XML element name '{k}' is not a valid XML identifier"
                        ));
                    }
                }
                if !compact {
                    push_spaces(out.buf_mut(), depth * step);
                }
                if entries.is_empty() {
                    let buf = out.buf_mut();
                    buf.push('<');
                    buf.push_str(tag);
                    buf.push_str("/>");
                    if !compact {
                        buf.push('\n');
                    }
                    out.maybe_flush();
                    return Ok(());
                }
                {
                    let buf = out.buf_mut();
                    buf.push('<');
                    buf.push_str(tag);
                    buf.push('>');
                    if !compact {
                        buf.push('\n');
                    }
                }
                for (child_name, child_val) in entries {
                    if let Value::Array(items) = child_val {
                        for item in items {
                            write_xml_element(child_name, item, depth + 1, step, compact, out)?;
                        }
                    } else {
                        write_xml_element(child_name, child_val, depth + 1, step, compact, out)?;
                    }
                }
                if !compact {
                    push_spaces(out.buf_mut(), depth * step);
                }
                {
                    let buf = out.buf_mut();
                    buf.push_str("</");
                    buf.push_str(tag);
                    buf.push('>');
                    if !compact {
                        buf.push('\n');
                    }
                }
                out.maybe_flush();
                return Ok(());
            }

            let mut attrs: Vec<(&str, &Value)> = Vec::new();
            let mut text_val: Option<&Value> = None;
            let mut children: Vec<(&str, &Value)> = Vec::new();
            for (k, v) in entries {
                if let Some(attr_name) = k.strip_prefix('@') {
                    if !is_valid_xml_name(attr_name) {
                        return Err(format!(
                            "XML attribute name '{attr_name}' is not a valid XML identifier"
                        ));
                    }
                    attrs.push((attr_name, v));
                } else if k == "#text" {
                    text_val = Some(v);
                } else {
                    if !is_valid_xml_name(k) {
                        return Err(format!(
                            "XML element name '{k}' is not a valid XML identifier"
                        ));
                    }
                    children.push((k.as_str(), v));
                }
            }

            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            {
                let buf = out.buf_mut();
                buf.push('<');
                buf.push_str(tag);
                for (attr_name, attr_v) in &attrs {
                    buf.push(' ');
                    buf.push_str(attr_name);
                    buf.push_str("=\"");
                    write_xml_scalar(attr_v, true, buf).map_err(|_| {
                        format!("XML attribute '@{attr_name}' must be a scalar value")
                    })?;
                    buf.push('"');
                }
            }

            if children.is_empty() {
                match text_val {
                    None | Some(Value::Null) => {
                        out.buf_mut().push_str("/>");
                        if !compact {
                            out.buf_mut().push('\n');
                        }
                    }
                    Some(Value::Str(s)) if s.is_empty() => {
                        out.buf_mut().push_str("/>");
                        if !compact {
                            out.buf_mut().push('\n');
                        }
                    }
                    Some(tv) => {
                        let buf = out.buf_mut();
                        buf.push('>');
                        write_xml_scalar(tv, false, buf)?;
                        buf.push_str("</");
                        buf.push_str(tag);
                        buf.push('>');
                        if !compact {
                            buf.push('\n');
                        }
                    }
                }
                out.maybe_flush();
                return Ok(());
            }

            {
                let buf = out.buf_mut();
                buf.push('>');
                if !compact {
                    buf.push('\n');
                }
            }

            if let Some(tv) = text_val {
                if !matches!(tv, Value::Null) && !matches!(tv, Value::Str(s) if s.is_empty()) {
                    if !compact {
                        push_spaces(out.buf_mut(), (depth + 1) * step);
                    }
                    write_xml_scalar(tv, false, out.buf_mut())?;
                    if !compact {
                        out.buf_mut().push('\n');
                    }
                }
            }

            for (child_name, child_val) in children {
                if let Value::Array(items) = child_val {
                    for item in items {
                        write_xml_element(child_name, item, depth + 1, step, compact, out)?;
                    }
                } else {
                    write_xml_element(child_name, child_val, depth + 1, step, compact, out)?;
                }
            }

            if !compact {
                push_spaces(out.buf_mut(), depth * step);
            }
            {
                let buf = out.buf_mut();
                buf.push_str("</");
                buf.push_str(tag);
                buf.push('>');
                if !compact {
                    buf.push('\n');
                }
            }
            out.maybe_flush();
            Ok(())
        }
    }
}

// ============================================================================
// CSV / TSV (RFC 4180)
// ============================================================================

/// Visit every parsed RFC 4180 CSV/TSV row in order without retaining all rows in memory.
pub(crate) fn for_each_delimited_row<F>(
    input: &str,
    delim: char,
    mut on_row: F,
) -> Result<(), String>
where
    F: FnMut(Vec<String>),
{
    let text = input.trim_start_matches('\u{feff}');
    let mut row: Vec<String> = Vec::new();

    if delim.is_ascii() {
        let delim_b = delim as u8;
        let bytes = text.as_bytes();
        let mut pos = 0usize;
        let mut row_had_quotes = false;
        let mut in_quotes = false;
        let mut field = String::new();
        let mut field_started = false;
        let mut chunk_start = 0usize;

        while pos < bytes.len() {
            let b = bytes[pos];
            if in_quotes {
                if b == b'"' {
                    if pos > chunk_start {
                        field.push_str(&text[chunk_start..pos]);
                    }
                    if bytes.get(pos + 1) == Some(&b'"') {
                        field.push('"');
                        pos += 2;
                        chunk_start = pos;
                    } else {
                        in_quotes = false;
                        pos += 1;
                        chunk_start = pos;
                    }
                } else {
                    pos += 1;
                }
            } else if b == b'"' && !field_started && pos == chunk_start {
                in_quotes = true;
                row_had_quotes = true;
                field_started = true;
                pos += 1;
                chunk_start = pos;
            } else if b == delim_b {
                let cell = if field.is_empty() {
                    text[chunk_start..pos].to_string()
                } else {
                    if pos > chunk_start {
                        field.push_str(&text[chunk_start..pos]);
                    }
                    std::mem::take(&mut field)
                };
                row.push(cell);
                field_started = false;
                pos += 1;
                chunk_start = pos;
            } else if b == b'\r' || b == b'\n' {
                let cell = if field.is_empty() {
                    text[chunk_start..pos].to_string()
                } else {
                    if pos > chunk_start {
                        field.push_str(&text[chunk_start..pos]);
                    }
                    std::mem::take(&mut field)
                };
                row.push(cell);
                if b == b'\r' && bytes.get(pos + 1) == Some(&b'\n') {
                    pos += 2;
                } else {
                    pos += 1;
                }
                if row_had_quotes || !(row.len() == 1 && row[0].is_empty()) {
                    let next_cap = row.len();
                    on_row(std::mem::replace(&mut row, Vec::with_capacity(next_cap)));
                } else {
                    row.clear();
                }
                row_had_quotes = false;
                field_started = false;
                chunk_start = pos;
            } else {
                field_started = true;
                pos += 1;
            }
        }
        if in_quotes {
            return Err("CSV/TSV: unterminated quoted field".to_string());
        }
        if row_had_quotes || !field.is_empty() || chunk_start < pos || !row.is_empty() {
            let cell = if field.is_empty() {
                text[chunk_start..pos].to_string()
            } else {
                if pos > chunk_start {
                    field.push_str(&text[chunk_start..pos]);
                }
                field
            };
            row.push(cell);
            on_row(row);
        }
    } else {
        let mut field = String::new();
        let mut in_quotes = false;
        let mut row_had_quotes = false;
        let mut chars = text.chars().peekable();

        while let Some(ch) = chars.next() {
            if in_quotes {
                if ch == '"' {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        field.push('"');
                    } else {
                        in_quotes = false;
                    }
                } else {
                    field.push(ch);
                }
            } else if ch == '"' && field.is_empty() {
                in_quotes = true;
                row_had_quotes = true;
            } else if ch == delim {
                row.push(std::mem::take(&mut field));
            } else if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                if row_had_quotes || !(row.len() == 1 && row[0].is_empty()) {
                    on_row(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                row_had_quotes = false;
            } else if ch == '\n' {
                row.push(std::mem::take(&mut field));
                if row_had_quotes || !(row.len() == 1 && row[0].is_empty()) {
                    on_row(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                row_had_quotes = false;
            } else {
                field.push(ch);
            }
        }
        if in_quotes {
            return Err("CSV/TSV: unterminated quoted field".to_string());
        }
        if row_had_quotes || !field.is_empty() || !row.is_empty() {
            row.push(field);
            on_row(row);
        }
    }
    Ok(())
}

pub fn parse_delimited(input: &str, delim: char) -> Result<Value, String> {
    let mut headers: Option<Vec<String>> = None;
    let mut out: Vec<Value> = Vec::new();
    for_each_delimited_row(input, delim, |r| {
        if let Some(ref hdrs) = headers {
            let mut cell_iter = r.into_iter();
            let mut obj = Vec::with_capacity(hdrs.len());
            for h in hdrs {
                let cell = cell_iter.next().unwrap_or_default();
                obj.push((h.clone(), Value::Str(cell)));
            }
            out.push(Value::Object(obj));
        } else {
            headers = Some(r);
        }
    })?;
    Ok(Value::Array(out))
}

fn encode_delimited_headers(row: Vec<String>, sort_keys: bool) -> Vec<(usize, String)> {
    let mut cols: Vec<(String, usize, String)> = row
        .into_iter()
        .enumerate()
        .map(|(col_idx, raw)| {
            let mut encoded = String::with_capacity(raw.len() + 2);
            write_json_str(&raw, &mut encoded);
            (raw, col_idx, encoded)
        })
        .collect();
    if sort_keys {
        cols.sort_by(|a, b| a.0.cmp(&b.0));
    }
    cols.into_iter()
        .map(|(_, col_idx, encoded)| (col_idx, encoded))
        .collect()
}

/// Stream CSV/TSV directly to JSON without constructing an intermediate `Value` AST,
/// producing byte-for-byte identical output to `emit_json_with_options(&parse_delimited(input, delim)?, opts)`.
fn stream_delimited_to_json(
    input: &str,
    delim: char,
    opts: &DataFormatOptions,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    let pretty = !opts.compact;
    let step = opts.effective_indent();
    let mut encoded_headers: Option<Vec<(usize, String)>> = None;
    let mut row_count = 0usize;

    for_each_delimited_row(input, delim, |r| {
        if let Some(ref hdrs) = encoded_headers {
            let buf = out.buf_mut();
            if row_count == 0 {
                buf.push('[');
            } else {
                buf.push(',');
            }
            if pretty {
                buf.push('\n');
                push_spaces(buf, step);
            }
            if hdrs.is_empty() {
                buf.push_str("{}");
            } else {
                buf.push('{');
                for (i, &(col_idx, ref h_json)) in hdrs.iter().enumerate() {
                    if i > 0 {
                        buf.push(',');
                    }
                    if pretty {
                        buf.push('\n');
                        push_spaces(buf, step * 2);
                    }
                    buf.push_str(h_json);
                    buf.push_str(if pretty { ": " } else { ":" });
                    let cell = r.get(col_idx).map(String::as_str).unwrap_or("");
                    write_json_str(cell, buf);
                }
                if pretty {
                    buf.push('\n');
                    push_spaces(buf, step);
                }
                buf.push('}');
            }
            row_count += 1;
            out.maybe_flush();
        } else {
            encoded_headers = Some(encode_delimited_headers(r, opts.sort_keys));
        }
    })?;

    if row_count == 0 {
        out.buf_mut().push_str("[]\n");
    } else {
        if pretty {
            out.buf_mut().push('\n');
        }
        out.buf_mut().push_str("]\n");
    }
    Ok(())
}

/// Stream CSV/TSV directly to JSONL (one compact JSON object per line) without an intermediate AST.
fn stream_delimited_to_jsonl(
    input: &str,
    delim: char,
    opts: &DataFormatOptions,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    let mut encoded_headers: Option<Vec<(usize, String)>> = None;

    for_each_delimited_row(input, delim, |r| {
        if let Some(ref hdrs) = encoded_headers {
            let buf = out.buf_mut();
            buf.push('{');
            for (i, &(col_idx, ref h_json)) in hdrs.iter().enumerate() {
                if i > 0 {
                    buf.push(',');
                }
                buf.push_str(h_json);
                buf.push(':');
                let cell = r.get(col_idx).map(String::as_str).unwrap_or("");
                write_json_str(cell, buf);
            }
            buf.push_str("}\n");
            out.maybe_flush();
        } else {
            encoded_headers = Some(encode_delimited_headers(r, opts.sort_keys));
        }
    })?;
    Ok(())
}

pub fn emit_delimited(val: &Value, delim: char) -> Result<String, String> {
    emit_delimited_with_options(val, delim, &DataFormatOptions::default())
}

pub fn emit_delimited_with_options(
    val: &Value,
    delim: char,
    opts: &DataFormatOptions,
) -> Result<String, String> {
    let mut out = OutBuf::in_memory();
    if opts.sort_keys {
        let mut sorted = val.clone();
        sort_value_keys(&mut sorted);
        write_delimited_out(&sorted, delim, true, &mut out)?;
    } else {
        write_delimited_out(val, delim, false, &mut out)?;
    }
    Ok(out.into_string())
}

fn write_delimited_out(
    val: &Value,
    delim: char,
    sort_keys: bool,
    out: &mut OutBuf<'_>,
) -> Result<(), String> {
    let rows: Vec<&[(String, Value)]> = match val {
        Value::Array(items) => {
            if items.is_empty() {
                return Ok(());
            }
            let mut objs = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Object(map) => objs.push(map.as_slice()),
                    _ => {
                        return Err(
                            "CSV/TSV output requires an array of objects or a single object"
                                .to_string(),
                        );
                    }
                }
            }
            objs
        }
        Value::Object(map) => {
            // If an object wraps a single array of objects (like TOML `[[items]]`), unwrap it.
            if map.len() == 1 {
                if let Value::Array(items) = &map[0].1 {
                    if !items.is_empty() && items.iter().all(|x| matches!(x, Value::Object(_))) {
                        return write_delimited_out(&map[0].1, delim, sort_keys, out);
                    }
                }
            }
            vec![map.as_slice()]
        }
        _ => return Err("CSV/TSV output requires an object or array of objects".to_string()),
    };

    let mut headers: Vec<&str> = Vec::new();
    let mut seen_headers: HashSet<&str> = HashSet::new();
    for obj in &rows {
        for (k, _) in *obj {
            if seen_headers.insert(k.as_str()) {
                headers.push(k.as_str());
            }
        }
    }
    if sort_keys {
        headers.sort_unstable();
    }

    let single_col = headers.len() == 1;

    for (i, &h) in headers.iter().enumerate() {
        if i > 0 {
            out.buf_mut().push(delim);
        }
        write_delim_cell(h, delim, single_col, out.buf_mut());
    }
    out.buf_mut().push('\n');

    for obj in &rows {
        let buf = out.buf_mut();
        for (col_idx, &h) in headers.iter().enumerate() {
            if col_idx > 0 {
                buf.push(delim);
            }
            // Fast path: rows in tabular datasets almost always match header column order.
            let val_opt = match obj.get(col_idx) {
                Some((k, v)) if k == h => Some(v),
                _ => obj.iter().find(|(k, _)| k == h).map(|(_, v)| v),
            };
            match val_opt {
                None | Some(Value::Null) => {
                    if single_col {
                        buf.push_str("\"\"");
                    }
                }
                Some(Value::Str(s)) => write_delim_cell(s, delim, single_col, buf),
                Some(Value::Bool(b)) => buf.push_str(if *b { "true" } else { "false" }),
                Some(Value::Int(i)) => push_i64(buf, *i),
                Some(Value::Float(f)) => {
                    let _ = write!(buf, "{f}");
                }
                Some(other) => {
                    let compact = emit_json_compact(other);
                    write_delim_cell(&compact, delim, single_col, buf);
                }
            }
        }
        buf.push('\n');
        out.maybe_flush();
    }
    Ok(())
}

fn write_delim_cell(cell: &str, delim: char, single_col: bool, out: &mut String) {
    let needs_quote = if single_col && cell.is_empty() {
        true
    } else if delim.is_ascii() {
        let db = delim as u8;
        cell.bytes()
            .any(|b| b == db || b == b'"' || b == b'\n' || b == b'\r')
    } else {
        cell.contains(delim) || cell.contains('"') || cell.contains('\n') || cell.contains('\r')
    };

    if needs_quote {
        out.push('"');
        let bytes = cell.as_bytes();
        let mut last = 0usize;
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'"' {
                if i > last {
                    out.push_str(&cell[last..i]);
                }
                out.push_str("\"\"");
                last = i + 1;
            }
        }
        if last < cell.len() {
            out.push_str(&cell[last..]);
        }
        out.push('"');
    } else {
        out.push_str(cell);
    }
}

// ============================================================================
// Helpers
// ============================================================================

const FLUSH_THRESHOLD: usize = 64 * 1024;

struct OutBuf<'a> {
    buf: String,
    writer: Option<&'a mut dyn io::Write>,
    written_any: bool,
    last_two: [u8; 2],
    io_err: Option<String>,
}

impl<'a> OutBuf<'a> {
    fn in_memory() -> Self {
        Self {
            buf: String::new(),
            writer: None,
            written_any: false,
            last_two: [0, 0],
            io_err: None,
        }
    }

    fn streaming(writer: &'a mut dyn io::Write) -> Self {
        Self {
            buf: String::with_capacity(FLUSH_THRESHOLD + 1024),
            writer: Some(writer),
            written_any: false,
            last_two: [0, 0],
            io_err: None,
        }
    }

    #[inline]
    fn buf_mut(&mut self) -> &mut String {
        &mut self.buf
    }

    #[inline]
    fn is_empty(&self) -> bool {
        !self.written_any && self.buf.is_empty()
    }

    #[inline]
    fn ends_with_byte(&self, b: u8) -> bool {
        if let Some(&last) = self.buf.as_bytes().last() {
            last == b
        } else {
            self.written_any && self.last_two[1] == b
        }
    }

    #[inline]
    fn ends_with_double_newline(&self) -> bool {
        let bs = self.buf.as_bytes();
        match bs.len() {
            0 => self.written_any && self.last_two == *b"\n\n",
            1 => self.written_any && self.last_two[1] == b'\n' && bs[0] == b'\n',
            n => bs[n - 2] == b'\n' && bs[n - 1] == b'\n',
        }
    }

    #[inline]
    fn maybe_flush(&mut self) {
        if self.writer.is_some() && self.buf.len() >= FLUSH_THRESHOLD {
            self.flush_now();
        }
    }

    fn flush_now(&mut self) {
        if self.io_err.is_some() || self.buf.is_empty() {
            return;
        }
        if let Some(ref mut w) = self.writer {
            let bs = self.buf.as_bytes();
            let n = bs.len();
            if n >= 2 {
                self.last_two = [bs[n - 2], bs[n - 1]];
            } else if n == 1 {
                self.last_two = [self.last_two[1], bs[0]];
            }
            self.written_any = true;
            if let Err(e) = w.write_all(bs) {
                self.io_err = Some(format!("Failed to write converted data: {e}"));
            }
            self.buf.clear();
        }
    }

    fn finish_writer(mut self) -> Result<(), String> {
        self.flush_now();
        if let Some(err) = self.io_err {
            return Err(err);
        }
        if let Some(w) = self.writer {
            w.flush()
                .map_err(|e| format!("Failed to flush converted data: {e}"))?;
        }
        Ok(())
    }

    fn into_string(self) -> String {
        self.buf
    }
}

struct ObjectBuilder {
    entries: Vec<(String, Value)>,
    index: Option<HashMap<String, usize>>,
}

impl ObjectBuilder {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: None,
        }
    }

    fn insert(&mut self, key: String, val: Value) {
        if let Some(ref mut map) = self.index {
            if let Some(&idx) = map.get(&key) {
                self.entries[idx].1 = val;
            } else {
                let idx = self.entries.len();
                map.insert(key.clone(), idx);
                self.entries.push((key, val));
            }
            return;
        }
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| k == &key) {
            *existing = val;
            return;
        }
        self.entries.push((key, val));
        if self.entries.len() == 16 {
            let mut map = HashMap::with_capacity(32);
            for (idx, (k, _)) in self.entries.iter().enumerate() {
                map.insert(k.clone(), idx);
            }
            self.index = Some(map);
        }
    }

    fn finish(self) -> Vec<(String, Value)> {
        self.entries
    }
}

fn push_i64(out: &mut String, n: i64) {
    if n < 0 {
        out.push('-');
    }
    let mut v = n.unsigned_abs();
    let mut buf = [0u8; 20];
    let mut i = buf.len();
    loop {
        i -= 1;
        buf[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    out.push_str(std::str::from_utf8(&buf[i..]).unwrap());
}

fn push_f64_with_decimal(out: &mut String, f: f64) {
    let start = out.len();
    let _ = write!(out, "{f}");
    let written = &out.as_bytes()[start..];
    if !written.iter().any(|&b| b == b'.' || b == b'e' || b == b'E') {
        out.push_str(".0");
    }
}

fn set_key(entries: &mut Vec<(String, Value)>, key: String, val: Value) {
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == &key) {
        *existing = val;
    } else {
        entries.push((key, val));
    }
}

fn push_spaces(out: &mut String, mut count: usize) {
    const SPACES: &str = "                                                                ";
    while count > 0 {
        let take = count.min(SPACES.len());
        out.push_str(&SPACES[..take]);
        count -= take;
    }
}

fn split_top_level(text: &str, sep: char) -> Vec<&str> {
    split_top_level_with(text, sep, false)
}

fn split_top_level_with(text: &str, sep: char, allow_triple_quotes: bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = text.as_bytes();
    let mut start = 0;
    let mut depth = 0i32;
    let mut state = TomlQuoteState::Normal;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        match state {
            TomlQuoteState::Normal => {
                if allow_triple_quotes && bytes[i..].starts_with(b"\"\"\"") {
                    state = TomlQuoteState::MultiDouble;
                    i += 3;
                } else if allow_triple_quotes && bytes[i..].starts_with(b"'''") {
                    state = TomlQuoteState::MultiSingle;
                    i += 3;
                } else if b == b'"' {
                    state = TomlQuoteState::Double;
                    i += 1;
                } else if b == b'\'' {
                    state = TomlQuoteState::Single;
                    i += 1;
                } else if b == b'[' || b == b'{' {
                    depth += 1;
                    i += 1;
                } else if b == b']' || b == b'}' {
                    depth -= 1;
                    i += 1;
                } else if depth == 0 && text[i..].starts_with(sep) {
                    parts.push(&text[start..i]);
                    i += sep.len_utf8();
                    start = i;
                } else {
                    i += text[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            TomlQuoteState::Double => {
                if b == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i += text[i..].chars().next().map_or(1, char::len_utf8);
                    }
                } else if b == b'"' {
                    state = TomlQuoteState::Normal;
                    i += 1;
                } else {
                    i += text[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            TomlQuoteState::Single => {
                if b == b'\'' {
                    state = TomlQuoteState::Normal;
                }
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
            TomlQuoteState::MultiDouble => {
                if b == b'\\' {
                    i += 1;
                    if i < bytes.len() {
                        i += text[i..].chars().next().map_or(1, char::len_utf8);
                    }
                } else if b == b'"' {
                    let mut run = 0;
                    while i + run < bytes.len() && bytes[i + run] == b'"' {
                        run += 1;
                    }
                    if run >= 3 {
                        state = TomlQuoteState::Normal;
                    }
                    i += run;
                } else {
                    i += text[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
            TomlQuoteState::MultiSingle => {
                if b == b'\'' {
                    let mut run = 0;
                    while i + run < bytes.len() && bytes[i + run] == b'\'' {
                        run += 1;
                    }
                    if run >= 3 {
                        state = TomlQuoteState::Normal;
                    }
                    i += run;
                } else {
                    i += text[i..].chars().next().map_or(1, char::len_utf8);
                }
            }
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(entries: Vec<(&str, Value)>) -> Value {
        Value::Object(
            entries
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        )
    }

    #[test]
    fn json_yaml_toml_roundtrip() {
        let src = r#"{"name":"convto","version":1,"enabled":true,"tags":["linux","dolphin"],"server":{"host":"127.0.0.1","port":8080}}"#;
        let yaml = convert_data(src, Format::Json, Format::Yaml).unwrap();
        let toml = convert_data(&yaml, Format::Yaml, Format::Toml).unwrap();
        let back = convert_data(&toml, Format::Toml, Format::Json).unwrap();
        assert_eq!(parse_json(src).unwrap(), parse_json(&back).unwrap());
    }

    #[test]
    fn csv_tsv_json_roundtrip() {
        let csv = "name,note,zip\n\"Alice\",\"hello, \"\"world\"\"\",01234\nBob,plain,90210\n";
        let json = convert_data(csv, Format::Csv, Format::Json).unwrap();
        let tsv = convert_data(&json, Format::Json, Format::Tsv).unwrap();
        let back = convert_data(&tsv, Format::Tsv, Format::Csv).unwrap();
        assert_eq!(
            parse_delimited(csv, ',').unwrap(),
            parse_delimited(&back, ',').unwrap()
        );
    }

    #[test]
    fn strips_utf8_bom_across_all_parsers() {
        assert_eq!(
            parse_json("\u{feff}{\"ok\": true}").unwrap(),
            obj(vec![("ok", Value::Bool(true))])
        );
        assert_eq!(
            parse_yaml("\u{feff}ok: true\n").unwrap(),
            obj(vec![("ok", Value::Bool(true))])
        );
        assert_eq!(
            parse_yaml("\u{feff}---\n[1, 2]\n").unwrap(),
            Value::Array(vec![Value::Int(1), Value::Int(2)])
        );
        assert_eq!(
            parse_toml("\u{feff}ok = true\n").unwrap(),
            obj(vec![("ok", Value::Bool(true))])
        );
        assert_eq!(
            parse_delimited("\u{feff}a,b\n1,2\n", ',').unwrap(),
            Value::Array(vec![obj(vec![
                ("a", Value::Str("1".to_string())),
                ("b", Value::Str("2".to_string())),
            ])])
        );
        assert_eq!(
            parse_delimited("\u{feff}a\tb\n1\t2\n", '\t').unwrap(),
            Value::Array(vec![obj(vec![
                ("a", Value::Str("1".to_string())),
                ("b", Value::Str("2".to_string())),
            ])])
        );
    }

    #[test]
    fn json_parses_escapes_surrogate_pairs_and_control_roundtrip() {
        assert_eq!(
            parse_json(r#""\b\f\n\r\t\/\\\"\u00e9""#).unwrap(),
            Value::Str("\u{0008}\u{000c}\n\r\t/\\\"é".to_string())
        );
        assert_eq!(
            parse_json(r#""\uD83D\uDE00\uD83C\uDF0D""#).unwrap(),
            Value::Str("😀🌍".to_string())
        );

        let ctrl = Value::Str("a\x00b\x1fc\x7fd".to_string());
        let encoded = emit_json(&ctrl);
        assert!(encoded.contains("\\u0000"));
        assert!(encoded.contains("\\u001f"));
        assert!(encoded.contains("\\u007f"));
        assert_eq!(parse_json(&encoded).unwrap(), ctrl);

        assert_eq!(emit_json(&Value::Float(f64::NAN)), "null\n");
        assert_eq!(emit_json(&Value::Float(f64::INFINITY)), "null\n");
    }

    #[test]
    fn json_rejects_malformed_inputs() {
        for bad in [
            "",
            "   ",
            r#""\uD83D""#,
            r#""\uD83Dabc""#,
            r#""\uD83D\u0041""#,
            r#""\uDC00""#,
            r#""\u12""#,
            r#""\q""#,
            "\"raw\nnewline\"",
            "\"unterminated",
            "01",
            "1.",
            "1e",
            "1e+",
            "-",
            "[1,]",
            r#"{"a": 1,}"#,
            r#"{"a" 1}"#,
            "1 2",
            "tru",
            "[1, 2",
            r#"{"a": 1"#,
        ] {
            assert!(parse_json(bad).is_err(), "expected JSON error for: {bad:?}");
        }
    }

    #[test]
    fn json_enforces_nesting_depth_limit() {
        let ok_arrays = format!(
            "{}0{}",
            "[".repeat(MAX_NESTING_DEPTH),
            "]".repeat(MAX_NESTING_DEPTH)
        );
        assert!(parse_json(&ok_arrays).is_ok());

        let too_deep_arrays = format!(
            "{}0{}",
            "[".repeat(MAX_NESTING_DEPTH + 1),
            "]".repeat(MAX_NESTING_DEPTH + 1)
        );
        let err = parse_json(&too_deep_arrays).unwrap_err();
        assert!(err.contains("depth"), "unexpected error: {err}");

        let ok_objs = format!(
            "{}1{}",
            r#"{"a":"#.repeat(MAX_NESTING_DEPTH),
            "}".repeat(MAX_NESTING_DEPTH)
        );
        assert!(parse_json(&ok_objs).is_ok());

        let too_deep_objs = format!(
            "{}1{}",
            r#"{"a":"#.repeat(MAX_NESTING_DEPTH + 1),
            "}".repeat(MAX_NESTING_DEPTH + 1)
        );
        let err = parse_json(&too_deep_objs).unwrap_err();
        assert!(err.contains("depth"), "unexpected error: {err}");

        // Sibling containers decrement depth cleanly on exit.
        let many_siblings = format!("[{}]", vec!["[]"; 500].join(","));
        assert!(parse_json(&many_siblings).is_ok());

        // Very deep input must return Err cleanly without overflowing the stack.
        let extreme = format!("{}{}", "[".repeat(2000), "]".repeat(2000));
        assert!(parse_json(&extreme).is_err());
    }

    #[test]
    fn yaml_flow_roots_after_comments_and_doc_markers() {
        assert_eq!(
            parse_yaml("# leading comment\n{\"a\": 1, \"b\": 2}\n").unwrap(),
            obj(vec![("a", Value::Int(1)), ("b", Value::Int(2))])
        );
        assert_eq!(
            parse_yaml("---\n[1, 2, 3]\n...\n").unwrap(),
            Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)])
        );
        assert_eq!(
            parse_yaml("# header\n---\n{\n\t\"a\": 1,\n\t\"b\": [2, 3,]\n}\n...\n").unwrap(),
            obj(vec![
                ("a", Value::Int(1)),
                ("b", Value::Array(vec![Value::Int(2), Value::Int(3)])),
            ])
        );
        assert_eq!(
            parse_yaml("{\"a\": 1} # inline comment\n").unwrap(),
            obj(vec![("a", Value::Int(1))])
        );
    }

    #[test]
    fn yaml_comments_trailing_commas_and_flow_edge_cases() {
        let src = "\
name: convto\t# tab-preceded comment
mode: fast # space-preceded comment
url: https://example.com#frag
quoted: \"a # b\"\t# trailing comment
nums: [1, 2,]
map: {a: 1, b: \"x, y\",}
compact: {\"k\":42,}
nested: {list: [1, 2,], inner: {x: true,},}
single_quote_apos: ['''', 'ok']
";
        let val = parse_yaml(src).unwrap();
        assert_eq!(
            val,
            obj(vec![
                ("name", Value::Str("convto".to_string())),
                ("mode", Value::Str("fast".to_string())),
                ("url", Value::Str("https://example.com#frag".to_string())),
                ("quoted", Value::Str("a # b".to_string())),
                ("nums", Value::Array(vec![Value::Int(1), Value::Int(2)])),
                (
                    "map",
                    obj(vec![
                        ("a", Value::Int(1)),
                        ("b", Value::Str("x, y".to_string())),
                    ])
                ),
                ("compact", obj(vec![("k", Value::Int(42))])),
                (
                    "nested",
                    obj(vec![
                        ("list", Value::Array(vec![Value::Int(1), Value::Int(2)])),
                        ("inner", obj(vec![("x", Value::Bool(true))])),
                    ])
                ),
                (
                    "single_quote_apos",
                    Value::Array(vec![
                        Value::Str("'".to_string()),
                        Value::Str("ok".to_string()),
                    ])
                ),
            ])
        );

        assert!(parse_yaml("bad: [1, , 2]\n").is_err());
        assert!(parse_yaml("bad: {,}\n").is_err());
    }

    #[test]
    fn yaml_nested_maps_in_sequences_and_custom_dash_spacing() {
        let src = "\
users:
  -   name: alice
      age: 30
      meta:
        role: admin
        active: true
  -   name: bob
      age: 25
      tags:
        - dev
        - ops
";
        let val = parse_yaml(src).unwrap();
        assert_eq!(
            val,
            obj(vec![(
                "users",
                Value::Array(vec![
                    obj(vec![
                        ("name", Value::Str("alice".to_string())),
                        ("age", Value::Int(30)),
                        (
                            "meta",
                            obj(vec![
                                ("role", Value::Str("admin".to_string())),
                                ("active", Value::Bool(true)),
                            ])
                        ),
                    ]),
                    obj(vec![
                        ("name", Value::Str("bob".to_string())),
                        ("age", Value::Int(25)),
                        (
                            "tags",
                            Value::Array(vec![
                                Value::Str("dev".to_string()),
                                Value::Str("ops".to_string()),
                            ])
                        ),
                    ]),
                ])
            )])
        );
    }

    #[test]
    fn yaml_control_char_quoting_non_finite_floats_and_tab_rejection() {
        let ctrl_obj = obj(vec![
            ("nul", Value::Str("a\x00b".to_string())),
            ("bel", Value::Str("ring\x07".to_string())),
            ("esc", Value::Str("\x1b[31mred".to_string())),
            ("del", Value::Str("cut\x7fhere".to_string())),
        ]);
        let emitted = emit_yaml(&ctrl_obj);
        assert!(emitted.contains("\\u0000"), "{emitted}");
        assert!(emitted.contains("\\u0007"), "{emitted}");
        assert!(emitted.contains("\\u001b"), "{emitted}");
        assert!(emitted.contains("\\u007f"), "{emitted}");
        assert_eq!(parse_yaml(&emitted).unwrap(), ctrl_obj);

        let non_finite = obj(vec![
            ("nan", Value::Float(f64::NAN)),
            ("pos_inf", Value::Float(f64::INFINITY)),
            ("neg_inf", Value::Float(f64::NEG_INFINITY)),
            ("ok", Value::Float(2.0)),
        ]);
        let yaml_nf = emit_yaml(&non_finite);
        assert_eq!(
            yaml_nf,
            "\"nan\": null\npos_inf: null\nneg_inf: null\nok: 2.0\n"
        );
        assert_eq!(
            parse_yaml(&yaml_nf).unwrap(),
            obj(vec![
                ("nan", Value::Null),
                ("pos_inf", Value::Null),
                ("neg_inf", Value::Null),
                ("ok", Value::Float(2.0)),
            ])
        );

        let err = parse_yaml("root:\n\tchild: 1\n").unwrap_err();
        assert!(err.contains("tabs"), "unexpected error: {err}");
        assert!(parse_yaml("\tkey: value\n").is_err());
    }

    #[test]
    fn toml_multiline_basic_and_literal_strings_and_literal_validation() {
        let src = r#"
single_basic = """hello "world"""" # trailing comment
single_lit = '''it's \raw\''' # trailing comment
empty_basic = """"""
empty_lit = ''''''
one_quote = """""""
two_quotes = """"""""
multi_basic = """
  # not a comment
  line 1 "quoted"
  escaped \""" and \u00e9 and \U0001F600
""" # end comment
trimmed = """\
  The quick brown \
  fox jumps over \
  the lazy dog.\
"""
multi_lit = '''
  # still not a comment
  C:\Users\alice\file.txt
  it's ''fine''
''' # end comment
in_array = [
  """
  # item 1, "a, b"
  """,
  '''it's, literal''',
]
"#;
        let val = parse_toml(src).unwrap();
        assert_eq!(
            val,
            obj(vec![
                ("single_basic", Value::Str("hello \"world\"".to_string())),
                ("single_lit", Value::Str(r"it's \raw\".to_string())),
                ("empty_basic", Value::Str(String::new())),
                ("empty_lit", Value::Str(String::new())),
                ("one_quote", Value::Str("\"".to_string())),
                ("two_quotes", Value::Str("\"\"".to_string())),
                (
                    "multi_basic",
                    Value::Str(
                        "  # not a comment\n  line 1 \"quoted\"\n  escaped \"\"\" and é and 😀\n"
                            .to_string()
                    )
                ),
                (
                    "trimmed",
                    Value::Str("The quick brown fox jumps over the lazy dog.".to_string())
                ),
                (
                    "multi_lit",
                    Value::Str(
                        "  # still not a comment\n  C:\\Users\\alice\\file.txt\n  it's ''fine''\n"
                            .to_string()
                    )
                ),
                (
                    "in_array",
                    Value::Array(vec![
                        Value::Str("  # item 1, \"a, b\"\n  ".to_string()),
                        Value::Str("it's, literal".to_string()),
                    ])
                ),
            ])
        );

        // CRLF multiline TOML and escaped backslash immediately before closing """.
        let crlf_toml = "a = \"\"\"\r\nline1\r\nline2\r\n\"\"\"\r\nb = \"\"\"trail\\\\\"\"\"\r\n";
        assert_eq!(
            parse_toml(crlf_toml).unwrap(),
            obj(vec![
                ("a", Value::Str("line1\nline2\n".to_string())),
                ("b", Value::Str("trail\\".to_string())),
            ])
        );

        // Single-line literal strings must reject unescaped inner single quotes.
        assert!(parse_toml("bad = 'it's broken'\n").is_err());
        assert!(parse_toml("bad = 'a'b'\n").is_err());
        // Unterminated multiline strings and invalid 6-quote runs must fail cleanly.
        assert!(parse_toml("bad = \"\"\"\nnever closed\n").is_err());
        assert!(parse_toml("bad = '''\nnever closed\n").is_err());
        assert!(parse_toml("bad = \"\"\"\"\"\"\"\"\"\n").is_err());
    }

    #[test]
    fn toml_radix_integers_datetimes_inline_tables_and_array_tables() {
        let src = r#"
hex = 0xdead_beef
oct = 0o755
bin = 0b1101_0110
local_date = 2026-11-29
local_time = 07:32:00
local_time_frac = 23:59:59.123456
local_dt = 2026-11-29T07:32:00
offset_dt = 2026-11-29 07:32:00.5-07:00
point = { x = 1, y = 2, meta.tag = "origin" }

[[products]]
name = "Hammer"
sku = 738594937

[[products]]
name = "Nail"
sku = 284758393
color = "gray"
"#;
        let val = parse_toml(src).unwrap();
        assert_eq!(
            val,
            obj(vec![
                ("hex", Value::Int(0xdead_beef)),
                ("oct", Value::Int(0o755)),
                ("bin", Value::Int(0b1101_0110)),
                ("local_date", Value::Str("2026-11-29".to_string())),
                ("local_time", Value::Str("07:32:00".to_string())),
                ("local_time_frac", Value::Str("23:59:59.123456".to_string())),
                ("local_dt", Value::Str("2026-11-29T07:32:00".to_string())),
                (
                    "offset_dt",
                    Value::Str("2026-11-29 07:32:00.5-07:00".to_string())
                ),
                (
                    "point",
                    obj(vec![
                        ("x", Value::Int(1)),
                        ("y", Value::Int(2)),
                        ("meta", obj(vec![("tag", Value::Str("origin".to_string()))])),
                    ])
                ),
                (
                    "products",
                    Value::Array(vec![
                        obj(vec![
                            ("name", Value::Str("Hammer".to_string())),
                            ("sku", Value::Int(738_594_937)),
                        ]),
                        obj(vec![
                            ("name", Value::Str("Nail".to_string())),
                            ("sku", Value::Int(284_758_393)),
                            ("color", Value::Str("gray".to_string())),
                        ]),
                    ])
                ),
            ])
        );

        let emitted = emit_toml(&val).unwrap();
        assert_eq!(parse_toml(&emitted).unwrap(), val);

        for bad in [
            "bad = 0o88\n",
            "bad = 0b102\n",
            "bad = 0x-1\n",
            "bad = 99:99:99\n",
            "bad = 07:32:00Z\n",
            "bad = 07:32:00abc\n",
        ] {
            assert!(parse_toml(bad).is_err(), "expected TOML error for: {bad:?}");
        }
    }

    #[test]
    fn toml_rejects_null_in_array_and_non_finite_floats() {
        let null_in_arr = obj(vec![(
            "items",
            Value::Array(vec![Value::Int(1), Value::Null]),
        )]);
        let err = emit_toml(&null_in_arr).unwrap_err();
        assert!(err.contains("null"), "unexpected error: {err}");

        assert!(emit_toml(&Value::Int(42)).is_err());

        for bad_float in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let top = obj(vec![("x", Value::Float(bad_float))]);
            let err = emit_toml(&top).unwrap_err();
            assert!(err.contains("non-finite"), "unexpected error: {err}");

            let nested = obj(vec![("arr", Value::Array(vec![Value::Float(bad_float)]))]);
            assert!(emit_toml(&nested).is_err());
        }
    }

    #[test]
    fn csv_and_tsv_crlf_multiline_quotes_and_errors() {
        let csv_crlf = "name,bio,note\r\nAlice,\"line 1\r\nline 2\",\"she said \"\"hi\"\"\"\r\nBob,\"plain\nmulti\",\r\n";
        let parsed = parse_delimited(csv_crlf, ',').unwrap();
        assert_eq!(
            parsed,
            Value::Array(vec![
                obj(vec![
                    ("name", Value::Str("Alice".to_string())),
                    ("bio", Value::Str("line 1\r\nline 2".to_string())),
                    ("note", Value::Str("she said \"hi\"".to_string())),
                ]),
                obj(vec![
                    ("name", Value::Str("Bob".to_string())),
                    ("bio", Value::Str("plain\nmulti".to_string())),
                    ("note", Value::Str(String::new())),
                ]),
            ])
        );
        let re_emitted = emit_delimited(&parsed, ',').unwrap();
        assert_eq!(parse_delimited(&re_emitted, ',').unwrap(), parsed);

        let tsv = "k\tv\r\nfirst\t\"a\tb\nc\"\r\n";
        let parsed_tsv = parse_delimited(tsv, '\t').unwrap();
        assert_eq!(
            parsed_tsv,
            Value::Array(vec![obj(vec![
                ("k", Value::Str("first".to_string())),
                ("v", Value::Str("a\tb\nc".to_string())),
            ])])
        );
        let re_tsv = emit_delimited(&parsed_tsv, '\t').unwrap();
        assert_eq!(parse_delimited(&re_tsv, '\t').unwrap(), parsed_tsv);

        let err_csv = parse_delimited("a,b\n1,\"unterminated\n2,3\n", ',').unwrap_err();
        assert!(
            err_csv.contains("unterminated"),
            "unexpected error: {err_csv}"
        );
        let err_tsv = parse_delimited("a\tb\n1\t\"unterminated", '\t').unwrap_err();
        assert!(
            err_tsv.contains("unterminated"),
            "unexpected error: {err_tsv}"
        );

        assert!(emit_delimited(&Value::Array(vec![Value::Int(1)]), ',').is_err());
        assert!(emit_delimited(&Value::Int(1), ',').is_err());
    }

    #[test]
    fn yaml_block_and_toml_inline_enforce_nesting_depth_limit() {
        // Deep YAML block maps must return Err instead of overflowing the stack.
        let mut deep_yaml_map = String::new();
        for i in 0..(MAX_NESTING_DEPTH + 10) {
            for _ in 0..(i * 2) {
                deep_yaml_map.push(' ');
            }
            deep_yaml_map.push_str("a:\n");
        }
        let err = parse_yaml(&deep_yaml_map).unwrap_err();
        assert!(err.contains("depth"), "unexpected YAML map err: {err}");

        // Deep YAML block sequences must return Err cleanly.
        let mut deep_yaml_seq = String::new();
        for i in 0..(MAX_NESTING_DEPTH + 10) {
            for _ in 0..(i * 2) {
                deep_yaml_seq.push(' ');
            }
            deep_yaml_seq.push_str("-\n");
        }
        let err = parse_yaml(&deep_yaml_seq).unwrap_err();
        assert!(err.contains("depth"), "unexpected YAML seq err: {err}");

        // Combined YAML block + flow nesting must share the depth budget.
        let mut combined_yaml = String::new();
        for i in 0..70 {
            for _ in 0..(i * 2) {
                combined_yaml.push(' ');
            }
            combined_yaml.push_str("k:\n");
        }
        for _ in 0..(70 * 2) {
            combined_yaml.push(' ');
        }
        combined_yaml.push_str("v: ");
        combined_yaml.push_str(&"[".repeat(70));
        combined_yaml.push('1');
        combined_yaml.push_str(&"]".repeat(70));
        combined_yaml.push('\n');
        let err = parse_yaml(&combined_yaml).unwrap_err();
        assert!(err.contains("depth"), "unexpected YAML combined err: {err}");

        // Deep TOML inline arrays and tables must return Err cleanly.
        let deep_toml_arr = format!(
            "a = {}1{}\n",
            "[".repeat(MAX_NESTING_DEPTH + 1),
            "]".repeat(MAX_NESTING_DEPTH + 1)
        );
        let err = parse_toml(&deep_toml_arr).unwrap_err();
        assert!(err.contains("depth"), "unexpected TOML array err: {err}");

        let mut deep_toml_tbl = String::from("a = ");
        for _ in 0..(MAX_NESTING_DEPTH + 1) {
            deep_toml_tbl.push_str("{k = ");
        }
        deep_toml_tbl.push('1');
        for _ in 0..(MAX_NESTING_DEPTH + 1) {
            deep_toml_tbl.push('}');
        }
        deep_toml_tbl.push('\n');
        let err = parse_toml(&deep_toml_tbl).unwrap_err();
        assert!(err.contains("depth"), "unexpected TOML table err: {err}");

        // Deep TOML dotted keys must also be bounded.
        let deep_dotted = format!("{} = 1\n", vec!["a"; MAX_NESTING_DEPTH + 2].join("."));
        let err = parse_toml(&deep_dotted).unwrap_err();
        assert!(err.contains("depth"), "unexpected TOML dotted err: {err}");

        // Valid moderate nesting succeeds cleanly across YAML and TOML.
        let ok_toml = format!("a = {}1{}\n", "[".repeat(16), "]".repeat(16));
        assert!(parse_toml(&ok_toml).is_ok());
    }

    #[test]
    fn yaml_block_scalars_literal_folded_chomping_and_roundtrip() {
        let src = "\
literal_clip: |
  line 1
  # not a comment
  \tindented with tab

  line 2

literal_strip: |-
  alpha
  beta

literal_keep: |+
  keep me


folded_clip: >
  hello
  world

  second
  paragraph
    more indented 1
    more indented 2
  back to normal
folded_strip: >- # inline comment on header
  one
  two
folded_keep: >+
  end
  here

explicit_indent: |2
    two leading spaces
  flush
empty_clip: |
empty_keep: |+

items:
  - |
    seq item 1
    seq item 2
  - >-
    folded
    seq item
  - run: |-
      cargo fmt
      cargo test
    name: verify
";
        let val = parse_yaml(src).unwrap();
        assert_eq!(
            val,
            obj(vec![
                (
                    "literal_clip",
                    Value::Str("line 1\n# not a comment\n\tindented with tab\n\nline 2\n".into())
                ),
                ("literal_strip", Value::Str("alpha\nbeta".into())),
                ("literal_keep", Value::Str("keep me\n\n\n".into())),
                (
                    "folded_clip",
                    Value::Str(
                        "hello world\nsecond paragraph\n  more indented 1\n  more indented 2\nback to normal\n"
                            .into()
                    )
                ),
                ("folded_strip", Value::Str("one two".into())),
                ("folded_keep", Value::Str("end here\n\n".into())),
                (
                    "explicit_indent",
                    Value::Str("  two leading spaces\nflush\n".into())
                ),
                ("empty_clip", Value::Str(String::new())),
                ("empty_keep", Value::Str("\n".into())),
                (
                    "items",
                    Value::Array(vec![
                        Value::Str("seq item 1\nseq item 2\n".into()),
                        Value::Str("folded seq item".into()),
                        obj(vec![
                            ("run", Value::Str("cargo fmt\ncargo test".into())),
                            ("name", Value::Str("verify".into())),
                        ]),
                    ])
                ),
            ])
        );

        // Round-trip parsed YAML block scalars through JSON and back to YAML without data loss.
        let as_json = convert_data(src, Format::Yaml, Format::Json).unwrap();
        assert_eq!(parse_json(&as_json).unwrap(), val);
        let back_yaml = convert_data(&as_json, Format::Json, Format::Yaml).unwrap();
        assert_eq!(parse_yaml(&back_yaml).unwrap(), val);

        // Simple object with block scalars round-trips cleanly to TOML and back to JSON.
        let simple_yaml = "title: convto\nscript: |-\n  echo hi\n  echo bye\nnotes: >-\n  a\n  b\n";
        let as_toml = convert_data(simple_yaml, Format::Yaml, Format::Toml).unwrap();
        let from_toml = parse_toml(&as_toml).unwrap();
        assert_eq!(from_toml, parse_yaml(simple_yaml).unwrap());

        // Quoted "|" or ">" stays a plain string, not a block scalar.
        let quoted = "a: \"|\"\nb: '>'\n";
        assert_eq!(
            parse_yaml(quoted).unwrap(),
            obj(vec![
                ("a", Value::Str("|".into())),
                ("b", Value::Str(">".into())),
            ])
        );
    }

    #[test]
    fn optimized_byte_slice_parsers_and_streaming_writers_handle_utf8_escapes_and_large_objects() {
        // Multi-byte UTF-8 interleaved with escapes, control chars, and surrogate pairs.
        let tricky_json = r#"{"plain":"café 日本語 🚀","escaped":"é\"\\/\b\f\n\r\t\u001f\uD83D\uDE80日本語","min":-9223372036854775808,"max":9223372036854775807}"#;
        let parsed = parse_json(tricky_json).unwrap();
        let emitted = emit_json(&parsed);
        assert_eq!(parse_json(&emitted).unwrap(), parsed);

        // Invalid escape followed by multi-byte UTF-8 returns Err cleanly without panicking.
        assert!(parse_json("\"\\é\"").is_err());

        // push_i64 matches std Display across boundary values.
        for n in [i64::MIN, i64::MIN + 1, -1, 0, 1, 42, i64::MAX - 1, i64::MAX] {
            let mut s = String::new();
            push_i64(&mut s, n);
            assert_eq!(s, n.to_string());
        }

        // Large object (> 16 keys crossing ObjectBuilder HashMap threshold) preserves insertion
        // order and last-value-wins duplicate overwrite semantics in both JSON and YAML.
        let mut json_obj = String::from("{");
        let mut yaml_obj = String::new();
        for i in 0..40 {
            if i > 0 {
                json_obj.push(',');
            }
            json_obj.push_str(&format!("\"k{i:02}\":{i}"));
            yaml_obj.push_str(&format!("k{i:02}: {i}\n"));
        }
        // Overwrite early and late duplicate keys.
        json_obj.push_str(",\"k00\":999,\"k25\":888}");
        yaml_obj.push_str("k00: 999\nk25: 888\n");

        let Value::Object(j_entries) = parse_json(&json_obj).unwrap() else {
            panic!("expected JSON object");
        };
        let Value::Object(y_entries) = parse_yaml(&yaml_obj).unwrap() else {
            panic!("expected YAML object");
        };
        assert_eq!(j_entries.len(), 40);
        assert_eq!(j_entries, y_entries);
        assert_eq!(j_entries[0], ("k00".to_string(), Value::Int(999)));
        assert_eq!(j_entries[25], ("k25".to_string(), Value::Int(888)));
        assert_eq!(j_entries[39], ("k39".to_string(), Value::Int(39)));

        // Streaming convert_data_to_writer across >64 KiB output (crossing FLUSH_THRESHOLD)
        // matches in-memory convert_data byte-for-byte for JSON/YAML/TOML/CSV/TSV.
        let mut big_csv = String::from("\u{feff}id,label,notes\r\n");
        for i in 0..1200 {
            big_csv.push_str(&format!(
                "{i:04},\"café 日本語 🚀 #{i}\",\"line1\nwith \"\"quotes\"\" & comma, {i}\"\r\n"
            ));
        }
        let expected_json = emit_json(&parse_delimited(&big_csv, ',').unwrap());
        assert!(expected_json.len() > FLUSH_THRESHOLD);
        let fast_json = convert_data(&big_csv, Format::Csv, Format::Json).unwrap();
        assert_eq!(fast_json, expected_json);

        let mut streamed_json = Vec::new();
        convert_data_to_writer(
            big_csv.clone(),
            Format::Csv,
            Format::Json,
            &mut streamed_json,
        )
        .unwrap();
        assert_eq!(String::from_utf8(streamed_json).unwrap(), expected_json);

        // Streamed JSON -> YAML, JSON -> TOML, and JSON -> CSV match convert_data byte-for-byte.
        for target in [Format::Yaml, Format::Toml, Format::Csv, Format::Tsv] {
            let mem = convert_data(&expected_json, Format::Json, target).unwrap();
            let mut streamed = Vec::new();
            convert_data_to_writer(expected_json.clone(), Format::Json, target, &mut streamed)
                .unwrap();
            assert_eq!(
                String::from_utf8(streamed).unwrap(),
                mem,
                "streaming mismatch for JSON -> {target}"
            );
        }

        // Single-column quoted empty cell and header-only CSV stream cleanly to JSON.
        let one_col = "col\n\"\"\nval\n";
        assert_eq!(
            convert_data(one_col, Format::Csv, Format::Json).unwrap(),
            emit_json(&parse_delimited(one_col, ',').unwrap())
        );
        assert_eq!(
            convert_data("only_header\n", Format::Csv, Format::Json).unwrap(),
            "[]\n"
        );
    }

    #[test]
    fn jsonl_roundtrip_across_all_data_formats_and_bom_and_blank_lines() {
        // BOM + blank lines + CRLF + mixed spaces.
        let src = "\u{feff}\n  {\"id\": 1, \"name\": \"Alice\", \"ok\": true}\r\n\r\n   \t  \n{\"id\": 2, \"name\": \"Bob\", \"ok\": false}\n\n";
        let parsed = parse_jsonl(src).unwrap();
        let expected = Value::Array(vec![
            obj(vec![
                ("id", Value::Int(1)),
                ("name", Value::Str("Alice".into())),
                ("ok", Value::Bool(true)),
            ]),
            obj(vec![
                ("id", Value::Int(2)),
                ("name", Value::Str("Bob".into())),
                ("ok", Value::Bool(false)),
            ]),
        ]);
        assert_eq!(parsed, expected);

        // JSONL -> JSON -> JSONL round-trip.
        let as_json = convert_data(src, Format::Jsonl, Format::Json).unwrap();
        assert_eq!(parse_json(&as_json).unwrap(), expected);
        let back_jsonl = convert_data(&as_json, Format::Json, Format::Jsonl).unwrap();
        assert_eq!(
            back_jsonl,
            "{\"id\":1,\"name\":\"Alice\",\"ok\":true}\n{\"id\":2,\"name\":\"Bob\",\"ok\":false}\n"
        );
        assert_eq!(parse_jsonl(&back_jsonl).unwrap(), expected);

        // JSONL -> YAML -> JSONL round-trip.
        let as_yaml = convert_data(src, Format::Jsonl, Format::Yaml).unwrap();
        let yaml_to_jsonl = convert_data(&as_yaml, Format::Yaml, Format::Jsonl).unwrap();
        assert_eq!(parse_jsonl(&yaml_to_jsonl).unwrap(), expected);

        // JSONL -> TOML (emits `[[items]]`) and TOML -> JSONL (single object line).
        let as_toml = convert_data(src, Format::Jsonl, Format::Toml).unwrap();
        assert!(as_toml.contains("[[items]]"), "toml:\n{as_toml}");
        let toml_to_jsonl = convert_data(&as_toml, Format::Toml, Format::Jsonl).unwrap();
        assert_eq!(toml_to_jsonl.lines().count(), 1);
        assert_eq!(
            parse_json(toml_to_jsonl.trim()).unwrap(),
            parse_toml(&as_toml).unwrap()
        );

        // CSV/TSV <-> JSONL round-trip (via zero-AST streaming path).
        let csv = "id,name,note\n001,Alice,\"a, b\"\n002,Bob,\"line1\nline2\"\n";
        let csv_jsonl = convert_data(csv, Format::Csv, Format::Jsonl).unwrap();
        assert_eq!(csv_jsonl.lines().count(), 2);
        let back_csv = convert_data(&csv_jsonl, Format::Jsonl, Format::Csv).unwrap();
        assert_eq!(
            parse_delimited(&back_csv, ',').unwrap(),
            parse_delimited(csv, ',').unwrap()
        );
        let tsv_jsonl = convert_data("a\tb\n1\t2\n", Format::Tsv, Format::Jsonl).unwrap();
        assert_eq!(tsv_jsonl, "{\"a\":\"1\",\"b\":\"2\"}\n");
        let back_tsv = convert_data(&tsv_jsonl, Format::Jsonl, Format::Tsv).unwrap();
        assert_eq!(back_tsv, "a\tb\n1\t2\n");

        // Empty JSONL and empty array round-trip cleanly.
        assert_eq!(parse_jsonl("").unwrap(), Value::Array(Vec::new()));
        assert_eq!(
            parse_jsonl("  \n\r\n\t\n").unwrap(),
            Value::Array(Vec::new())
        );
        assert_eq!(emit_jsonl(&Value::Array(Vec::new())), "");
        assert_eq!(
            convert_data("", Format::Jsonl, Format::Json).unwrap(),
            "[]\n"
        );

        // Single non-array object and scalar root emit 1 compact line in JSONL.
        assert_eq!(
            convert_data(r#"{"b": 2, "a": 1}"#, Format::Json, Format::Jsonl).unwrap(),
            "{\"b\":2,\"a\":1}\n"
        );
        assert_eq!(
            convert_data("42", Format::Json, Format::Jsonl).unwrap(),
            "42\n"
        );

        // Heterogeneous JSONL lines (object, array, string, int, bool, null).
        let mixed = "{\"a\":1}\n[2,3]\n\"hi\"\n42\ntrue\nnull\n";
        let mixed_json = convert_data(mixed, Format::Jsonl, Format::Json).unwrap();
        let mixed_back = convert_data(&mixed_json, Format::Json, Format::Jsonl).unwrap();
        assert_eq!(mixed_back, mixed);
    }

    #[test]
    fn jsonl_rejects_malformed_lines_with_line_numbers() {
        let err1 = parse_jsonl("{bad").unwrap_err();
        assert!(err1.contains("JSONL line 1:"), "err1={err1}");

        // Blank line on line 2 must preserve 1-based line number 3 on the broken line.
        let err3 = parse_jsonl("{\"ok\":1}\n\n{\"broken\": }\n{\"ok\":2}\n").unwrap_err();
        assert!(err3.contains("JSONL line 3:"), "err3={err3}");

        // Two JSON values on the same line must fail on that line.
        let err2 = parse_jsonl("{\"a\":1}\n{\"b\":2} {\"c\":3}\n").unwrap_err();
        assert!(err2.contains("JSONL line 2:"), "err2={err2}");
        assert!(err2.contains("trailing data"), "err2={err2}");

        // Deep nesting bomb inside JSONL line returns Err cleanly.
        let bomb = format!("{}0{}", "[".repeat(140), "]".repeat(140));
        let err_depth = parse_jsonl(&bomb).unwrap_err();
        assert!(err_depth.contains("JSONL line 1:"), "err_depth={err_depth}");
        assert!(err_depth.contains("nesting depth"), "err_depth={err_depth}");
    }

    #[test]
    fn formatting_options_compact_sort_keys_and_indent_across_formats() {
        assert_eq!(parse_indent("1"), Ok(1));
        assert_eq!(parse_indent("2"), Ok(2));
        assert_eq!(parse_indent("4"), Ok(4));
        assert_eq!(parse_indent("8"), Ok(8));
        for bad in ["0", "9", "16", "-2", "", "abc", "2.5"] {
            assert!(parse_indent(bad).is_err(), "expected err for '{bad}'");
        }

        let input = r#"{"z":1,"a":{"d":4,"b":2},"m":[{"y":9,"x":8}]}"#;

        // 1. JSON --compact --sort-keys
        let compact_sorted = DataFormatOptions {
            compact: true,
            sort_keys: true,
            indent: None,
        };
        let out_compact =
            convert_data_with_options(input, Format::Json, Format::Json, &compact_sorted).unwrap();
        assert_eq!(
            out_compact,
            "{\"a\":{\"b\":2,\"d\":4},\"m\":[{\"x\":8,\"y\":9}],\"z\":1}\n"
        );

        // 2. JSON --indent 4 --sort-keys
        let indent4_sorted = DataFormatOptions {
            compact: false,
            sort_keys: true,
            indent: Some(4),
        };
        let out_indent4 =
            convert_data_with_options(input, Format::Json, Format::Json, &indent4_sorted).unwrap();
        let expected_indent4 = "\
{
    \"a\": {
        \"b\": 2,
        \"d\": 4
    },
    \"m\": [
        {
            \"x\": 8,
            \"y\": 9
        }
    ],
    \"z\": 1
}
";
        assert_eq!(out_indent4, expected_indent4);

        // 3. JSON --indent 1
        let indent1 = DataFormatOptions {
            compact: false,
            sort_keys: false,
            indent: Some(1),
        };
        let out_indent1 =
            convert_data_with_options(r#"{"a":[1]}"#, Format::Json, Format::Json, &indent1)
                .unwrap();
        assert_eq!(out_indent1, "{\n \"a\": [\n  1\n ]\n}\n");

        // 4. JSONL --sort-keys (recursive across every record)
        let jsonl_in = "{\"z\":1,\"a\":{\"d\":4,\"b\":2}}\n{\"c\":3,\"a\":1}\n";
        let sorted_only = DataFormatOptions {
            compact: false,
            sort_keys: true,
            indent: None,
        };
        let jsonl_sorted =
            convert_data_with_options(jsonl_in, Format::Jsonl, Format::Jsonl, &sorted_only)
                .unwrap();
        assert_eq!(
            jsonl_sorted,
            "{\"a\":{\"b\":2,\"d\":4},\"z\":1}\n{\"a\":1,\"c\":3}\n"
        );

        // 5. YAML --indent 4 --sort-keys & --indent 1 & --compact
        let yaml_i4 =
            convert_data_with_options(input, Format::Json, Format::Yaml, &indent4_sorted).unwrap();
        assert_eq!(
            yaml_i4,
            "a:\n    b: 2\n    d: 4\nm:\n    - x: 8\n      y: 9\nz: 1\n"
        );
        assert_eq!(
            parse_yaml(&yaml_i4).unwrap(),
            parse_json(&out_indent4).unwrap()
        );

        let yaml_i1 =
            convert_data_with_options(input, Format::Json, Format::Yaml, &indent1).unwrap();
        assert_eq!(parse_yaml(&yaml_i1).unwrap(), parse_json(input).unwrap());

        let yaml_compact =
            convert_data_with_options(input, Format::Json, Format::Yaml, &compact_sorted).unwrap();
        assert_eq!(yaml_compact, out_compact);
        assert_eq!(
            parse_yaml(&yaml_compact).unwrap(),
            parse_json(&out_compact).unwrap()
        );

        // 6. TOML --sort-keys and --compact --sort-keys
        // Note: TOML requires root scalar fields before `[table]` sections; keys are sorted within
        // each section (root scalars, subtables, and nested keys).
        let toml_input = r#"{"z":1,"c":3,"a":{"d":4,"b":2},"m":[{"y":9,"x":8}]}"#;
        let toml_sorted =
            convert_data_with_options(toml_input, Format::Json, Format::Toml, &sorted_only)
                .unwrap();
        assert_eq!(
            toml_sorted,
            "c = 3\nz = 1\n\n[a]\nb = 2\nd = 4\n\n[[m]]\nx = 8\ny = 9\n"
        );
        let mut parsed_toml = parse_toml(&toml_sorted).unwrap();
        sort_value_keys(&mut parsed_toml);
        let mut expected_toml_val = parse_json(toml_input).unwrap();
        sort_value_keys(&mut expected_toml_val);
        assert_eq!(parsed_toml, expected_toml_val);

        let toml_compact =
            convert_data_with_options(toml_input, Format::Json, Format::Toml, &compact_sorted)
                .unwrap();
        assert_eq!(toml_compact, "c=3\nz=1\n[a]\nb=2\nd=4\n[[m]]\nx=8\ny=9\n");
        let mut parsed_toml_compact = parse_toml(&toml_compact).unwrap();
        sort_value_keys(&mut parsed_toml_compact);
        assert_eq!(parsed_toml_compact, expected_toml_val);

        // 7. CSV/TSV --sort-keys sorts derived headers and nested JSON cell objects
        let records = r#"[{"z":1,"a":{"d":4,"b":2}},{"m":3,"a":1}]"#;
        let csv_sorted =
            convert_data_with_options(records, Format::Json, Format::Csv, &sorted_only).unwrap();
        assert_eq!(
            csv_sorted,
            "a,m,z\n\"{\"\"b\"\":2,\"\"d\"\":4}\",,1\n1,3,\n"
        );
        let tsv_sorted =
            convert_data_with_options(records, Format::Json, Format::Tsv, &sorted_only).unwrap();
        assert!(tsv_sorted.starts_with("a\tm\tz\n"));

        // 8. Streaming parity for CSV->JSON, CSV->JSONL, JSONL->JSON, JSONL->JSONL under all options.
        let csv_src = "z,a,m\n1,2,3\n4,5,6\n";
        let all_opts = [
            DataFormatOptions::default(),
            compact_sorted,
            indent4_sorted,
            indent1,
            sorted_only,
        ];
        for opts in all_opts {
            let parsed_csv = parse_delimited(csv_src, ',').unwrap();
            assert_eq!(
                convert_data_with_options(csv_src, Format::Csv, Format::Json, &opts).unwrap(),
                emit_json_with_options(&parsed_csv, &opts),
                "CSV->JSON streaming parity failed for {opts:?}"
            );
            assert_eq!(
                convert_data_with_options(csv_src, Format::Csv, Format::Jsonl, &opts).unwrap(),
                emit_jsonl_with_options(&parsed_csv, &opts),
                "CSV->JSONL streaming parity failed for {opts:?}"
            );

            let parsed_jsonl = parse_jsonl(jsonl_in).unwrap();
            assert_eq!(
                convert_data_with_options(jsonl_in, Format::Jsonl, Format::Json, &opts).unwrap(),
                emit_json_with_options(&parsed_jsonl, &opts),
                "JSONL->JSON streaming parity failed for {opts:?}"
            );
            assert_eq!(
                convert_data_with_options(jsonl_in, Format::Jsonl, Format::Jsonl, &opts).unwrap(),
                emit_jsonl_with_options(&parsed_jsonl, &opts),
                "JSONL->JSONL streaming parity failed for {opts:?}"
            );

            let mut writer_buf = Vec::new();
            convert_data_to_writer_with_options(
                jsonl_in.to_string(),
                Format::Jsonl,
                Format::Json,
                &opts,
                &mut writer_buf,
            )
            .unwrap();
            assert_eq!(
                String::from_utf8(writer_buf).unwrap(),
                emit_json_with_options(&parsed_jsonl, &opts)
            );
        }
    }

    #[test]
    fn ini_parse_emit_roundtrip_comments_nested_sections_and_errors() {
        let ini = "\u{feff}\
; leading semicolon comment
# leading hash comment
app = convto ; inline comment
color = #ff00aa
zip = 01234
empty =

[server]
host = 127.0.0.1 # local host
port = 8080
ratio = 0.75
enabled = true
disabled = false
unset = null
quoted = \"hello ; # world\\nline2\"
single = 'it''s ok'

[server.tls]
cert = /etc/ssl/cert.pem

[\"a.b\"]
key = value
";
        let parsed = parse_ini(ini).unwrap();
        let expected = obj(vec![
            ("app", Value::Str("convto".into())),
            ("color", Value::Str("#ff00aa".into())),
            ("zip", Value::Str("01234".into())),
            ("empty", Value::Str(String::new())),
            (
                "server",
                obj(vec![
                    ("host", Value::Str("127.0.0.1".into())),
                    ("port", Value::Int(8080)),
                    ("ratio", Value::Float(0.75)),
                    ("enabled", Value::Bool(true)),
                    ("disabled", Value::Bool(false)),
                    ("unset", Value::Null),
                    ("quoted", Value::Str("hello ; # world\nline2".into())),
                    ("single", Value::Str("it's ok".into())),
                    (
                        "tls",
                        obj(vec![("cert", Value::Str("/etc/ssl/cert.pem".into()))]),
                    ),
                ]),
            ),
            ("a.b", obj(vec![("key", Value::Str("value".into()))])),
        ]);
        assert_eq!(parsed, expected);

        // INI -> JSON -> INI and INI -> YAML -> INI round-trip losslessly.
        let as_json = convert_data(ini, Format::Ini, Format::Json).unwrap();
        let back_ini = convert_data(&as_json, Format::Json, Format::Ini).unwrap();
        assert_eq!(parse_ini(&back_ini).unwrap(), expected);

        let as_yaml = convert_data(ini, Format::Ini, Format::Yaml).unwrap();
        let yaml_ini = convert_data(&as_yaml, Format::Yaml, Format::Ini).unwrap();
        assert_eq!(parse_ini(&yaml_ini).unwrap(), expected);

        // --sort-keys and --compact sort root keys and sections cleanly.
        let sorted_opts = DataFormatOptions {
            compact: false,
            sort_keys: true,
            indent: None,
        };
        let ini_sorted = convert_data_with_options(
            r#"{"z":1,"a":2,"s2":{"y":2,"x":1},"s1":{"b":2,"a":1}}"#,
            Format::Json,
            Format::Ini,
            &sorted_opts,
        )
        .unwrap();
        assert_eq!(
            ini_sorted,
            "a = 2\nz = 1\n\n[s1]\na = 1\nb = 2\n\n[s2]\nx = 1\ny = 2\n"
        );
        let compact_opts = DataFormatOptions {
            compact: true,
            sort_keys: true,
            indent: None,
        };
        let ini_compact = convert_data_with_options(
            r#"{"z":1,"a":2,"s1":{"b":2,"a":1}}"#,
            Format::Json,
            Format::Ini,
            &compact_opts,
        )
        .unwrap();
        assert_eq!(ini_compact, "a=2\nz=1\n[s1]\na=1\nb=2\n");

        // Reject malformed INI inputs with 1-based line numbers and enforce depth guard.
        for bad in [
            "[]\n",
            "[unclosed\n",
            "[sec] trailing\n",
            "[a..b]\n",
            "missing_equals\n",
            "= no_key\n",
        ] {
            let err = parse_ini(bad).unwrap_err();
            assert!(err.contains("INI line 1:"), "bad={bad:?} err={err}");
        }
        let deep_sec = format!("[{}]\nk = 1\n", vec!["a"; 140].join("."));
        assert!(parse_ini(&deep_sec).unwrap_err().contains("nesting depth"));
        assert!(emit_ini(&Value::Array(vec![Value::Int(1)])).is_err());
    }

    #[test]
    fn env_parse_emit_roundtrip_quotes_escapes_multiline_comments_flattening_and_errors() {
        let env_src = "\u{feff}\
# leading comment\r\n\
\r\n\
APP_NAME=convto # inline comment\r\n\
export PORT=8080\r\n\
EXPORT_DIR=/var/exports\r\n\
COLOR=#ff00aa\r\n\
EMPTY=\r\n\
ONLY_COMMENT=   # ignored\r\n\
SINGLE='C:\\Users\\demo\\#keep'\r\n\
DOUBLE=\"line1\\nline2\\t\\\"quoted\\\"\\\\end\"\r\n\
MULTI_DOUBLE=\"first\r\nsecond\"\r\n\
MULTI_SINGLE='alpha\r\nbeta'\r\n\
DUP=first\r\n\
DUP=second\r\n\
";
        let parsed = parse_env(env_src).unwrap();
        let expected = obj(vec![
            ("APP_NAME", Value::Str("convto".into())),
            ("PORT", Value::Str("8080".into())),
            ("EXPORT_DIR", Value::Str("/var/exports".into())),
            ("COLOR", Value::Str("#ff00aa".into())),
            ("EMPTY", Value::Str(String::new())),
            ("ONLY_COMMENT", Value::Str(String::new())),
            ("SINGLE", Value::Str("C:\\Users\\demo\\#keep".into())),
            ("DOUBLE", Value::Str("line1\nline2\t\"quoted\"\\end".into())),
            ("MULTI_DOUBLE", Value::Str("first\nsecond".into())),
            ("MULTI_SINGLE", Value::Str("alpha\nbeta".into())),
            ("DUP", Value::Str("second".into())),
        ]);
        assert_eq!(parsed, expected);

        // ENV -> JSON -> ENV and ENV -> YAML -> ENV round-trip losslessly.
        let as_json = convert_data(env_src, Format::Env, Format::Json).unwrap();
        let back_env = convert_data(&as_json, Format::Json, Format::Env).unwrap();
        assert_eq!(parse_env(&back_env).unwrap(), expected);

        let as_yaml = convert_data(env_src, Format::Env, Format::Yaml).unwrap();
        let yaml_env = convert_data(&as_yaml, Format::Yaml, Format::Env).unwrap();
        assert_eq!(parse_env(&yaml_env).unwrap(), expected);

        // Nested objects flatten cleanly with '_' and respect --sort-keys.
        let sorted_opts = DataFormatOptions {
            compact: false,
            sort_keys: true,
            indent: None,
        };
        let flattened = convert_data_with_options(
            r#"{"z":true,"db":{"port":5432,"host":"localhost"},"tags":["a","b"],"empty":null}"#,
            Format::Json,
            Format::Env,
            &sorted_opts,
        )
        .unwrap();
        assert_eq!(
            flattened,
            "db_host=localhost\ndb_port=5432\nempty=\ntags=\"[\\\"a\\\",\\\"b\\\"]\"\nz=true\n"
        );
        let reparsed_flat = parse_env(&flattened).unwrap();
        assert_eq!(
            reparsed_flat,
            obj(vec![
                ("db_host", Value::Str("localhost".into())),
                ("db_port", Value::Str("5432".into())),
                ("empty", Value::Str(String::new())),
                ("tags", Value::Str("[\"a\",\"b\"]".into())),
                ("z", Value::Str("true".into())),
            ])
        );

        // Reject malformed ENV inputs with 1-based line numbers.
        for (bad, needle) in [
            ("=missing_key\n", "empty key"),
            ("NO_EQUALS_HERE\n", "expected 'KEY=VALUE'"),
            ("BAD KEY=1\n", "invalid key"),
            ("UNTERM=\"hello\n", "unterminated double-quoted"),
            ("UNTERM='hello\n", "unterminated single-quoted"),
            ("TRAIL=\"ok\" junk\n", "unexpected trailing"),
        ] {
            let err = parse_env(bad).unwrap_err();
            assert!(
                err.contains("ENV line 1:") && err.contains(needle),
                "bad={bad:?} err={err}"
            );
        }

        // Reject non-object roots, invalid keys, and flattened key collisions on emit.
        assert!(emit_env(&Value::Array(vec![Value::Int(1)])).is_err());
        assert!(emit_env(&obj(vec![("bad key", Value::Str("x".into()))])).is_err());
        let collision = obj(vec![
            ("a_b", Value::Str("1".into())),
            ("a", obj(vec![("b", Value::Str("2".into()))])),
        ]);
        assert!(emit_env(&collision).unwrap_err().contains("collision"));
    }

    #[test]
    fn xml_parse_emit_roundtrip_attributes_cdata_entities_repeated_tags_and_errors() {
        let xml_src = "\u{feff}\
<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\
<!-- catalog comment -->\r\n\
<!DOCTYPE catalog [ <!ENTITY ignored \"never_expanded\"> ]>\r\n\
<catalog version=\"2.0\">\r\n\
  <book id=\"b1\" lang='en'>\r\n\
    <title>Tom &amp; Jerry &lt;1&gt; &#65; &#x1F600;</title>\r\n\
    <raw><![CDATA[a < b & c > d]]></raw>\r\n\
    <note>  keep spaces  </note>\r\n\
    <empty/>\r\n\
    <tag name=\"classic\"/>\r\n\
  </book>\r\n\
  <book id=\"b2\" lang=\"de\">\r\n\
    <title>&quot;Rust&apos;s&quot; CLI</title>\r\n\
    <price currency=\"EUR\">19.99</price>\r\n\
  </book>\r\n\
</catalog>\r\n\
<?pi trailing?>\r\n\
";
        let parsed = parse_xml(xml_src).unwrap();
        let expected = obj(vec![(
            "catalog",
            obj(vec![
                ("@version", Value::Str("2.0".into())),
                (
                    "book",
                    Value::Array(vec![
                        obj(vec![
                            ("@id", Value::Str("b1".into())),
                            ("@lang", Value::Str("en".into())),
                            ("title", Value::Str("Tom & Jerry <1> A \u{1f600}".into())),
                            ("raw", Value::Str("a < b & c > d".into())),
                            ("note", Value::Str("  keep spaces  ".into())),
                            ("empty", Value::Str(String::new())),
                            ("tag", obj(vec![("@name", Value::Str("classic".into()))])),
                        ]),
                        obj(vec![
                            ("@id", Value::Str("b2".into())),
                            ("@lang", Value::Str("de".into())),
                            ("title", Value::Str("\"Rust's\" CLI".into())),
                            (
                                "price",
                                obj(vec![
                                    ("@currency", Value::Str("EUR".into())),
                                    ("#text", Value::Str("19.99".into())),
                                ]),
                            ),
                        ]),
                    ]),
                ),
            ]),
        )]);
        assert_eq!(parsed, expected);

        // XML -> JSON -> XML and XML -> YAML -> XML preserve full structure losslessly.
        let as_json = convert_data(xml_src, Format::Xml, Format::Json).unwrap();
        let back_xml = convert_data(&as_json, Format::Json, Format::Xml).unwrap();
        assert_eq!(parse_xml(&back_xml).unwrap(), expected);

        let as_yaml = convert_data(xml_src, Format::Xml, Format::Yaml).unwrap();
        let yaml_xml = convert_data(&as_yaml, Format::Yaml, Format::Xml).unwrap();
        assert_eq!(parse_xml(&yaml_xml).unwrap(), expected);

        // Compact, --indent 4, and --sort-keys options work cleanly on XML.
        let compact_sorted = DataFormatOptions {
            compact: true,
            sort_keys: true,
            indent: None,
        };
        let xml_compact = convert_data_with_options(
            r#"{"app":{"@z":"1","@a":"2","b":"two","a":"one"}}"#,
            Format::Json,
            Format::Xml,
            &compact_sorted,
        )
        .unwrap();
        assert_eq!(
            xml_compact,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?><app a=\"2\" z=\"1\"><a>one</a><b>two</b></app>\n"
        );
        let indent4 = DataFormatOptions {
            compact: false,
            sort_keys: true,
            indent: Some(4),
        };
        let xml_indent4 =
            convert_data_with_options(r#"{"z":1,"a":2}"#, Format::Json, Format::Xml, &indent4)
                .unwrap();
        assert_eq!(
            xml_indent4,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<root>\n    <a>2</a>\n    <z>1</z>\n</root>\n"
        );

        // Root array wraps cleanly into <root><item>...</item></root>.
        let arr_xml = emit_xml(&Value::Array(vec![Value::Int(1), Value::Int(2)])).unwrap();
        assert!(arr_xml.contains("<root>"));
        assert!(arr_xml.contains("<item>1</item>"));
        assert!(parse_xml(&arr_xml).is_ok());

        // Reject malformed XML, entity edge cases, and depth bombs.
        for bad in [
            "",
            "   ",
            "<a/><b/>",
            "<a><b></a></b>",
            "<a>unclosed",
            "<a x=\"1\" x=\"2\"/>",
            "<a x=\"1\"y=\"2\"/>",
            "<a x=\"bad<val\"/>",
            "<!-- unclosed",
            "<!-- bad -- comment --><a/>",
            "<a><![CDATA[unclosed</a>",
            "<a>bad ]]> text</a>",
            "<a>&unknown;</a>",
            "<a>stray & ampersand</a>",
            "<a>&#0;</a>",
            "<a>&#xD800;</a>",
            "<a>&#x110000;</a>",
            "<a>&#;</a>",
            "<a>&#xZZ;</a>",
            "<?xml unclosed",
            "<!DOCTYPE root [ > <root/>",
            "<1bad/>",
            "</a>",
        ] {
            assert!(parse_xml(bad).is_err(), "expected error for XML: {bad:?}");
        }

        let deep_xml = format!("{}ok{}", "<a>".repeat(129), "</a>".repeat(129));
        assert!(parse_xml(&deep_xml).unwrap_err().contains("nesting depth"));
    }
}
