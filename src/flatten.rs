use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::data::{
    emit_data_with_options, emit_delimited_with_options, parse_data, DataFormatOptions, Value,
};
use crate::format::{detect_format, format_from_path, Family, Format};
use crate::merge::write_file_atomic;

/// Maximum nesting depth allowed during flattening and unflattening.
pub const MAX_FLATTEN_DEPTH: usize = 128;

/// Maximum array index allowed during `unflatten` to prevent sparse-index OOM/DoS attacks.
pub const MAX_UNFLATTEN_INDEX: usize = 10_000;

/// Options controlling `flatten_value` and `flatten_file`.
#[derive(Debug, Clone)]
pub struct FlattenOptions<'a> {
    pub delimiter: &'a str,
    pub preserve_empty: bool,
    pub from_format: Option<Format>,
    pub target_format: Option<Format>,
    pub data_format: DataFormatOptions,
    pub out_path: Option<&'a Path>,
}

impl Default for FlattenOptions<'_> {
    fn default() -> Self {
        Self {
            delimiter: ".",
            preserve_empty: false,
            from_format: None,
            target_format: None,
            data_format: DataFormatOptions::default(),
            out_path: None,
        }
    }
}

/// Options controlling `unflatten_value` and `unflatten_file`.
#[derive(Debug, Clone)]
pub struct UnflattenOptions<'a> {
    pub delimiter: &'a str,
    pub no_arrays: bool,
    pub from_format: Option<Format>,
    pub target_format: Option<Format>,
    pub data_format: DataFormatOptions,
    pub out_path: Option<&'a Path>,
}

impl Default for UnflattenOptions<'_> {
    fn default() -> Self {
        Self {
            delimiter: ".",
            no_arrays: false,
            from_format: None,
            target_format: None,
            data_format: DataFormatOptions::default(),
            out_path: None,
        }
    }
}

/// Output produced by `flatten_file` / `unflatten_file` and their reader/str counterparts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlattenOutput {
    pub input_format: Format,
    pub output_format: Format,
    pub rendered: String,
    pub output_path: Option<PathBuf>,
    pub output_bytes: usize,
}

/// Parse an output format accepted by `convto flatten` (`json`, `yaml`, `toml`, `env`, `csv`, `tsv`, `ini`).
pub fn parse_flatten_output_format(raw: &str) -> Result<Format, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "json" => Ok(Format::Json),
        "yaml" | "yml" => Ok(Format::Yaml),
        "toml" => Ok(Format::Toml),
        "env" | "dotenv" => Ok(Format::Env),
        "csv" => Ok(Format::Csv),
        "tsv" => Ok(Format::Tsv),
        "ini" => Ok(Format::Ini),
        _ => Err(format!(
            "invalid output format '{raw}' for flatten (expected json, yaml, toml, env, csv, tsv, or ini)"
        )),
    }
}

/// Validate a `Format` for `convto flatten` output.
pub fn validate_flatten_output_format(fmt: Format) -> Result<Format, String> {
    if matches!(
        fmt,
        Format::Json
            | Format::Yaml
            | Format::Toml
            | Format::Env
            | Format::Csv
            | Format::Tsv
            | Format::Ini
    ) {
        Ok(fmt)
    } else {
        Err(format!(
            "unsupported output format '{fmt}' for flatten (expected json, yaml, toml, env, csv, tsv, or ini)"
        ))
    }
}

fn value_kind_name(val: &Value) -> &'static str {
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

struct FlatCollector {
    entries: Vec<(String, Value)>,
    index: HashMap<String, usize>,
}

impl FlatCollector {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::new(),
        }
    }

    fn insert(&mut self, key: String, val: Value) {
        if let Some(&pos) = self.index.get(&key) {
            self.entries[pos].1 = val;
        } else {
            let pos = self.entries.len();
            self.index.insert(key.clone(), pos);
            self.entries.push((key, val));
        }
    }
}

