use std::fs;
use std::path::{Component, Path, PathBuf};

/// A resolved input file produced by expanding CLI arguments (including recursive directories).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputItem {
    /// Path to the file to convert or shrink.
    pub path: PathBuf,
    /// Relative parent subdirectory beneath a walked directory root, used to
    /// preserve hierarchy under `--out-dir`. `None` for explicitly passed files
    /// or files directly inside a walked root directory.
    pub rel_dir: Option<PathBuf>,
    /// True when discovered by walking a directory rather than passed explicitly.
    pub from_dir: bool,
}

/// Filtering and exclusion options for `walk_inputs_with_options`.
#[derive(Debug, Clone, Default)]
pub struct WalkOptions<'a> {
    /// Recurse into directory arguments.
    pub recursive: bool,
    /// Normalized lowercase extensions (without leading dot) to include; empty means all.
    pub ext_filter: &'a [String],
    /// Glob exclusion patterns (`*`, `?`, `**`) matched against basenames and `/`-normalized relative paths.
    pub excludes: &'a [String],
    /// Directory to skip when encountered inside a walked tree (e.g. a nested `--out-dir`).
    pub exclude_dir: Option<&'a Path>,
    /// File path to skip when encountered inside a walked tree (e.g. a nested `--manifest` file).
    pub exclude_file: Option<&'a Path>,
}

/// Normalize a single file extension token by trimming whitespace, stripping
/// leading dots, and lowercasing.
pub fn normalize_ext(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('.').to_ascii_lowercase();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// Parse a comma-separated `--ext` value (e.g. `"jpg,png"` or `".JSON, .Yaml"`).
pub fn parse_ext_filter(raw: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        match normalize_ext(part) {
            Some(ext) => {
                if !out.contains(&ext) {
                    out.push(ext);
                }
            }
            None => {
                return Err(format!("invalid empty extension in --ext '{raw}'"));
            }
        }
    }
    if out.is_empty() {
        return Err("--ext requires at least one file extension".to_string());
    }
    Ok(out)
}

/// Validate and normalize an `--exclude` glob pattern (rejecting empty patterns and
/// normalizing path separators to `/`).
pub fn parse_exclude_pattern(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("--exclude requires a non-empty glob pattern".to_string());
    }
    let normalized = trimmed.replace('\\', "/");
    let stripped = normalized.trim_start_matches("./");
    if stripped.is_empty() || stripped == "/" {
        return Err(format!("invalid --exclude pattern '{raw}'"));
    }
    Ok(stripped.to_string())
}

/// Return true if `path` matches any normalized extension in `exts` (or if `exts` is empty).
/// Supports compound extensions such as `tar.gz`, dotenv files (`.env`, `.env.local`), and single extensions.
pub fn matches_ext_filter(path: &Path, exts: &[String]) -> bool {
    if exts.is_empty() {
        return true;
    }
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    exts.iter().any(|ext| {
        if (ext == "env" || ext == "dotenv")
            && (lower == ".env"
                || (lower.starts_with(".env.")
                    && crate::format::format_from_path(path) == Some(crate::format::Format::Env)))
        {
            return true;
        }
        lower.len() > ext.len() + 1
            && lower.ends_with(ext.as_str())
            && lower.as_bytes()[lower.len() - ext.len() - 1] == b'.'
    })
}

