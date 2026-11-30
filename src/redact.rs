use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::batch::write_json_quoted;
use crate::data::{emit_data_with_options, parse_data, DataFormatOptions, Value};
use crate::format::{detect_format, format_from_path, Family, Format};
use crate::merge::write_file_atomic;
use crate::patch::parse_json_pointer;
use crate::query::{parse_query_path, PathSegment};

/// Maximum nesting depth allowed during redaction traversal.
pub const MAX_REDACT_DEPTH: usize = 128;

/// Default replacement string inserted for redacted values.
pub const DEFAULT_REPLACEMENT: &str = "[REDACTED]";

const PRESET_KEY_SUBSTRINGS: &[&str] = &[
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "access_key",
    "private_key",
    "client_secret",
    "authorization",
    "cookie",
    "session_id",
    "connection_string",
    "bearer",
];

/// A single step in an explicit `--paths` redaction selector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedactPathSeg {
    /// Matches an object key (or an array element whose decimal index equals the token).
    Token(String),
    /// Matches a specific non-negative array index.
    Index(usize),
    /// Matches any object key or array element (`*` / `[*]`).
    Wildcard,
}

/// Parsed `--paths` redaction selector supporting dot/bracket paths (`db.password`,
/// `users[*].token`) and RFC 6901 JSON Pointers (`/auth/token`, `/a~1b/secret`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactPath {
    pub raw: String,
    pub segments: Vec<RedactPathSeg>,
}

/// Record of a single redacted leaf value (intentionally omits the original secret value).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactionHit {
    pub path: String,
    pub rule: String,
}

/// Pure redaction rules applied by `redact_value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactRules {
    /// Case-insensitive exact key names to redact (`--keys`).
    pub keys: Vec<String>,
    /// Case-insensitive key substrings to redact (`--key-contains`).
    pub key_contains: Vec<String>,
    /// Explicit dot or JSON-Pointer paths to redact (`--paths`).
    pub paths: Vec<RedactPath>,
    /// Enable built-in secret key and value-prefix detectors (`--default-secrets` / `--presets`).
    pub default_secrets: bool,
    /// Replacement string (default `"[REDACTED]"`).
    pub replacement: String,
    /// Optional number of leading Unicode scalar characters to keep on non-empty strings.
    pub keep_prefix: Option<usize>,
}

impl Default for RedactRules {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            key_contains: Vec::new(),
            paths: Vec::new(),
            default_secrets: false,
            replacement: DEFAULT_REPLACEMENT.to_string(),
            keep_prefix: None,
        }
    }
}

impl RedactRules {
    /// Returns whether built-in secret presets are active (explicitly requested OR active by
    /// default when no explicit `--keys`, `--key-contains`, or `--paths` were specified).
    pub fn presets_active(&self) -> bool {
        self.default_secrets
            || (self.keys.is_empty() && self.key_contains.is_empty() && self.paths.is_empty())
    }
}

/// Full execution options for `redact_file` and `redact_from_reader`.
#[derive(Debug, Clone, Default)]
pub struct RedactOptions<'a> {
    pub rules: RedactRules,
    pub from_format: Option<Format>,
    pub target_format: Option<Format>,
    pub data_format: DataFormatOptions,
    pub out_path: Option<&'a Path>,
    pub report_only: bool,
}

/// Result produced by `redact_file` / `redact_from_reader`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedactOutput {
    pub input_format: Format,
    pub output_format: Format,
    pub rendered: String,
    pub output_path: Option<PathBuf>,
    pub output_bytes: usize,
    pub hits: Vec<RedactionHit>,
}

/// Parse a comma-separated list of key names or key substrings for `--keys` / `--key-contains`.
pub fn parse_key_list(raw: &str, flag: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for piece in raw.split(',') {
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            return Err(format!("{flag} contains an empty item in '{raw}'"));
        }
        let lower = trimmed.to_ascii_lowercase();
        if !out.contains(&lower) {
            out.push(lower);
        }
    }
    if out.is_empty() {
        return Err(format!("{flag} requires at least one non-empty item"));
    }
    Ok(out)
}