fn flatten_walk(
    val: &Value,
    prefix: &str,
    delimiter: &str,
    preserve_empty: bool,
    depth: usize,
    out: &mut FlatCollector,
) -> Result<(), String> {
    if depth > MAX_FLATTEN_DEPTH {
        return Err(format!(
            "flatten exceeded maximum nesting depth of {MAX_FLATTEN_DEPTH}"
        ));
    }
    match val {
        Value::Object(entries) => {
            if entries.is_empty() {
                if preserve_empty && !prefix.is_empty() {
                    out.insert(prefix.to_string(), Value::Object(Vec::new()));
                }
                return Ok(());
            }
            for (k, v) in entries {
                let next_key = if prefix.is_empty() {
                    k.clone()
                } else {
                    let mut buf = String::with_capacity(prefix.len() + delimiter.len() + k.len());
                    buf.push_str(prefix);
                    buf.push_str(delimiter);
                    buf.push_str(k);
                    buf
                };
                flatten_walk(v, &next_key, delimiter, preserve_empty, depth + 1, out)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            if items.is_empty() {
                if preserve_empty && !prefix.is_empty() {
                    out.insert(prefix.to_string(), Value::Array(Vec::new()));
                }
                return Ok(());
            }
            for (idx, item) in items.iter().enumerate() {
                let idx_str = idx.to_string();
                let next_key = if prefix.is_empty() {
                    idx_str
                } else {
                    let mut buf =
                        String::with_capacity(prefix.len() + delimiter.len() + idx_str.len());
                    buf.push_str(prefix);
                    buf.push_str(delimiter);
                    buf.push_str(&idx_str);
                    buf
                };
                flatten_walk(item, &next_key, delimiter, preserve_empty, depth + 1, out)?;
            }
            Ok(())
        }
        leaf => {
            out.insert(prefix.to_string(), leaf.clone());
            Ok(())
        }
    }
}

/// Flatten a nested `Value` (object or array root) into a flat `Value::Object`
/// using `delimiter`-separated paths.
pub fn flatten_value(val: &Value, delimiter: &str, preserve_empty: bool) -> Result<Value, String> {
    if delimiter.is_empty() {
        return Err("--delimiter must not be empty".to_string());
    }
    if !matches!(val, Value::Object(_) | Value::Array(_)) {
        return Err(format!(
            "flatten requires an object or array root (got {})",
            value_kind_name(val)
        ));
    }
    let mut out = FlatCollector::new();
    flatten_walk(val, "", delimiter, preserve_empty, 0, &mut out)?;
    Ok(Value::Object(out.entries))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SegmentKind<'a> {
    Index(usize),
    Key(&'a str),
}

fn classify_segment(seg: &str, no_arrays: bool) -> Result<SegmentKind<'_>, String> {
    if no_arrays || seg.is_empty() {
        return Ok(SegmentKind::Key(seg));
    }
    let bytes = seg.as_bytes();
    if !bytes.iter().all(u8::is_ascii_digit) {
        return Ok(SegmentKind::Key(seg));
    }
    // Leading zeros on multi-digit strings (e.g. "007", "01") stay object keys.
    if bytes.len() > 1 && bytes[0] == b'0' {
        return Ok(SegmentKind::Key(seg));
    }
    match seg.parse::<usize>() {
        Ok(idx) if idx <= MAX_UNFLATTEN_INDEX => Ok(SegmentKind::Index(idx)),
        _ => Err(format!(
            "array index '{seg}' exceeds maximum allowed index ({MAX_UNFLATTEN_INDEX}); pass --no-arrays to treat numeric segments as object keys"
        )),
    }
}

#[derive(Debug)]
enum UnflattenNode {
    Object(Vec<(String, UnflattenNode)>),
    Array(Vec<Option<UnflattenNode>>),
    Leaf(Value),
}

impl UnflattenNode {
    fn kind_label(&self) -> &'static str {
        match self {
            Self::Object(_) => "object",
            Self::Array(_) => "array",
            Self::Leaf(v) => value_kind_name(v),
        }
    }

    fn into_value(self) -> Value {
        match self {
            Self::Object(entries) => Value::Object(
                entries
                    .into_iter()
                    .map(|(k, child)| (k, child.into_value()))
                    .collect(),
            ),
            Self::Array(slots) => Value::Array(
                slots
                    .into_iter()
                    .map(|slot| slot.map(Self::into_value).unwrap_or(Value::Null))
                    .collect(),
            ),
            Self::Leaf(v) => v,
        }
    }
}

