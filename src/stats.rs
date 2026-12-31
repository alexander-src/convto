use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{
    emit_json_with_options, for_each_delimited_row, for_each_jsonl_value, parse_data,
    DataFormatOptions, Value,
};
use crate::format::{detect_format, Family, Format};
use crate::shrink::format_bytes;

const MAX_UNIQUE_TRACKED: usize = 100_000;

/// Exact numeric summary computed for purely numeric (`int` or `float`) columns/fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NumericSummary {
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub median: f64,
}

/// Summary statistics for a single column (tabular arrays) or top-level key (objects).
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnStats {
    pub name: String,
    pub inferred_type: &'static str,
    pub non_null: usize,
    pub null_count: usize,
    pub unique_count: usize,
    pub unique_capped: bool,
    pub numeric: Option<NumericSummary>,
}

/// Complete schema and numeric summary for a structured data file.
#[derive(Debug, Clone, PartialEq)]
pub struct FileStats {
    pub path: PathBuf,
    pub format: Format,
    pub bytes: u64,
    pub root_kind: &'static str,
    pub record_count: Option<usize>,
    pub key_count: Option<usize>,
    pub max_depth: usize,
    pub columns: Vec<ColumnStats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeenKind {
    Bool,
    Int,
    Float,
    Str,
}

struct ColumnAccumulator {
    name: String,
    non_null: usize,
    null_count: usize,
    has_bool: bool,
    has_int: bool,
    has_float: bool,
    has_str: bool,
    has_array: bool,
    has_object: bool,
    unique_count: usize,
    unique_capped: bool,
    unique_bools: u8,
    unique_ints: HashSet<i64>,
    unique_floats: HashSet<u64>,
    unique_strs: HashSet<String>,
    unique_csv_nums: HashSet<String>,
    unique_complex: HashSet<String>,
    nums: Vec<f64>,
}

impl ColumnAccumulator {
    fn new(name: String) -> Self {
        Self {
            name,
            non_null: 0,
            null_count: 0,
            has_bool: false,
            has_int: false,
            has_float: false,
            has_str: false,
            has_array: false,
            has_object: false,
            unique_count: 0,
            unique_capped: false,
            unique_bools: 0,
            unique_ints: HashSet::new(),
            unique_floats: HashSet::new(),
            unique_strs: HashSet::new(),
            unique_csv_nums: HashSet::new(),
            unique_complex: HashSet::new(),
            nums: Vec::new(),
        }
    }

    #[inline]
    fn record_unique_bool(&mut self, b: bool) {
        let bit = if b { 2u8 } else { 1u8 };
        if (self.unique_bools & bit) != 0 {
            return;
        }
        if self.unique_count >= MAX_UNIQUE_TRACKED {
            self.unique_capped = true;
            return;
        }
        self.unique_bools |= bit;
        self.unique_count += 1;
    }

    #[inline]
    fn record_unique_int(&mut self, i: i64) {
        if self.unique_ints.contains(&i) {
            return;
        }
        if self.unique_count >= MAX_UNIQUE_TRACKED {
            self.unique_capped = true;
            return;
        }
        self.unique_ints.insert(i);
        self.unique_count += 1;
    }

    #[inline]
    fn record_unique_float(&mut self, f: f64) {
        let bits = if f.is_nan() {
            f64::NAN.to_bits()
        } else {
            f.to_bits()
        };
        if self.unique_floats.contains(&bits) {
            return;
        }
        if self.unique_count >= MAX_UNIQUE_TRACKED {
            self.unique_capped = true;
            return;
        }
        self.unique_floats.insert(bits);
        self.unique_count += 1;
    }

    #[inline]
    fn record_unique_str(&mut self, s: &str) {
        if self.unique_strs.contains(s) {
            return;
        }
        if self.unique_count >= MAX_UNIQUE_TRACKED {
            self.unique_capped = true;
            return;
        }
        self.unique_strs.insert(s.to_owned());
        self.unique_count += 1;
    }

    #[inline]
    fn record_unique_csv_num(&mut self, s: &str) {
        if self.unique_csv_nums.contains(s) {
            return;
        }
        if self.unique_count >= MAX_UNIQUE_TRACKED {
            self.unique_capped = true;
            return;
        }
        self.unique_csv_nums.insert(s.to_owned());
        self.unique_count += 1;
    }

    fn record_unique_complex(&mut self, token: String) {
        if self.unique_complex.contains(&token) {
            return;
        }
        if self.unique_count >= MAX_UNIQUE_TRACKED {
            self.unique_capped = true;
            return;
        }
        self.unique_complex.insert(token);
        self.unique_count += 1;
    }

    #[inline]
    fn observe_missing(&mut self) {
        self.null_count += 1;
    }

