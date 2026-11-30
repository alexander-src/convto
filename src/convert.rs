use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::data;
use crate::detect::Backends;
use crate::format::{detect_format, stem_without_format, Family, Format};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Default)]
pub struct ConvertOptions {
    pub overwrite: bool,
    pub force_same: bool,
    pub delete_source: bool,
    pub dry_run: bool,
    pub out_dir: Option<PathBuf>,
    pub quality: Option<u8>,
    pub strip_metadata: bool,
    pub max_dim: Option<u32>,
    pub fps: Option<f64>,
    pub audio_bitrate: Option<String>,
    pub data_format: data::DataFormatOptions,
}

/// Validate a `--resize` / `--max-dim` pixel limit (`>= 32`).
pub fn parse_max_dim(raw: &str) -> Result<u32, String> {
    match raw.trim().parse::<u32>() {
        Ok(px) if px >= 32 => Ok(px),
        _ => Err(format!(
            "invalid dimension '{raw}' (expected integer >= 32)"
        )),
    }
}

/// Validate an `--fps` frame rate value (finite, `0.1..=240.0`).
pub fn parse_fps(raw: &str) -> Result<f64, String> {
    match raw.trim().parse::<f64>() {
        Ok(fps) if fps.is_finite() && (0.1..=240.0).contains(&fps) => Ok(fps),
        _ => Err(format!("invalid --fps '{raw}' (expected 0.1..=240)")),
    }
}

/// Validate and normalize an `--audio-bitrate` value matching `^[1-9][0-9]*[kKmM]?$`
/// (for example `128k`, `192k`, `320k`, `1M`). Normalizes `K` -> `k` and `m` -> `M`
/// so ffmpeg never misinterprets lowercase `m` as milli.
pub fn parse_audio_bitrate(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("invalid --audio-bitrate '' (examples: 128k, 192k, 320k, 1M)".to_string());
    }
    let bytes = t.as_bytes();
    let (digits, suffix) = match bytes[bytes.len() - 1] {
        b'k' | b'K' => (&t[..t.len() - 1], Some('k')),
        b'm' | b'M' => (&t[..t.len() - 1], Some('M')),
        _ => (t, None),
    };
    if digits.is_empty()
        || !matches!(digits.as_bytes()[0], b'1'..=b'9')
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || digits.parse::<u32>().is_err()
    {
        return Err(format!(
            "invalid --audio-bitrate '{raw}' (examples: 128k, 192k, 320k, 1M)"
        ));
    }
    let mut out = String::with_capacity(digits.len() + 1);
    out.push_str(digits);
    if let Some(s) = suffix {
        out.push(s);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Converted {
        source: PathBuf,
        source_format: Format,
        outputs: Vec<PathBuf>,
        backend: String,
    },
    DryRun {
        source: PathBuf,
        source_format: Format,
        destination: PathBuf,
        backend: String,
    },
    Skipped {
        source: PathBuf,
        reason: String,
    },
}

struct TempFileGuard {
    path: PathBuf,
    armed: bool,
}

impl TempFileGuard {
    fn new(dir: &Path, ext: &str) -> Self {
        let pid = std::process::id();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".convto-{pid}-{seq}.tmp.{ext}"));
        Self { path, armed: true }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn commit(mut self, dest: &Path) -> Result<(), String> {
        fs::rename(&self.path, dest).map_err(|e| {
            format!(
                "Failed to move temporary output {} to {}: {e}",
                self.path.display(),
                dest.display()
            )
        })?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn create(parent: &Path) -> Result<Self, String> {
        let pid = std::process::id();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".convto-stage-{pid}-{seq}"));
        fs::create_dir_all(&path)
            .map_err(|e| format!("Failed to create staging dir {}: {e}", path.display()))?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub fn pick_destination(
    src: &Path,
    target: Format,
    out_dir: Option<&Path>,
    overwrite: bool,
) -> Result<PathBuf, String> {
    pick_destination_inner(src, target, out_dir, overwrite, true, None)
}

fn reservation_key(path: &Path) -> PathBuf {
    let Some(file_name) = path.file_name() else {
        return path.to_path_buf();
    };
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    if let Ok(canon_parent) = fs::canonicalize(parent) {
        canon_parent.join(file_name)
    } else {
        let mut norm = PathBuf::new();
        for comp in path.components() {
            if comp != Component::CurDir {
                norm.push(comp);
            }
        }
        if norm.as_os_str().is_empty() {
            path.to_path_buf()
        } else {
            norm
        }
    }
}

fn pick_destination_inner(
    src: &Path,
    target: Format,
    out_dir: Option<&Path>,
    overwrite: bool,
    create_dir: bool,
    reserved: Option<&Mutex<HashSet<PathBuf>>>,
) -> Result<PathBuf, String> {
    let dir = match out_dir {
        Some(d) => {
            if create_dir {
                fs::create_dir_all(d).map_err(|e| {
                    format!("Failed to create output directory {}: {e}", d.display())
                })?;
            }
            d.to_path_buf()
        }
        None => src
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
    };
    let stem = stem_without_format(src);
    let ext = target.ext();
    let base = dir.join(format!("{stem}.{ext}"));

    let mut guard = reserved.map(|m| m.lock().unwrap());
    let is_claimed = |g: &Option<std::sync::MutexGuard<'_, HashSet<PathBuf>>>, p: &Path| {
        g.as_ref()
            .is_some_and(|set| set.contains(&reservation_key(p)))
    };

    if !paths_refer_to_same(src, &base)
        && !is_claimed(&guard, &base)
        && (overwrite || !base.exists())
    {
        if let Some(set) = guard.as_mut() {
            set.insert(reservation_key(&base));
        }
        return Ok(base);
    }
    for n in 1..=9999u32 {
        let candidate = dir.join(format!("{stem} ({n}).{ext}"));
        if !candidate.exists()
            && !paths_refer_to_same(src, &candidate)
            && !is_claimed(&guard, &candidate)
        {
            if let Some(set) = guard.as_mut() {
                set.insert(reservation_key(&candidate));
            }
            return Ok(candidate);
        }
    }
    Err(format!(
        "Could not find a free output filename for {} in {}",
        src.display(),
        dir.display()
    ))
}

fn pick_page_destination(
    dir: &Path,
    stem: &str,
    page: usize,
    ext: &str,
    overwrite: bool,
    reserved: Option<&Mutex<HashSet<PathBuf>>>,
) -> PathBuf {
    let mut guard = reserved.map(|m| m.lock().unwrap());
    let is_claimed = |g: &Option<std::sync::MutexGuard<'_, HashSet<PathBuf>>>, p: &Path| {
        g.as_ref()
            .is_some_and(|set| set.contains(&reservation_key(p)))
    };

    let base = dir.join(format!("{stem}-page-{page}.{ext}"));
    if !is_claimed(&guard, &base) && (overwrite || !base.exists()) {
        if let Some(set) = guard.as_mut() {
            set.insert(reservation_key(&base));
        }
        return base;
    }
    for n in 1..=9999u32 {
        let candidate = dir.join(format!("{stem}-page-{page} ({n}).{ext}"));
        if !candidate.exists() && !is_claimed(&guard, &candidate) {
            if let Some(set) = guard.as_mut() {
                set.insert(reservation_key(&candidate));
            }
            return candidate;
        }
    }
    base
}

