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

pub fn convert_data(input: &str, from: Format, to: Format) -> Result<String, String> {
    let val = match from {
        Format::Json => parse_json(input)?,
        Format::Yaml => parse_yaml(input)?,
        Format::Toml => parse_toml(input)?,
        Format::Csv => parse_delimited(input, ',')?,
        Format::Tsv => parse_delimited(input, '\t')?,
        _ => return Err(format!("Unsupported structured data input format: {from}")),
    };
    match to {
        Format::Json => Ok(emit_json(&val)),
        Format::Yaml => Ok(emit_yaml(&val)),
        Format::Toml => emit_toml(&val),
        Format::Csv => emit_delimited(&val, ','),
        Format::Tsv => emit_delimited(&val, '\t'),
        _ => Err(format!("Unsupported structured data output format: {to}")),
    }
}

// ============================================================================
// JSON (RFC 8259)
// ============================================================================

const MAX_NESTING_DEPTH: usize = 128;

struct JsonParser<'a> {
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
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "JSON: unterminated escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xd800..=0xdbff).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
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
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| "JSON: invalid unicode escape".to_string())?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(format!("JSON: invalid escape \\{}", esc as char)),
                }
            } else if b < 0x20 {
                return Err(format!(
                    "JSON: unescaped control character at offset {}",
                    self.pos
                ));
            } else {
                let s = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| "JSON: invalid UTF-8".to_string())?;
                let ch = s.chars().next().unwrap();
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("JSON: unterminated string".to_string())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "JSON: truncated \\u escape".to_string())?;
        let text = std::str::from_utf8(slice).map_err(|_| "JSON: invalid hex".to_string())?;
        let v = u16::from_str_radix(text, 16)
            .map_err(|_| format!("JSON: invalid hex escape {text}"))?;
        self.pos += 4;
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
        let text = std::str::from_utf8(&self.bytes[start..self.pos]).unwrap();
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
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Object(entries));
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
            set_key(&mut entries, key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Object(entries));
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
    let mut out = String::new();
    write_json(val, 0, true, &mut out);
    out.push('\n');
    out
}

fn emit_json_compact(val: &Value) -> String {
    let mut out = String::new();
    write_json(val, 0, false, &mut out);
    out
}

fn write_json(val: &Value, indent: usize, pretty: bool, out: &mut String) {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => {
            if f.is_finite() {
                let s = f.to_string();
                out.push_str(&s);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    out.push_str(".0");
                }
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
                    push_spaces(out, indent + 2);
                }
                write_json(item, indent + 2, pretty, out);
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
                    push_spaces(out, indent + 2);
                }
                write_json_str(k, out);
                out.push_str(if pretty { ": " } else { ":" });
                write_json(v, indent + 2, pretty, out);
            }
            if pretty {
                out.push('\n');
                push_spaces(out, indent);
            }
            out.push('}');
        }
    }
}

fn write_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{007f}' => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

// ============================================================================
// YAML (clean block + flow subset)
// ============================================================================

#[derive(Debug, Clone)]
struct YamlLine {
    indent: usize,
    text: String,
    lineno: usize,
}