    #[inline]
    fn observe_delimited_cell(&mut self, s: &str) {
        let t = s.trim();
        if t.is_empty() {
            self.null_count += 1;
            return;
        }
        if let Some((kind, num_opt)) = infer_csv_cell_type(t) {
            self.non_null += 1;
            match kind {
                SeenKind::Bool => {
                    self.has_bool = true;
                    self.record_unique_bool(t.as_bytes()[0].eq_ignore_ascii_case(&b't'));
                }
                SeenKind::Int => {
                    self.has_int = true;
                    if let Some(n) = num_opt {
                        self.nums.push(n);
                    }
                    self.record_unique_csv_num(t);
                }
                SeenKind::Float => {
                    self.has_float = true;
                    if let Some(n) = num_opt {
                        self.nums.push(n);
                    }
                    self.record_unique_csv_num(t);
                }
                SeenKind::Str => {
                    self.has_str = true;
                    self.record_unique_str(s);
                }
            }
        }
    }

    fn observe_value(&mut self, val: &Value, infer_delimited_text: bool) {
        if infer_delimited_text {
            if let Value::Str(s) = val {
                self.observe_delimited_cell(s);
                return;
            }
        }

        match val {
            Value::Null => {
                self.null_count += 1;
            }
            Value::Bool(b) => {
                self.non_null += 1;
                self.has_bool = true;
                self.record_unique_bool(*b);
            }
            Value::Int(i) => {
                self.non_null += 1;
                self.has_int = true;
                self.nums.push(*i as f64);
                self.record_unique_int(*i);
            }
            Value::Float(f) => {
                self.non_null += 1;
                self.has_float = true;
                if f.is_finite() {
                    self.nums.push(*f);
                }
                self.record_unique_float(*f);
            }
            Value::Str(s) => {
                self.non_null += 1;
                self.has_str = true;
                self.record_unique_str(s);
            }
            Value::Array(_) => {
                self.non_null += 1;
                self.has_array = true;
                let compact = emit_json_with_options(
                    val,
                    &DataFormatOptions {
                        compact: true,
                        sort_keys: true,
                        indent: None,
                    },
                );
                self.record_unique_complex(format!("a:{compact}"));
            }
            Value::Object(_) => {
                self.non_null += 1;
                self.has_object = true;
                let compact = emit_json_with_options(
                    val,
                    &DataFormatOptions {
                        compact: true,
                        sort_keys: true,
                        indent: None,
                    },
                );
                self.record_unique_complex(format!("o:{compact}"));
            }
        }
    }

    fn finish(mut self) -> ColumnStats {
        let non_numeric_kinds = (self.has_bool as u8)
            + (self.has_str as u8)
            + (self.has_array as u8)
            + (self.has_object as u8);
        let has_numeric = self.has_int || self.has_float;

        let inferred_type = if self.non_null == 0 {
            "null"
        } else if non_numeric_kinds == 0 && has_numeric {
            if self.has_float {
                "float"
            } else {
                "int"
            }
        } else if non_numeric_kinds == 1 && !has_numeric {
            if self.has_bool {
                "bool"
            } else if self.has_str {
                "string"
            } else if self.has_array {
                "array"
            } else {
                "object"
            }
        } else {
            "mixed"
        };

        let numeric = if matches!(inferred_type, "int" | "float") && !self.nums.is_empty() {
            self.nums.sort_unstable_by(f64::total_cmp);
            let n = self.nums.len();
            let min = self.nums[0];
            let max = self.nums[n - 1];
            // Kahan summation for accurate mean across large numeric columns.
            let mut sum = 0.0f64;
            let mut comp = 0.0f64;
            for &x in &self.nums {
                let y = x - comp;
                let t = sum + y;
                comp = (t - sum) - y;
                sum = t;
            }
            let mean = sum / (n as f64);
            let median = if n % 2 == 1 {
                self.nums[n / 2]
            } else {
                (self.nums[n / 2 - 1] + self.nums[n / 2]) / 2.0
            };
            Some(NumericSummary {
                min,
                max,
                mean,
                median,
            })
        } else {
            None
        };

        ColumnStats {
            name: self.name,
            inferred_type,
            non_null: self.non_null,
            null_count: self.null_count,
            unique_count: self.unique_count,
            unique_capped: self.unique_capped,
            numeric,
        }
    }
}

fn infer_csv_cell_type(t: &str) -> Option<(SeenKind, Option<f64>)> {
    if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false") {
        return Some((SeenKind::Bool, None));
    }
    let unsigned = t
        .strip_prefix('-')
        .or_else(|| t.strip_prefix('+'))
        .unwrap_or(t);
    let has_leading_zero_int =
        unsigned.len() > 1 && unsigned.starts_with('0') && unsigned.as_bytes()[1].is_ascii_digit();
    if !has_leading_zero_int {
        if let Ok(i) = t.parse::<i64>() {
            return Some((SeenKind::Int, Some(i as f64)));
        }
        if (t.contains('.') || t.contains('e') || t.contains('E'))
            && !t.starts_with("0x")
            && !t.starts_with("0X")
        {
            if let Ok(f) = t.parse::<f64>() {
                if f.is_finite() {
                    return Some((SeenKind::Float, Some(f)));
                }
            }
        }
    }
    Some((SeenKind::Str, None))
}

