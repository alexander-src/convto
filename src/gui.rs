use std::path::Path;
use std::process::Command;

use crate::detect::Backends;

const GTK4_UI_SCRIPT: &str = include_str!("gui.py");

pub fn has_gtk4_gui(backends: &Backends) -> bool {
    let Some(py) = backends.python3.as_deref() else {
        return false;
    };
    Command::new(py)
        .args([
            "-c",
            "import gi; gi.require_version('Gtk', '4.0'); from gi.repository import Gtk",
        ])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Parse an interactive fallback dialog input (from kdialog or zenity) into
/// `convto shrink` CLI arguments.
///
/// Supports percentages (`50%`), `lossless`, direct quality (`q=80` or
/// `quality=80`), and target sizes (`10MB`, `500 KB`). Returns `None` when the
/// user input is empty or whitespace-only.
pub fn build_fallback_shrink_args(
    choice: &str,
    notify: bool,
    files: &[String],
) -> Option<Vec<String>> {
    let trimmed = choice.trim();
    if trimmed.is_empty() {
        return None;
    }

    let mut args = vec!["shrink".to_string()];
    if notify {
        args.push("--notify".to_string());
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower == "lossless" {
        args.push("--lossless".to_string());
    } else if let Some(q) = lower
        .strip_prefix("quality=")
        .or_else(|| lower.strip_prefix("q="))
    {
        args.push("--quality".to_string());
        args.push(q.trim().to_string());
    } else if let Some(pct) = trimmed.strip_suffix('%') {
        args.push("--percent".to_string());
        args.push(pct.trim().to_string());
    } else {
        args.push("--target-size".to_string());
        args.push(trimmed.to_string());
    }

    args.push("--".to_string());
    args.extend(files.iter().cloned());
    Some(args)
}

/// Launch the interactive shrink dialog. Prefers native GTK4 (+ Libadwaita when installed)
/// and falls back cleanly to kdialog or zenity on minimal setups.
pub fn launch_shrink_gui(
    convto_bin: &Path,
    files: &[String],
    notify: bool,
    backends: &Backends,
) -> Result<(), String> {
    if files.is_empty() {
        return Err("No files provided to shrink dialog".to_string());
    }
    if has_gtk4_gui(backends) {
        let py = backends.python3.as_deref().unwrap();
        let status = Command::new(py)
            .arg("-c")
            .arg(GTK4_UI_SCRIPT)
            .arg(convto_bin)
            .arg(if notify { "1" } else { "0" })
            .args(files)
            .status()
            .map_err(|e| format!("Failed to launch GTK4 shrink dialog: {e}"))?;
        if status.success() {
            return Ok(());
        }
        return Err("Shrink dialog exited with an error".to_string());
    }

    // Fallback: kdialog (KDE) or zenity (GNOME/XFCE) simple prompt.
    let choice = if let Some(kdialog) = backends.kdialog.as_deref() {
        let out = Command::new(kdialog)
            .args([
                "--title",
                "convto - Shrink & Optimize",
                "--inputbox",
                "Enter target size (10MB, 500KB), percentage (50%), quality (q=80), or lossless:",
                "50%",
            ])
            .output()
            .map_err(|e| format!("Failed to run kdialog: {e}"))?;
        if !out.status.success() {
            return Ok(()); // cancelled by user
        }
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else if let Some(zenity) = backends.zenity.as_deref() {
        let out = Command::new(zenity)
            .args([
                "--entry",
                "--title=convto - Shrink & Optimize",
                "--text=Enter target size (10MB, 500KB), percentage (50%), quality (q=80), or lossless:",
                "--entry-text=50%",
            ])
            .output()
            .map_err(|e| format!("Failed to run zenity: {e}"))?;
        if !out.status.success() {
            return Ok(());
        }
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    } else {
        return Err(
            "Interactive shrink UI requires python3 + GTK4 (python-gobject), kdialog, or zenity"
                .to_string(),
        );
    };

    let Some(args) = build_fallback_shrink_args(&choice, notify, files) else {
        return Ok(());
    };

    let st = Command::new(convto_bin)
        .args(&args)
        .status()
        .map_err(|e| format!("Failed to run convto shrink: {e}"))?;
    if st.success() {
        Ok(())
    } else {
        Err("Shrink failed".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::build_fallback_shrink_args;

    #[test]
    fn empty_or_whitespace_choice_returns_none() {
        let files = vec!["photo.png".to_string()];
        assert_eq!(build_fallback_shrink_args("", false, &files), None);
        assert_eq!(build_fallback_shrink_args("   \t\n ", true, &files), None);
    }

    #[test]
    fn parses_percentage_choice() {
        let files = vec!["clip.mp4".to_string()];
        assert_eq!(
            build_fallback_shrink_args("50%", false, &files),
            Some(vec![
                "shrink".to_string(),
                "--percent".to_string(),
                "50".to_string(),
                "--".to_string(),
                "clip.mp4".to_string(),
            ])
        );
        assert_eq!(
            build_fallback_shrink_args(" 75 % ", true, &files),
            Some(vec![
                "shrink".to_string(),
                "--notify".to_string(),
                "--percent".to_string(),
                "75".to_string(),
                "--".to_string(),
                "clip.mp4".to_string(),
            ])
        );
    }

    #[test]
    fn parses_lossless_choice_case_insensitively() {
        let files = vec!["banner.png".to_string()];
        assert_eq!(
            build_fallback_shrink_args("LOSSLESS", false, &files),
            Some(vec![
                "shrink".to_string(),
                "--lossless".to_string(),
                "--".to_string(),
                "banner.png".to_string(),
            ])
        );
        assert_eq!(
            build_fallback_shrink_args("  lossless  ", true, &files),
            Some(vec![
                "shrink".to_string(),
                "--notify".to_string(),
                "--lossless".to_string(),
                "--".to_string(),
                "banner.png".to_string(),
            ])
        );
    }

    #[test]
    fn parses_quality_shorthand_and_long_form() {
        let files = vec!["photo.jpg".to_string()];
        assert_eq!(
            build_fallback_shrink_args("q=80", false, &files),
            Some(vec![
                "shrink".to_string(),
                "--quality".to_string(),
                "80".to_string(),
                "--".to_string(),
                "photo.jpg".to_string(),
            ])
        );
        assert_eq!(
            build_fallback_shrink_args("Q= 65 ", false, &files),
            Some(vec![
                "shrink".to_string(),
                "--quality".to_string(),
                "65".to_string(),
                "--".to_string(),
                "photo.jpg".to_string(),
            ])
        );
        assert_eq!(
            build_fallback_shrink_args("quality=75", true, &files),
            Some(vec![
                "shrink".to_string(),
                "--notify".to_string(),
                "--quality".to_string(),
                "75".to_string(),
                "--".to_string(),
                "photo.jpg".to_string(),
            ])
        );
    }

    #[test]
    fn parses_target_size_and_preserves_leading_dash_filenames_after_sentinel() {
        let files = vec!["-weird.jpg".to_string(), "second.jpg".to_string()];
        assert_eq!(
            build_fallback_shrink_args(" 2.5 MiB ", true, &files),
            Some(vec![
                "shrink".to_string(),
                "--notify".to_string(),
                "--target-size".to_string(),
                "2.5 MiB".to_string(),
                "--".to_string(),
                "-weird.jpg".to_string(),
                "second.jpg".to_string(),
            ])
        );
    }
}