fn paths_refer_to_same(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

pub fn convert_file(
    src: &Path,
    target: Format,
    backends: &Backends,
    opts: &ConvertOptions,
) -> Result<Outcome, String> {
    convert_file_inner(src, target, backends, opts, None)
}

pub fn convert_file_with_reservations(
    src: &Path,
    target: Format,
    backends: &Backends,
    opts: &ConvertOptions,
    reserved: &Mutex<HashSet<PathBuf>>,
) -> Result<Outcome, String> {
    convert_file_inner(src, target, backends, opts, Some(reserved))
}

fn convert_file_inner(
    src: &Path,
    target: Format,
    backends: &Backends,
    opts: &ConvertOptions,
    reserved: Option<&Mutex<HashSet<PathBuf>>>,
) -> Result<Outcome, String> {
    if !src.exists() {
        return Err(format!("File not found: {}", src.display()));
    }
    if src.is_dir() {
        return Err(format!("Cannot convert directory: {}", src.display()));
    }
    let src_fmt =
        detect_format(src).ok_or_else(|| format!("Unrecognized file format: {}", src.display()))?;

    let reformat_data =
        src_fmt.family() == Family::Data && opts.data_format.has_explicit_formatting();
    if src_fmt == target && !opts.force_same && !reformat_data {
        return Ok(Outcome::Skipped {
            source: src.to_path_buf(),
            reason: format!("already {target}"),
        });
    }

    if !src_fmt.valid_targets().contains(&target) {
        return Err(format!(
            "Cannot convert {} ({}) to {}",
            src.display(),
            src_fmt,
            target
        ));
    }

    let backend_label = planned_backend_name_with_opts(src_fmt, target, backends, opts)?;
    let dest = pick_destination_inner(
        src,
        target,
        opts.out_dir.as_deref(),
        opts.overwrite,
        !opts.dry_run,
        reserved,
    )?;
    let out_dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if opts.dry_run {
        return Ok(Outcome::DryRun {
            source: src.to_path_buf(),
            source_format: src_fmt,
            destination: dest,
            backend: backend_label,
        });
    }

    let outputs = match (src_fmt.family(), target.family()) {
        (Family::Data, Family::Data) => {
            convert_data_file(src, src_fmt, target, out_dir, &dest, &opts.data_format)?;
            vec![dest]
        }
        (Family::Image, Family::Image | Family::Gif | Family::Pdf)
        | (Family::Gif, Family::Image) => {
            convert_image_file(src, src_fmt, target, out_dir, &dest, backends, opts)?;
            vec![dest]
        }
        (Family::Gif, Family::Video)
        | (Family::Audio, Family::Audio)
        | (Family::Video, Family::Video | Family::Audio | Family::Gif) => {
            convert_media_file(src, src_fmt, target, out_dir, &dest, backends, opts)?;
            vec![dest]
        }
        (Family::Pdf, Family::Image | Family::Document) => {
            convert_pdf_file(src, target, out_dir, &dest, backends, opts, reserved)?
        }
        (Family::Archive, Family::Archive) => {
            convert_archive_file(src, src_fmt, target, out_dir, &dest, backends)?;
            vec![dest]
        }
        (Family::Document, Family::Document | Family::Pdf) => {
            convert_document_file(src, target, out_dir, &dest, backends)?;
            vec![dest]
        }
        _ => {
            return Err(format!("No conversion path from {src_fmt} to {target}"));
        }
    };

    if opts.delete_source {
        fs::remove_file(src).map_err(|e| {
            format!(
                "Converted successfully, but failed to delete source {}: {e}",
                src.display()
            )
        })?;
    }

    Ok(Outcome::Converted {
        source: src.to_path_buf(),
        source_format: src_fmt,
        outputs,
        backend: backend_label,
    })
}

#[cfg(test)]
fn planned_backend_name(
    src_fmt: Format,
    target: Format,
    backends: &Backends,
) -> Result<String, String> {
    planned_backend_name_with_opts(src_fmt, target, backends, &ConvertOptions::default())
}

fn planned_backend_name_with_opts(
    src_fmt: Format,
    target: Format,
    backends: &Backends,
    opts: &ConvertOptions,
) -> Result<String, String> {
    match (src_fmt.family(), target.family()) {
        (Family::Data, Family::Data) => Ok("builtin".to_string()),
        (Family::Image, Family::Image | Family::Gif | Family::Pdf)
        | (Family::Gif, Family::Image) => {
            let prefer_magick_for_svg =
                src_fmt == Format::Svg && (opts.max_dim.is_some() || opts.strip_metadata);
            if src_fmt == Format::Svg
                && target == Format::Png
                && backends.rsvg_convert.is_some()
                && (!prefer_magick_for_svg || backends.image_tool().is_none())
            {
                Ok("rsvg-convert".to_string())
            } else if backends.magick.is_some() {
                Ok("magick".to_string())
            } else if backends.convert.is_some() {
                Ok("convert".to_string())
            } else {
                Err("Image conversion requires ImageMagick ('magick' or 'convert')".to_string())
            }
        }
        (Family::Gif, Family::Video)
        | (Family::Audio, Family::Audio)
        | (Family::Video, Family::Video | Family::Audio | Family::Gif) => {
            if backends.ffmpeg.is_some() {
                Ok("ffmpeg".to_string())
            } else {
                Err("Audio/video conversion requires 'ffmpeg'".to_string())
            }
        }
        (Family::Pdf, Family::Document) if target == Format::Txt => {
            if backends.pdftotext.is_some() {
                Ok("pdftotext".to_string())
            } else {
                Err("PDF to text conversion requires 'pdftotext' (poppler)".to_string())
            }
        }
        (Family::Pdf, Family::Image) => {
            if target == Format::Webp && backends.image_tool().is_none() {
                return Err(
                    "PDF to WebP conversion requires ImageMagick ('magick' or 'convert')"
                        .to_string(),
                );
            }
            if backends.pdftoppm.is_some() {
                Ok("pdftoppm".to_string())
            } else if backends.magick.is_some() {
                Ok("magick".to_string())
            } else if backends.convert.is_some() {
                Ok("convert".to_string())
            } else {
                Err(
                    "PDF to image conversion requires 'pdftoppm' (poppler) or ImageMagick"
                        .to_string(),
                )
            }
        }
        (Family::Archive, Family::Archive) => {
            let extract = planned_archive_extract_tool(src_fmt, backends)?;
            let pack = planned_archive_pack_tool(target, backends)?;
            if extract == pack {
                Ok(extract.to_string())
            } else {
                Ok(format!("{extract}+{pack}"))
            }
        }
        (Family::Document, Family::Document | Family::Pdf) => {
            if target == Format::Pdf && backends.libreoffice.is_some() {
                Ok("libreoffice".to_string())
            } else if backends.pandoc.is_some() {
                Ok("pandoc".to_string())
            } else if backends.libreoffice.is_some() {
                Ok("libreoffice".to_string())
            } else {
                Err("Document conversion requires 'pandoc' or 'libreoffice'".to_string())
            }
        }
        _ => Err(format!("Unsupported conversion: {src_fmt} -> {target}")),
    }
}

fn planned_archive_extract_tool(
    src_fmt: Format,
    backends: &Backends,
) -> Result<&'static str, String> {
    match src_fmt {
        Format::Tar | Format::TarGz | Format::TarXz | Format::TarBz2 => {
            if backends.tar.is_some() {
                Ok("tar")
            } else if backends.bsdtar.is_some() {
                Ok("bsdtar")
            } else {
                Err("Extracting tar archives requires 'tar' or 'bsdtar'".to_string())
            }
        }
        Format::TarZst => {
            let tool = if backends.tar.is_some() {
                "tar"
            } else if backends.bsdtar.is_some() {
                "bsdtar"
            } else {
                return Err(
                    "Extracting tar.zst archives requires 'tar' or 'bsdtar' and 'zstd'".to_string(),
                );
            };
            if backends.zstd.is_none() {
                return Err("Extracting tar.zst archives requires 'zstd'".to_string());
            }
            Ok(tool)
        }
        Format::Zip => {
            if backends.bsdtar.is_some() {
                Ok("bsdtar")
            } else if backends.unzip.is_some() {
                Ok("unzip")
            } else if backends.seven_z.is_some() {
                Ok("7z")
            } else {
                Err("Extracting ZIP archives requires 'bsdtar', 'unzip', or '7z'".to_string())
            }
        }
        Format::SevenZ => {
            if backends.seven_z.is_some() {
                Ok("7z")
            } else {
                Err("Extracting 7z archives requires '7z'".to_string())
            }
        }
        Format::Rar => {
            if backends.seven_z.is_some() {
                Ok("7z")
            } else if backends.unrar.is_some() {
                Ok("unrar")
            } else {
                Err("Extracting RAR archives requires '7z' or 'unrar'".to_string())
            }
        }
        _ => Err(format!("Unsupported archive format: {src_fmt}")),
    }
}

fn planned_archive_pack_tool(target: Format, backends: &Backends) -> Result<&'static str, String> {
    match target {
        Format::Zip => {
            if backends.zip.is_some() {
                Ok("zip")
            } else if backends.bsdtar.is_some() {
                Ok("bsdtar")
            } else if backends.seven_z.is_some() {
                Ok("7z")
            } else {
                Err("Creating ZIP archives requires 'zip', 'bsdtar', or '7z'".to_string())
            }
        }
        Format::SevenZ => {
            if backends.seven_z.is_some() {
                Ok("7z")
            } else {
                Err("Creating 7z archives requires '7z'".to_string())
            }
        }
        Format::Tar | Format::TarGz | Format::TarXz | Format::TarBz2 => {
            if backends.tar.is_some() {
                Ok("tar")
            } else if backends.bsdtar.is_some() {
                Ok("bsdtar")
            } else {
                Err("Creating tar archives requires 'tar' or 'bsdtar'".to_string())
            }
        }
        Format::TarZst => {
            let tool = if backends.tar.is_some() {
                "tar"
            } else if backends.bsdtar.is_some() {
                "bsdtar"
            } else {
                return Err(
                    "Creating tar.zst archives requires 'tar' or 'bsdtar' and 'zstd'".to_string(),
                );
            };
            if backends.zstd.is_none() {
                return Err("Creating tar.zst archives requires 'zstd'".to_string());
            }
            Ok(tool)
        }
        _ => Err(format!("Cannot pack archive target: {target}")),
    }
}