fn compute_max_depth(val: &Value) -> usize {
    match val {
        Value::Array(items) => 1 + items.iter().map(compute_max_depth).max().unwrap_or(0),
        Value::Object(entries) => {
            1 + entries
                .iter()
                .map(|(_, v)| compute_max_depth(v))
                .max()
                .unwrap_or(0)
        }
        _ => 0,
    }
}

/// Compute schema and numeric summary statistics for an already-parsed `Value`.
pub fn stats_value(path: PathBuf, format: Format, bytes: u64, root: &Value) -> FileStats {
    let max_depth = compute_max_depth(root);
    let infer_delimited = matches!(format, Format::Csv | Format::Tsv);

    match root {
        Value::Array(items) => {
            let record_count = Some(items.len());
            let has_obj = items.iter().any(|v| matches!(v, Value::Object(_)));
            let all_obj_or_null = has_obj
                && items
                    .iter()
                    .all(|v| matches!(v, Value::Object(_) | Value::Null));

            if all_obj_or_null {
                let mut accs: Vec<ColumnAccumulator> = Vec::new();
                let mut col_idx: HashMap<String, usize> = HashMap::new();
                let mut seen_in_row: Vec<bool> = Vec::new();

                for (row_i, item) in items.iter().enumerate() {
                    if let Value::Object(entries) = item {
                        // Fast path when row keys match established schema in exact order.
                        if !accs.is_empty()
                            && entries.len() == accs.len()
                            && entries
                                .iter()
                                .zip(accs.iter())
                                .all(|((k, _), acc)| k == &acc.name)
                        {
                            for (acc, (_, v)) in accs.iter_mut().zip(entries.iter()) {
                                acc.observe_value(v, infer_delimited);
                            }
                            continue;
                        }
                        seen_in_row.clear();
                        seen_in_row.resize(accs.len(), false);
                        for (k, v) in entries {
                            let idx = if let Some(&existing) = col_idx.get(k) {
                                existing
                            } else {
                                let new_idx = accs.len();
                                col_idx.insert(k.clone(), new_idx);
                                let mut acc = ColumnAccumulator::new(k.clone());
                                acc.null_count = row_i;
                                accs.push(acc);
                                seen_in_row.push(false);
                                new_idx
                            };
                            if !seen_in_row[idx] {
                                seen_in_row[idx] = true;
                                accs[idx].observe_value(v, infer_delimited);
                            }
                        }
                        for (idx, seen) in seen_in_row.iter().enumerate() {
                            if !*seen {
                                accs[idx].observe_missing();
                            }
                        }
                    } else {
                        for acc in &mut accs {
                            acc.observe_missing();
                        }
                    }
                }

                let columns: Vec<ColumnStats> =
                    accs.into_iter().map(ColumnAccumulator::finish).collect();
                let key_count = Some(columns.len());
                FileStats {
                    path,
                    format,
                    bytes,
                    root_kind: "array",
                    record_count,
                    key_count,
                    max_depth,
                    columns,
                }
            } else if items.is_empty() {
                FileStats {
                    path,
                    format,
                    bytes,
                    root_kind: "array",
                    record_count,
                    key_count: Some(0),
                    max_depth,
                    columns: Vec::new(),
                }
            } else {
                let mut acc = ColumnAccumulator::new("$".to_string());
                for item in items {
                    acc.observe_value(item, infer_delimited);
                }
                FileStats {
                    path,
                    format,
                    bytes,
                    root_kind: "array",
                    record_count,
                    key_count: Some(1),
                    max_depth,
                    columns: vec![acc.finish()],
                }
            }
        }
        Value::Object(entries) => {
            let mut columns = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                let mut acc = ColumnAccumulator::new(k.clone());
                acc.observe_value(v, false);
                columns.push(acc.finish());
            }
            FileStats {
                path,
                format,
                bytes,
                root_kind: "object",
                record_count: None,
                key_count: Some(entries.len()),
                max_depth,
                columns,
            }
        }
        scalar => {
            let mut acc = ColumnAccumulator::new("$".to_string());
            acc.observe_value(scalar, false);
            FileStats {
                path,
                format,
                bytes,
                root_kind: "scalar",
                record_count: None,
                key_count: Some(0),
                max_depth,
                columns: vec![acc.finish()],
            }
        }
    }
}