pub fn parse_yaml(input: &str) -> Result<Value, String> {
    let raw_text = input.trim_start_matches('\u{feff}');
    if raw_text.trim().is_empty() {
        return Ok(Value::Object(Vec::new()));
    }

    let mut lines = Vec::new();
    let mut is_flow_root = false;
    for (idx, raw) in raw_text.lines().enumerate() {
        let stripped = strip_yaml_comment(raw);
        let t = stripped.trim_end();
        let trimmed_line = t.trim();
        if trimmed_line.is_empty() || trimmed_line == "---" || trimmed_line == "..." {
            continue;
        }
        if lines.is_empty() && (trimmed_line.starts_with('{') || trimmed_line.starts_with('[')) {
            is_flow_root = true;
        }
        if is_flow_root {
            lines.push(YamlLine {
                indent: 0,
                text: trimmed_line.to_string(),
                lineno: idx + 1,
            });
            continue;
        }
        let indent = t.bytes().take_while(|&b| b == b' ').count();
        if t[indent..].starts_with('\t') {
            return Err(format!(
                "YAML line {}: tabs are not allowed for indentation",
                idx + 1
            ));
        }
        lines.push(YamlLine {
            indent,
            text: t[indent..].to_string(),
            lineno: idx + 1,
        });
    }
    if lines.is_empty() {
        return Ok(Value::Object(Vec::new()));
    }
    if is_flow_root {
        let joined = lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        return parse_yaml_flow(&joined);
    }
    let mut pos = 0;
    let base_indent = lines[0].indent;
    parse_yaml_block(&lines, &mut pos, base_indent)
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

fn parse_yaml_block(lines: &[YamlLine], pos: &mut usize, indent: usize) -> Result<Value, String> {
    if *pos >= lines.len() {
        return Ok(Value::Null);
    }
    let first = &lines[*pos];
    if first.text == "-" || first.text.starts_with("- ") {
        parse_yaml_seq(lines, pos, indent)
    } else if split_yaml_kv(&first.text).is_some() {
        parse_yaml_map(lines, pos, indent)
    } else {
        *pos += 1;
        parse_yaml_scalar(&first.text)
    }
}

fn parse_yaml_seq(lines: &[YamlLine], pos: &mut usize, indent: usize) -> Result<Value, String> {
    let mut out = Vec::new();
    while *pos < lines.len() {
        let line = &lines[*pos];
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
        *pos += 1;
        if rest.is_empty() {
            if *pos < lines.len() && lines[*pos].indent > indent {
                let child_indent = lines[*pos].indent;
                out.push(parse_yaml_block(lines, pos, child_indent)?);
            } else {
                out.push(Value::Null);
            }
        } else if let Some((k, v)) = split_yaml_kv(rest) {
            let mut entries = Vec::new();
            let first_val = if v.is_empty() {
                if *pos < lines.len() && lines[*pos].indent > item_indent {
                    let child_indent = lines[*pos].indent;
                    parse_yaml_block(lines, pos, child_indent)?
                } else {
                    Value::Null
                }
            } else {
                parse_yaml_inline_value(v)?
            };
            set_key(&mut entries, k, first_val);
            while *pos < lines.len() && lines[*pos].indent >= item_indent {
                if lines[*pos].indent > item_indent {
                    return Err(format!(
                        "YAML line {}: unexpected indentation in sequence map",
                        lines[*pos].lineno
                    ));
                }
                if lines[*pos].text == "-" || lines[*pos].text.starts_with("- ") {
                    break;
                }
                let next_line = &lines[*pos];
                let (nk, nv) = split_yaml_kv(&next_line.text).ok_or_else(|| {
                    format!("YAML line {}: expected key: value", next_line.lineno)
                })?;
                *pos += 1;
                let nval = if nv.is_empty() {
                    if *pos < lines.len() && lines[*pos].indent > item_indent {
                        let child_indent = lines[*pos].indent;
                        parse_yaml_block(lines, pos, child_indent)?
                    } else {
                        Value::Null
                    }
                } else {
                    parse_yaml_inline_value(nv)?
                };
                set_key(&mut entries, nk, nval);
            }
            out.push(Value::Object(entries));
        } else {
            out.push(parse_yaml_inline_value(rest)?);
        }
    }
    Ok(Value::Array(out))
}

fn parse_yaml_map(lines: &[YamlLine], pos: &mut usize, indent: usize) -> Result<Value, String> {
    let mut entries = Vec::new();
    while *pos < lines.len() {
        let line = &lines[*pos];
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
        let (key, rest) = split_yaml_kv(&line.text)
            .ok_or_else(|| format!("YAML line {}: expected 'key: value'", line.lineno))?;
        *pos += 1;
        let val = if rest.is_empty() {
            if *pos < lines.len()
                && (lines[*pos].indent > indent
                    || (lines[*pos].indent == indent
                        && (lines[*pos].text == "-" || lines[*pos].text.starts_with("- "))))
            {
                let child_indent = lines[*pos].indent;
                parse_yaml_block(lines, pos, child_indent)?
            } else {
                Value::Null
            }
        } else {
            parse_yaml_inline_value(rest)?
        };
        set_key(&mut entries, key, val);
    }
    Ok(Value::Object(entries))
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

fn parse_yaml_inline_value(text: &str) -> Result<Value, String> {
    parse_yaml_inline_value_depth(text, 0)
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
        let mut entries = Vec::new();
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
            set_key(&mut entries, k, val);
        }
        return Ok(Value::Object(entries));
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
            Ok(Value::Str(t.to_string()))
        }
    }
}

