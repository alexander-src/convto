use std::fs;
use std::path::{Path, PathBuf};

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

/// Return true if `path` matches any normalized extension in `exts` (or if `exts` is empty).
/// Supports compound extensions such as `tar.gz` as well as single extensions.
pub fn matches_ext_filter(path: &Path, exts: &[String]) -> bool {
    if exts.is_empty() {
        return true;
    }
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = file_name.to_ascii_lowercase();
    exts.iter().any(|ext| {
        lower.len() > ext.len() + 1
            && lower.ends_with(ext.as_str())
            && lower.as_bytes()[lower.len() - ext.len() - 1] == b'.'
    })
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
    let mut items = Vec::new();
    for raw in raw_inputs {
        let path = PathBuf::from(raw);
        let meta = match fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => {
                if ext_filter.is_empty() || matches_ext_filter(&path, ext_filter) {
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
            if !recursive {
                return Err(format!(
                    "'{}' is a directory (pass -r/--recursive to process directories)",
                    path.display()
                ));
            }
            let mut dir_items = Vec::new();
            walk_dir(&path, &path, ext_filter, &mut dir_items)?;
            dir_items.sort_by(|a, b| a.path.cmp(&b.path));
            items.extend(dir_items);
        } else if matches_ext_filter(&path, ext_filter) {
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
            walk_dir(root, &entry_path, ext_filter, out)?;
            continue;
        } else if !ft.is_file() {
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
    fn walks_nested_directories_deterministically_with_ext_filter() {
        let root = TempDir::new("nested");
        let sub_b = root.path.join("b_sub");
        let sub_a = root.path.join("a_sub/deep");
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
                PathBuf::from("a_sub/deep/one.json"),
                PathBuf::from("a_sub/deep/skip.toml"),
                PathBuf::from("b_sub/two.JSON"),
                PathBuf::from("z.json"),
            ]
        );
        assert!(all.iter().all(|item| item.from_dir));
        assert_eq!(all[0].rel_dir, None);
        assert_eq!(all[1].rel_dir, Some(PathBuf::from("a_sub/deep")));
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
                PathBuf::from("a_sub/deep/one.json"),
                PathBuf::from("b_sub/two.JSON"),
                PathBuf::from("z.json"),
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
                PathBuf::from("child/nested.json"),
                PathBuf::from("top.json")
            ]
        );
    }

    #[test]
    fn item_out_dir_preserves_subdirectories_under_out_dir() {
        assert_eq!(item_out_dir(None, Some(Path::new("sub"))), None);
        assert_eq!(
            item_out_dir(Some(Path::new("/out")), None),
            Some(PathBuf::from("/out"))
        );
        assert_eq!(
            item_out_dir(Some(Path::new("/out")), Some(Path::new(""))),
            Some(PathBuf::from("/out"))
        );
        assert_eq!(
            item_out_dir(Some(Path::new("/out")), Some(Path::new("a/b"))),
            Some(PathBuf::from("/out/a/b"))
        );
    }
}