fn stream_stats_jsonl(path: &Path, bytes: u64, text: &str) -> Result<Option<FileStats>, String> {
    let mut accs: Vec<ColumnAccumulator> = Vec::new();
    let mut col_idx: HashMap<String, usize> = HashMap::new();
    let mut seen_in_row: Vec<bool> = Vec::new();
    let mut record_count = 0usize;
    let mut max_item_depth = 0usize;
    let mut saw_obj = false;
    let mut saw_non_obj = false;

    for_each_jsonl_value(text, |_, val| {
        if saw_non_obj {
            return Ok(());
        }
        let d = compute_max_depth(&val);
        if d > max_item_depth {
            max_item_depth = d;
        }
        match val {
            Value::Object(entries) => {
                saw_obj = true;
                if !accs.is_empty()
                    && entries.len() == accs.len()
                    && entries
                        .iter()
                        .zip(accs.iter())
                        .all(|((k, _), acc)| k == &acc.name)
                {
                    for (acc, (_, v)) in accs.iter_mut().zip(entries.iter()) {
                        acc.observe_value(v, false);
                    }
                } else {
                    seen_in_row.clear();
                    seen_in_row.resize(accs.len(), false);
                    for (k, v) in entries {
                        let idx = if let Some(&existing) = col_idx.get(&k) {
                            existing
                        } else {
                            let new_idx = accs.len();
                            col_idx.insert(k.clone(), new_idx);
                            let mut acc = ColumnAccumulator::new(k);
                            acc.null_count = record_count;
                            accs.push(acc);
                            seen_in_row.push(false);
                            new_idx
                        };
                        if !seen_in_row[idx] {
                            seen_in_row[idx] = true;
                            accs[idx].observe_value(&v, false);
                        }
                    }
                    for (idx, seen) in seen_in_row.iter().enumerate() {
                        if !*seen {
                            accs[idx].observe_missing();
                        }
                    }
                }
                record_count += 1;
            }
            Value::Null => {
                for acc in &mut accs {
                    acc.observe_missing();
                }
                record_count += 1;
            }
            _ => {
                saw_non_obj = true;
            }
        }
        Ok(())
    })?;

    if saw_non_obj || (!saw_obj && record_count > 0) {
        return Ok(None);
    }

    let columns: Vec<ColumnStats> = accs.into_iter().map(ColumnAccumulator::finish).collect();
    let key_count = Some(columns.len());
    Ok(Some(FileStats {
        path: path.to_path_buf(),
        format: Format::Jsonl,
        bytes,
        root_kind: "array",
        record_count: Some(record_count),
        key_count,
        max_depth: 1 + max_item_depth,
        columns,
    }))
}

fn stream_stats_delimited(
    path: &Path,
    fmt: Format,
    bytes: u64,
    text: &str,
) -> Result<FileStats, String> {
    let delim = if fmt == Format::Tsv { '\t' } else { ',' };
    let mut headers_seen = false;
    let mut accs: Vec<ColumnAccumulator> = Vec::new();
    let mut col_map: Vec<Option<usize>> = Vec::new();
    let mut record_count = 0usize;

    for_each_delimited_row(text, delim, |row| {
        if !headers_seen {
            headers_seen = true;
            let mut seen_names: HashMap<String, usize> = HashMap::with_capacity(row.len());
            col_map.reserve(row.len());
            for h in row {
                if seen_names.contains_key(&h) {
                    col_map.push(None);
                } else {
                    let idx = accs.len();
                    seen_names.insert(h.clone(), idx);
                    accs.push(ColumnAccumulator::new(h));
                    col_map.push(Some(idx));
                }
            }
            return;
        }
        record_count += 1;
        for (col_pos, mapped) in col_map.iter().enumerate() {
            if let Some(acc_idx) = *mapped {
                let cell = row.get(col_pos).map(String::as_str).unwrap_or("");
                accs[acc_idx].observe_delimited_cell(cell);
            }
        }
    })?;

    if record_count == 0 {
        return Ok(FileStats {
            path: path.to_path_buf(),
            format: fmt,
            bytes,
            root_kind: "array",
            record_count: Some(0),
            key_count: Some(0),
            max_depth: 1,
            columns: Vec::new(),
        });
    }

    let columns: Vec<ColumnStats> = accs.into_iter().map(ColumnAccumulator::finish).collect();
    let key_count = Some(columns.len());
    Ok(FileStats {
        path: path.to_path_buf(),
        format: fmt,
        bytes,
        root_kind: "array",
        record_count: Some(record_count),
        key_count,
        max_depth: 2,
        columns,
    })
}

/// Output format for `convto stats`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatsOutputFormat {
    Text,
    Json,
    Markdown,
    Csv,
}

impl StatsOutputFormat {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            "md" | "markdown" => Ok(Self::Markdown),
            "csv" => Ok(Self::Csv),
            other => Err(format!(
                "invalid --format '{other}' for stats (expected text, json, md, markdown, or csv)"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
            Self::Markdown => "markdown",
            Self::Csv => "csv",
        }
    }
}

fn stats_from_str(path: PathBuf, fmt: Format, text: &str) -> Result<FileStats, String> {
    let byte_len = text.len() as u64;
    if fmt == Format::Jsonl {
        match stream_stats_jsonl(&path, byte_len, text) {
            Ok(Some(st)) => return Ok(st),
            Ok(None) => {}
            Err(e) => return Err(format!("Failed to parse {} as {fmt}: {e}", path.display())),
        }
    } else if matches!(fmt, Format::Csv | Format::Tsv) {
        return stream_stats_delimited(&path, fmt, byte_len, text)
            .map_err(|e| format!("Failed to parse {} as {fmt}: {e}", path.display()));
    }
    let val = parse_data(text, fmt)
        .map_err(|e| format!("Failed to parse {} as {fmt}: {e}", path.display()))?;
    Ok(stats_value(path, fmt, byte_len, &val))
}