fn container_for_segment(seg: &SegmentKind<'_>) -> UnflattenNode {
    match seg {
        SegmentKind::Index(_) => UnflattenNode::Array(Vec::new()),
        SegmentKind::Key(_) => UnflattenNode::Object(Vec::new()),
    }
}

fn insert_unflatten_path(
    node: &mut UnflattenNode,
    segments: &[SegmentKind<'_>],
    leaf: Value,
    full_key: &str,
    prefix: &str,
    delimiter: &str,
) -> Result<(), String> {
    let Some((first, rest)) = segments.split_first() else {
        return Ok(());
    };

    match (node, first) {
        (UnflattenNode::Object(entries), SegmentKind::Key(key)) => {
            let next_prefix = if prefix.is_empty() {
                (*key).to_string()
            } else {
                format!("{prefix}{delimiter}{key}")
            };
            let existing_pos = entries.iter().position(|(k, _)| k == key);
            if rest.is_empty() {
                if let Some(pos) = existing_pos {
                    if !matches!(entries[pos].1, UnflattenNode::Leaf(_)) {
                        return Err(format!(
                            "structural conflict at '{next_prefix}': cannot assign value because '{next_prefix}' is already an {}",
                            entries[pos].1.kind_label()
                        ));
                    }
                    entries[pos].1 = UnflattenNode::Leaf(leaf);
                } else {
                    entries.push(((*key).to_string(), UnflattenNode::Leaf(leaf)));
                }
                Ok(())
            } else {
                let child = if let Some(pos) = existing_pos {
                    &mut entries[pos].1
                } else {
                    entries.push(((*key).to_string(), container_for_segment(&rest[0])));
                    let last = entries.len() - 1;
                    &mut entries[last].1
                };
                if matches!(child, UnflattenNode::Leaf(_)) {
                    return Err(format!(
                        "structural conflict at '{next_prefix}': cannot assign nested path '{full_key}' because '{next_prefix}' is already a {}",
                        child.kind_label()
                    ));
                }
                insert_unflatten_path(child, rest, leaf, full_key, &next_prefix, delimiter)
            }
        }
        (UnflattenNode::Array(slots), SegmentKind::Index(idx)) => {
            let idx_str = idx.to_string();
            let next_prefix = if prefix.is_empty() {
                idx_str
            } else {
                format!("{prefix}{delimiter}{idx_str}")
            };
            if slots.len() <= *idx {
                slots.resize_with(*idx + 1, || None);
            }
            if rest.is_empty() {
                if let Some(ref existing) = slots[*idx] {
                    if !matches!(existing, UnflattenNode::Leaf(_)) {
                        return Err(format!(
                            "structural conflict at '{next_prefix}': cannot assign value because '{next_prefix}' is already an {}",
                            existing.kind_label()
                        ));
                    }
                }
                slots[*idx] = Some(UnflattenNode::Leaf(leaf));
                Ok(())
            } else {
                let child = slots[*idx].get_or_insert_with(|| container_for_segment(&rest[0]));
                if matches!(child, UnflattenNode::Leaf(_)) {
                    return Err(format!(
                        "structural conflict at '{next_prefix}': cannot assign nested path '{full_key}' because '{next_prefix}' is already a {}",
                        child.kind_label()
                    ));
                }
                insert_unflatten_path(child, rest, leaf, full_key, &next_prefix, delimiter)
            }
        }
        (UnflattenNode::Object(_), SegmentKind::Index(idx)) => {
            let loc = if prefix.is_empty() { "root" } else { prefix };
            Err(format!(
                "structural conflict at '{loc}': cannot mix object keys with array index '{idx}' in '{full_key}' (pass --no-arrays to treat numeric segments as object keys)"
            ))
        }
        (UnflattenNode::Array(_), SegmentKind::Key(key)) => {
            let loc = if prefix.is_empty() { "root" } else { prefix };
            Err(format!(
                "structural conflict at '{loc}': cannot mix array indices with object key '{key}' in '{full_key}' (pass --no-arrays to treat numeric segments as object keys)"
            ))
        }
        (UnflattenNode::Leaf(existing), _) => {
            let loc = if prefix.is_empty() { "root" } else { prefix };
            Err(format!(
                "structural conflict at '{loc}': cannot assign nested path '{full_key}' because '{loc}' is already a {}",
                value_kind_name(existing)
            ))
        }
    }
}

fn extract_flat_pairs(val: &Value) -> Result<Vec<(&str, &Value)>, String> {
    match val {
        Value::Object(entries) => Ok(entries.iter().map(|(k, v)| (k.as_str(), v)).collect()),
        Value::Array(rows) => {
            let mut pairs = Vec::with_capacity(rows.len());
            for (idx, row) in rows.iter().enumerate() {
                let Value::Object(entries) = row else {
                    return Err(format!(
                        "unflatten requires an object or a CSV/TSV array of {{key, value}} rows (got {} at index {idx})",
                        value_kind_name(row)
                    ));
                };
                let key_val =
                    entries
                        .iter()
                        .rev()
                        .find_map(|(k, v)| if k == "key" { Some(v) } else { None });
                let val_val =
                    entries
                        .iter()
                        .rev()
                        .find_map(|(k, v)| if k == "value" { Some(v) } else { None });
                match (key_val, val_val) {
                    (Some(Value::Str(k)), Some(v)) => pairs.push((k.as_str(), v)),
                    _ => {
                        return Err(format!(
                            "unflatten array input requires {{key, value}} objects with string 'key' (invalid row at index {idx})"
                        ));
                    }
                }
            }
            Ok(pairs)
        }
        other => Err(format!(
            "unflatten requires an object or a CSV/TSV array of {{key, value}} rows (got {})",
            value_kind_name(other)
        )),
    }
}

/// Reconstruct a nested `Value` (objects and arrays) from a flat delimited `Value::Object`
/// (or a `[{"key": "...", "value": ...}]` array emitted by `convto flatten --format csv|tsv`).
pub fn unflatten_value(val: &Value, delimiter: &str, no_arrays: bool) -> Result<Value, String> {
    if delimiter.is_empty() {
        return Err("--delimiter must not be empty".to_string());
    }
    let pairs = extract_flat_pairs(val)?;
    if pairs.is_empty() {
        return Ok(Value::Object(Vec::new()));
    }

    let mut parsed_paths: Vec<(&str, Vec<SegmentKind<'_>>, &Value)> =
        Vec::with_capacity(pairs.len());
    for (key, leaf) in pairs {
        let mut segments = Vec::new();
        for raw_seg in key.split(delimiter) {
            if segments.len() >= MAX_FLATTEN_DEPTH {
                return Err(format!(
                    "unflatten path '{key}' exceeds maximum nesting depth of {MAX_FLATTEN_DEPTH}"
                ));
            }
            segments.push(classify_segment(raw_seg, no_arrays)?);
        }
        parsed_paths.push((key, segments, leaf));
    }

    let mut root = container_for_segment(&parsed_paths[0].1[0]);
    for (full_key, segments, leaf) in parsed_paths {
        insert_unflatten_path(&mut root, &segments, leaf.clone(), full_key, "", delimiter)?;
    }

    Ok(root.into_value())
}

fn render_flattened(
    flat: &Value,
    output_format: Format,
    data_format: &DataFormatOptions,
) -> Result<String, String> {
    match output_format {
        Format::Csv | Format::Tsv => {
            let delim = if output_format == Format::Csv {
                ','
            } else {
                '\t'
            };
            let Value::Object(entries) = flat else {
                return Err("flattened output must be an object".to_string());
            };
            if entries.is_empty() {
                return Ok(format!("key{delim}value\n"));
            }
            let mut pairs: Vec<(&String, &Value)> = entries.iter().map(|(k, v)| (k, v)).collect();
            if data_format.sort_keys {
                pairs.sort_by_key(|(a, _)| *a);
            }
            let rows = Value::Array(
                pairs
                    .into_iter()
                    .map(|(k, v)| {
                        Value::Object(vec![
                            ("key".to_string(), Value::Str(k.clone())),
                            ("value".to_string(), v.clone()),
                        ])
                    })
                    .collect(),
            );
            emit_delimited_with_options(
                &rows,
                delim,
                &DataFormatOptions {
                    compact: data_format.compact,
                    sort_keys: false,
                    indent: data_format.indent,
                },
            )
        }
        other => emit_data_with_options(flat, other, data_format),
    }
}

fn resolve_flatten_output_format(opts: &FlattenOptions<'_>) -> Result<Format, String> {
    if let Some(fmt) = opts.target_format {
        return validate_flatten_output_format(fmt);
    }
    if let Some(dest) = opts.out_path {
        if let Some(ext_fmt) = format_from_path(dest) {
            return validate_flatten_output_format(ext_fmt);
        }
    }
    Ok(Format::Json)
}

fn resolve_unflatten_output_format(opts: &UnflattenOptions<'_>) -> Result<Format, String> {
    if let Some(fmt) = opts.target_format {
        if fmt.family() != Family::Data {
            return Err(format!(
                "unsupported output format '{fmt}' ({}) for unflatten (expected json, jsonl, yaml, toml, ini, env, xml, csv, or tsv)",
                fmt.family()
            ));
        }
        return Ok(fmt);
    }
    if let Some(dest) = opts.out_path {
        if let Some(ext_fmt) = format_from_path(dest) {
            if ext_fmt.family() != Family::Data {
                return Err(format!(
                    "unsupported output file extension '{ext_fmt}' ({}) for unflatten (expected json, jsonl, yaml, toml, ini, env, xml, csv, or tsv)",
                    ext_fmt.family()
                ));
            }
            return Ok(ext_fmt);
        }
    }
    Ok(Format::Json)
}

/// Flatten structured data already loaded as text in format `fmt`.
pub fn flatten_from_str(
    input: &str,
    fmt: Format,
    opts: &FlattenOptions<'_>,
) -> Result<FlattenOutput, String> {
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid format '{fmt}' ({}): flatten supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let output_format = resolve_flatten_output_format(opts)?;
    let parsed =
        parse_data(input, fmt).map_err(|e| format!("Failed to parse input as {fmt}: {e}"))?;
    let flattened = flatten_value(&parsed, opts.delimiter, opts.preserve_empty)?;
    let rendered = render_flattened(&flattened, output_format, &opts.data_format)?;
    let output_bytes = rendered.len();
    let output_path = if let Some(dest) = opts.out_path {
        write_file_atomic(dest, &rendered)?;
        Some(dest.to_path_buf())
    } else {
        None
    };
    Ok(FlattenOutput {
        input_format: fmt,
        output_format,
        rendered,
        output_path,
        output_bytes,
    })
}

/// Read structured data from `reader` (e.g. stdin) and flatten it.
pub fn flatten_from_reader<R: Read>(
    mut reader: R,
    opts: &FlattenOptions<'_>,
) -> Result<FlattenOutput, String> {
    let fmt = opts.from_format.unwrap_or(Format::Json);
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid --from format '{fmt}' ({}): flatten supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| format!("Failed to read stdin: {e}"))?;
    flatten_from_str(&text, fmt, opts)
}

/// Read a structured data file on disk (or stdin when `path == "-"`) and flatten it.
pub fn flatten_file(path: &Path, opts: &FlattenOptions<'_>) -> Result<FlattenOutput, String> {
    if path == Path::new("-") {
        return flatten_from_reader(std::io::stdin().lock(), opts);
    }
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!("Cannot flatten directory: {}", path.display()));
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
    flatten_from_str(&text, fmt, opts).map_err(|e| {
        if let Some(rest) = e.strip_prefix("Failed to parse input as ") {
            format!("Failed to parse {} as {rest}", path.display())
        } else {
            e
        }
    })
}