pub fn emit_yaml(val: &Value) -> String {
    let mut out = String::new();
    write_yaml(val, 0, &mut out);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

fn write_yaml(val: &Value, indent: usize, out: &mut String) {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => {
            if f.is_finite() {
                let s = f.to_string();
                out.push_str(&s);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    out.push_str(".0");
                }
            } else {
                out.push_str("null");
            }
        }
        Value::Str(s) => write_yaml_str(s, out),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push('\n');
                    push_spaces(out, indent);
                }
                match item {
                    Value::Object(entries) if !entries.is_empty() => {
                        out.push_str("- ");
                        write_yaml_map(entries, indent + 2, true, out);
                    }
                    Value::Array(sub) if !sub.is_empty() => {
                        out.push_str("-\n");
                        push_spaces(out, indent + 2);
                        write_yaml(item, indent + 2, out);
                    }
                    _ => {
                        out.push_str("- ");
                        write_yaml(item, indent + 2, out);
                    }
                }
            }
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            write_yaml_map(entries, indent, false, out);
        }
    }
}

fn write_yaml_map(
    entries: &[(String, Value)],
    indent: usize,
    inline_first: bool,
    out: &mut String,
) {
    for (idx, (k, v)) in entries.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
            push_spaces(out, indent);
        } else if !inline_first {
            // caller already indented
        }
        write_yaml_key(k, out);
        out.push(':');
        match v {
            Value::Array(items) if !items.is_empty() => {
                out.push('\n');
                push_spaces(out, indent + 2);
                write_yaml(v, indent + 2, out);
            }
            Value::Object(sub) if !sub.is_empty() => {
                out.push('\n');
                push_spaces(out, indent + 2);
                write_yaml(v, indent + 2, out);
            }
            _ => {
                out.push(' ');
                write_yaml(v, indent + 2, out);
            }
        }
    }
}