/// Inspect a structured data stream (such as stdin) and compute schema + numeric statistics.
pub fn stats_reader<R: Read>(
    mut reader: R,
    forced_format: Option<Format>,
) -> Result<FileStats, String> {
    let fmt = match forced_format {
        Some(f) if f.family() == Family::Data => f,
        Some(f) => {
            return Err(format!(
                "Unsupported format '{f}' ({}): stats supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                f.family()
            ));
        }
        None => Format::Json,
    };
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| format!("Failed to read stdin: {e}"))?;
    stats_from_str(PathBuf::from("-"), fmt, &text)
}

/// Inspect a structured data file on disk (or stdin when `path == "-"`) and compute schema + numeric statistics.
pub fn stats_file(path: &Path, forced_format: Option<Format>) -> Result<FileStats, String> {
    if path == Path::new("-") {
        return stats_reader(std::io::stdin().lock(), forced_format);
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
            "Cannot compute stats for directory: {} (pass -r/--recursive to scan directories)",
            path.display()
        ));
    }
    let fmt = match forced_format {
        Some(f) if f.family() == Family::Data => f,
        Some(f) => {
            return Err(format!(
                "Unsupported format '{f}' ({}): stats supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                f.family()
            ));
        }
        None => match detect_format(path) {
            Some(f) if f.family() == Family::Data => f,
            Some(f) => {
                return Err(format!(
                    "Unsupported format '{f}' ({}): stats supports json, jsonl, yaml, toml, ini, env, xml, csv, tsv",
                    f.family()
                ));
            }
            None => {
                return Err(format!(
                    "Unrecognized structured data format for {} (use --from <fmt>)",
                    path.display()
                ));
            }
        },
    };
    let text =
        fs::read_to_string(path).map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
    stats_from_str(path.to_path_buf(), fmt, &text)
}

fn push_json_num(v: f64, out: &mut String) {
    if !v.is_finite() {
        out.push_str("null");
    } else if v == 0.0 {
        out.push('0');
    } else {
        let _ = write!(out, "{v}");
    }
}

fn fmt_human_num(v: f64) -> String {
    if !v.is_finite() {
        return "n/a".to_string();
    }
    let clean = if v == 0.0 { 0.0 } else { v };
    if clean.fract() == 0.0 && clean.abs() < 1e15 {
        format!("{clean:.0}")
    } else {
        let s = format!("{clean:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Render a single `FileStats` record as deterministic single-line JSON (NDJSON-friendly).
pub fn format_stats_json_line(stats: &FileStats) -> String {
    let mut out = String::with_capacity(256 + stats.columns.len() * 128);
    out.push_str("{\"status\":\"ok\",\"path\":");
    write_json_quoted(&stats.path.display().to_string(), &mut out);
    out.push_str(",\"format\":");
    write_json_quoted(stats.format.ext(), &mut out);
    let _ = write!(out, ",\"bytes\":{},\"root_kind\":", stats.bytes);
    write_json_quoted(stats.root_kind, &mut out);
    out.push_str(",\"record_count\":");
    match stats.record_count {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"key_count\":");
    match stats.key_count {
        Some(n) => {
            let _ = write!(out, "{n}");
        }
        None => out.push_str("null"),
    }
    let _ = write!(out, ",\"max_depth\":{},\"columns\":[", stats.max_depth);
    for (idx, col) in stats.columns.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"name\":");
        write_json_quoted(&col.name, &mut out);
        out.push_str(",\"type\":");
        write_json_quoted(col.inferred_type, &mut out);
        let _ = write!(
            out,
            ",\"non_null\":{},\"null_count\":{},\"unique_count\":{},\"unique_capped\":{},\"min\":",
            col.non_null, col.null_count, col.unique_count, col.unique_capped
        );
        match col.numeric {
            Some(num) => {
                push_json_num(num.min, &mut out);
                out.push_str(",\"max\":");
                push_json_num(num.max, &mut out);
                out.push_str(",\"mean\":");
                push_json_num(num.mean, &mut out);
                out.push_str(",\"median\":");
                push_json_num(num.median, &mut out);
            }
            None => {
                out.push_str("null,\"max\":null,\"mean\":null,\"median\":null");
            }
        }
        out.push('}');
    }
    out.push_str("]}");
    out
}

/// Render a single `FileStats` record as a clean human-readable summary table.
pub fn format_stats_text(stats: &FileStats) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "file:       {} ({})",
        stats.path.display(),
        format_bytes(stats.bytes)
    );
    let mut summary_parts = vec![stats.root_kind.to_string()];
    if let Some(recs) = stats.record_count {
        let noun = if recs == 1 { "record" } else { "records" };
        summary_parts.push(format!("{recs} {noun}"));
    }
    if let Some(keys) = stats.key_count {
        let noun = if stats.root_kind == "array" {
            if keys == 1 {
                "column"
            } else {
                "columns"
            }
        } else if keys == 1 {
            "key"
        } else {
            "keys"
        };
        summary_parts.push(format!("{keys} {noun}"));
    }
    summary_parts.push(format!("max depth {}", stats.max_depth));
    let _ = writeln!(
        out,
        "format:     {} ({})",
        stats.format,
        summary_parts.join(", ")
    );

    if stats.columns.is_empty() {
        return out;
    }

    let name_w = stats
        .columns
        .iter()
        .map(|c| c.name.len())
        .max()
        .unwrap_or(4)
        .clamp(4, 32);
    let label = if stats.root_kind == "array" {
        "columns:"
    } else {
        "fields:"
    };
    let _ = writeln!(out, "{label}");
    let _ = writeln!(
        out,
        "  {:<name_w$}  {:<7}  {:>8}  {:>6}  {:>8}  stats",
        "name", "type", "non-null", "null", "unique"
    );
    for col in &stats.columns {
        let uniq_str = if col.unique_capped {
            format!("{}+", col.unique_count)
        } else {
            col.unique_count.to_string()
        };
        let stat_str = match col.numeric {
            Some(num) => format!(
                "min={} max={} mean={} median={}",
                fmt_human_num(num.min),
                fmt_human_num(num.max),
                fmt_human_num(num.mean),
                fmt_human_num(num.median),
            ),
            None => "-".to_string(),
        };
        let _ = writeln!(
            out,
            "  {:<name_w$}  {:<7}  {:>8}  {:>6}  {:>8}  {stat_str}",
            col.name, col.inferred_type, col.non_null, col.null_count, uniq_str
        );
    }
    out
}