fn convert_data_file(
    src: &Path,
    src_fmt: Format,
    target: Format,
    out_dir: &Path,
    dest: &Path,
    data_format: &data::DataFormatOptions,
) -> Result<(), String> {
    let text =
        fs::read_to_string(src).map_err(|e| format!("Failed to read {}: {e}", src.display()))?;
    let tmp = TempFileGuard::new(out_dir, target.ext());
    let mut file = fs::File::create(tmp.path())
        .map_err(|e| format!("Failed to write {}: {e}", tmp.path().display()))?;
    data::convert_data_to_writer_with_options(text, src_fmt, target, data_format, &mut file)?;
    drop(file);
    tmp.commit(dest)
}

fn build_rsvg_convert_command(
    rsvg: &Path,
    src: &Path,
    tmp_out: &Path,
    opts: &ConvertOptions,
) -> Command {
    let mut cmd = Command::new(rsvg);
    cmd.arg("-f").arg("png");
    if let Some(max_dim) = opts.max_dim {
        let px = max_dim.to_string();
        cmd.arg("-a").arg("-w").arg(&px).arg("-h").arg(&px);
    }
    cmd.arg("-o")
        .arg(normalize_tool_path(tmp_out))
        .arg(normalize_tool_path(src));
    cmd
}

fn build_image_convert_command(
    tool: &Path,
    src: &Path,
    src_fmt: Format,
    target: Format,
    tmp_out: &Path,
    opts: &ConvertOptions,
) -> Command {
    let mut cmd = Command::new(tool);

    if src_fmt == Format::Svg {
        cmd.arg("-background")
            .arg("none")
            .arg("-density")
            .arg("192");
    }

    cmd.arg(normalize_tool_path(src));

    // Flatten animated GIF to frame 0 when targeting a static format, without using `[0]`
    // in the filename (which would break on literal brackets in filenames).
    if src_fmt == Format::Gif && target != Format::Webp && target != Format::Gif {
        cmd.arg("-coalesce").arg("-delete").arg("1--1");
    } else if src_fmt == Format::Gif && target == Format::Webp {
        cmd.arg("-coalesce");
    }

    if matches!(target, Format::Jpg | Format::Bmp) {
        cmd.arg("-background")
            .arg("white")
            .arg("-alpha")
            .arg("remove")
            .arg("-alpha")
            .arg("off");
    }

    if target == Format::Ico {
        let cap = opts.max_dim.map_or(256, |m| m.min(256));
        cmd.arg("-resize")
            .arg(format!("{cap}x{cap}>"))
            .arg("-define")
            .arg("icon:auto-resize=256,128,64,48,32,16");
    } else if let Some(max_dim) = opts.max_dim {
        cmd.arg("-resize").arg(format!("{max_dim}x{max_dim}>"));
    }

    if opts.strip_metadata {
        cmd.arg("-strip");
    }

    let default_quality = match target {
        Format::Avif => Some(82),
        Format::Jpg | Format::Webp | Format::Jxl => Some(88),
        _ => None,
    };
    if let Some(q) = opts.quality.or(default_quality) {
        let clamped = q.clamp(1, 100);
        cmd.arg("-quality").arg(clamped.to_string());
    }

    cmd.arg(normalize_tool_path(tmp_out));
    cmd
}

fn convert_image_file(
    src: &Path,
    src_fmt: Format,
    target: Format,
    out_dir: &Path,
    dest: &Path,
    backends: &Backends,
    opts: &ConvertOptions,
) -> Result<(), String> {
    let tmp = TempFileGuard::new(out_dir, target.ext());

    // Prefer native librsvg for crisp SVG -> PNG rendering when installed; when resize or
    // metadata stripping is requested, use ImageMagick if available, else fall back to rsvg-convert.
    let prefer_magick_for_svg =
        src_fmt == Format::Svg && (opts.max_dim.is_some() || opts.strip_metadata);
    if src_fmt == Format::Svg
        && target == Format::Png
        && (!prefer_magick_for_svg || backends.image_tool().is_none())
    {
        if let Some(rsvg) = &backends.rsvg_convert {
            let mut cmd = build_rsvg_convert_command(rsvg, src, tmp.path(), opts);
            run_checked(&mut cmd, "rsvg-convert")?;
            return tmp.commit(dest);
        }
    }

    let tool = backends.image_tool().ok_or_else(|| {
        "Image conversion requires ImageMagick ('magick' or 'convert')".to_string()
    })?;
    let mut cmd = build_image_convert_command(tool, src, src_fmt, target, tmp.path(), opts);
    run_checked(&mut cmd, "magick")?;
    tmp.commit(dest)
}