/// Unflatten structured data already loaded as text in format `fmt`.
pub fn unflatten_from_str(
    input: &str,
    fmt: Format,
    opts: &UnflattenOptions<'_>,
) -> Result<FlattenOutput, String> {
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid format '{fmt}' ({}): unflatten supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let output_format = resolve_unflatten_output_format(opts)?;
    let parsed =
        parse_data(input, fmt).map_err(|e| format!("Failed to parse input as {fmt}: {e}"))?;
    let nested = unflatten_value(&parsed, opts.delimiter, opts.no_arrays)?;
    let rendered = emit_data_with_options(&nested, output_format, &opts.data_format)?;
    let output_bytes = rendered.len();
    let output_path = if let Some(dest) = opts.out_path {
        write_file_atomic(dest, &rendered)?;
        Some(dest.to_path_buf())
    } else {
        None
    };
    Ok(FlattenOutput {
        input_format: fmt,
        output_format,
        rendered,
        output_path,
        output_bytes,
    })
}

/// Read flat structured data from `reader` (e.g. stdin) and unflatten it.
pub fn unflatten_from_reader<R: Read>(
    mut reader: R,
    opts: &UnflattenOptions<'_>,
) -> Result<FlattenOutput, String> {
    let fmt = opts.from_format.unwrap_or(Format::Json);
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid --from format '{fmt}' ({}): unflatten supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| format!("Failed to read stdin: {e}"))?;
    unflatten_from_str(&text, fmt, opts)
}