fn md_inline_code(s: &str) -> String {
    let mut sanitized = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '|' => sanitized.push_str("\\|"),
            '\r' | '\n' => sanitized.push(' '),
            c => sanitized.push(c),
        }
    }
    let mut max_run = 0usize;
    let mut cur = 0usize;
    for ch in sanitized.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    let fence = "`".repeat(max_run + 1);
    if sanitized.starts_with('`') || sanitized.ends_with('`') {
        format!("{fence} {sanitized} {fence}")
    } else {
        format!("{fence}{sanitized}{fence}")
    }
}

fn write_csv_field(out: &mut String, s: &str) {
    if !s.bytes().any(|b| matches!(b, b',' | b'"' | b'\n' | b'\r')) {
        out.push_str(s);
        return;
    }
    out.push('"');
    for ch in s.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
}

fn push_csv_num(v: f64, out: &mut String) {
    if !v.is_finite() {
        return;
    }
    let clean = if v == 0.0 { 0.0 } else { v };
    let _ = write!(out, "{clean}");
}

/// Render one or more `FileStats` records as GitHub-flavored Markdown tables.
pub fn format_stats_markdown(stats_list: &[FileStats]) -> String {
    let mut out = String::new();
    for (idx, st) in stats_list.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let path_str = st.path.display().to_string();
        let _ = writeln!(out, "### {}\n", md_inline_code(&path_str));
        let rec_str = st
            .record_count
            .map(|n| n.to_string())
            .unwrap_or_else(|| "n/a".to_string());
        let key_str = st
            .key_count
            .map(|n| n.to_string())
            .unwrap_or_else(|| "n/a".to_string());
        let _ = writeln!(
            out,
            "- Format: `{}`, size: {} ({} B), root: `{}`, records: `{}`, keys: `{}`, max depth: `{}`",
            st.format.ext(),
            format_bytes(st.bytes),
            st.bytes,
            st.root_kind,
            rec_str,
            key_str,
            st.max_depth
        );
        if st.columns.is_empty() {
            continue;
        }
        let col_heading = if st.root_kind == "array" {
            "Column"
        } else {
            "Field"
        };
        let _ = writeln!(
            out,
            "\n| {col_heading} | Type | Non-null | Null | Unique | Min | Max | Mean | Median |"
        );
        let _ = writeln!(
            out,
            "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |"
        );
        for col in &st.columns {
            let uniq = if col.unique_capped {
                format!("{}+", col.unique_count)
            } else {
                col.unique_count.to_string()
            };
            let (min_s, max_s, mean_s, med_s) = match col.numeric {
                Some(num) => (
                    fmt_human_num(num.min),
                    fmt_human_num(num.max),
                    fmt_human_num(num.mean),
                    fmt_human_num(num.median),
                ),
                None => (
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                    "-".to_string(),
                ),
            };
            let _ = writeln!(
                out,
                "| {} | `{}` | {} | {} | {} | {} | {} | {} | {} |",
                md_inline_code(&col.name),
                col.inferred_type,
                col.non_null,
                col.null_count,
                uniq,
                min_s,
                max_s,
                mean_s,
                med_s
            );
        }
    }
    out
}