fn format_fps_filter_value(fps: f64) -> String {
    if fps.fract().abs() < 1e-9 {
        format!("{}", fps.round() as u32)
    } else {
        let s = format!("{fps:.3}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn build_video_vf(max_dim: Option<u32>, fps: Option<f64>) -> String {
    let mut parts = Vec::new();
    if let Some(f) = fps {
        parts.push(format!("fps={}", format_fps_filter_value(f)));
    }
    match max_dim {
        Some(limit) => parts.push(format!(
            "scale='if(gt(iw,ih),min({limit},iw),-2)':'if(gt(iw,ih),-2,min({limit},ih))',scale=trunc(iw/2)*2:trunc(ih/2)*2"
        )),
        None => parts.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string()),
    }
    parts.join(",")
}

fn build_gif_vf(max_dim: Option<u32>, fps: Option<f64>) -> String {
    let fps_str = fps
        .map(format_fps_filter_value)
        .unwrap_or_else(|| "15".to_string());
    let width_cap = max_dim.unwrap_or(640);
    format!(
        "fps={fps_str},scale='min({width_cap},iw)':-1:flags=lanczos,split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=3"
    )
}

fn build_media_convert_command(
    ffmpeg: &Path,
    src: &Path,
    src_fmt: Format,
    target: Format,
    tmp_out: &Path,
    opts: &ConvertOptions,
) -> Result<Command, String> {
    let mut cmd = Command::new(ffmpeg);
    cmd.arg("-hide_banner")
        .arg("-loglevel")
        .arg("error")
        .arg("-y")
        .arg("-i")
        .arg(normalize_tool_path(src));

    let custom_ab = opts.audio_bitrate.as_deref();
    match target {
        Format::Mp3 => {
            cmd.args(["-vn", "-c:a", "libmp3lame"]);
            if let Some(br) = custom_ab {
                cmd.args(["-b:a", br]);
            } else {
                cmd.args(["-q:a", "2"]);
            }
        }
        Format::Wav => {
            cmd.args(["-vn", "-c:a", "pcm_s16le"]);
        }
        Format::Flac => {
            cmd.args(["-vn", "-c:a", "flac"]);
        }
        Format::Ogg => {
            cmd.args(["-vn", "-c:a", "libvorbis"]);
            if let Some(br) = custom_ab {
                cmd.args(["-b:a", br]);
            } else {
                cmd.args(["-q:a", "5"]);
            }
        }
        Format::Opus => {
            let br = custom_ab.unwrap_or("128k");
            cmd.args(["-vn", "-c:a", "libopus", "-b:a", br]);
        }
        Format::M4a => {
            let br = custom_ab.unwrap_or("192k");
            cmd.args(["-vn", "-c:a", "aac", "-b:a", br]);
        }
        Format::Mp4 => {
            let vf = build_video_vf(opts.max_dim, opts.fps);
            if src_fmt == Format::Gif {
                cmd.args([
                    "-movflags",
                    "+faststart",
                    "-pix_fmt",
                    "yuv420p",
                    "-vf",
                    &vf,
                    "-c:v",
                    "libx264",
                    "-crf",
                    "20",
                ]);
            } else {
                let br = custom_ab.unwrap_or("192k");
                cmd.args([
                    "-vf",
                    &vf,
                    "-c:v",
                    "libx264",
                    "-pix_fmt",
                    "yuv420p",
                    "-crf",
                    "22",
                    "-preset",
                    "medium",
                    "-c:a",
                    "aac",
                    "-b:a",
                    br,
                    "-movflags",
                    "+faststart",
                ]);
            }
        }
        Format::Mkv => {
            let vf = build_video_vf(opts.max_dim, opts.fps);
            let br = custom_ab.unwrap_or("192k");
            cmd.args([
                "-vf", &vf, "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "22", "-preset",
                "medium", "-c:a", "aac", "-b:a", br,
            ]);
        }
        Format::Mov => {
            let vf = build_video_vf(opts.max_dim, opts.fps);
            let br = custom_ab.unwrap_or("192k");
            cmd.args([
                "-vf",
                &vf,
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-crf",
                "22",
                "-preset",
                "medium",
                "-c:a",
                "aac",
                "-b:a",
                br,
                "-movflags",
                "+faststart",
            ]);
        }
        Format::Webm => {
            let vf = build_video_vf(opts.max_dim, opts.fps);
            if src_fmt == Format::Gif {
                cmd.args([
                    "-vf",
                    &vf,
                    "-c:v",
                    "libvpx-vp9",
                    "-crf",
                    "28",
                    "-b:v",
                    "0",
                    "-pix_fmt",
                    "yuv420p",
                ]);
            } else {
                let br = custom_ab.unwrap_or("128k");
                cmd.args([
                    "-vf",
                    &vf,
                    "-c:v",
                    "libvpx-vp9",
                    "-crf",
                    "30",
                    "-b:v",
                    "0",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "libopus",
                    "-b:a",
                    br,
                ]);
            }
        }
        Format::Gif => {
            let vf = build_gif_vf(opts.max_dim, opts.fps);
            cmd.args(["-vf", &vf]);
        }
        _ => return Err(format!("Unsupported ffmpeg target format: {target}")),
    }

    if opts.strip_metadata {
        cmd.args(["-map_metadata", "-1"]);
    }

    cmd.arg(normalize_tool_path(tmp_out));
    Ok(cmd)
}

fn convert_media_file(
    src: &Path,
    src_fmt: Format,
    target: Format,
    out_dir: &Path,
    dest: &Path,
    backends: &Backends,
    opts: &ConvertOptions,
) -> Result<(), String> {
    let ffmpeg = backends
        .ffmpeg
        .as_deref()
        .ok_or_else(|| "Audio/video conversion requires 'ffmpeg'".to_string())?;
    let tmp = TempFileGuard::new(out_dir, target.ext());
    let mut cmd = build_media_convert_command(ffmpeg, src, src_fmt, target, tmp.path(), opts)?;
    run_checked(&mut cmd, "ffmpeg")?;
    tmp.commit(dest)
}

fn convert_pdf_file(
    src: &Path,
    target: Format,
    out_dir: &Path,
    dest: &Path,
    backends: &Backends,
    opts: &ConvertOptions,
    reserved: Option<&Mutex<HashSet<PathBuf>>>,
) -> Result<Vec<PathBuf>, String> {
    let safe_src = normalize_tool_path(src);
    if target == Format::Txt {
        let pdftotext = backends
            .pdftotext
            .as_deref()
            .ok_or_else(|| "PDF to text requires 'pdftotext' (poppler)".to_string())?;
        let tmp = TempFileGuard::new(out_dir, "txt");
        let mut cmd = Command::new(pdftotext);
        cmd.arg(&safe_src).arg(normalize_tool_path(tmp.path()));
        run_checked(&mut cmd, "pdftotext")?;
        tmp.commit(dest)?;
        return Ok(vec![dest.to_path_buf()]);
    }

    if !matches!(target, Format::Png | Format::Jpg | Format::Webp) {
        return Err(format!("Unsupported PDF target: {target}"));
    }
    if target == Format::Webp && backends.image_tool().is_none() {
        return Err(
            "PDF to WebP conversion requires ImageMagick ('magick' or 'convert')".to_string(),
        );
    }

    let stage = TempDirGuard::create(out_dir)?;
    if let Some(pdftoppm) = backends.pdftoppm.as_deref() {
        let prefix = stage.path().join("page");
        let mut cmd = Command::new(pdftoppm);
        match target {
            Format::Png | Format::Webp => {
                cmd.arg("-png");
            }
            Format::Jpg => {
                cmd.arg("-jpeg");
            }
            _ => unreachable!(),
        }
        cmd.arg("-r")
            .arg("200")
            .arg(&safe_src)
            .arg(normalize_tool_path(&prefix));
        run_checked(&mut cmd, "pdftoppm")?;
    } else if let Some(tool) = backends.image_tool() {
        let stage_ext = match target {
            Format::Png | Format::Webp => "png",
            Format::Jpg => "jpg",
            _ => unreachable!(),
        };
        let stage_out = stage.path().join(format!("page.{stage_ext}"));
        let mut cmd = Command::new(tool);
        cmd.arg("-density").arg("200").arg(&safe_src);
        if target == Format::Jpg {
            cmd.arg("-background")
                .arg("white")
                .arg("-alpha")
                .arg("remove")
                .arg("-alpha")
                .arg("off");
            let q = opts.quality.unwrap_or(88).clamp(1, 100);
            cmd.arg("-quality").arg(q.to_string());
        }
        cmd.arg(normalize_tool_path(&stage_out));
        run_checked(&mut cmd, "magick")?;
    } else {
        return Err(
            "PDF to image conversion requires 'pdftoppm' (poppler) or ImageMagick".to_string(),
        );
    }

    let mut pages: Vec<PathBuf> = fs::read_dir(stage.path())
        .map_err(|e| format!("Failed to read rendered PDF pages: {e}"))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.is_file())
        .collect();
    sort_rendered_pages(&mut pages);

    if pages.is_empty() {
        return Err(format!("No pages rendered from {}", src.display()));
    }

    let stem = stem_without_format(src);
    let mut outputs = Vec::with_capacity(pages.len());

    for (idx, page_path) in pages.iter().enumerate() {
        let final_path = if pages.len() == 1 {
            dest.to_path_buf()
        } else {
            pick_page_destination(
                out_dir,
                &stem,
                idx + 1,
                target.ext(),
                opts.overwrite,
                reserved,
            )
        };

        if target == Format::Webp {
            convert_image_file(
                page_path,
                Format::Png,
                Format::Webp,
                out_dir,
                &final_path,
                backends,
                opts,
            )?;
        } else {
            fs::rename(page_path, &final_path).map_err(|e| {
                format!(
                    "Failed to move rendered page to {}: {e}",
                    final_path.display()
                )
            })?;
        }
        outputs.push(final_path);
    }

    Ok(outputs)
}

fn convert_archive_file(
    src: &Path,
    src_fmt: Format,
    target: Format,
    out_dir: &Path,
    dest: &Path,
    backends: &Backends,
) -> Result<(), String> {
    let stage = TempDirGuard::create(out_dir)?;
    extract_archive_safely(src, src_fmt, stage.path(), backends)?;
    reject_symlinks_in_dir(stage.path())?;

    let entries: Vec<String> = fs::read_dir(stage.path())
        .map_err(|e| format!("Failed to list extracted archive contents: {e}"))?
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    if entries.is_empty() {
        return Err(format!("Archive is empty: {}", src.display()));
    }

    let tmp = TempFileGuard::new(out_dir, target.ext());
    pack_archive(stage.path(), &entries, tmp.path(), target, backends)?;
    tmp.commit(dest)
}

fn extract_archive_safely(
    src: &Path,
    src_fmt: Format,
    stage_dir: &Path,
    backends: &Backends,
) -> Result<(), String> {
    let safe_src = normalize_tool_path(src);
    let safe_stage = normalize_tool_path(stage_dir);
    match src_fmt {
        Format::Tar | Format::TarGz | Format::TarZst | Format::TarXz | Format::TarBz2 => {
            if src_fmt == Format::TarZst && backends.zstd.is_none() {
                return Err("Extracting tar.zst archives requires 'zstd'".to_string());
            }
            let tar = backends
                .tar
                .as_deref()
                .or(backends.bsdtar.as_deref())
                .ok_or_else(|| "Extracting tar archives requires 'tar' or 'bsdtar'".to_string())?;
            let list = run_capture(Command::new(tar).arg("-tf").arg(&safe_src), "tar")?;
            validate_member_paths(&list)?;
            let mut cmd = Command::new(tar);
            cmd.arg("-xf").arg(&safe_src).arg("-C").arg(&safe_stage);
            run_checked(&mut cmd, "tar")
        }
        Format::Zip => {
            if let Some(bsdtar) = &backends.bsdtar {
                let list = run_capture(Command::new(bsdtar).arg("-tf").arg(&safe_src), "bsdtar")?;
                validate_member_paths(&list)?;
                let mut cmd = Command::new(bsdtar);
                cmd.arg("-xf").arg(&safe_src).arg("-C").arg(&safe_stage);
                run_checked(&mut cmd, "bsdtar")
            } else if let Some(unzip) = &backends.unzip {
                let list = run_capture(Command::new(unzip).args(["-Z1"]).arg(&safe_src), "unzip")?;
                validate_member_paths(&list)?;
                let mut cmd = Command::new(unzip);
                cmd.args(["-qq"]).arg(&safe_src).arg("-d").arg(&safe_stage);
                run_checked(&mut cmd, "unzip")
            } else if let Some(seven_z) = &backends.seven_z {
                extract_with_7z(seven_z, src, stage_dir)
            } else {
                Err("Extracting ZIP archives requires 'bsdtar', 'unzip', or '7z'".to_string())
            }
        }
        Format::SevenZ => {
            let seven_z = backends
                .seven_z
                .as_deref()
                .ok_or_else(|| "Extracting 7z archives requires '7z'".to_string())?;
            extract_with_7z(seven_z, src, stage_dir)
        }
        Format::Rar => {
            if let Some(seven_z) = &backends.seven_z {
                extract_with_7z(seven_z, src, stage_dir)
            } else if let Some(unrar) = &backends.unrar {
                let list = run_capture(Command::new(unrar).arg("lb").arg(&safe_src), "unrar")?;
                validate_member_paths(&list)?;
                let mut cmd = Command::new(unrar);
                cmd.args(["x", "-inul", "-y"])
                    .arg(&safe_src)
                    .arg(&safe_stage);
                run_checked(&mut cmd, "unrar")
            } else {
                Err("Extracting RAR archives requires '7z' or 'unrar'".to_string())
            }
        }
        _ => Err(format!("Unsupported archive format: {src_fmt}")),
    }
}