/// Iterative O(N*M) wildcard matcher for a single path segment (`*` and `?`, no `/`).
fn match_segment(pat: &str, text: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Iterative O(P*S) segment-level glob matcher where `"**"` matches zero or more path segments.
fn match_path_segments(pat_segs: &[&str], path_segs: &[&str]) -> bool {
    let (mut pi, mut si) = (0usize, 0usize);
    let mut globstar_pi: Option<usize> = None;
    let mut globstar_si = 0usize;

    while si < path_segs.len() {
        if pi < pat_segs.len() && pat_segs[pi] == "**" {
            globstar_pi = Some(pi);
            pi += 1;
            globstar_si = si;
        } else if pi < pat_segs.len() && match_segment(pat_segs[pi], path_segs[si]) {
            pi += 1;
            si += 1;
        } else if let Some(gp) = globstar_pi {
            pi = gp + 1;
            globstar_si += 1;
            si = globstar_si;
        } else {
            return false;
        }
    }
    while pi < pat_segs.len() && pat_segs[pi] == "**" {
        pi += 1;
    }
    pi == pat_segs.len()
}

/// Match a glob pattern (`*`, `?`, `**`) against a `/`-normalized relative path.
///
/// - Patterns without `/` (after stripping an optional trailing `/`) match against the
///   entry's basename (at any depth).
/// - Patterns containing `/` match against the `/`-normalized relative path from the root.
/// - Patterns ending with `/` only match directories (and prune their subtree during walks).
/// - For directories (`is_dir == true`), patterns ending with `/**` also match the directory
///   itself so recursive walks can prune the subtree before descending.
pub fn glob_matches(pattern: &str, rel_path: &str, is_dir: bool) -> bool {
    let raw = pattern.trim().replace('\\', "/");
    let raw = raw.trim_start_matches("./");
    let dir_only = raw.ends_with('/');
    let pat = raw.trim_end_matches('/');
    if pat.is_empty() {
        return false;
    }
    if dir_only && !is_dir {
        return false;
    }

    let rel = rel_path
        .replace('\\', "/")
        .trim_start_matches("./")
        .trim_matches('/')
        .to_string();
    if rel.is_empty() {
        return false;
    }
    let basename = rel.rsplit('/').next().unwrap_or(&rel);

    if pat == "**" {
        return true;
    }

    if !pat.contains('/') {
        return match_segment(pat, basename);
    }

    let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
    let path_segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    if pat_segs.is_empty() || path_segs.is_empty() {
        return false;
    }
    if match_path_segments(&pat_segs, &path_segs) {
        return true;
    }

    // For directory pruning, `build/**` or `**/cache/**` also prunes the `build` / `cache`
    // directory itself so traversal never descends into excluded subtrees.
    if is_dir {
        let mut trimmed_end = pat_segs.len();
        while trimmed_end > 0 && pat_segs[trimmed_end - 1] == "**" {
            trimmed_end -= 1;
        }
        if trimmed_end > 0
            && trimmed_end < pat_segs.len()
            && match_path_segments(&pat_segs[..trimmed_end], &path_segs)
        {
            return true;
        }
    }

    false
}

fn path_to_slash_string(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        if let Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    parts.join("/")
}

fn matches_any_exclude(rel_path: &Path, is_dir: bool, excludes: &[String]) -> bool {
    if excludes.is_empty() {
        return false;
    }
    let rel_str = path_to_slash_string(rel_path);
    excludes
        .iter()
        .any(|pat| glob_matches(pat, &rel_str, is_dir))
}

/// Normalize a path lexically (making it absolute against CWD and collapsing `.` and `..`)
/// when `fs::canonicalize` is unavailable (for example, when `--out-dir` does not exist yet).
fn normalize_lexical(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve a path to a canonical identity when it exists, or canonicalize its deepest
/// existing ancestor + remaining tail, falling back to lexical normalization.
fn resolve_path_identity(path: &Path) -> PathBuf {
    if let Ok(canon) = fs::canonicalize(path) {
        return canon;
    }
    let lexical = normalize_lexical(path);
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = lexical.as_path();
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(mut canon_parent) = fs::canonicalize(parent) {
            for seg in tail.into_iter().rev() {
                canon_parent.push(seg);
            }
            return canon_parent;
        }
        cursor = parent;
    }
    lexical
}

fn same_path_identity(candidate: &Path, target_identity: &Path) -> bool {
    resolve_path_identity(candidate) == target_identity
}

/// Compute the effective output directory for an `InputItem`, preserving relative
/// subdirectory layout under `base_out_dir` when walking directory inputs.
pub fn item_out_dir(base_out_dir: Option<&Path>, rel_dir: Option<&Path>) -> Option<PathBuf> {
    match (base_out_dir, rel_dir) {
        (Some(base), Some(rel)) if !rel.as_os_str().is_empty() => Some(base.join(rel)),
        (Some(base), _) => Some(base.to_path_buf()),
        (None, _) => None,
    }
}

/// Expand CLI path arguments into a deterministic list of `InputItem`s.
///
/// - Directories require `recursive == true`; otherwise an actionable error is returned.
/// - Directory traversal uses `fs::symlink_metadata` and skips directory symlinks so
///   symlink cycles can never cause infinite recursion.
/// - Files discovered inside each directory root are sorted deterministically by path.
/// - Non-existent paths passed explicitly on the CLI are passed through as explicit items
///   so batch runners can report per-file missing errors cleanly.
pub fn walk_inputs(
    raw_inputs: &[String],
    recursive: bool,
    ext_filter: &[String],
) -> Result<Vec<InputItem>, String> {
    walk_inputs_with_options(
        raw_inputs,
        &WalkOptions {
            recursive,
            ext_filter,
            ..Default::default()
        },
    )
}

/// Expand CLI path arguments using full `WalkOptions` (recursion, extension filter,
/// glob exclusions with directory pruning, and nested output directory / manifest skipping).
pub fn walk_inputs_with_options(
    raw_inputs: &[String],
    opts: &WalkOptions<'_>,
) -> Result<Vec<InputItem>, String> {
    let exclude_dir_id = opts.exclude_dir.map(resolve_path_identity);
    let exclude_file_id = opts.exclude_file.map(resolve_path_identity);

    let mut items = Vec::new();
    for raw in raw_inputs {
        let path = PathBuf::from(raw);
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                if (opts.ext_filter.is_empty() || matches_ext_filter(&path, opts.ext_filter))
                    && !matches_any_exclude(&path, false, opts.excludes)
                {
                    items.push(InputItem {
                        path,
                        rel_dir: None,
                        from_dir: false,
                    });
                }
                continue;
            }
        };

        if meta.is_dir() {
            if !opts.recursive {
                return Err(format!(
                    "'{}' is a directory (pass -r/--recursive to process directories)",
                    path.display()
                ));
            }
            let mut dir_items = Vec::new();
            walk_dir(
                &path,
                &path,
                opts.ext_filter,
                opts.excludes,
                exclude_dir_id.as_deref(),
                exclude_file_id.as_deref(),
                &mut dir_items,
            )?;
            dir_items.sort_by(|a, b| a.path.cmp(&b.path));
            items.extend(dir_items);
        } else if matches_ext_filter(&path, opts.ext_filter)
            && !matches_any_exclude(&path, false, opts.excludes)
        {
            if let Some(ex_file) = exclude_file_id.as_deref() {
                if same_path_identity(&path, ex_file) {
                    continue;
                }
            }
            items.push(InputItem {
                path,
                rel_dir: None,
                from_dir: false,
            });
        }
    }
    Ok(items)
}