/// Render one or more `FileStats` records as strict RFC 4180 CSV.
pub fn format_stats_csv(stats_list: &[FileStats]) -> String {
    let mut out = String::with_capacity(256 + stats_list.len() * 256);
    out.push_str(
        "path,format,bytes,root_kind,record_count,key_count,max_depth,column,type,non_null,null_count,unique_count,unique_capped,min,max,mean,median\n",
    );
    for st in stats_list {
        let path_str = st.path.display().to_string();
        let rec_str = st.record_count.map(|n| n.to_string()).unwrap_or_default();
        let key_str = st.key_count.map(|n| n.to_string()).unwrap_or_default();
        if st.columns.is_empty() {
            write_csv_field(&mut out, &path_str);
            let _ = writeln!(
                out,
                ",{},{},{},{},{},{},,,,,,,,,,",
                st.format.ext(),
                st.bytes,
                st.root_kind,
                rec_str,
                key_str,
                st.max_depth
            );
            continue;
        }
        for col in &st.columns {
            write_csv_field(&mut out, &path_str);
            let _ = write!(
                out,
                ",{},{},{},{},{},{},",
                st.format.ext(),
                st.bytes,
                st.root_kind,
                rec_str,
                key_str,
                st.max_depth
            );
            write_csv_field(&mut out, &col.name);
            let _ = write!(
                out,
                ",{},{},{},{},{},",
                col.inferred_type,
                col.non_null,
                col.null_count,
                col.unique_count,
                col.unique_capped
            );
            if let Some(num) = col.numeric {
                push_csv_num(num.min, &mut out);
                out.push(',');
                push_csv_num(num.max, &mut out);
                out.push(',');
                push_csv_num(num.mean, &mut out);
                out.push(',');
                push_csv_num(num.median, &mut out);
            } else {
                out.push_str(",,,");
            }
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::parse_json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "convto-stats-test-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn write(&self, name: &str, content: &str) -> PathBuf {
            let p = self.path.join(name);
            fs::write(&p, content).unwrap();
            p
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn computes_exact_tabular_numeric_null_and_mixed_stats_on_csv_and_jsonl() {
        let dir = TempDir::new("tabular");
        let csv_path = dir.write(
            "metrics.csv",
            "name,age,score,active,mixed\nalice,20,10.0,true,1\nbob,,20.5,false,two\ncarol,30,15.0,true,3\ndave,50,14.5,true,4\n",
        );
        let st = stats_file(&csv_path, None).unwrap();
        assert_eq!(st.root_kind, "array");
        assert_eq!(st.record_count, Some(4));
        assert_eq!(st.key_count, Some(5));
        assert_eq!(st.max_depth, 2);

        let age = &st.columns[1];
        assert_eq!(age.name, "age");
        assert_eq!(age.inferred_type, "int");
        assert_eq!(age.non_null, 3);
        assert_eq!(age.null_count, 1);
        assert_eq!(age.unique_count, 3);
        let age_num = age.numeric.unwrap();
        assert_eq!(age_num.min, 20.0);
        assert_eq!(age_num.max, 50.0);
        assert!((age_num.mean - (100.0 / 3.0)).abs() < 1e-9);
        assert_eq!(age_num.median, 30.0);

        let score = &st.columns[2];
        assert_eq!(score.inferred_type, "float");
        let score_num = score.numeric.unwrap();
        assert_eq!(score_num.min, 10.0);
        assert_eq!(score_num.max, 20.5);
        assert!((score_num.mean - 15.0).abs() < 1e-9);
        assert!((score_num.median - 14.75).abs() < 1e-9);

        let active = &st.columns[3];
        assert_eq!(active.inferred_type, "bool");
        assert_eq!(active.unique_count, 2);
        assert!(active.numeric.is_none());

        let mixed = &st.columns[4];
        assert_eq!(mixed.inferred_type, "mixed");
        assert!(mixed.numeric.is_none());

        let json_line = format_stats_json_line(&st);
        assert!(parse_json(&json_line).is_ok());
        assert!(json_line.contains("\"record_count\":4"));
        assert!(json_line.contains("\"median\":14.75"));

        // JSONL with missing keys, nulls, and int+float promotion -> float numeric stats.
        let jsonl_path = dir.write(
            "events.jsonl",
            "{\"id\":1,\"lat\":10}\n{\"id\":2,\"lat\":20.5}\n{\"id\":3,\"lat\":null}\n{\"id\":4}\n",
        );
        let jst = stats_file(&jsonl_path, None).unwrap();
        assert_eq!(jst.record_count, Some(4));
        let lat = &jst.columns[1];
        assert_eq!(lat.inferred_type, "float");
        assert_eq!(lat.non_null, 2);
        assert_eq!(lat.null_count, 2);
        let lat_num = lat.numeric.unwrap();
        assert_eq!(lat_num.min, 10.0);
        assert_eq!(lat_num.max, 20.5);
        assert!((lat_num.mean - 15.25).abs() < 1e-9);
        assert!((lat_num.median - 15.25).abs() < 1e-9);
    }

    #[test]
    fn handles_empty_arrays_and_nested_objects_across_formats() {
        let dir = TempDir::new("nested");
        let empty = dir.write("empty.json", "[]");
        let est = stats_file(&empty, None).unwrap();
        assert_eq!(est.root_kind, "array");
        assert_eq!(est.record_count, Some(0));
        assert_eq!(est.columns.len(), 0);

        let yaml_path = dir.write(
            "cfg.yaml",
            "app: convto\nport: 8080\nnested:\n  tls:\n    enabled: true\n",
        );
        let yst = stats_file(&yaml_path, None).unwrap();
        assert_eq!(yst.root_kind, "object");
        assert_eq!(yst.record_count, None);
        assert_eq!(yst.key_count, Some(3));
        assert_eq!(yst.max_depth, 3);
        assert_eq!(yst.columns[1].inferred_type, "int");
        assert_eq!(yst.columns[1].numeric.unwrap().min, 8080.0);

        let txt = format_stats_text(&yst);
        assert!(txt.contains("max depth 3"));
        assert!(txt.contains("min=8080"));
    }

    #[test]
    fn streaming_jsonl_and_csv_stats_match_ast_stats_value_identically() {
        let dir = TempDir::new("stream_eq");

        // Heterogeneous JSONL with nulls, missing keys, reordered keys, floats/ints, and fallback case.
        let jsonl = concat!(
            "{\"a\":1,\"b\":\"x\",\"c\":true}\n",
            "{\"b\":\"y\",\"a\":2.5,\"d\":[1,2]}\n",
            "null\n",
            "{\"a\":1,\"b\":\"x\",\"c\":false,\"e\":{\"k\":1}}\n",
        );
        let j_path = dir.write("mix.jsonl", jsonl);
        let streamed_j = stats_file(&j_path, None).unwrap();
        let parsed_j = parse_data(jsonl, Format::Jsonl).unwrap();
        let ast_j = stats_value(j_path.clone(), Format::Jsonl, jsonl.len() as u64, &parsed_j);
        assert_eq!(streamed_j, ast_j);
        assert_eq!(
            format_stats_json_line(&streamed_j),
            format_stats_json_line(&ast_j)
        );

        // Non-object JSONL falls back cleanly and matches stats_value identically.
        let scalar_jsonl = "1\n2\n3.5\n";
        let sj_path = dir.write("nums.jsonl", scalar_jsonl);
        let streamed_sj = stats_file(&sj_path, None).unwrap();
        let parsed_sj = parse_data(scalar_jsonl, Format::Jsonl).unwrap();
        let ast_sj = stats_value(
            sj_path.clone(),
            Format::Jsonl,
            scalar_jsonl.len() as u64,
            &parsed_sj,
        );
        assert_eq!(streamed_sj, ast_sj);

        // CSV with duplicate header name, empty cells, leading zeros, bools, and int+float promotion.
        let csv = "id,val,id,zip,ok\n1,10,999,00123,true\n2,20.5,888,,FALSE\n3,,777,00123,true\n";
        let c_path = dir.write("dup.csv", csv);
        let streamed_c = stats_file(&c_path, None).unwrap();
        let parsed_c = parse_data(csv, Format::Csv).unwrap();
        let ast_c = stats_value(c_path.clone(), Format::Csv, csv.len() as u64, &parsed_c);
        assert_eq!(streamed_c, ast_c);
        assert_eq!(
            format_stats_json_line(&streamed_c),
            format_stats_json_line(&ast_c)
        );
    }

    #[test]
    fn stats_reader_markdown_and_csv_handle_stdin_escaping_and_nonfinite_safety() {
        let input = b"[{\"a|b, \\\"c\\\"\":1,\"ms\":10},{\"a|b, \\\"c\\\"\":2,\"ms\":20.5}]";
        let st = stats_reader(&input[..], Some(Format::Json)).unwrap();
        assert_eq!(st.path, PathBuf::from("-"));
        assert_eq!(st.format, Format::Json);
        assert_eq!(st.record_count, Some(2));

        let md = format_stats_markdown(std::slice::from_ref(&st));
        assert!(md.contains("### `-`"));
        assert!(md.contains("| `a\\|b, \"c\"` |"));
        assert!(md.contains("| `ms` | `float` | 2 | 0 | 2 | 10 | 20.5 | 15.25 | 15.25 |"));

        let csv = format_stats_csv(std::slice::from_ref(&st));
        assert!(csv.starts_with("path,format,bytes,root_kind,"));
        assert!(csv.contains("-,json,"));
        assert!(csv.contains("\"a|b, \"\"c\"\"\",int,2,0,2,false,1,2,1.5,1.5"));
        assert!(csv.contains(",ms,float,2,0,2,false,10,20.5,15.25,15.25"));

        // Escapes column commas/quotes and strips NaN/Infinity without emitting "NaN"
        let hostile = FileStats {
            path: PathBuf::from("dir,1/bad.json"),
            format: Format::Json,
            bytes: 12,
            root_kind: "array",
            record_count: Some(0),
            key_count: Some(1),
            max_depth: 1,
            columns: vec![ColumnStats {
                name: "x, \"y\"".to_string(),
                inferred_type: "float",
                non_null: 1,
                null_count: 0,
                unique_count: 1,
                unique_capped: false,
                numeric: Some(NumericSummary {
                    min: f64::NAN,
                    max: f64::INFINITY,
                    mean: 1.5,
                    median: -0.0,
                }),
            }],
        };
        let hostile_csv = format_stats_csv(&[hostile]);
        assert!(hostile_csv.contains(
            "\"dir,1/bad.json\",json,12,array,0,1,1,\"x, \"\"y\"\"\",float,1,0,1,false,,,1.5,0\n"
        ));
        assert!(!hostile_csv.contains("NaN"));
        assert!(!hostile_csv.contains("inf"));
    }
}