fn extract_with_7z(seven_z: &Path, src: &Path, stage_dir: &Path) -> Result<(), String> {
    let safe_src = if !src.is_absolute() && src.to_string_lossy().starts_with('@') {
        Path::new(".").join(src)
    } else {
        normalize_tool_path(src)
    };
    let listing = run_capture(
        Command::new(seven_z)
            .args(["l", "-slt", "--"])
            .arg(&safe_src),
        "7z",
    )?;
    let mut paths = String::new();
    for line in listing.lines() {
        if let Some(p) = line.strip_prefix("Path = ") {
            if p != src.to_string_lossy() && p != safe_src.to_string_lossy() {
                paths.push_str(p);
                paths.push('\n');
            }
        }
    }
    validate_member_paths(&paths)?;
    let mut out_arg = std::ffi::OsString::from("-o");
    out_arg.push(stage_dir.as_os_str());
    let mut cmd = Command::new(seven_z);
    cmd.args(["x", "-y", "-bd"])
        .arg(out_arg)
        .arg("--")
        .arg(&safe_src);
    run_checked(&mut cmd, "7z")
}

fn has_windows_drive_prefix(path: &str) -> bool {
    let stripped = path.trim_start_matches("./");
    let b = stripped.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn reject_symlinks_in_dir(root: &Path) -> Result<(), String> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = fs::read_dir(&dir).map_err(|e| {
            format!(
                "Failed to inspect extracted directory {}: {e}",
                dir.display()
            )
        })?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                format!(
                    "Failed to inspect entry in extracted directory {}: {e}",
                    dir.display()
                )
            })?;
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).map_err(|e| {
                format!(
                    "Failed to inspect extracted archive entry {}: {e}",
                    path.display()
                )
            })?;
            let ft = meta.file_type();
            if ft.is_symlink() {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                return Err(format!(
                    "Refusing unsafe symlink in archive: {}",
                    rel.display()
                ));
            }
            if ft.is_dir() {
                stack.push(path);
            }
        }
    }
    Ok(())
}

pub fn validate_member_paths(listing: &str) -> Result<(), String> {
    for raw in listing.lines() {
        let entry = raw.trim();
        if entry.is_empty() {
            continue;
        }
        let normalized = entry.replace('\\', "/");
        if has_windows_drive_prefix(&normalized) {
            return Err(format!(
                "Refusing unsafe archive drive-letter path: {entry}"
            ));
        }
        let path = Path::new(&normalized);
        if path.is_absolute() {
            return Err(format!("Refusing unsafe absolute archive path: {entry}"));
        }
        for comp in path.components() {
            if matches!(
                comp,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            ) {
                return Err(format!("Refusing unsafe archive traversal path: {entry}"));
            }
        }
    }
    Ok(())
}

fn safe_archive_entries(entries: &[String]) -> Vec<String> {
    entries
        .iter()
        .map(|entry| {
            if entry.starts_with("./") {
                entry.clone()
            } else {
                format!("./{entry}")
            }
        })
        .collect()
}

fn build_zip_pack_command(
    zip: &Path,
    stage_dir: &Path,
    out_path: &Path,
    safe_entries: &[String],
) -> Command {
    // Info-ZIP 3.0 rejects `--`; out_path is normalized/absolute and every entry is
    // `./`-prefixed so neither can be parsed as an option flag.
    let mut cmd = Command::new(zip);
    cmd.current_dir(stage_dir)
        .arg("-rq")
        .arg(normalize_tool_path(out_path))
        .args(safe_entries);
    cmd
}

fn pack_archive(
    stage_dir: &Path,
    entries: &[String],
    out_path: &Path,
    target: Format,
    backends: &Backends,
) -> Result<(), String> {
    let abs_out = if out_path.is_absolute() {
        out_path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("Failed to read cwd: {e}"))?
            .join(out_path)
    };
    let safe_entries = safe_archive_entries(entries);
    match target {
        Format::Zip => {
            if let Some(zip) = &backends.zip {
                let mut cmd = build_zip_pack_command(zip, stage_dir, &abs_out, &safe_entries);
                run_checked(&mut cmd, "zip")
            } else if let Some(bsdtar) = &backends.bsdtar {
                let mut cmd = Command::new(bsdtar);
                cmd.current_dir(stage_dir)
                    .args(["--format", "zip", "-cf"])
                    .arg(&abs_out)
                    .arg("--")
                    .args(&safe_entries);
                run_checked(&mut cmd, "bsdtar")
            } else if let Some(seven_z) = &backends.seven_z {
                let mut cmd = Command::new(seven_z);
                cmd.current_dir(stage_dir)
                    .args(["a", "-tzip", "-bd", "-y", "--"])
                    .arg(&abs_out)
                    .args(&safe_entries);
                run_checked(&mut cmd, "7z")
            } else {
                Err("Creating ZIP archives requires 'zip', 'bsdtar', or '7z'".to_string())
            }
        }
        Format::SevenZ => {
            let seven_z = backends
                .seven_z
                .as_deref()
                .ok_or_else(|| "Creating 7z archives requires '7z'".to_string())?;
            let mut cmd = Command::new(seven_z);
            cmd.current_dir(stage_dir)
                .args(["a", "-t7z", "-bd", "-y", "--"])
                .arg(&abs_out)
                .args(&safe_entries);
            run_checked(&mut cmd, "7z")
        }
        Format::Tar | Format::TarGz | Format::TarZst | Format::TarXz | Format::TarBz2 => {
            let tar = backends
                .tar
                .as_deref()
                .or(backends.bsdtar.as_deref())
                .ok_or_else(|| "Creating tar archives requires 'tar' or 'bsdtar'".to_string())?;
            let mut cmd = Command::new(tar);
            cmd.current_dir(stage_dir);
            match target {
                Format::Tar => {
                    cmd.arg("-cf");
                }
                Format::TarGz => {
                    cmd.arg("-czf");
                }
                Format::TarBz2 => {
                    cmd.arg("-cjf");
                }
                Format::TarXz => {
                    cmd.arg("-cJf");
                }
                Format::TarZst => {
                    if backends.zstd.is_none() {
                        return Err("Creating tar.zst archives requires 'zstd'".to_string());
                    }
                    cmd.arg("--zstd").arg("-cf");
                }
                _ => unreachable!(),
            }
            cmd.arg(&abs_out).arg("--").args(&safe_entries);
            run_checked(&mut cmd, "tar")
        }
        _ => Err(format!("Cannot pack archive target: {target}")),
    }
}

fn convert_document_file(
    src: &Path,
    target: Format,
    out_dir: &Path,
    dest: &Path,
    backends: &Backends,
) -> Result<(), String> {
    if target == Format::Pdf {
        if let Some(lo) = &backends.libreoffice {
            return convert_with_libreoffice(lo, src, target, out_dir, dest);
        }
    }
    if let Some(pandoc) = &backends.pandoc {
        let tmp = TempFileGuard::new(out_dir, target.ext());
        let mut cmd = Command::new(pandoc);
        cmd.arg(normalize_tool_path(src))
            .arg("-o")
            .arg(normalize_tool_path(tmp.path()));
        run_checked(&mut cmd, "pandoc")?;
        return tmp.commit(dest);
    }
    if let Some(lo) = &backends.libreoffice {
        return convert_with_libreoffice(lo, src, target, out_dir, dest);
    }
    Err("Document conversion requires 'pandoc' or 'libreoffice'".to_string())
}

fn convert_with_libreoffice(
    lo: &Path,
    src: &Path,
    target: Format,
    out_dir: &Path,
    dest: &Path,
) -> Result<(), String> {
    let stage = TempDirGuard::create(out_dir)?;
    let mut cmd = Command::new(lo);
    cmd.args(["--headless", "--convert-to"])
        .arg(target.ext())
        .arg("--outdir")
        .arg(normalize_tool_path(stage.path()))
        .arg(normalize_tool_path(src));
    run_checked(&mut cmd, "libreoffice")?;
    let expected_ext = OsStr::new(target.ext());
    let produced = fs::read_dir(stage.path())
        .map_err(|e| format!("Failed to read LibreOffice output: {e}"))?
        .filter_map(|e| e.ok().map(|x| x.path()))
        .find(|p| p.extension() == Some(expected_ext))
        .ok_or_else(|| format!("LibreOffice produced no .{} file", target.ext()))?;
    fs::rename(&produced, dest).map_err(|e| {
        format!(
            "Failed to move {} to {}: {e}",
            produced.display(),
            dest.display()
        )
    })
}