fn walk_dir(
    root: &Path,
    dir: &Path,
    ext_filter: &[String],
    excludes: &[String],
    exclude_dir_id: Option<&Path>,
    exclude_file_id: Option<&Path>,
    out: &mut Vec<InputItem>,
) -> Result<(), String> {
    let read = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read directory {}: {e}", dir.display()))?;
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| format!("Failed to read entry in {}: {e}", dir.display()))?;
        entries.push(entry.path());
    }
    entries.sort();

    for entry_path in entries {
        let sym_meta = match fs::symlink_metadata(&entry_path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let ft = sym_meta.file_type();
        let rel_path = entry_path
            .strip_prefix(root)
            .unwrap_or(entry_path.as_path());

        if ft.is_symlink() {
            // Never recurse into directory symlinks (prevents symlink cycles).
            // Regular-file symlinks are allowed if their target is a regular file.
            let is_target_file = fs::metadata(&entry_path)
                .map(|m| m.is_file())
                .unwrap_or(false);
            if !is_target_file {
                continue;
            }
        } else if ft.is_dir() {
            // Skip nested `--out-dir` so generated outputs are never re-ingested on re-runs.
            if let Some(ex_dir) = exclude_dir_id {
                if same_path_identity(&entry_path, ex_dir) {
                    continue;
                }
            }
            // Prune excluded directory subtrees before reading/descending into them.
            if matches_any_exclude(rel_path, true, excludes) {
                continue;
            }
            walk_dir(
                root,
                &entry_path,
                ext_filter,
                excludes,
                exclude_dir_id,
                exclude_file_id,
                out,
            )?;
            continue;
        } else if !ft.is_file() {
            continue;
        }

        if let Some(ex_file) = exclude_file_id {
            if same_path_identity(&entry_path, ex_file) {
                continue;
            }
        }
        if matches_any_exclude(rel_path, false, excludes) {
            continue;
        }
        if !matches_ext_filter(&entry_path, ext_filter) {
            continue;
        }

        let rel_dir = entry_path
            .parent()
            .and_then(|p| p.strip_prefix(root).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
            .map(Path::to_path_buf);

        out.push(InputItem {
            path: entry_path,
            rel_dir,
            from_dir: true,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static WALK_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = WALK_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("convto-walk-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn parses_and_matches_extensions_case_insensitively() {
        let exts = parse_ext_filter(".JSON, yaml , .Tar.Gz,json").unwrap();
        assert_eq!(exts, vec!["json", "yaml", "tar.gz"]);

        assert!(matches_ext_filter(Path::new("config.JSON"), &exts));
        assert!(matches_ext_filter(Path::new("dir/data.yaml"), &exts));
        assert!(matches_ext_filter(Path::new("bundle.TAR.GZ"), &exts));
        assert!(!matches_ext_filter(Path::new("notes.txt"), &exts));
        assert!(!matches_ext_filter(Path::new("myjson"), &exts));
        assert!(!matches_ext_filter(Path::new(".json"), &exts));

        assert!(parse_ext_filter("").is_err());
        assert!(parse_ext_filter("jpg,,png").is_err());
        assert!(parse_ext_filter(".").is_err());
    }

    #[test]
    fn glob_matching_supports_wildcards_globstar_basenames_and_dir_pruning() {
        // Basename patterns match at any depth.
        assert!(glob_matches("*.tmp", "draft.tmp", false));
        assert!(glob_matches("*.tmp", "a/b/draft.tmp", false));
        assert!(!glob_matches("*.tmp", "a/b/draft.json", false));
        assert!(glob_matches("img_?.png", "sub/img_1.png", false));
        assert!(!glob_matches("img_?.png", "sub/img_10.png", false));
        assert!(glob_matches("node_modules", "web/node_modules", true));

        // Directory-only trailing slash matches dirs, not files.
        assert!(glob_matches("cache/", "a/cache", true));
        assert!(!glob_matches("cache/", "a/cache", false));

        // Relative path patterns with `*` and `**`.
        assert!(glob_matches("build/**", "build/out.json", false));
        assert!(glob_matches("build/**", "build/deep/sub/out.json", false));
        assert!(glob_matches("build/**", "build", true)); // dir pruning!
        assert!(!glob_matches("build/**", "other/build/out.json", false));

        assert!(glob_matches("**/cache/**", "cache/a.png", false));
        assert!(glob_matches("**/cache/**", "a/b/cache/c/d.png", false));
        assert!(glob_matches("**/cache/**", "a/b/cache", true)); // dir pruning!
        assert!(!glob_matches("**/cache/**", "a/b/cached/d.png", false));

        // Single `*` does NOT cross `/` and does NOT falsely prune `build` for `build/*`.
        assert!(glob_matches("build/*", "build/a.json", false));
        assert!(!glob_matches("build/*", "build/sub/a.json", false));
        assert!(!glob_matches("build/*", "build", true));

        // Backslashes in patterns or paths are normalized cleanly (Windows portability).
        assert!(glob_matches(
            r"assets\**\*.bak",
            r"assets\sub\pic.bak",
            false
        ));

        // Pathological wildcard input finishes instantaneously (non-exponential).
        let long = format!("{}b", "a".repeat(64));
        assert!(!glob_matches("*a*a*a*a*a*a*a*a*c", &long, false));

        assert!(parse_exclude_pattern("").is_err());
        assert!(parse_exclude_pattern("   ").is_err());
        assert!(parse_exclude_pattern("./").is_err());
        assert_eq!(parse_exclude_pattern(r".\build\**").unwrap(), "build/**");
    }

    #[test]
    fn walks_nested_directories_deterministically_with_ext_filter() {
        let root = TempDir::new("nested");
        let sub_b = root.path.join("b_sub");
        let sub_a = root.path.join("a_sub").join("deep");
        fs::create_dir_all(&sub_b).unwrap();
        fs::create_dir_all(&sub_a).unwrap();

        fs::write(root.path.join("z.json"), "{}").unwrap();
        fs::write(root.path.join("a.txt"), "hi").unwrap();
        fs::write(sub_b.join("two.JSON"), "{}").unwrap();
        fs::write(sub_a.join("one.json"), "{}").unwrap();
        fs::write(sub_a.join("skip.toml"), "a = 1").unwrap();

        let root_str = root.path.display().to_string();

        // Without -r, passing a directory errors with an actionable hint.
        let err = walk_inputs(std::slice::from_ref(&root_str), false, &[]).unwrap_err();
        assert!(
            err.contains("-r/--recursive"),
            "expected recursive hint, got: {err}"
        );

        // Full recursive walk returns deterministically sorted paths with rel_dir populated.
        let all = walk_inputs(std::slice::from_ref(&root_str), true, &[]).unwrap();
        let rel_paths: Vec<PathBuf> = all
            .iter()
            .map(|item| item.path.strip_prefix(&root.path).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            rel_paths,
            vec![
                PathBuf::from("a.txt"),
                PathBuf::from("a_sub").join("deep").join("one.json"),
                PathBuf::from("a_sub").join("deep").join("skip.toml"),
                PathBuf::from("b_sub").join("two.JSON"),
                PathBuf::from("z.json"),
            ]
        );
        assert!(all.iter().all(|item| item.from_dir));
        assert_eq!(all[0].rel_dir, None);
        assert_eq!(all[1].rel_dir, Some(PathBuf::from("a_sub").join("deep")));
        assert_eq!(all[3].rel_dir, Some(PathBuf::from("b_sub")));
        assert_eq!(all[4].rel_dir, None);

        // With --ext json, only JSON files (case-insensitive) are returned.
        let exts = parse_ext_filter(".json").unwrap();
        let filtered = walk_inputs(&[root_str], true, &exts).unwrap();
        let filtered_rel: Vec<PathBuf> = filtered
            .iter()
            .map(|item| item.path.strip_prefix(&root.path).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            filtered_rel,
            vec![
                PathBuf::from("a_sub").join("deep").join("one.json"),
                PathBuf::from("b_sub").join("two.JSON"),
                PathBuf::from("z.json"),
            ]
        );
    }

    #[test]
    fn skips_nested_out_dir_manifest_and_prunes_excluded_globs() {
        let root = TempDir::new("exclude_and_nested_out");
        let keep_dir = root.path.join("keep");
        let nested_out = root.path.join("out");
        let nested_out_sub = nested_out.join("keep");
        let ignored_dir = root.path.join("build");
        let deep_cache = root.path.join("keep").join("cache");
        fs::create_dir_all(&keep_dir).unwrap();
        fs::create_dir_all(&nested_out_sub).unwrap();
        fs::create_dir_all(&ignored_dir).unwrap();
        fs::create_dir_all(&deep_cache).unwrap();

        fs::write(root.path.join("root.json"), "{}").unwrap();
        fs::write(root.path.join("draft.tmp.json"), "{}").unwrap();
        fs::write(root.path.join("manifest.json"), "{}").unwrap();
        fs::write(keep_dir.join("good.json"), "{}").unwrap();
        fs::write(nested_out.join("prev.json"), "{}").unwrap();
        fs::write(nested_out_sub.join("prev_sub.json"), "{}").unwrap();
        fs::write(ignored_dir.join("artifact.json"), "{}").unwrap();
        fs::write(deep_cache.join("cached.json"), "{}").unwrap();

        let root_str = root.path.display().to_string();
        let excludes = vec![
            parse_exclude_pattern("*.tmp.json").unwrap(),
            parse_exclude_pattern("build/**").unwrap(),
            parse_exclude_pattern("**/cache/**").unwrap(),
        ];
        // Pass a non-normalized nested --out-dir path (`root/keep/../out`) to prove canonical matching.
        let unnormalized_out = root.path.join("keep").join("..").join("out");
        let manifest_path = root.path.join("manifest.json");

        let found = walk_inputs_with_options(
            &[root_str],
            &WalkOptions {
                recursive: true,
                ext_filter: &[],
                excludes: &excludes,
                exclude_dir: Some(&unnormalized_out),
                exclude_file: Some(&manifest_path),
            },
        )
        .unwrap();

        let rels: Vec<PathBuf> = found
            .iter()
            .map(|item| item.path.strip_prefix(&root.path).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            rels,
            vec![
                PathBuf::from("keep").join("good.json"),
                PathBuf::from("root.json"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn skips_symlink_directory_cycles_without_looping() {
        use std::os::unix::fs::symlink;

        let root = TempDir::new("symlink_cycle");
        let sub = root.path.join("child");
        fs::create_dir_all(&sub).unwrap();
        fs::write(root.path.join("top.json"), "{}").unwrap();
        fs::write(sub.join("nested.json"), "{}").unwrap();

        // Create a directory symlink pointing back to root (infinite cycle if followed),
        // plus a broken symlink.
        symlink(&root.path, sub.join("loop_to_parent")).unwrap();
        symlink(root.path.join("does_not_exist"), sub.join("broken_link")).unwrap();

        let root_str = root.path.display().to_string();
        let found = walk_inputs(&[root_str], true, &[]).unwrap();
        let names: Vec<PathBuf> = found
            .iter()
            .map(|item| item.path.strip_prefix(&root.path).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            names,
            vec![
                PathBuf::from("child").join("nested.json"),
                PathBuf::from("top.json")
            ]
        );
    }

    #[test]
    fn item_out_dir_preserves_subdirectories_under_out_dir() {
        assert_eq!(item_out_dir(None, Some(Path::new("sub"))), None);
        assert_eq!(
            item_out_dir(Some(Path::new("out")), None),
            Some(PathBuf::from("out"))
        );
        assert_eq!(
            item_out_dir(Some(Path::new("out")), Some(Path::new(""))),
            Some(PathBuf::from("out"))
        );
        assert_eq!(
            item_out_dir(Some(Path::new("out")), Some(&PathBuf::from("a").join("b"))),
            Some(PathBuf::from("out").join("a").join("b"))
        );
    }
}