/// Parse a single explicit redaction path in either RFC 6901 JSON Pointer (`/auth/token`)
/// or dot/bracket notation (`db.password`, `users[*].token`, `$.items[0].secret`).
pub fn parse_redact_path(raw: &str) -> Result<RedactPath, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty path in --paths".to_string());
    }
    if trimmed.starts_with('/') {
        let jp = parse_json_pointer(trimmed)
            .map_err(|e| format!("invalid JSON Pointer in --paths '{trimmed}': {e}"))?;
        if jp.tokens.is_empty() {
            return Err(format!(
                "invalid path '{trimmed}' in --paths: cannot target empty root"
            ));
        }
        let segments = jp
            .tokens
            .into_iter()
            .map(|tok| {
                if tok == "*" {
                    RedactPathSeg::Wildcard
                } else {
                    RedactPathSeg::Token(tok)
                }
            })
            .collect();
        return Ok(RedactPath {
            raw: trimmed.to_string(),
            segments,
        });
    }

    let qp = parse_query_path(trimmed)
        .map_err(|e| format!("invalid path in --paths '{trimmed}': {e}"))?;
    if qp.segments.is_empty() {
        return Err(format!(
            "invalid path '{trimmed}' in --paths: root selector cannot be targeted"
        ));
    }
    let mut segments = Vec::with_capacity(qp.segments.len());
    for seg in qp.segments {
        match seg {
            PathSegment::Key(k) => segments.push(RedactPathSeg::Token(k)),
            PathSegment::Index(i) if i >= 0 => segments.push(RedactPathSeg::Index(i as usize)),
            PathSegment::Index(i) => {
                return Err(format!(
                    "invalid negative index '{i}' in --paths '{trimmed}' (use non-negative index or '*')"
                ));
            }
            PathSegment::Wildcard => segments.push(RedactPathSeg::Wildcard),
        }
    }
    Ok(RedactPath {
        raw: trimmed.to_string(),
        segments,
    })
}

/// Split and parse a comma-separated `--paths` argument (respecting quoted brackets).
pub fn parse_redact_paths(raw: &str) -> Result<Vec<RedactPath>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Err("--paths requires one or more comma-separated paths".to_string());
    }
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut bracket_depth: usize = 0;
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for (byte_idx, ch) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '[' {
            bracket_depth += 1;
        } else if ch == ']' {
            bracket_depth = bracket_depth.saturating_sub(1);
        } else if ch == ',' && bracket_depth == 0 {
            parts.push(&s[start..byte_idx]);
            start = byte_idx + 1;
        }
    }
    parts.push(&s[start..]);

    let mut out = Vec::with_capacity(parts.len());
    for part in parts {
        out.push(parse_redact_path(part)?);
    }
    Ok(out)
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

#[derive(Debug, Clone)]
enum TrailStep<'a> {
    Key(&'a str),
    Index(usize),
}