fn normalize_tool_path(path: &Path) -> PathBuf {
    if !path.is_absolute() && path.to_string_lossy().starts_with('-') {
        Path::new(".").join(path)
    } else {
        path.to_path_buf()
    }
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let (mut ia, mut ib) = (0, 0);
    while ia < ab.len() && ib < bb.len() {
        if ab[ia].is_ascii_digit() && bb[ib].is_ascii_digit() {
            let a_start = ia;
            while ia < ab.len() && ab[ia].is_ascii_digit() {
                ia += 1;
            }
            let b_start = ib;
            while ib < bb.len() && bb[ib].is_ascii_digit() {
                ib += 1;
            }
            let a_trim = &ab[a_start..ia];
            let b_trim = &bb[b_start..ib];
            let a_nz = a_trim
                .iter()
                .position(|&c| c != b'0')
                .map_or(&b"0"[..], |p| &a_trim[p..]);
            let b_nz = b_trim
                .iter()
                .position(|&c| c != b'0')
                .map_or(&b"0"[..], |p| &b_trim[p..]);
            let ord = a_nz.len().cmp(&b_nz.len()).then_with(|| a_nz.cmp(b_nz));
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        } else {
            let ord = ab[ia].cmp(&bb[ib]);
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
            ia += 1;
            ib += 1;
        }
    }
    (ab.len() - ia).cmp(&(bb.len() - ib)).then_with(|| a.cmp(b))
}

fn sort_rendered_pages(pages: &mut [PathBuf]) {
    pages.sort_by(|a, b| {
        let an = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
        natural_cmp(an, bn).then_with(|| a.cmp(b))
    });
}