/// Read a flat structured data file on disk (or stdin when `path == "-"`) and unflatten it.
pub fn unflatten_file(path: &Path, opts: &UnflattenOptions<'_>) -> Result<FlattenOutput, String> {
    if path == Path::new("-") {
        return unflatten_from_reader(std::io::stdin().lock(), opts);
    }
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!("Cannot unflatten directory: {}", path.display()));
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
    unflatten_from_str(&text, fmt, opts).map_err(|e| {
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
    use crate::data::{parse_env, parse_json, parse_toml, parse_yaml};

    #[test]
    fn flattens_and_unflattens_nested_objects_arrays_and_empty_containers() {
        let nested = parse_json(
            r#"{
              "server": {
                "host": "localhost",
                "ports": [8080, 8443],
                "tls": {"enabled": true, "note": null}
              },
              "matrix": [[1, 2], [3, 4]],
              "users": [
                {"name": "alice", "roles": ["admin", "dev"]},
                {"name": "bob",   "roles": ["viewer"]}
              ]
            }"#,
        )
        .unwrap();

        let flat = flatten_value(&nested, ".", false).unwrap();
        let expected_flat = parse_json(
            r#"{
              "server.host": "localhost",
              "server.ports.0": 8080,
              "server.ports.1": 8443,
              "server.tls.enabled": true,
              "server.tls.note": null,
              "matrix.0.0": 1,
              "matrix.0.1": 2,
              "matrix.1.0": 3,
              "matrix.1.1": 4,
              "users.0.name": "alice",
              "users.0.roles.0": "admin",
              "users.0.roles.1": "dev",
              "users.1.name": "bob",
              "users.1.roles.0": "viewer"
            }"#,
        )
        .unwrap();
        assert_eq!(flat, expected_flat);

        // 100% exact round-trip back to nested structure.
        let roundtrip = unflatten_value(&flat, ".", false).unwrap();
        assert_eq!(roundtrip, nested);

        // Custom delimiter round-trip (e.g. keys containing literal dots).
        let dotted_keys = parse_json(r#"{"a.b": {"c.d": [10, 20]}}"#).unwrap();
        let flat_slash = flatten_value(&dotted_keys, "/", false).unwrap();
        assert_eq!(
            flat_slash,
            parse_json(r#"{"a.b/c.d/0": 10, "a.b/c.d/1": 20}"#).unwrap()
        );
        assert_eq!(
            unflatten_value(&flat_slash, "/", false).unwrap(),
            dotted_keys
        );

        // --preserve-empty retains empty objects and empty arrays for exact round-trip.
        let with_empties =
            parse_json(r#"{"keep": 1, "empty_obj": {}, "nested": {"empty_arr": []}}"#).unwrap();
        let flat_drop = flatten_value(&with_empties, ".", false).unwrap();
        assert_eq!(flat_drop, parse_json(r#"{"keep": 1}"#).unwrap());

        let flat_keep = flatten_value(&with_empties, ".", true).unwrap();
        assert_eq!(
            flat_keep,
            parse_json(r#"{"keep": 1, "empty_obj": {}, "nested.empty_arr": []}"#).unwrap()
        );
        assert_eq!(
            unflatten_value(&flat_keep, ".", false).unwrap(),
            with_empties
        );

        // Top-level array flattens to numeric keys and unflattens back to a top-level array.
        let root_arr = parse_json(r#"[{"id": 1}, {"id": 2}]"#).unwrap();
        let flat_arr = flatten_value(&root_arr, ".", false).unwrap();
        assert_eq!(flat_arr, parse_json(r#"{"0.id": 1, "1.id": 2}"#).unwrap());
        assert_eq!(unflatten_value(&flat_arr, ".", false).unwrap(), root_arr);

        // --no-arrays treats numeric segments as object keys instead of array indices.
        let no_arr = unflatten_value(&flat_arr, ".", true).unwrap();
        assert_eq!(
            no_arr,
            parse_json(r#"{"0": {"id": 1}, "1": {"id": 2}}"#).unwrap()
        );

        // Leading-zero numeric segments stay object keys (e.g. ZIP codes / IDs).
        let zip_flat = parse_json(r#"{"zips.00123": "ny"}"#).unwrap();
        assert_eq!(
            unflatten_value(&zip_flat, ".", false).unwrap(),
            parse_json(r#"{"zips": {"00123": "ny"}}"#).unwrap()
        );
    }

    #[test]
    fn renders_csv_tsv_env_yaml_toml_ini_and_roundtrips_csv_rows() {
        let input = r#"{"db":{"host":"localhost","port":5432},"ports":[80,443]}"#;

        let csv_out = flatten_from_str(
            input,
            Format::Json,
            &FlattenOptions {
                target_format: Some(Format::Csv),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            csv_out.rendered,
            "key,value\ndb.host,localhost\ndb.port,5432\nports.0,80\nports.1,443\n"
        );

        // Unflattening CSV key,value rows reconstructs the nested object/array cleanly.
        let from_csv =
            unflatten_from_str(&csv_out.rendered, Format::Csv, &UnflattenOptions::default())
                .unwrap();
        assert_eq!(
            parse_json(&from_csv.rendered).unwrap(),
            parse_json(r#"{"db":{"host":"localhost","port":"5432"},"ports":["80","443"]}"#)
                .unwrap()
        );

        let env_out = flatten_from_str(
            input,
            Format::Json,
            &FlattenOptions {
                delimiter: "_",
                target_format: Some(Format::Env),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            parse_env(&env_out.rendered).unwrap(),
            parse_json(
                r#"{"db_host":"localhost","db_port":"5432","ports_0":"80","ports_1":"443"}"#
            )
            .unwrap()
        );

        let yaml_out = flatten_from_str(
            input,
            Format::Json,
            &FlattenOptions {
                target_format: Some(Format::Yaml),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(parse_yaml(&yaml_out.rendered).is_ok());

        let toml_out = flatten_from_str(
            input,
            Format::Json,
            &FlattenOptions {
                target_format: Some(Format::Toml),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(parse_toml(&toml_out.rendered).is_ok());

        let ini_out = flatten_from_str(
            input,
            Format::Json,
            &FlattenOptions {
                target_format: Some(Format::Ini),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(ini_out.rendered.contains("db.host = localhost"));

        // Empty object flattened to CSV still emits the key,value header.
        let empty_csv = flatten_from_str(
            "{}",
            Format::Json,
            &FlattenOptions {
                target_format: Some(Format::Csv),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(empty_csv.rendered, "key,value\n");
    }

    #[test]
    fn rejects_empty_delimiter_conflicts_depth_bombs_and_dos_array_indices() {
        let obj = parse_json(r#"{"a": 1}"#).unwrap();
        assert!(flatten_value(&obj, "", false).is_err());
        assert!(unflatten_value(&obj, "", false).is_err());
        assert!(flatten_value(&Value::Int(1), ".", false).is_err());
        assert!(unflatten_value(&Value::Int(1), ".", false).is_err());

        // Scalar vs object conflict (both orderings).
        let c1 = parse_json(r#"{"a": 1, "a.b": 2}"#).unwrap();
        let e1 = unflatten_value(&c1, ".", false).unwrap_err();
        assert!(e1.contains("structural conflict"), "unexpected: {e1}");

        let c2 = parse_json(r#"{"a.b": 2, "a": 1}"#).unwrap();
        let e2 = unflatten_value(&c2, ".", false).unwrap_err();
        assert!(e2.contains("structural conflict"), "unexpected: {e2}");

        // Mixed array index and object key at same level.
        let c3 = parse_json(r#"{"a.0": 1, "a.b": 2}"#).unwrap();
        let e3 = unflatten_value(&c3, ".", false).unwrap_err();
        assert!(e3.contains("structural conflict"), "unexpected: {e3}");

        let c4 = parse_json(r#"{"a.b": 2, "a.0": 1}"#).unwrap();
        let e4 = unflatten_value(&c4, ".", false).unwrap_err();
        assert!(e4.contains("structural conflict"), "unexpected: {e4}");

        // Excessive array index DoS guard (MAX_UNFLATTEN_INDEX = 10_000).
        let dos = parse_json(r#"{"a.10001": 1}"#).unwrap();
        let e_dos = unflatten_value(&dos, ".", false).unwrap_err();
        assert!(
            e_dos.contains("exceeds maximum allowed index"),
            "unexpected: {e_dos}"
        );
        // Same key succeeds safely with --no-arrays!
        assert_eq!(
            unflatten_value(&dos, ".", true).unwrap(),
            parse_json(r#"{"a": {"10001": 1}}"#).unwrap()
        );

        // Depth bomb guards on both flatten and unflatten.
        let mut deep = Value::Int(1);
        for _ in 0..=MAX_FLATTEN_DEPTH {
            deep = Value::Object(vec![("a".to_string(), deep)]);
        }
        assert!(flatten_value(&deep, ".", false)
            .unwrap_err()
            .contains("maximum nesting depth"));

        let deep_key = vec!["a"; MAX_FLATTEN_DEPTH + 2].join(".");
        let deep_flat = Value::Object(vec![(deep_key, Value::Int(1))]);
        assert!(unflatten_value(&deep_flat, ".", false)
            .unwrap_err()
            .contains("maximum nesting depth"));
    }
}