fn trail_matches_path(trail: &[TrailStep<'_>], path: &RedactPath) -> bool {
    if trail.len() != path.segments.len() {
        return false;
    }
    trail
        .iter()
        .zip(path.segments.iter())
        .all(|(step, seg)| match (step, seg) {
            (_, RedactPathSeg::Wildcard) => true,
            (TrailStep::Key(k), RedactPathSeg::Token(tok)) => k == tok,
            (TrailStep::Index(idx), RedactPathSeg::Index(want)) => idx == want,
            (TrailStep::Index(idx), RedactPathSeg::Token(tok)) => {
                tok.parse::<usize>().ok() == Some(*idx)
            }
            (TrailStep::Key(_), RedactPathSeg::Index(_)) => false,
        })
}

fn match_preset_key(key: &str) -> Option<&'static str> {
    let stripped = key.strip_prefix('@').unwrap_or(key);
    let norm: String = stripped
        .chars()
        .map(|c| {
            if c == '-' {
                '_'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect();
    for &stem in PRESET_KEY_SUBSTRINGS {
        if norm.contains(stem) {
            return Some(stem);
        }
    }
    // Match short 3-letter `dsn` on segment boundaries (e.g. `dsn`, `db_dsn`, `SENTRY_DSN`)
    // so unrelated English words containing "dsn" do not trigger false positives.
    if norm == "dsn" || norm.split(['_', '.', '/']).any(|seg| seg == "dsn") {
        return Some("dsn");
    }
    None
}

fn match_preset_value(s: &str, replacement: &str) -> Option<&'static str> {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed == replacement {
        return None;
    }
    if !replacement.is_empty() && trimmed.ends_with(replacement) {
        return None;
    }
    if trimmed.starts_with("ghp_") && trimmed.len() > 4 {
        return Some("ghp_");
    }
    if trimmed.starts_with("github_pat_") && trimmed.len() > 11 {
        return Some("github_pat_");
    }
    for prefix in ["gho_", "ghu_", "ghs_", "ghr_"] {
        if trimmed.starts_with(prefix) && trimmed.len() > prefix.len() {
            return Some(prefix);
        }
    }
    if trimmed.starts_with("sk-") && trimmed.len() > 3 {
        return Some("sk-");
    }
    if trimmed.starts_with("AKIA")
        && trimmed.len() >= 8
        && trimmed.as_bytes()[4..8]
            .iter()
            .all(u8::is_ascii_alphanumeric)
    {
        return Some("AKIA");
    }
    if trimmed.starts_with("-----BEGIN ") {
        return Some("-----BEGIN ");
    }
    if trimmed.len() > 7
        && trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ")
        && !trimmed[7..].trim().is_empty()
    {
        return Some("Bearer ");
    }
    ["xoxb-", "xoxp-", "xoxa-", "glpat-"]
        .into_iter()
        .find(|&prefix| trimmed.starts_with(prefix) && trimmed.len() > prefix.len())
}

fn match_key_rules(key: &str, rules: &RedactRules, presets_active: bool) -> Option<String> {
    let lower = key.to_ascii_lowercase();
    let lower_no_at = lower.strip_prefix('@').unwrap_or(&lower);
    for want in &rules.keys {
        if lower == *want || lower_no_at == *want {
            return Some(format!("key:{want}"));
        }
    }
    for sub in &rules.key_contains {
        if lower.contains(sub.as_str()) {
            return Some(format!("key-contains:{sub}"));
        }
    }
    if presets_active {
        if let Some(stem) = match_preset_key(key) {
            return Some(format!("preset:key({stem})"));
        }
    }
    None
}

fn match_path_rules(trail: &[TrailStep<'_>], rules: &RedactRules) -> Option<String> {
    for p in &rules.paths {
        if trail_matches_path(trail, p) {
            return Some(format!("path:{}", p.raw));
        }
    }
    None
}

fn redact_string_value(s: &str, replacement: &str, keep_prefix: Option<usize>) -> String {
    match keep_prefix {
        Some(n) if n > 0 && !s.is_empty() => {
            let prefix: String = s.chars().take(n).collect();
            format!("{prefix}{replacement}")
        }
        _ => replacement.to_string(),
    }
}

fn is_already_redacted(val: &Value, replacement: &str) -> bool {
    match val {
        Value::Str(s) => {
            let trimmed = s.trim();
            trimmed == replacement || (!replacement.is_empty() && trimmed.ends_with(replacement))
        }
        _ => false,
    }
}

fn redact_leaf(
    val: &mut Value,
    display_path: &str,
    rule: &str,
    from_preset: bool,
    rules: &RedactRules,
    hits: &mut Vec<RedactionHit>,
) {
    match val {
        Value::Null => {}
        Value::Str(s) => {
            if from_preset
                && (s.trim().is_empty()
                    || is_already_redacted(&Value::Str(s.clone()), &rules.replacement))
            {
                return;
            }
            let replaced = redact_string_value(s, &rules.replacement, rules.keep_prefix);
            *val = Value::Str(replaced);
            hits.push(RedactionHit {
                path: display_path.to_string(),
                rule: rule.to_string(),
            });
        }
        Value::Bool(_) | Value::Int(_) | Value::Float(_) => {
            *val = Value::Str(rules.replacement.clone());
            hits.push(RedactionHit {
                path: display_path.to_string(),
                rule: rule.to_string(),
            });
        }
        Value::Array(_) | Value::Object(_) => {}
    }
}

fn redact_subtree(
    val: &mut Value,
    display_path: &str,
    rule: &str,
    from_preset: bool,
    rules: &RedactRules,
    depth: usize,
    hits: &mut Vec<RedactionHit>,
) -> Result<(), String> {
    if depth > MAX_REDACT_DEPTH {
        return Err(format!(
            "redact exceeded maximum nesting depth of {MAX_REDACT_DEPTH}"
        ));
    }
    match val {
        Value::Object(entries) => {
            for (k, v) in entries.iter_mut() {
                let child_path = format_child_key(display_path, k);
                redact_subtree(v, &child_path, rule, from_preset, rules, depth + 1, hits)?;
            }
            Ok(())
        }
        Value::Array(items) => {
            for (idx, item) in items.iter_mut().enumerate() {
                let child_path = format!("{display_path}[{idx}]");
                redact_subtree(item, &child_path, rule, from_preset, rules, depth + 1, hits)?;
            }
            Ok(())
        }
        other => {
            redact_leaf(other, display_path, rule, from_preset, rules, hits);
            Ok(())
        }
    }
}

fn redact_walk(
    val: &mut Value,
    display_path: &str,
    trail: &mut Vec<TrailStep<'_>>,
    rules: &RedactRules,
    presets_active: bool,
    depth: usize,
    hits: &mut Vec<RedactionHit>,
) -> Result<(), String> {
    if depth > MAX_REDACT_DEPTH {
        return Err(format!(
            "redact exceeded maximum nesting depth of {MAX_REDACT_DEPTH}"
        ));
    }

    match val {
        Value::Object(entries) => {
            for (k, v) in entries.iter_mut() {
                let child_path = format_child_key(display_path, k);
                let key_str = k.clone();
                let mut child_trail: Vec<TrailStep<'_>> = Vec::with_capacity(trail.len() + 1);
                child_trail.extend(trail.iter().cloned());
                child_trail.push(TrailStep::Key(key_str.as_str()));

                let explicit_path_rule = match_path_rules(&child_trail, rules);
                let key_rule = match_key_rules(&key_str, rules, presets_active);

                if let Some(rule) = explicit_path_rule {
                    redact_subtree(v, &child_path, &rule, false, rules, depth + 1, hits)?;
                } else if let Some(rule) = key_rule {
                    let from_preset = rule.starts_with("preset:");
                    redact_subtree(v, &child_path, &rule, from_preset, rules, depth + 1, hits)?;
                } else {
                    redact_walk(
                        v,
                        &child_path,
                        &mut child_trail,
                        rules,
                        presets_active,
                        depth + 1,
                        hits,
                    )?;
                }
            }
            Ok(())
        }
        Value::Array(items) => {
            for (idx, item) in items.iter_mut().enumerate() {
                let child_path = format!("{display_path}[{idx}]");
                trail.push(TrailStep::Index(idx));
                let matched_path = match_path_rules(trail, rules);
                let res = if let Some(rule) = matched_path {
                    redact_subtree(item, &child_path, &rule, false, rules, depth + 1, hits)
                } else {
                    redact_walk(
                        item,
                        &child_path,
                        trail,
                        rules,
                        presets_active,
                        depth + 1,
                        hits,
                    )
                };
                trail.pop();
                res?;
            }
            Ok(())
        }
        Value::Str(s) if presets_active => {
            if let Some(prefix_tag) = match_preset_value(s, &rules.replacement) {
                let rule = format!("preset:value({prefix_tag})");
                let replaced = redact_string_value(s, &rules.replacement, rules.keep_prefix);
                *val = Value::Str(replaced);
                hits.push(RedactionHit {
                    path: display_path.to_string(),
                    rule,
                });
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Redact sensitive fields and secret values inside `val` according to `rules`,
/// returning `(redacted_value, hits)` where `hits` contains only paths and rule names
/// (never original secret values).
pub fn redact_value(
    val: &Value,
    rules: &RedactRules,
) -> Result<(Value, Vec<RedactionHit>), String> {
    let mut out = val.clone();
    let mut hits = Vec::new();
    let mut trail = Vec::new();
    let presets_active = rules.presets_active();
    redact_walk(
        &mut out,
        "$",
        &mut trail,
        rules,
        presets_active,
        0,
        &mut hits,
    )?;
    Ok((out, hits))
}

/// Format redaction hits as a human-readable report (zero original secret values emitted).
pub fn format_redact_report_text(hits: &[RedactionHit]) -> String {
    if hits.is_empty() {
        return "Redacted 0 values.\n".to_string();
    }
    let noun = if hits.len() == 1 { "value" } else { "values" };
    let mut out = format!("Redacted {} {noun}:\n", hits.len());
    for hit in hits {
        let _ = writeln!(out, "  - {} [{}]", hit.path, hit.rule);
    }
    out
}

/// Format redaction hits as deterministic JSON (zero original secret values emitted).
pub fn format_redact_report_json(hits: &[RedactionHit]) -> String {
    let mut out = String::with_capacity(64 + hits.len() * 64);
    let _ = write!(out, "{{\"redacted_count\":{},\"hits\":[", hits.len());
    for (idx, hit) in hits.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str("{\"path\":");
        write_json_quoted(&hit.path, &mut out);
        out.push_str(",\"rule\":");
        write_json_quoted(&hit.rule, &mut out);
        out.push('}');
    }
    out.push_str("]}\n");
    out
}

fn resolve_redact_output_format(
    input_format: Format,
    opts: &RedactOptions<'_>,
) -> Result<Format, String> {
    if let Some(fmt) = opts.target_format {
        if fmt.family() != Family::Data {
            return Err(format!(
                "unsupported output format '{fmt}' ({}) for redact (expected json, jsonl, yaml, toml, ini, env, xml, csv, or tsv)",
                fmt.family()
            ));
        }
        return Ok(fmt);
    }
    if let Some(dest) = opts.out_path {
        if let Some(ext_fmt) = format_from_path(dest) {
            if ext_fmt.family() != Family::Data {
                return Err(format!(
                    "unsupported output file extension '{ext_fmt}' ({}) for redact (expected json, jsonl, yaml, toml, ini, env, xml, csv, or tsv)",
                    ext_fmt.family()
                ));
            }
            return Ok(ext_fmt);
        }
    }
    Ok(input_format)
}

/// Redact structured data already loaded as text in format `fmt`.
pub fn redact_from_str(
    input: &str,
    fmt: Format,
    opts: &RedactOptions<'_>,
) -> Result<RedactOutput, String> {
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid format '{fmt}' ({}): redact supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let output_format = resolve_redact_output_format(fmt, opts)?;
    let parsed =
        parse_data(input, fmt).map_err(|e| format!("Failed to parse input as {fmt}: {e}"))?;
    let (redacted, hits) = redact_value(&parsed, &opts.rules)?;

    let (rendered, output_bytes, output_path) = if opts.report_only && opts.out_path.is_none() {
        (String::new(), 0, None)
    } else {
        let text = emit_data_with_options(&redacted, output_format, &opts.data_format)?;
        let bytes = text.len();
        let out_p = if let Some(dest) = opts.out_path {
            write_file_atomic(dest, &text)?;
            Some(dest.to_path_buf())
        } else {
            None
        };
        (text, bytes, out_p)
    };

    Ok(RedactOutput {
        input_format: fmt,
        output_format,
        rendered,
        output_path,
        output_bytes,
        hits,
    })
}

/// Read structured data from `reader` (e.g. stdin) and redact it.
pub fn redact_from_reader<R: Read>(
    mut reader: R,
    opts: &RedactOptions<'_>,
) -> Result<RedactOutput, String> {
    let fmt = opts.from_format.unwrap_or(Format::Json);
    if fmt.family() != Family::Data {
        return Err(format!(
            "invalid --from format '{fmt}' ({}): redact supports structured data formats only (json, jsonl, yaml, toml, ini, env, xml, csv, tsv)",
            fmt.family()
        ));
    }
    let mut text = String::new();
    reader
        .read_to_string(&mut text)
        .map_err(|e| format!("Failed to read stdin: {e}"))?;
    redact_from_str(&text, fmt, opts)
}

/// Read a structured data file on disk (or stdin when `path == "-"`) and redact it.
pub fn redact_file(path: &Path, opts: &RedactOptions<'_>) -> Result<RedactOutput, String> {
    if path == Path::new("-") {
        return redact_from_reader(std::io::stdin().lock(), opts);
    }
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("File not found: {}", path.display()));
        }
        Err(e) => return Err(format!("Failed to stat {}: {e}", path.display())),
    };
    if meta.is_dir() {
        return Err(format!("Cannot redact directory: {}", path.display()));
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
    redact_from_str(&text, fmt, opts).map_err(|e| {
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
    use crate::data::parse_json;

    #[test]
    fn redacts_default_secret_keys_and_value_prefixes_without_false_positives() {
        let doc = parse_json(
            r#"{
              "app": "convto",
              "wednesday": "2026-11-30",
              "empty_password": "",
              "null_token": null,
              "db": {
                "host": "localhost",
                "password": "super-secret-password",
                "dsn": "postgres://user:pass@localhost/app"
              },
              "auth": {
                "api-key": "k-12345678",
                "client_secret": "cs-99999",
                "session_id": "sess-abc"
              },
              "notes": [
                "plain note",
                "ghp_1234567890abcdefghij",
                "github_pat_11ABCDEF0123456789",
                "sk-live-secret98765",
                "AKIAIOSFODNN7EXAMPLE",
                "-----BEGIN PRIVATE KEY-----\nMIIE...\n-----END PRIVATE KEY-----"
              ]
            }"#,
        )
        .unwrap();

        let rules = RedactRules {
            default_secrets: true,
            ..Default::default()
        };
        let (redacted, hits) = redact_value(&doc, &rules).unwrap();

        assert_eq!(hits.len(), 10);
        assert_eq!(
            redacted,
            parse_json(
                r#"{
                  "app": "convto",
                  "wednesday": "2026-11-30",
                  "empty_password": "",
                  "null_token": null,
                  "db": {
                    "host": "localhost",
                    "password": "[REDACTED]",
                    "dsn": "[REDACTED]"
                  },
                  "auth": {
                    "api-key": "[REDACTED]",
                    "client_secret": "[REDACTED]",
                    "session_id": "[REDACTED]"
                  },
                  "notes": [
                    "plain note",
                    "[REDACTED]",
                    "[REDACTED]",
                    "[REDACTED]",
                    "[REDACTED]",
                    "[REDACTED]"
                  ]
                }"#
            )
            .unwrap()
        );

        // Idempotent: re-scanning redacted output with --default-secrets yields 0 hits!
        let (_, second_hits) = redact_value(&redacted, &rules).unwrap();
        assert!(
            second_hits.is_empty(),
            "expected idempotent 0 hits, got {second_hits:?}"
        );

        // Report contains paths and rule names, NEVER original secrets.
        let report_text = format_redact_report_text(&hits);
        let report_json = format_redact_report_json(&hits);
        assert!(parse_json(&report_json).is_ok());
        for secret in [
            "super-secret-password",
            "postgres://user:pass",
            "k-12345678",
            "cs-99999",
            "ghp_1234567890",
            "AKIAIOSFODNN7EXAMPLE",
        ] {
            assert!(!report_text.contains(secret));
            assert!(!report_json.contains(secret));
        }
        assert!(report_text.contains("$.db.password"));
        assert!(report_json.contains("\"redacted_count\":10"));
    }

    #[test]
    fn supports_keys_key_contains_paths_replacement_and_utf8_keep_prefix() {
        let doc = parse_json(
            r#"{
              "email": "alice@example.com",
              "db": {"passphrase": "é😀secret-value", "short": "é"},
              "auth": {"token": "ghp_abcdef123456"},
              "users": [
                {"ssn": "111-11-1111", "name": "alice"},
                {"ssn": "222-22-2222", "name": "bob"}
              ]
            }"#,
        )
        .unwrap();

        let rules = RedactRules {
            keys: parse_key_list("EMAIL", "--keys").unwrap(),
            key_contains: parse_key_list("pass", "--key-contains").unwrap(),
            paths: parse_redact_paths("/auth/token,users[*].ssn,db.short").unwrap(),
            default_secrets: false,
            replacement: "***".to_string(),
            keep_prefix: Some(4),
        };
        let (redacted, hits) = redact_value(&doc, &rules).unwrap();
        assert_eq!(hits.len(), 6);
        assert_eq!(
            redacted,
            parse_json(
                r#"{
                  "email": "alic***",
                  "db": {"passphrase": "é😀se***", "short": "é***"},
                  "auth": {"token": "ghp_***"},
                  "users": [
                    {"ssn": "111-***", "name": "alice"},
                    {"ssn": "222-***", "name": "bob"}
                  ]
                }"#
            )
            .unwrap()
        );
    }

    #[test]
    fn enforces_recursion_depth_guard_and_path_validation() {
        let mut deep = Value::Str("ghp_1234567890".into());
        for _ in 0..=MAX_REDACT_DEPTH {
            deep = Value::Object(vec![("a".to_string(), deep)]);
        }
        let err = redact_value(&deep, &RedactRules::default()).unwrap_err();
        assert!(err.contains("maximum nesting depth"), "unexpected: {err}");

        assert!(parse_redact_paths("").is_err());
        assert!(parse_redact_path("/bad~2escape").is_err());
        assert!(parse_redact_path("$").is_err());
        assert!(parse_redact_path("items[-1]").is_err());
        assert!(parse_key_list("a,,b", "--keys").is_err());
    }
}