fn run_checked(cmd: &mut Command, tool: &str) -> Result<(), String> {
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run '{tool}': {e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let detail = stderr
        .lines()
        .chain(stdout.lines())
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("non-zero exit status");
    Err(format!("{tool} failed: {detail}"))
}

fn run_capture(cmd: &mut Command, tool: &str) -> Result<String, String> {
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run '{tool}': {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("non-zero exit status");
        return Err(format!("{tool} failed: {detail}"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_backends() -> Backends {
        Backends {
            magick: None,
            convert: None,
            ffmpeg: None,
            ffprobe: None,
            rsvg_convert: None,
            pdftoppm: None,
            pdftotext: None,
            gs: None,
            pngquant: None,
            jpegoptim: None,
            tar: None,
            bsdtar: None,
            seven_z: None,
            zip: None,
            unzip: None,
            unrar: None,
            zstd: None,
            gzip: None,
            bzip2: None,
            xz: None,
            pandoc: None,
            libreoffice: None,
            notify_send: None,
            kbuildsycoca6: None,
            kbuildsycoca5: None,
            python3: None,
            kdialog: None,
            zenity: None,
        }
    }

    #[test]
    fn rejects_zip_slip_paths() {
        assert!(validate_member_paths("dir/file.txt\nsub/a.png\n./normal.txt\n").is_ok());
        assert!(validate_member_paths("dir/12:30.txt\n.hidden:1\n").is_ok());
        assert!(validate_member_paths("../evil.sh\n").is_err());
        assert!(validate_member_paths("a/../../etc/passwd\n").is_err());
        assert!(validate_member_paths("/etc/passwd\n").is_err());
        assert!(validate_member_paths("..\\windows\\evil\n").is_err());
        // Windows drive-letter prefixes must be rejected on Linux/macOS too.
        assert!(validate_member_paths("C:\\Windows\\System32\\evil.dll\n").is_err());
        assert!(validate_member_paths("C:/evil.txt\n").is_err());
        assert!(validate_member_paths("c:drive-relative.txt\n").is_err());
        assert!(validate_member_paths("./D:/evil.txt\n").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_in_staging_dir() {
        use std::os::unix::fs::symlink;

        let root = TempDirGuard::create(&std::env::temp_dir()).unwrap();
        let nested = root.path().join("sub/deep");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("ok.txt"), "safe").unwrap();
        assert!(reject_symlinks_in_dir(root.path()).is_ok());

        // Nested dangling file symlink.
        let bad_link = nested.join("leak.txt");
        symlink("/etc/passwd", &bad_link).unwrap();
        let err = reject_symlinks_in_dir(root.path()).unwrap_err();
        assert!(err.contains("symlink"), "unexpected error: {err}");
        fs::remove_file(&bad_link).unwrap();

        // Top-level directory symlink pointing outside staging dir.
        let bad_dir_link = root.path().join("escape_dir");
        symlink("/tmp", &bad_dir_link).unwrap();
        let err = reject_symlinks_in_dir(root.path()).unwrap_err();
        assert!(err.contains("symlink"), "unexpected error: {err}");
    }

    #[test]
    fn dry_run_does_not_create_out_dir() {
        let root = TempDirGuard::create(&std::env::temp_dir()).unwrap();
        let src = root.path().join("config.json");
        fs::write(&src, "{\"ok\": true}\n").unwrap();

        let target_dir = root.path().join("never-created/nested");
        let backends = empty_backends();
        let opts = ConvertOptions {
            dry_run: true,
            out_dir: Some(target_dir.clone()),
            ..Default::default()
        };

        let Outcome::DryRun {
            destination,
            backend,
            ..
        } = convert_file(&src, Format::Yaml, &backends, &opts).unwrap()
        else {
            panic!("expected DryRun outcome");
        };
        assert_eq!(destination, target_dir.join("config.yaml"));
        assert_eq!(backend, "builtin");
        assert!(
            !root.path().join("never-created").exists(),
            "dry-run must not create --out-dir"
        );

        // Without dry_run, the directory is created and the output is written.
        let real_opts = ConvertOptions {
            dry_run: false,
            out_dir: Some(target_dir.clone()),
            ..Default::default()
        };
        let Outcome::Converted { outputs, .. } =
            convert_file(&src, Format::Yaml, &backends, &real_opts).unwrap()
        else {
            panic!("expected Converted outcome");
        };
        assert_eq!(outputs, vec![target_dir.join("config.yaml")]);
        assert!(target_dir.join("config.yaml").exists());
    }

    #[test]
    fn natural_sorts_rendered_pdf_pages() {
        let mut pages: Vec<PathBuf> = [
            "page-10.png",
            "page-2.png",
            "page-1.png",
            "page-9.png",
            "page-0.png",
            "page-11.png",
            "page-100.png",
            "page-20.png",
        ]
        .into_iter()
        .map(|name| PathBuf::from("/tmp/stage").join(name))
        .collect();

        sort_rendered_pages(&mut pages);
        let names: Vec<&str> = pages
            .iter()
            .map(|p| p.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "page-0.png",
                "page-1.png",
                "page-2.png",
                "page-9.png",
                "page-10.png",
                "page-11.png",
                "page-20.png",
                "page-100.png",
            ]
        );

        // Leading-zero and trailing-token ordering edge cases.
        let mut padded: Vec<PathBuf> = ["page-10.png", "page-02.png", "page-01.png", "page-2.png"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        sort_rendered_pages(&mut padded);
        let padded_names: Vec<&str> = padded.iter().map(|p| p.to_str().unwrap()).collect();
        assert_eq!(
            padded_names,
            vec!["page-01.png", "page-02.png", "page-2.png", "page-10.png"]
        );
        assert_eq!(natural_cmp("a0001", "a1x"), std::cmp::Ordering::Less);
    }

    #[test]
    fn planned_backend_name_pdf_and_webp_matrix() {
        let none = empty_backends();
        assert!(planned_backend_name(Format::Pdf, Format::Png, &none).is_err());
        assert!(planned_backend_name(Format::Pdf, Format::Jpg, &none).is_err());
        assert!(planned_backend_name(Format::Pdf, Format::Webp, &none).is_err());
        assert!(planned_backend_name(Format::Pdf, Format::Txt, &none).is_err());

        // Only pdftoppm: PNG and JPG work, but WebP requires ImageMagick.
        let mut only_ppm = empty_backends();
        only_ppm.pdftoppm = Some(PathBuf::from("/usr/bin/pdftoppm"));
        assert_eq!(
            planned_backend_name(Format::Pdf, Format::Png, &only_ppm).unwrap(),
            "pdftoppm"
        );
        assert_eq!(
            planned_backend_name(Format::Pdf, Format::Jpg, &only_ppm).unwrap(),
            "pdftoppm"
        );
        assert!(planned_backend_name(Format::Pdf, Format::Webp, &only_ppm).is_err());

        // pdftoppm + magick: all three image targets use pdftoppm (with ImageMagick for WebP).
        let mut ppm_and_magick = only_ppm.clone();
        ppm_and_magick.magick = Some(PathBuf::from("/usr/bin/magick"));
        assert_eq!(
            planned_backend_name(Format::Pdf, Format::Webp, &ppm_and_magick).unwrap(),
            "pdftoppm"
        );

        // Only magick: PDF -> PNG/JPG/WebP fallback reports "magick".
        let mut only_magick = empty_backends();
        only_magick.magick = Some(PathBuf::from("/usr/bin/magick"));
        for target in [Format::Png, Format::Jpg, Format::Webp] {
            assert_eq!(
                planned_backend_name(Format::Pdf, target, &only_magick).unwrap(),
                "magick"
            );
        }

        // Only legacy convert: PDF -> PNG/JPG/WebP fallback reports "convert".
        let mut only_convert = empty_backends();
        only_convert.convert = Some(PathBuf::from("/usr/bin/convert"));
        for target in [Format::Png, Format::Jpg, Format::Webp] {
            assert_eq!(
                planned_backend_name(Format::Pdf, target, &only_convert).unwrap(),
                "convert"
            );
        }

        let mut only_txt = empty_backends();
        only_txt.pdftotext = Some(PathBuf::from("/usr/bin/pdftotext"));
        assert_eq!(
            planned_backend_name(Format::Pdf, Format::Txt, &only_txt).unwrap(),
            "pdftotext"
        );
    }

    #[test]
    fn normalizes_leading_dash_relative_paths() {
        assert_eq!(
            normalize_tool_path(Path::new("-input.png")),
            PathBuf::from("./-input.png")
        );
        assert_eq!(
            normalize_tool_path(Path::new("--evil.pdf")),
            PathBuf::from("./--evil.pdf")
        );
        assert_eq!(
            normalize_tool_path(Path::new("-dir/clip.mp4")),
            PathBuf::from("./-dir/clip.mp4")
        );
        assert_eq!(
            normalize_tool_path(Path::new("./-input.png")),
            PathBuf::from("./-input.png")
        );
        assert_eq!(
            normalize_tool_path(Path::new("sub/-input.png")),
            PathBuf::from("sub/-input.png")
        );
        assert_eq!(
            normalize_tool_path(Path::new("/tmp/-input.png")),
            PathBuf::from("/tmp/-input.png")
        );
        assert_eq!(
            normalize_tool_path(Path::new("normal.png")),
            PathBuf::from("normal.png")
        );
    }

    #[test]
    fn zip_pack_command_omits_double_dash_and_prefixes_entries() {
        let entries = vec![
            "normal.txt".to_string(),
            "-dash.txt".to_string(),
            "@at.txt".to_string(),
            "./already.txt".to_string(),
        ];
        let safe = safe_archive_entries(&entries);
        assert_eq!(
            safe,
            vec!["./normal.txt", "./-dash.txt", "./@at.txt", "./already.txt"]
        );

        let cmd = build_zip_pack_command(
            Path::new("/usr/bin/zip"),
            Path::new("/tmp/stage"),
            Path::new("/tmp/out.zip"),
            &safe,
        );
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(!args.contains(&"--"), "Info-ZIP 3.0 rejects --: {args:?}");
        assert_eq!(
            args,
            vec![
                "-rq",
                "/tmp/out.zip",
                "./normal.txt",
                "./-dash.txt",
                "./@at.txt",
                "./already.txt",
            ]
        );

        let dash_dest = build_zip_pack_command(
            Path::new("/usr/bin/zip"),
            Path::new("/tmp/stage"),
            Path::new("-out.zip"),
            &safe[..1],
        );
        let dash_args: Vec<&str> = dash_dest.get_args().map(|a| a.to_str().unwrap()).collect();
        let expected_dash_dest = Path::new(".").join("-out.zip");
        assert_eq!(
            dash_args,
            vec!["-rq", expected_dash_dest.to_str().unwrap(), "./normal.txt"]
        );
    }

    #[test]
    fn planned_backend_name_archive_matrix_checks_extract_and_pack_tools() {
        let mut only_tar = empty_backends();
        only_tar.tar = Some(PathBuf::from("/usr/bin/tar"));

        assert_eq!(
            planned_backend_name(Format::TarGz, Format::Tar, &only_tar).unwrap(),
            "tar"
        );
        // Only tar cannot handle zip, 7z, rar, or tar.zst.
        let err_to_zip = planned_backend_name(Format::TarGz, Format::Zip, &only_tar).unwrap_err();
        assert!(
            err_to_zip.contains("zip") && err_to_zip.contains("bsdtar"),
            "{err_to_zip}"
        );

        let err_from_zip = planned_backend_name(Format::Zip, Format::Tar, &only_tar).unwrap_err();
        assert!(
            err_from_zip.contains("unzip") && err_from_zip.contains("bsdtar"),
            "{err_from_zip}"
        );

        let err_to_7z = planned_backend_name(Format::TarGz, Format::SevenZ, &only_tar).unwrap_err();
        assert!(err_to_7z.contains("7z"), "{err_to_7z}");

        let err_from_7z = planned_backend_name(Format::SevenZ, Format::Tar, &only_tar).unwrap_err();
        assert!(err_from_7z.contains("7z"), "{err_from_7z}");

        let err_from_rar = planned_backend_name(Format::Rar, Format::Tar, &only_tar).unwrap_err();
        assert!(
            err_from_rar.contains("unrar") && err_from_rar.contains("7z"),
            "{err_from_rar}"
        );

        let err_to_zst =
            planned_backend_name(Format::TarGz, Format::TarZst, &only_tar).unwrap_err();
        assert!(err_to_zst.contains("zstd"), "{err_to_zst}");

        let err_from_zst =
            planned_backend_name(Format::TarZst, Format::Tar, &only_tar).unwrap_err();
        assert!(err_from_zst.contains("zstd"), "{err_from_zst}");

        // Adding zstd unlocks tar.zst in both directions.
        let mut tar_and_zstd = only_tar.clone();
        tar_and_zstd.zstd = Some(PathBuf::from("/usr/bin/zstd"));
        assert_eq!(
            planned_backend_name(Format::TarGz, Format::TarZst, &tar_and_zstd).unwrap(),
            "tar"
        );
        assert_eq!(
            planned_backend_name(Format::TarZst, Format::Tar, &tar_and_zstd).unwrap(),
            "tar"
        );

        // Asymmetric zip vs unzip availability.
        let mut tar_and_zip = only_tar.clone();
        tar_and_zip.zip = Some(PathBuf::from("/usr/bin/zip"));
        assert_eq!(
            planned_backend_name(Format::TarGz, Format::Zip, &tar_and_zip).unwrap(),
            "tar+zip"
        );
        assert!(planned_backend_name(Format::Zip, Format::Tar, &tar_and_zip).is_err());

        let mut tar_and_unzip = only_tar.clone();
        tar_and_unzip.unzip = Some(PathBuf::from("/usr/bin/unzip"));
        assert_eq!(
            planned_backend_name(Format::Zip, Format::Tar, &tar_and_unzip).unwrap(),
            "unzip+tar"
        );
        assert!(planned_backend_name(Format::TarGz, Format::Zip, &tar_and_unzip).is_err());

        // unrar + tar handles rar -> tar.gz, not rar -> 7z.
        let mut tar_and_unrar = only_tar.clone();
        tar_and_unrar.unrar = Some(PathBuf::from("/usr/bin/unrar"));
        assert_eq!(
            planned_backend_name(Format::Rar, Format::TarGz, &tar_and_unrar).unwrap(),
            "unrar+tar"
        );
        assert!(planned_backend_name(Format::Rar, Format::SevenZ, &tar_and_unrar).is_err());

        // 7z alone handles zip/7z/rar pairs, but not tar output.
        let mut only_7z = empty_backends();
        only_7z.seven_z = Some(PathBuf::from("/usr/bin/7z"));
        assert_eq!(
            planned_backend_name(Format::SevenZ, Format::Zip, &only_7z).unwrap(),
            "7z"
        );
        assert_eq!(
            planned_backend_name(Format::Rar, Format::SevenZ, &only_7z).unwrap(),
            "7z"
        );
        assert!(planned_backend_name(Format::SevenZ, Format::Tar, &only_7z).is_err());

        // End-to-end --dry-run reports missing archive tools cleanly instead of falsely succeeding.
        let root = TempDirGuard::create(&std::env::temp_dir()).unwrap();
        let src_tgz = root.path().join("bundle.tar.gz");
        fs::write(&src_tgz, b"\x1f\x8b\x08dummy").unwrap();
        let dry_opts = ConvertOptions {
            dry_run: true,
            ..Default::default()
        };
        let dry_err = convert_file(&src_tgz, Format::SevenZ, &only_tar, &dry_opts).unwrap_err();
        assert!(dry_err.contains("7z"), "unexpected dry-run err: {dry_err}");
    }

    #[test]
    fn validates_convert_transform_values() {
        assert_eq!(parse_max_dim("32").unwrap(), 32);
        assert_eq!(parse_max_dim(" 1920 ").unwrap(), 1920);
        for bad_dim in ["", "0", "31", "-100", "abc", "1920.5"] {
            assert!(
                parse_max_dim(bad_dim).is_err(),
                "expected max_dim err for {bad_dim:?}"
            );
        }

        assert!((parse_fps("0.1").unwrap() - 0.1).abs() < 1e-9);
        assert!((parse_fps("24").unwrap() - 24.0).abs() < 1e-9);
        assert!((parse_fps("29.97").unwrap() - 29.97).abs() < 1e-9);
        assert!((parse_fps("240").unwrap() - 240.0).abs() < 1e-9);
        for bad_fps in ["", "0", "0.09", "240.1", "-24", "NaN", "inf", "abc"] {
            assert!(
                parse_fps(bad_fps).is_err(),
                "expected fps err for {bad_fps:?}"
            );
        }

        assert_eq!(parse_audio_bitrate("128k").unwrap(), "128k");
        assert_eq!(parse_audio_bitrate(" 192K ").unwrap(), "192k");
        assert_eq!(parse_audio_bitrate("320k").unwrap(), "320k");
        assert_eq!(parse_audio_bitrate("1M").unwrap(), "1M");
        assert_eq!(parse_audio_bitrate("1m").unwrap(), "1M");
        assert_eq!(parse_audio_bitrate("128000").unwrap(), "128000");
        for bad_br in [
            "", "0", "0k", "0128k", "-128k", "k", "M", "128kbps", "12.8k",
        ] {
            assert!(
                parse_audio_bitrate(bad_br).is_err(),
                "expected bitrate err for {bad_br:?}"
            );
        }
    }

    #[test]
    fn builds_image_convert_commands_with_transforms_and_svg_fallback() {
        let tool = Path::new("/usr/bin/magick");
        let dash_src = Path::new("-shot.png");
        let tmp_out = Path::new("/tmp/out.jpg");
        let opts = ConvertOptions {
            strip_metadata: true,
            max_dim: Some(800),
            quality: Some(85),
            ..Default::default()
        };
        let cmd =
            build_image_convert_command(tool, dash_src, Format::Png, Format::Jpg, tmp_out, &opts);
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        let expected_src = Path::new(".").join("-shot.png");
        assert_eq!(args[0], expected_src.to_str().unwrap());
        assert!(args.windows(2).any(|w| w == ["-resize", "800x800>"]));
        assert!(args.contains(&"-strip"));
        assert!(args.windows(2).any(|w| w == ["-quality", "85"]));
        assert_eq!(*args.last().unwrap(), "/tmp/out.jpg");

        // ICO respects max_dim up to 256px.
        let ico_opts = ConvertOptions {
            max_dim: Some(64),
            ..Default::default()
        };
        let ico_cmd = build_image_convert_command(
            tool,
            Path::new("logo.png"),
            Format::Png,
            Format::Ico,
            Path::new("/tmp/logo.ico"),
            &ico_opts,
        );
        let ico_args: Vec<&str> = ico_cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(ico_args.windows(2).any(|w| w == ["-resize", "64x64>"]));

        // SVG -> PNG backend selection: rsvg-convert by default, magick when resize/strip set,
        // and rsvg-convert -a -w/-h fallback when magick is absent.
        let mut both = empty_backends();
        both.rsvg_convert = Some(PathBuf::from("/usr/bin/rsvg-convert"));
        both.magick = Some(PathBuf::from("/usr/bin/magick"));
        assert_eq!(
            planned_backend_name_with_opts(
                Format::Svg,
                Format::Png,
                &both,
                &ConvertOptions::default()
            )
            .unwrap(),
            "rsvg-convert"
        );
        assert_eq!(
            planned_backend_name_with_opts(Format::Svg, Format::Png, &both, &opts).unwrap(),
            "magick"
        );

        let mut only_rsvg = empty_backends();
        only_rsvg.rsvg_convert = Some(PathBuf::from("/usr/bin/rsvg-convert"));
        assert_eq!(
            planned_backend_name_with_opts(Format::Svg, Format::Png, &only_rsvg, &opts).unwrap(),
            "rsvg-convert"
        );
        let rsvg_cmd = build_rsvg_convert_command(
            Path::new("/usr/bin/rsvg-convert"),
            dash_src,
            Path::new("/tmp/out.png"),
            &opts,
        );
        let rsvg_args: Vec<&str> = rsvg_cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(rsvg_args.contains(&"-a"));
        assert!(rsvg_args.windows(2).any(|w| w == ["-w", "800"]));
        assert!(rsvg_args.windows(2).any(|w| w == ["-h", "800"]));
    }

    #[test]
    fn builds_media_convert_commands_with_strip_resize_fps_and_audio_bitrate() {
        let ffmpeg = Path::new("/usr/bin/ffmpeg");
        let dash_src = Path::new("-clip.mkv");
        let tmp_mp4 = Path::new("/tmp/out.mp4");

        // MP4 with all transform flags enabled.
        let opts = ConvertOptions {
            strip_metadata: true,
            max_dim: Some(1280),
            fps: Some(24.0),
            audio_bitrate: Some("256k".to_string()),
            ..Default::default()
        };
        let cmd =
            build_media_convert_command(ffmpeg, dash_src, Format::Mkv, Format::Mp4, tmp_mp4, &opts)
                .unwrap();
        let args: Vec<&str> = cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        let expected_src = Path::new(".").join("-clip.mkv");
        assert!(args
            .windows(2)
            .any(|w| w == ["-i", expected_src.to_str().unwrap()]));
        let vf_idx = args.iter().position(|&a| a == "-vf").unwrap();
        let vf = args[vf_idx + 1];
        assert!(vf.starts_with("fps=24,"), "vf={vf}");
        assert!(vf.contains("min(1280,iw)"), "vf={vf}");
        assert!(vf.ends_with("scale=trunc(iw/2)*2:trunc(ih/2)*2"), "vf={vf}");
        assert!(args.windows(2).any(|w| w == ["-b:a", "256k"]));
        assert!(args.windows(2).any(|w| w == ["-map_metadata", "-1"]));

        // Video -> GIF respects custom fps and max_dim width cap + strip_metadata.
        let gif_opts = ConvertOptions {
            strip_metadata: true,
            max_dim: Some(480),
            fps: Some(12.5),
            ..Default::default()
        };
        let gif_cmd = build_media_convert_command(
            ffmpeg,
            Path::new("clip.mp4"),
            Format::Mp4,
            Format::Gif,
            Path::new("/tmp/out.gif"),
            &gif_opts,
        )
        .unwrap();
        let gif_args: Vec<&str> = gif_cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        let gif_vf = gif_args[gif_args.iter().position(|&a| a == "-vf").unwrap() + 1];
        assert!(gif_vf.starts_with("fps=12.5,scale='min(480,iw)':-1:flags=lanczos"));
        assert!(gif_args.windows(2).any(|w| w == ["-map_metadata", "-1"]));

        // MP3/OGG override -q:a with -b:a when audio_bitrate is specified; default keeps -q:a.
        let mp3_default = build_media_convert_command(
            ffmpeg,
            Path::new("a.wav"),
            Format::Wav,
            Format::Mp3,
            Path::new("/tmp/a.mp3"),
            &ConvertOptions::default(),
        )
        .unwrap();
        let mp3_def_args: Vec<&str> = mp3_default
            .get_args()
            .map(|a| a.to_str().unwrap())
            .collect();
        assert!(mp3_def_args.windows(2).any(|w| w == ["-q:a", "2"]));
        assert!(!mp3_def_args.contains(&"-b:a"));
        assert!(!mp3_def_args.contains(&"-map_metadata"));

        let mp3_custom = build_media_convert_command(
            ffmpeg,
            Path::new("a.wav"),
            Format::Wav,
            Format::Mp3,
            Path::new("/tmp/a.mp3"),
            &opts,
        )
        .unwrap();
        let mp3_cust_args: Vec<&str> = mp3_custom.get_args().map(|a| a.to_str().unwrap()).collect();
        assert!(mp3_cust_args.windows(2).any(|w| w == ["-b:a", "256k"]));
        assert!(!mp3_cust_args.contains(&"-q:a"));
        assert!(mp3_cust_args
            .windows(2)
            .any(|w| w == ["-map_metadata", "-1"]));

        // WebM fractional fps + custom opus audio bitrate.
        let webm_opts = ConvertOptions {
            fps: Some(29.97),
            audio_bitrate: Some("96k".to_string()),
            ..Default::default()
        };
        let webm_cmd = build_media_convert_command(
            ffmpeg,
            Path::new("clip.mp4"),
            Format::Mp4,
            Format::Webm,
            Path::new("/tmp/clip.webm"),
            &webm_opts,
        )
        .unwrap();
        let webm_args: Vec<&str> = webm_cmd.get_args().map(|a| a.to_str().unwrap()).collect();
        let webm_vf = webm_args[webm_args.iter().position(|&a| a == "-vf").unwrap() + 1];
        assert!(webm_vf.starts_with("fps=29.97,scale=trunc(iw/2)*2:trunc(ih/2)*2"));
        assert!(webm_args.windows(2).any(|w| w == ["-b:a", "96k"]));
    }
}