fn write_yaml_key(k: &str, out: &mut String) {
    if !k.is_empty()
        && k.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
        && !matches!(
            k,
            "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "True" | "False" | "Null"
        )
        && k.parse::<f64>().is_err()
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
        )
        || s.parse::<i64>().is_ok()
        || s.parse::<f64>().is_ok();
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
                items.push(parse_toml_value(p)?);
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
                let v = parse_toml_value(&p[eq + 1..])?;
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
    let entries = match val {
        Value::Object(entries) => entries.clone(),
        Value::Array(_) => vec![("items".to_string(), val.clone())],
        _ => return Err("TOML requires an object/table root (or array of tables)".to_string()),
    };
    let mut out = String::new();
    write_toml_table(&[], &entries, &mut out)?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn write_toml_table(
    prefix: &[String],
    entries: &[(String, Value)],
    out: &mut String,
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
                write_toml_key(k, out);
                out.push_str(" = ");
                write_toml_inline_val(v, out)?;
                out.push('\n');
            }
        }
    }
    // Pass 2: nested tables and arrays of tables.
    for (k, v) in entries {
        let mut path = prefix.to_vec();
        path.push(k.clone());
        match v {
            Value::Object(sub) => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                out.push('[');
                write_toml_path(&path, out);
                out.push_str("]\n");
                write_toml_table(&path, sub, out)?;
            }
            Value::Array(items)
                if !items.is_empty() && items.iter().all(|x| matches!(x, Value::Object(_))) =>
            {
                for item in items {
                    if let Value::Object(sub) = item {
                        if !out.is_empty() && !out.ends_with("\n\n") {
                            out.push('\n');
                        }
                        out.push_str("[[");
                        write_toml_path(&path, out);
                        out.push_str("]]\n");
                        write_toml_table(&path, sub, out)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn write_toml_path(path: &[String], out: &mut String) {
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

fn write_toml_inline_val(val: &Value, out: &mut String) -> Result<(), String> {
    match val {
        Value::Null => return Err("TOML does not support null values inside arrays".to_string()),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => {
            if !f.is_finite() {
                return Err("TOML does not support non-finite float values".to_string());
            }
            let s = f.to_string();
            out.push_str(&s);
            if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                out.push_str(".0");
            }
        }
        Value::Str(s) => write_json_str(s, out),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_toml_inline_val(item, out)?;
            }
            out.push(']');
        }
        Value::Object(entries) => {
            out.push_str("{ ");
            let mut first = true;
            for (k, v) in entries {
                if matches!(v, Value::Null) {
                    continue;
                }
                if !first {
                    out.push_str(", ");
                }
                first = false;
                write_toml_key(k, out);
                out.push_str(" = ");
                write_toml_inline_val(v, out)?;
            }
            out.push_str(" }");
        }
    }
    Ok(())
}

// ============================================================================
// CSV / TSV (RFC 4180)
// ============================================================================

pub fn parse_delimited(input: &str, delim: char) -> Result<Value, String> {
    let text = input.trim_start_matches('\u{feff}');
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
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
        } else if ch == delim {
            row.push(std::mem::take(&mut field));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut field));
            if !(row.len() == 1 && row[0].is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else if ch == '\n' {
            row.push(std::mem::take(&mut field));
            if !(row.len() == 1 && row[0].is_empty()) {
                rows.push(std::mem::take(&mut row));
            } else {
                row.clear();
            }
        } else {
            field.push(ch);
        }
    }
    if in_quotes {
        return Err("CSV/TSV: unterminated quoted field".to_string());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    if rows.is_empty() {
        return Ok(Value::Array(Vec::new()));
    }
    let headers = rows[0].clone();
    let mut out = Vec::with_capacity(rows.len().saturating_sub(1));
    for r in rows.into_iter().skip(1) {
        let mut obj = Vec::with_capacity(headers.len());
        for (i, h) in headers.iter().enumerate() {
            let cell = r.get(i).cloned().unwrap_or_default();
            obj.push((h.clone(), Value::Str(cell)));
        }
        out.push(Value::Object(obj));
    }
    Ok(Value::Array(out))
}

pub fn emit_delimited(val: &Value, delim: char) -> Result<String, String> {
    let rows: Vec<Vec<(String, Value)>> = match val {
        Value::Array(items) => {
            if items.is_empty() {
                return Ok(String::new());
            }
            let mut objs = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Value::Object(map) => objs.push(map.clone()),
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
                        return emit_delimited(&map[0].1, delim);
                    }
                }
            }
            vec![map.clone()]
        }
        _ => return Err("CSV/TSV output requires an object or array of objects".to_string()),
    };

    let mut headers: Vec<String> = Vec::new();
    for obj in &rows {
        for (k, _) in obj {
            if !headers.contains(k) {
                headers.push(k.clone());
            }
        }
    }

    let mut out = String::new();
    write_delim_row(headers.iter().map(|s| s.as_str()), delim, &mut out);
    for obj in &rows {
        let cells: Vec<String> = headers
            .iter()
            .map(|h| match obj.iter().find(|(k, _)| k == h).map(|(_, v)| v) {
                None | Some(Value::Null) => String::new(),
                Some(Value::Str(s)) => s.clone(),
                Some(Value::Bool(b)) => b.to_string(),
                Some(Value::Int(i)) => i.to_string(),
                Some(Value::Float(f)) => f.to_string(),
                Some(other) => emit_json_compact(other),
            })
            .collect();
        write_delim_row(cells.iter().map(|s| s.as_str()), delim, &mut out);
    }
    Ok(out)
}

fn write_delim_row<'a>(cells: impl Iterator<Item = &'a str>, delim: char, out: &mut String) {
    for (i, cell) in cells.enumerate() {
        if i > 0 {
            out.push(delim);
        }
        if cell.contains(delim) || cell.contains('"') || cell.contains('\n') || cell.contains('\r')
        {
            out.push('"');
            for ch in cell.chars() {
                if ch == '"' {
                    out.push_str("\"\"");
                } else {
                    out.push(ch);
                }
            }
            out.push('"');
        } else {
            out.push_str(cell);
        }
    }
    out.push('\n');
}

// ============================================================================
// Helpers
// ============================================================================

fn set_key(entries: &mut Vec<(String, Value)>, key: String, val: Value) {
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == &key) {
        *existing = val;
    } else {
        entries.push((key, val));
    }
}

fn push_spaces(out: &mut String, count: usize) {
    for _ in 0..count {
        out.push(' ');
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
}
