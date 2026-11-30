use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::detect::Backends;
use crate::format::{detect_format, stem_without_format, Family, Format};

static SHRINK_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShrinkGoal {
    /// Fit output under this byte ceiling at the highest possible quality.
    TargetBytes(u64),
    /// Target a percentage of the original file size (1..=99%) at the highest possible quality.
    SizePercent(f64),
    /// Direct perceptual quality level (1..=100).
    Quality(u8),
    /// Lossless metadata strip and maximum lossless recompression only.
    Lossless,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoPreset {
    Fast,
    Medium,
    Slow,
}

impl VideoPreset {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "fast" | "faster" => Some(Self::Fast),
            "medium" | "balanced" => Some(Self::Medium),
            "slow" | "high" | "quality" => Some(Self::Slow),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Medium => "medium",
            Self::Slow => "slow",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShrinkProfile {
    Discord,
    DiscordNitro,
    Email,
    Web,
    Thumbnail,
}

impl ShrinkProfile {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "discord" => Some(Self::Discord),
            "discord-nitro" | "discord_nitro" | "nitro" => Some(Self::DiscordNitro),
            "email" | "mail" => Some(Self::Email),
            "web" => Some(Self::Web),
            "thumbnail" | "thumb" => Some(Self::Thumbnail),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Discord => "discord",
            Self::DiscordNitro => "discord-nitro",
            Self::Email => "email",
            Self::Web => "web",
            Self::Thumbnail => "thumbnail",
        }
    }

    pub fn target_bytes(self) -> u64 {
        match self {
            Self::Discord => 10_000_000,
            Self::DiscordNitro => 50_000_000,
            Self::Email => 25_000_000,
            Self::Web => 1_000_000,
            Self::Thumbnail => 250_000,
        }
    }

    pub fn default_max_dim(self) -> Option<u32> {
        match self {
            Self::Discord | Self::DiscordNitro | Self::Email => None,
            Self::Web => Some(1920),
            Self::Thumbnail => Some(640),
        }
    }

    /// Apply this profile's target byte ceiling and default max dimension
    /// without overriding an explicit `max_dim` already set on `opts`.
    pub fn apply_to(self, opts: &mut ShrinkOptions) {
        opts.goal = ShrinkGoal::TargetBytes(self.target_bytes());
        if opts.max_dim.is_none() {
            opts.max_dim = self.default_max_dim();
        }
    }
}

#[derive(Debug, Clone)]
pub struct ShrinkOptions {
    pub goal: ShrinkGoal,
    pub target_format: Option<Format>,
    pub strip_metadata: bool,
    pub max_dim: Option<u32>,
    pub two_pass: bool,
    pub preset: VideoPreset,
    pub video_hevc: bool,
    pub in_place: bool,
    pub overwrite: bool,
    pub force: bool,
    pub dry_run: bool,
    pub out_dir: Option<PathBuf>,
}

impl Default for ShrinkOptions {
    fn default() -> Self {
        Self {
            goal: ShrinkGoal::Quality(82),
            target_format: None,
            strip_metadata: true,
            max_dim: None,
            two_pass: true,
            preset: VideoPreset::Medium,
            video_hevc: false,
            in_place: false,
            overwrite: false,
            force: false,
            dry_run: false,
            out_dir: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ShrinkOutcome {
    Shrunk {
        source: PathBuf,
        output: PathBuf,
        original_bytes: u64,
        final_bytes: u64,
        detail: String,
    },
    AlreadyOptimal {
        source: PathBuf,
        original_bytes: u64,
        reason: String,
    },
    DryRun {
        source: PathBuf,
        destination: PathBuf,
        original_bytes: u64,
        detail: String,
    },
}

struct TempPath {
    path: PathBuf,
    is_dir: bool,
    armed: bool,
}

impl TempPath {
    fn file(dir: &Path, ext: &str) -> Self {
        let pid = std::process::id();
        let seq = SHRINK_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".convto-shrink-{pid}-{seq}.{ext}"));
        Self {
            path,
            is_dir: false,
            armed: true,
        }
    }

    fn dir(parent: &Path) -> Result<Self, String> {
        let pid = std::process::id();
        let seq = SHRINK_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = parent.join(format!(".convto-shrink-dir-{pid}-{seq}"));
        fs::create_dir_all(&path)
            .map_err(|e| format!("Failed to create temp dir {}: {e}", path.display()))?;
        Ok(Self {
            path,
            is_dir: true,
            armed: true,
        })
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn commit(mut self, dest: &Path) -> Result<(), String> {
        fs::rename(&self.path, dest).map_err(|e| {
            format!(
                "Failed to move {} to {}: {e}",
                self.path.display(),
                dest.display()
            )
        })?;
        self.armed = false;
        Ok(())
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.armed {
            if self.is_dir {
                let _ = fs::remove_dir_all(&self.path);
            } else {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

/// Parse human size strings like `10MB`, `500 KB`, `2.5MiB`, `800k`, `1.2 GB`, `65536`.
pub fn parse_size_bytes(raw: &str) -> Result<u64, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Target size cannot be empty".to_string());
    }
    let split = trimmed
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(trimmed.len());
    let num_part = trimmed[..split].trim();
    let unit_part = trimmed[split..].trim().to_ascii_lowercase();
    let value: f64 = num_part
        .parse()
        .map_err(|_| format!("Invalid target size '{raw}' (examples: 10MB, 500KB, 2.5MiB)"))?;
    if !value.is_finite() || value <= 0.0 {
        return Err(format!("Target size must be greater than zero: '{raw}'"));
    }
    let mult: f64 = match unit_part.as_str() {
        "" | "b" | "byte" | "bytes" => 1.0,
        "k" | "kb" => 1_000.0,
        "kib" => 1_024.0,
        "m" | "mb" => 1_000_000.0,
        "mib" => 1_048_576.0,
        "g" | "gb" => 1_000_000_000.0,
        "gib" => 1_073_741_824.0,
        _ => {
            return Err(format!(
                "Unknown size unit '{unit_part}' in '{raw}' (use B, KB, MB, GB, KiB, MiB, GiB)"
            ));
        }
    };
    let bytes = value * mult;
    if !bytes.is_finite() || bytes < 1.0 || bytes > (u64::MAX as f64) {
        return Err(format!("Target size out of range: '{raw}'"));
    }
    Ok(bytes.floor() as u64)
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.2} MB", bytes as f64 / 1_000_000.0)
    } else if bytes >= 1_000 {
        format!("{:.1} KB", bytes as f64 / 1_000.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn savings_percent(before: u64, after: u64) -> f64 {
    if before == 0 {
        return 0.0;
    }
    ((before as f64 - after as f64) / before as f64) * 100.0
}

const MIN_VIDEO_KBPS: u32 = 50;
const MAX_VIDEO_KBPS: u32 = 100_000;
const MIN_AUDIO_KBPS: u32 = 24;
const MAX_AUDIO_KBPS: u32 = 320;

struct BestCandidate<T> {
    item: Option<(T, u64, String)>,
}

impl<T> BestCandidate<T> {
    fn new() -> Self {
        Self { item: None }
    }

    fn consider(&mut self, cand: T, bytes: u64, label: impl Into<String>) {
        if self
            .item
            .as_ref()
            .map_or(true, |(_, best, _)| bytes < *best)
        {
            self.item = Some((cand, bytes, label.into()));
        }
    }

    fn best_bytes(&self) -> Option<u64> {
        self.item.as_ref().map(|(_, bytes, _)| *bytes)
    }

    fn into_inner(self) -> Option<(T, u64, String)> {
        self.item
    }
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

fn normalize_tool_path(path: &Path) -> PathBuf {
    if !path.is_absolute() && path.to_string_lossy().starts_with('-') {
        Path::new(".").join(path)
    } else {
        path.to_path_buf()
    }
}

pub fn compute_percent_target(original_bytes: u64, pct: f64) -> Result<u64, String> {
    if !pct.is_finite() || !(1.0..=99.0).contains(&pct) {
        return Err(format!(
            "Size percentage must be between 1 and 99 (got {pct})"
        ));
    }
    if original_bytes <= 1 {
        return Ok(1);
    }
    let raw = ((original_bytes as f64) * (pct / 100.0)).round();
    let target = if !raw.is_finite() || raw < 1.0 {
        1
    } else if raw >= original_bytes as f64 {
        original_bytes - 1
    } else {
        raw as u64
    };
    Ok(target.clamp(1, original_bytes - 1))
}

pub fn pick_shrink_destination(
    src: &Path,
    src_fmt: Format,
    out_fmt: Format,
    opts: &ShrinkOptions,
) -> Result<PathBuf, String> {
    pick_shrink_destination_inner(src, src_fmt, out_fmt, opts, !opts.dry_run, None)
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

fn pick_shrink_destination_inner(
    src: &Path,
    src_fmt: Format,
    out_fmt: Format,
    opts: &ShrinkOptions,
    create_dir: bool,
    reserved: Option<&Mutex<HashSet<PathBuf>>>,
) -> Result<PathBuf, String> {
    if opts.in_place && src_fmt == out_fmt && opts.out_dir.is_none() {
        if let Some(mutex) = reserved {
            let mut set = mutex.lock().unwrap();
            let key = reservation_key(src);
            if !set.insert(key) {
                return Err(format!(
                    "Duplicate in-place destination in batch: {}",
                    src.display()
                ));
            }
        }
        return Ok(src.to_path_buf());
    }
    let dir = match &opts.out_dir {
        Some(d) => {
            if create_dir {
                fs::create_dir_all(d).map_err(|e| {
                    format!("Failed to create output directory {}: {e}", d.display())
                })?;
            }
            d.clone()
        }
        None => src
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
    };
    let stem = stem_without_format(src);
    let ext = out_fmt.ext();
    let base = if src_fmt == out_fmt && opts.out_dir.is_none() {
        dir.join(format!("{stem}-shrunk.{ext}"))
    } else {
        dir.join(format!("{stem}.{ext}"))
    };

    let mut guard = reserved.map(|m| m.lock().unwrap());
    let is_claimed = |g: &Option<std::sync::MutexGuard<'_, HashSet<PathBuf>>>, p: &Path| {
        g.as_ref()
            .is_some_and(|set| set.contains(&reservation_key(p)))
    };

    if opts.in_place && src_fmt == out_fmt && paths_refer_to_same(src, &base) {
        if is_claimed(&guard, &base) {
            return Err(format!(
                "Duplicate in-place destination in batch: {}",
                base.display()
            ));
        }
        if let Some(set) = guard.as_mut() {
            set.insert(reservation_key(&base));
        }
        return Ok(base);
    }
    if !paths_refer_to_same(src, &base)
        && !is_claimed(&guard, &base)
        && (opts.overwrite || !base.exists())
    {
        if let Some(set) = guard.as_mut() {
            set.insert(reservation_key(&base));
        }
        return Ok(base);
    }
    let prefix = if src_fmt == out_fmt && opts.out_dir.is_none() {
        format!("{stem}-shrunk")
    } else {
        stem
    };
    for n in 1..=9999u32 {
        let cand = dir.join(format!("{prefix} ({n}).{ext}"));
        if !cand.exists() && !paths_refer_to_same(src, &cand) && !is_claimed(&guard, &cand) {
            if let Some(set) = guard.as_mut() {
                set.insert(reservation_key(&cand));
            }
            return Ok(cand);
        }
    }
    Err(format!(
        "Could not find a free destination filename for {}",
        src.display()
    ))
}

pub fn shrink_file(
    src: &Path,
    backends: &Backends,
    opts: &ShrinkOptions,
) -> Result<ShrinkOutcome, String> {
    shrink_file_inner(src, backends, opts, None)
}

pub fn shrink_file_with_reservations(
    src: &Path,
    backends: &Backends,
    opts: &ShrinkOptions,
    reserved: &Mutex<HashSet<PathBuf>>,
) -> Result<ShrinkOutcome, String> {
    shrink_file_inner(src, backends, opts, Some(reserved))
}

fn shrink_file_inner(
    src: &Path,
    backends: &Backends,
    opts: &ShrinkOptions,
    reserved: Option<&Mutex<HashSet<PathBuf>>>,
) -> Result<ShrinkOutcome, String> {
    if !src.exists() {
        return Err(format!("File not found: {}", src.display()));
    }
    if src.is_dir() {
        return Err(format!("Cannot shrink directory: {}", src.display()));
    }
    let original_bytes = fs::metadata(src)
        .map_err(|e| format!("Failed to stat {}: {e}", src.display()))?
        .len();
    let src_fmt =
        detect_format(src).ok_or_else(|| format!("Unrecognized file format: {}", src.display()))?;
    let out_fmt = opts.target_format.unwrap_or(src_fmt);
    validate_shrink_pair(src_fmt, out_fmt)?;

    let effective_limit = match opts.goal {
        ShrinkGoal::TargetBytes(0) => {
            return Err("Target size must be greater than zero".to_string());
        }
        ShrinkGoal::TargetBytes(b) => Some(b),
        ShrinkGoal::SizePercent(pct) => Some(compute_percent_target(original_bytes, pct)?),
        ShrinkGoal::Quality(_) | ShrinkGoal::Lossless => None,
    };

    if let Some(limit) = effective_limit {
        if original_bytes <= limit && src_fmt == out_fmt && opts.max_dim.is_none() && !opts.force {
            return Ok(ShrinkOutcome::AlreadyOptimal {
                source: src.to_path_buf(),
                original_bytes,
                reason: format!(
                    "already {} (target <= {})",
                    format_bytes(original_bytes),
                    format_bytes(limit)
                ),
            });
        }
    }

    let dest = pick_shrink_destination_inner(src, src_fmt, out_fmt, opts, !opts.dry_run, reserved)?;
    let out_dir = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    if opts.dry_run {
        let goal_desc = match opts.goal {
            ShrinkGoal::TargetBytes(b) => format!("target <= {}", format_bytes(b)),
            ShrinkGoal::SizePercent(p) => {
                format!(
                    "target <= {p:.0}% ({})",
                    format_bytes(effective_limit.unwrap_or(original_bytes))
                )
            }
            ShrinkGoal::Quality(q) => format!("quality {q}%"),
            ShrinkGoal::Lossless => "lossless optimize".to_string(),
        };
        let dim_desc = match opts.max_dim {
            Some(px) => format!(", max {px}px"),
            None => String::new(),
        };
        return Ok(ShrinkOutcome::DryRun {
            source: src.to_path_buf(),
            destination: dest,
            original_bytes,
            detail: format!("{src_fmt} -> {out_fmt}, {goal_desc}{dim_desc}"),
        });
    }

    if !opts.in_place && paths_refer_to_same(src, &dest) {
        return Err(format!(
            "Refusing to overwrite source file {} without --in-place",
            src.display()
        ));
    }

    let (tmp_result, detail) = match (src_fmt.family(), out_fmt.family()) {
        (Family::Image | Family::Gif, Family::Image | Family::Gif) => shrink_image(
            src,
            src_fmt,
            out_fmt,
            out_dir,
            effective_limit,
            backends,
            opts,
        )?,
        (Family::Video | Family::Gif, Family::Video) => {
            shrink_video(src, out_fmt, out_dir, effective_limit, backends, opts)?
        }
        (Family::Audio | Family::Video, Family::Audio) => {
            shrink_audio(src, out_fmt, out_dir, effective_limit, backends, opts)?
        }
        (Family::Pdf, Family::Pdf) => shrink_pdf(src, out_dir, effective_limit, backends, opts)?,
        _ => {
            return Err(format!(
                "Shrinking {src_fmt} -> {out_fmt} is not supported (supported: images, GIF, video, audio, PDF)"
            ));
        }
    };

    let final_bytes = fs::metadata(tmp_result.path())
        .map_err(|e| format!("Failed to stat output {}: {e}", tmp_result.path().display()))?
        .len();

    // Never leave the user with a larger file when staying in the same format unless forced.
    if src_fmt == out_fmt && opts.max_dim.is_none() && final_bytes >= original_bytes && !opts.force
    {
        drop(tmp_result);
        return Ok(ShrinkOutcome::AlreadyOptimal {
            source: src.to_path_buf(),
            original_bytes,
            reason: format!(
                "already optimal ({} could not be reduced further)",
                format_bytes(original_bytes)
            ),
        });
    }

    tmp_result.commit(&dest)?;

    Ok(ShrinkOutcome::Shrunk {
        source: src.to_path_buf(),
        output: dest,
        original_bytes,
        final_bytes,
        detail,
    })
}

pub fn validate_shrink_pair(src: Format, out: Format) -> Result<(), String> {
    let ok = match (src.family(), out.family()) {
        (Family::Image | Family::Gif, Family::Image | Family::Gif) => matches!(
            out,
            Format::Png
                | Format::Jpg
                | Format::Webp
                | Format::Avif
                | Format::Jxl
                | Format::Gif
                | Format::Tiff
                | Format::Bmp
        ),
        (Family::Video | Family::Gif, Family::Video) => {
            matches!(out, Format::Mp4 | Format::Mkv | Format::Webm | Format::Mov)
        }
        (Family::Audio | Family::Video, Family::Audio) => {
            matches!(
                out,
                Format::Mp3 | Format::Opus | Format::Ogg | Format::M4a | Format::Flac | Format::Wav
            )
        }
        (Family::Pdf, Family::Pdf) => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "Cannot shrink {src} ({}) into {out} ({})",
            src.family(),
            out.family()
        ))
    }
}

// ============================================================================
// Images (binary-search quality solver + smart PNG quantization + gentle scale)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JpegoptimMode {
    Lossless,
    MaxQuality(u8),
    TargetKilobytes(u64),
}

fn build_jpegoptim_command(
    jpegoptim: &Path,
    src: &Path,
    mode: JpegoptimMode,
    strip_metadata: bool,
) -> Command {
    let mut cmd = Command::new(jpegoptim);
    cmd.arg("--quiet").arg("--stdout");
    if strip_metadata {
        cmd.arg("--strip-all");
    }
    match mode {
        JpegoptimMode::Lossless => {}
        JpegoptimMode::MaxQuality(q) => {
            cmd.arg(format!("--max={}", q.clamp(1, 100)));
        }
        JpegoptimMode::TargetKilobytes(kb) => {
            cmd.arg(format!("--size={}", kb.clamp(1, i32::MAX as u64)));
        }
    }
    cmd.arg("--").arg(normalize_tool_path(src));
    cmd
}

fn run_jpegoptim(
    jpegoptim: &Path,
    src: &Path,
    out_dir: &Path,
    mode: JpegoptimMode,
    strip_metadata: bool,
) -> Result<TempPath, String> {
    let mut cmd = build_jpegoptim_command(jpegoptim, src, mode, strip_metadata);
    let output = cmd
        .output()
        .map_err(|e| format!("Failed to run 'jpegoptim': {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("non-zero exit status");
        return Err(format!("jpegoptim failed: {detail}"));
    }
    if output.stdout.len() < 3
        || output.stdout[0] != 0xff
        || output.stdout[1] != 0xd8
        || output.stdout[2] != 0xff
    {
        return Err("jpegoptim produced invalid JPEG output".to_string());
    }
    let tmp = TempPath::file(out_dir, "jpg");
    fs::write(tmp.path(), &output.stdout)
        .map_err(|e| format!("Failed to write {}: {e}", tmp.path().display()))?;
    Ok(tmp)
}

fn shrink_image(
    src: &Path,
    src_fmt: Format,
    out_fmt: Format,
    out_dir: &Path,
    target_bytes: Option<u64>,
    backends: &Backends,
    opts: &ShrinkOptions,
) -> Result<(TempPath, String), String> {
    let can_use_jpegoptim =
        src_fmt == Format::Jpg && out_fmt == Format::Jpg && opts.max_dim.is_none();

    if matches!(opts.goal, ShrinkGoal::Lossless) {
        if can_use_jpegoptim {
            if let Some(jpegoptim) = backends.jpegoptim.as_deref() {
                if let Ok(tmp) = run_jpegoptim(
                    jpegoptim,
                    src,
                    out_dir,
                    JpegoptimMode::Lossless,
                    opts.strip_metadata,
                ) {
                    return Ok((tmp, "jpegoptim lossless".to_string()));
                }
            }
        }
        let tool = backends.image_tool().ok_or_else(|| {
            "Image shrinking requires ImageMagick ('magick' or 'convert')".to_string()
        })?;
        let tmp = encode_image_trial(
            tool, src, src_fmt, out_fmt, out_dir, None, None, None, true, opts,
        )?;
        return Ok((tmp, "lossless".to_string()));
    }

    if out_fmt == Format::Png {
        let tool = backends.image_tool().ok_or_else(|| {
            "Image shrinking requires ImageMagick ('magick' or 'convert')".to_string()
        })?;
        return shrink_png(tool, src, src_fmt, out_dir, target_bytes, backends, opts);
    }

    if let Some(limit) = target_bytes {
        let mut best_effort: BestCandidate<TempPath> = BestCandidate::new();

        // Fast path: try jpegoptim bounded-size mode for JPEG -> JPEG before binary searching.
        if can_use_jpegoptim && limit >= 1024 {
            if let Some(jpegoptim) = backends.jpegoptim.as_deref() {
                let target_kb = (limit / 1024).clamp(1, i32::MAX as u64);
                if let Ok(cand) = run_jpegoptim(
                    jpegoptim,
                    src,
                    out_dir,
                    JpegoptimMode::TargetKilobytes(target_kb),
                    opts.strip_metadata,
                ) {
                    let sz = fs::metadata(cand.path())
                        .map(|m| m.len())
                        .unwrap_or(u64::MAX);
                    if sz <= limit {
                        return Ok((cand, format!("jpegoptim <={target_kb}k")));
                    }
                    best_effort.consider(cand, sz, format!("jpegoptim <={target_kb}k"));
                }
            }
        }

        let Some(tool) = backends.image_tool() else {
            if let Some((tmp, _, label)) = best_effort.into_inner() {
                return Ok((tmp, format!("best-effort {label}")));
            }
            return Err("Image shrinking requires ImageMagick ('magick' or 'convert')".to_string());
        };

        // Binary search quality 14..=96 to find the highest quality fitting <= limit.
        let mut lo: u8 = 14;
        let mut hi: u8 = 96;
        let mut best: Option<(TempPath, u8, u64)> = None;

        while lo <= hi {
            let mid = lo + (hi - lo) / 2;
            let cand = match encode_image_trial(
                tool,
                src,
                src_fmt,
                out_fmt,
                out_dir,
                Some(mid),
                None,
                None,
                false,
                opts,
            ) {
                Ok(c) => c,
                Err(e) => {
                    if let Some((tmp, q, _)) = best {
                        return Ok((tmp, format!("binary-search q={q}")));
                    }
                    if let Some((tmp, _, label)) = best_effort.into_inner() {
                        return Ok((tmp, format!("best-effort {label}")));
                    }
                    return Err(e);
                }
            };
            let sz = fs::metadata(cand.path())
                .map(|m| m.len())
                .unwrap_or(u64::MAX);
            if sz <= limit {
                best = Some((cand, mid, sz));
                if mid == 96 {
                    break;
                }
                lo = mid + 1;
            } else {
                best_effort.consider(cand, sz, format!("q={mid}"));
                if mid == 14 {
                    break;
                }
                hi = mid - 1;
            }
        }

        if let Some((tmp, q, _)) = best {
            return Ok((tmp, format!("binary-search q={q}")));
        }

        // Even q=14 exceeded the target budget; gently scale down dimensions to fit cleanly
        // at a crisp quality instead of blocky artifacts.
        let min_sz = best_effort.best_bytes().unwrap_or(1).max(1);
        let ratio = (limit as f64 / min_sz as f64).clamp(0.0, 1.0);
        let mut scale_pct = ((ratio.sqrt() * 0.92 * 100.0).round() as u32).clamp(15, 85);

        for _ in 0..4 {
            let mut s_lo: u8 = 25;
            let mut s_hi: u8 = 88;
            let mut scaled_best: Option<(TempPath, u8)> = None;
            while s_lo <= s_hi {
                let mid = s_lo + (s_hi - s_lo) / 2;
                let cand = match encode_image_trial(
                    tool,
                    src,
                    src_fmt,
                    out_fmt,
                    out_dir,
                    Some(mid),
                    Some(scale_pct),
                    None,
                    false,
                    opts,
                ) {
                    Ok(c) => c,
                    Err(_) => break,
                };
                let sz = fs::metadata(cand.path())
                    .map(|m| m.len())
                    .unwrap_or(u64::MAX);
                if sz <= limit {
                    scaled_best = Some((cand, mid));
                    if mid == 88 {
                        break;
                    }
                    s_lo = mid + 1;
                } else {
                    best_effort.consider(cand, sz, format!("scaled {scale_pct}% q={mid}"));
                    if mid == 25 {
                        break;
                    }
                    s_hi = mid - 1;
                }
            }
            if let Some((tmp, q)) = scaled_best {
                return Ok((tmp, format!("scaled {scale_pct}% q={q}")));
            }
            if scale_pct <= 15 {
                break;
            }
            scale_pct = (scale_pct * 7 / 10).max(15);
        }

        // Fallback: return the smallest valid result achieved across all stages.
        if let Some((tmp, _, label)) = best_effort.into_inner() {
            return Ok((tmp, format!("best-effort {label}")));
        }
        return Err(format!("Failed to shrink {}", src.display()));
    }

    let q = match opts.goal {
        ShrinkGoal::Quality(q) => q.clamp(1, 100),
        _ => 82,
    };
    if can_use_jpegoptim {
        if let Some(jpegoptim) = backends.jpegoptim.as_deref() {
            if let Ok(tmp) = run_jpegoptim(
                jpegoptim,
                src,
                out_dir,
                JpegoptimMode::MaxQuality(q),
                opts.strip_metadata,
            ) {
                return Ok((tmp, format!("jpegoptim max={q}")));
            }
        }
    }
    let tool = backends.image_tool().ok_or_else(|| {
        "Image shrinking requires ImageMagick ('magick' or 'convert')".to_string()
    })?;
    let tmp = encode_image_trial(
        tool,
        src,
        src_fmt,
        out_fmt,
        out_dir,
        Some(q),
        None,
        None,
        false,
        opts,
    )?;
    Ok((tmp, format!("quality q={q}")))
}

fn shrink_png(
    tool: &Path,
    src: &Path,
    src_fmt: Format,
    out_dir: &Path,
    target_bytes: Option<u64>,
    backends: &Backends,
    opts: &ShrinkOptions,
) -> Result<(TempPath, String), String> {
    // Try max-effort lossless PNG first.
    let lossless = encode_image_trial(
        tool,
        src,
        src_fmt,
        Format::Png,
        out_dir,
        None,
        None,
        None,
        true,
        opts,
    )?;
    let lossless_sz = fs::metadata(lossless.path())
        .map(|m| m.len())
        .unwrap_or(u64::MAX);

    if let Some(limit) = target_bytes {
        if lossless_sz <= limit {
            return Ok((lossless, "lossless png".to_string()));
        }
        let mut best_effort: BestCandidate<TempPath> = BestCandidate::new();
        // Try pngquant if available before ImageMagick palette reduction.
        if let Some(pq) = backends.pngquant.as_deref() {
            for (min_q, max_q) in [(75, 95), (55, 85), (35, 70), (15, 55)] {
                let tmp = TempPath::file(out_dir, "png");
                let st = Command::new(pq)
                    .arg("--force")
                    .arg("--speed")
                    .arg("3")
                    .arg("--quality")
                    .arg(format!("{min_q}-{max_q}"))
                    .arg("--output")
                    .arg(normalize_tool_path(tmp.path()))
                    .arg(normalize_tool_path(lossless.path()))
                    .status();
                if st.map(|s| s.success()).unwrap_or(false) {
                    let sz = fs::metadata(tmp.path())
                        .map(|m| m.len())
                        .unwrap_or(u64::MAX);
                    if sz <= limit {
                        return Ok((tmp, format!("pngquant {min_q}-{max_q}")));
                    }
                    best_effort.consider(tmp, sz, format!("pngquant {min_q}-{max_q}"));
                }
            }
        }
        best_effort.consider(lossless, lossless_sz, "lossless png");

        // Palette quantization levels (256 -> 128 -> 64 -> 32 colors) keeping full resolution.
        for colors in [256u32, 128, 64, 32] {
            let Ok(cand) = encode_image_trial(
                tool,
                src,
                src_fmt,
                Format::Png,
                out_dir,
                None,
                None,
                Some(colors),
                false,
                opts,
            ) else {
                continue;
            };
            let sz = fs::metadata(cand.path())
                .map(|m| m.len())
                .unwrap_or(u64::MAX);
            if sz <= limit {
                return Ok((cand, format!("palette {colors} colors")));
            }
            best_effort.consider(cand, sz, format!("palette {colors} colors"));
        }
        // Gentle downscale + 256-color palette to meet tight byte target.
        let mut scale = 80u32;
        for _ in 0..5 {
            let Ok(cand) = encode_image_trial(
                tool,
                src,
                src_fmt,
                Format::Png,
                out_dir,
                None,
                Some(scale),
                Some(256),
                false,
                opts,
            ) else {
                break;
            };
            let sz = fs::metadata(cand.path())
                .map(|m| m.len())
                .unwrap_or(u64::MAX);
            if sz <= limit {
                return Ok((cand, format!("scaled {scale}% palette 256")));
            }
            best_effort.consider(cand, sz, format!("scaled {scale}% palette 256"));
            scale = (scale * 7 / 10).max(15);
        }
        // Try one final 64-color scaled pass and return the smallest result seen across all stages.
        if let Ok(fallback) = encode_image_trial(
            tool,
            src,
            src_fmt,
            Format::Png,
            out_dir,
            None,
            Some(scale),
            Some(64),
            false,
            opts,
        ) {
            let sz = fs::metadata(fallback.path())
                .map(|m| m.len())
                .unwrap_or(u64::MAX);
            best_effort.consider(fallback, sz, format!("scaled {scale}% palette 64"));
        }
        let (tmp, _, label) = best_effort
            .into_inner()
            .ok_or_else(|| format!("Failed to shrink PNG {}", src.display()))?;
        return Ok((tmp, format!("best-effort {label}")));
    }

    let q = match opts.goal {
        ShrinkGoal::Quality(q) => q.clamp(1, 100),
        _ => 85,
    };
    if q >= 95 {
        return Ok((lossless, "lossless png".to_string()));
    }
    if let Some(pq) = backends.pngquant.as_deref() {
        let min_q = q.saturating_sub(15).max(10);
        let tmp = TempPath::file(out_dir, "png");
        let st = Command::new(pq)
            .arg("--force")
            .arg("--speed")
            .arg("3")
            .arg("--quality")
            .arg(format!("{min_q}-{q}"))
            .arg("--output")
            .arg(normalize_tool_path(tmp.path()))
            .arg(normalize_tool_path(lossless.path()))
            .status();
        if st.map(|s| s.success()).unwrap_or(false) {
            return Ok((tmp, format!("pngquant q={q}")));
        }
    }
    let colors = match q {
        80..=94 => 256,
        60..=79 => 128,
        40..=59 => 64,
        _ => 32,
    };
    let quant = encode_image_trial(
        tool,
        src,
        src_fmt,
        Format::Png,
        out_dir,
        None,
        None,
        Some(colors),
        false,
        opts,
    )?;
    let q_sz = fs::metadata(quant.path())
        .map(|m| m.len())
        .unwrap_or(u64::MAX);
    if q_sz < lossless_sz {
        Ok((quant, format!("palette {colors} colors")))
    } else {
        Ok((lossless, "lossless png".to_string()))
    }
}

#[allow(clippy::too_many_arguments)]
fn encode_image_trial(
    tool: &Path,
    src: &Path,
    src_fmt: Format,
    out_fmt: Format,
    out_dir: &Path,
    quality: Option<u8>,
    scale_pct: Option<u32>,
    palette_colors: Option<u32>,
    lossless: bool,
    opts: &ShrinkOptions,
) -> Result<TempPath, String> {
    let tmp = TempPath::file(out_dir, out_fmt.ext());
    let mut cmd = Command::new(tool);

    if src_fmt == Format::Svg {
        cmd.args(["-background", "none", "-density", "192"]);
    }
    cmd.arg(normalize_tool_path(src));

    if src_fmt == Format::Gif && out_fmt != Format::Gif && out_fmt != Format::Webp {
        cmd.args(["-coalesce", "-delete", "1--1"]);
    } else if src_fmt == Format::Gif {
        cmd.arg("-coalesce");
    }

    if opts.strip_metadata {
        cmd.arg("-strip");
    }

    if let Some(dim) = opts.max_dim {
        cmd.arg("-resize").arg(format!("{dim}x{dim}>"));
    }
    if let Some(pct) = scale_pct {
        cmd.arg("-filter")
            .arg("Lanczos")
            .arg("-resize")
            .arg(format!("{pct}%"));
    }

    if matches!(out_fmt, Format::Jpg | Format::Bmp) {
        cmd.args(["-background", "white", "-alpha", "remove", "-alpha", "off"]);
    }

    match out_fmt {
        Format::Jpg => {
            cmd.args(["-interlace", "Plane", "-sampling-factor", "4:2:0"]);
            if let Some(q) = quality {
                cmd.arg("-quality").arg(q.to_string());
            } else if lossless {
                cmd.args(["-quality", "95"]);
            }
        }
        Format::Webp => {
            if lossless {
                cmd.args(["-define", "webp:lossless=true", "-define", "webp:method=6"]);
            } else {
                cmd.args(["-define", "webp:method=5"]);
                if let Some(q) = quality {
                    cmd.arg("-quality").arg(q.to_string());
                }
            }
        }
        Format::Avif => {
            if let Some(q) = quality {
                cmd.arg("-quality").arg(q.to_string());
            } else if lossless {
                cmd.args(["-quality", "100"]);
            }
        }
        Format::Jxl => {
            if lossless {
                cmd.args(["-quality", "100"]);
            } else if let Some(q) = quality {
                cmd.arg("-quality").arg(q.to_string());
            }
        }
        Format::Png => {
            if let Some(colors) = palette_colors {
                cmd.args(["-dither", "FloydSteinberg", "-colors"])
                    .arg(colors.to_string());
            }
            cmd.args([
                "-define",
                "png:compression-level=9",
                "-define",
                "png:compression-filter=5",
                "-define",
                "png:compression-strategy=1",
            ]);
        }
        Format::Gif => {
            cmd.args(["-layers", "Optimize"]);
            if let Some(q) = quality {
                let colors = ((q as u32 * 224) / 100 + 32).clamp(32, 256);
                cmd.arg("-colors").arg(colors.to_string());
            }
        }
        _ => {
            if let Some(q) = quality {
                cmd.arg("-quality").arg(q.to_string());
            }
        }
    }

    cmd.arg(normalize_tool_path(tmp.path()));
    run_checked(&mut cmd, "magick")?;
    Ok(tmp)
}

// ============================================================================
// Video & Audio (ffprobe duration + 2-pass exact bitrate targeting)
// ============================================================================

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub duration_secs: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub bit_rate: Option<u64>,
    pub has_audio: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeSection {
    Flat,
    Stream,
    Format,
}

#[derive(Default)]
struct StreamProbeRecord {
    codec_type: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    duration: Option<f64>,
    attached_pic: bool,
}

fn parse_positive_f64(raw: &str) -> Option<f64> {
    let d = raw.trim().parse::<f64>().ok()?;
    (d.is_finite() && d > 0.0).then_some(d)
}

fn parse_positive_u32(raw: &str) -> Option<u32> {
    let v = raw.trim().parse::<u32>().ok()?;
    (v > 0).then_some(v)
}

fn commit_stream_record(
    stream: StreamProbeRecord,
    width: &mut Option<u32>,
    height: &mut Option<u32>,
    stream_duration: &mut Option<f64>,
    has_audio: &mut bool,
) {
    match stream.codec_type.as_deref() {
        Some("audio") => {
            *has_audio = true;
        }
        Some("video") if !stream.attached_pic => {
            if width.is_none() {
                if let Some(w) = stream.width {
                    *width = Some(w);
                }
            }
            if height.is_none() {
                if let Some(h) = stream.height {
                    *height = Some(h);
                }
            }
        }
        _ => {}
    }

    if !stream.attached_pic {
        if let Some(d) = stream.duration {
            *stream_duration = Some(stream_duration.map_or(d, |prev| prev.max(d)));
        }
    }
}

pub fn parse_ffprobe_output(text: &str) -> Result<MediaInfo, String> {
    let mut format_duration: Option<f64> = None;
    let mut stream_duration: Option<f64> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut bit_rate: Option<u64> = None;
    let mut has_audio = false;

    let mut section = ProbeSection::Flat;
    let mut current_stream: Option<StreamProbeRecord> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        match line {
            "[STREAM]" => {
                if let Some(prev) = current_stream.take() {
                    commit_stream_record(
                        prev,
                        &mut width,
                        &mut height,
                        &mut stream_duration,
                        &mut has_audio,
                    );
                }
                section = ProbeSection::Stream;
                current_stream = Some(StreamProbeRecord::default());
                continue;
            }
            "[/STREAM]" => {
                if let Some(prev) = current_stream.take() {
                    commit_stream_record(
                        prev,
                        &mut width,
                        &mut height,
                        &mut stream_duration,
                        &mut has_audio,
                    );
                }
                section = ProbeSection::Flat;
                continue;
            }
            "[FORMAT]" => {
                if let Some(prev) = current_stream.take() {
                    commit_stream_record(
                        prev,
                        &mut width,
                        &mut height,
                        &mut stream_duration,
                        &mut has_audio,
                    );
                }
                section = ProbeSection::Format;
                continue;
            }
            "[/FORMAT]" => {
                section = ProbeSection::Flat;
                continue;
            }
            _ => {}
        }

        match section {
            ProbeSection::Stream => {
                let rec = current_stream.get_or_insert_with(StreamProbeRecord::default);
                if let Some(v) = line.strip_prefix("codec_type=") {
                    rec.codec_type = Some(v.trim().to_string());
                } else if let Some(v) = line.strip_prefix("width=") {
                    if rec.width.is_none() {
                        rec.width = parse_positive_u32(v);
                    }
                } else if let Some(v) = line.strip_prefix("height=") {
                    if rec.height.is_none() {
                        rec.height = parse_positive_u32(v);
                    }
                } else if let Some(v) = line.strip_prefix("duration=") {
                    if let Some(d) = parse_positive_f64(v) {
                        rec.duration = Some(d);
                    }
                } else if let Some(v) = line.strip_prefix("DISPOSITION:attached_pic=") {
                    if v.trim() == "1" {
                        rec.attached_pic = true;
                    }
                }
            }
            ProbeSection::Format => {
                if let Some(v) = line.strip_prefix("duration=") {
                    if let Some(d) = parse_positive_f64(v) {
                        format_duration = Some(d);
                    }
                } else if let Some(v) = line.strip_prefix("bit_rate=") {
                    if let Ok(br) = v.trim().parse::<u64>() {
                        if br > 0 {
                            bit_rate = Some(br);
                        }
                    }
                }
            }
            ProbeSection::Flat => {
                if let Some(v) = line.strip_prefix("codec_type=") {
                    if let Some(prev) = current_stream.take() {
                        commit_stream_record(
                            prev,
                            &mut width,
                            &mut height,
                            &mut stream_duration,
                            &mut has_audio,
                        );
                    }
                    let codec = v.trim().to_string();
                    if codec == "audio" {
                        has_audio = true;
                    }
                    current_stream = Some(StreamProbeRecord {
                        codec_type: Some(codec),
                        ..Default::default()
                    });
                } else if let Some(v) = line.strip_prefix("width=") {
                    if let Some(rec) = current_stream.as_mut() {
                        if rec.width.is_none() {
                            rec.width = parse_positive_u32(v);
                        }
                    }
                } else if let Some(v) = line.strip_prefix("height=") {
                    if let Some(rec) = current_stream.as_mut() {
                        if rec.height.is_none() {
                            rec.height = parse_positive_u32(v);
                        }
                    }
                } else if let Some(v) = line.strip_prefix("DISPOSITION:attached_pic=") {
                    if let Some(rec) = current_stream.as_mut() {
                        if v.trim() == "1" {
                            rec.attached_pic = true;
                        }
                    }
                } else if let Some(v) = line.strip_prefix("duration=") {
                    if let Some(d) = parse_positive_f64(v) {
                        if let Some(rec) = current_stream.as_mut() {
                            if rec.duration.is_none() {
                                rec.duration = Some(d);
                            } else {
                                format_duration = Some(d);
                            }
                        } else {
                            format_duration = Some(d);
                        }
                    }
                } else if let Some(v) = line.strip_prefix("bit_rate=") {
                    if let Ok(br) = v.trim().parse::<u64>() {
                        if br > 0 {
                            bit_rate = Some(br);
                        }
                    }
                }
            }
        }
    }

    if let Some(prev) = current_stream.take() {
        commit_stream_record(
            prev,
            &mut width,
            &mut height,
            &mut stream_duration,
            &mut has_audio,
        );
    }

    let duration_secs = format_duration.or(stream_duration).unwrap_or(0.0);
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return Err("Could not determine media duration from ffprobe output".to_string());
    }

    Ok(MediaInfo {
        duration_secs,
        width,
        height,
        bit_rate,
        has_audio,
    })
}

pub fn probe_media(src: &Path, backends: &Backends) -> Result<MediaInfo, String> {
    let ffprobe = backends
        .ffprobe
        .as_deref()
        .ok_or_else(|| "Exact target-size media shrinking requires 'ffprobe'".to_string())?;
    let out = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,bit_rate:stream=codec_type,width,height,duration:stream_disposition=attached_pic",
            "-of",
            "default",
        ])
        .arg(normalize_tool_path(src))
        .output()
        .map_err(|e| format!("Failed to run ffprobe: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    parse_ffprobe_output(&text)
        .map_err(|_| format!("Could not determine media duration for {}", src.display()))
}

/// Compute `(video_kbps, audio_kbps, auto_max_height)` for a target byte budget.
pub fn compute_video_bitrates(
    target_bytes: u64,
    duration_secs: f64,
    has_audio: bool,
    src_height: Option<u32>,
) -> (u32, u32, Option<u32>) {
    let safe_duration = if duration_secs.is_finite() && duration_secs > 0.0 {
        duration_secs.max(0.1)
    } else {
        1.0
    };
    // 6% mux/container safety headroom so final output stays comfortably under target_bytes.
    let total_bps = (target_bytes as f64 * 8.0 * 0.94) / safe_duration;
    let audio_kbps: u32 = if !has_audio {
        0
    } else if total_bps >= 1_500_000.0 {
        128
    } else if total_bps >= 500_000.0 {
        96
    } else if total_bps >= 200_000.0 {
        64
    } else {
        32
    };
    let raw_video_kbps = (total_bps / 1000.0) - (audio_kbps as f64);
    let video_kbps = if !raw_video_kbps.is_finite() {
        MIN_VIDEO_KBPS
    } else {
        raw_video_kbps
            .floor()
            .clamp(MIN_VIDEO_KBPS as f64, MAX_VIDEO_KBPS as f64) as u32
    };
    let auto_max_h = match src_height {
        Some(h) if h > 480 && video_kbps < 250 => Some(480),
        Some(h) if h > 720 && video_kbps < 500 => Some(720),
        _ => None,
    };
    (video_kbps, audio_kbps, auto_max_h)
}

pub fn compute_audio_bitrate_kbps(target_bytes: u64, duration_secs: f64) -> u32 {
    let safe_duration = if duration_secs.is_finite() && duration_secs > 0.0 {
        duration_secs.max(0.1)
    } else {
        1.0
    };
    let raw = (target_bytes as f64 * 8.0 * 0.95) / safe_duration / 1000.0;
    if !raw.is_finite() {
        MIN_AUDIO_KBPS
    } else {
        raw.floor()
            .clamp(MIN_AUDIO_KBPS as f64, MAX_AUDIO_KBPS as f64) as u32
    }
}

pub fn quality_to_crf(quality: u8) -> u8 {
    let q = quality.clamp(1, 100) as f64;
    (42.0 - (q / 100.0) * 26.0).round().clamp(16.0, 42.0) as u8
}

fn shrink_video(
    src: &Path,
    out_fmt: Format,
    out_dir: &Path,
    target_bytes: Option<u64>,
    backends: &Backends,
    opts: &ShrinkOptions,
) -> Result<(TempPath, String), String> {
    let ffmpeg = backends
        .ffmpeg
        .as_deref()
        .ok_or_else(|| "Video shrinking requires 'ffmpeg'".to_string())?;
    let tmp = TempPath::file(out_dir, out_fmt.ext());
    let safe_src = normalize_tool_path(src);
    let safe_tmp = normalize_tool_path(tmp.path());

    let (vcodec, acodec, is_webm) = if out_fmt == Format::Webm {
        ("libvpx-vp9", "libopus", true)
    } else if opts.video_hevc {
        ("libx265", "aac", false)
    } else {
        ("libx264", "aac", false)
    };

    if let Some(limit) = target_bytes {
        let info = probe_media(src, backends)?;
        let (video_kbps, audio_kbps, auto_max_h) =
            compute_video_bitrates(limit, info.duration_secs, info.has_audio, info.height);
        let maxrate_kbps = (video_kbps.saturating_mul(3) / 2).max(video_kbps.saturating_add(50));
        let bufsize_kbps = video_kbps.saturating_mul(2).max(100);
        let max_dim = opts.max_dim.or(auto_max_h);
        let vf = build_video_scale_filter(max_dim);

        if opts.two_pass && !opts.video_hevc {
            let log_dir = TempPath::dir(out_dir)?;
            let passlog = normalize_tool_path(&log_dir.path().join("ffmpeg2pass"));

            // Pass 1
            let mut p1 = Command::new(ffmpeg);
            p1.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&safe_src)
                .args(["-vf", &vf, "-c:v", vcodec, "-b:v"])
                .arg(format!("{video_kbps}k"));
            if !is_webm {
                p1.args(["-preset", opts.preset.as_str(), "-pix_fmt", "yuv420p"]);
            } else {
                p1.args(["-pix_fmt", "yuv420p"]);
            }
            p1.args(["-pass", "1", "-passlogfile"])
                .arg(&passlog)
                .args(["-an", "-f", "null"])
                .arg(null_sink());
            run_checked(&mut p1, "ffmpeg (pass 1)")?;

            // Pass 2
            let mut p2 = Command::new(ffmpeg);
            p2.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
                .arg(&safe_src)
                .args(["-vf", &vf, "-c:v", vcodec, "-b:v"])
                .arg(format!("{video_kbps}k"))
                .args(["-maxrate", &format!("{maxrate_kbps}k")])
                .args(["-bufsize", &format!("{bufsize_kbps}k")]);
            if !is_webm {
                p2.args(["-preset", opts.preset.as_str(), "-pix_fmt", "yuv420p"]);
            } else {
                p2.args(["-pix_fmt", "yuv420p"]);
            }
            p2.args(["-pass", "2", "-passlogfile"]).arg(&passlog);
            if info.has_audio {
                p2.args(["-c:a", acodec, "-b:a", &format!("{audio_kbps}k")]);
            } else {
                p2.arg("-an");
            }
            if opts.strip_metadata {
                p2.args(["-map_metadata", "-1"]);
            }
            if matches!(out_fmt, Format::Mp4 | Format::Mov) {
                p2.args(["-movflags", "+faststart"]);
            }
            p2.arg(&safe_tmp);
            run_checked(&mut p2, "ffmpeg (pass 2)")?;
            return Ok((
                tmp,
                format!("2-pass {vcodec} {video_kbps}k (audio {audio_kbps}k)"),
            ));
        }

        // Single-pass ABR fallback (used for HEVC or when --no-two-pass is set).
        let mut cmd = Command::new(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(&safe_src)
            .args(["-vf", &vf, "-c:v", vcodec, "-b:v"])
            .arg(format!("{video_kbps}k"))
            .args(["-maxrate", &format!("{maxrate_kbps}k")])
            .args(["-bufsize", &format!("{bufsize_kbps}k")]);
        if !is_webm {
            cmd.args(["-preset", opts.preset.as_str(), "-pix_fmt", "yuv420p"]);
        } else {
            cmd.args(["-pix_fmt", "yuv420p"]);
        }
        if info.has_audio {
            cmd.args(["-c:a", acodec, "-b:a", &format!("{audio_kbps}k")]);
        } else {
            cmd.arg("-an");
        }
        if opts.strip_metadata {
            cmd.args(["-map_metadata", "-1"]);
        }
        if matches!(out_fmt, Format::Mp4 | Format::Mov) {
            cmd.args(["-movflags", "+faststart"]);
        }
        cmd.arg(&safe_tmp);
        run_checked(&mut cmd, "ffmpeg")?;
        return Ok((tmp, format!("1-pass {vcodec} {video_kbps}k")));
    }

    // Quality / Lossless mode via perceptual CRF.
    let crf = match opts.goal {
        ShrinkGoal::Lossless => 16,
        ShrinkGoal::Quality(q) => quality_to_crf(q),
        _ => 23,
    };
    let vf = build_video_scale_filter(opts.max_dim);
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&safe_src)
        .args(["-vf", &vf, "-c:v", vcodec, "-crf", &crf.to_string()]);
    if is_webm {
        cmd.args([
            "-b:v", "0", "-pix_fmt", "yuv420p", "-c:a", acodec, "-b:a", "128k",
        ]);
    } else {
        cmd.args([
            "-preset",
            opts.preset.as_str(),
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            acodec,
            "-b:a",
            "160k",
        ]);
    }
    if opts.strip_metadata {
        cmd.args(["-map_metadata", "-1"]);
    }
    if matches!(out_fmt, Format::Mp4 | Format::Mov) {
        cmd.args(["-movflags", "+faststart"]);
    }
    cmd.arg(&safe_tmp);
    run_checked(&mut cmd, "ffmpeg")?;
    Ok((tmp, format!("{vcodec} crf={crf}")))
}

fn build_video_scale_filter(max_dim: Option<u32>) -> String {
    match max_dim {
        Some(limit) => format!(
            "scale='if(gt(iw,ih),min({limit},iw),-2)':'if(gt(iw,ih),-2,min({limit},ih))',scale=trunc(iw/2)*2:trunc(ih/2)*2"
        ),
        None => "scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string(),
    }
}

fn shrink_audio(
    src: &Path,
    out_fmt: Format,
    out_dir: &Path,
    target_bytes: Option<u64>,
    backends: &Backends,
    opts: &ShrinkOptions,
) -> Result<(TempPath, String), String> {
    let ffmpeg = backends
        .ffmpeg
        .as_deref()
        .ok_or_else(|| "Audio shrinking requires 'ffmpeg'".to_string())?;
    let tmp = TempPath::file(out_dir, out_fmt.ext());
    let safe_tmp = normalize_tool_path(tmp.path());
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(normalize_tool_path(src))
        .arg("-vn");

    if opts.strip_metadata {
        cmd.args(["-map_metadata", "-1"]);
    }

    if out_fmt == Format::Flac {
        cmd.args(["-c:a", "flac", "-compression_level", "12"]);
        cmd.arg(&safe_tmp);
        run_checked(&mut cmd, "ffmpeg")?;
        return Ok((tmp, "flac level 12".to_string()));
    }
    if out_fmt == Format::Wav {
        cmd.args(["-c:a", "pcm_s16le"]);
        cmd.arg(&safe_tmp);
        run_checked(&mut cmd, "ffmpeg")?;
        return Ok((tmp, "wav pcm_s16le".to_string()));
    }

    let kbps: u32 = if let Some(limit) = target_bytes {
        let info = probe_media(src, backends)?;
        compute_audio_bitrate_kbps(limit, info.duration_secs)
    } else {
        match opts.goal {
            ShrinkGoal::Lossless => MAX_AUDIO_KBPS,
            ShrinkGoal::Quality(q) => ((q.clamp(1, 100) as u32 * 288) / 100 + 32).clamp(32, 320),
            _ => 160,
        }
    };

    let codec = match out_fmt {
        Format::Mp3 => "libmp3lame",
        Format::Opus => "libopus",
        Format::Ogg => "libvorbis",
        Format::M4a => "aac",
        _ => return Err(format!("Unsupported audio shrink target: {out_fmt}")),
    };
    cmd.args(["-c:a", codec, "-b:a", &format!("{kbps}k")])
        .arg(&safe_tmp);
    run_checked(&mut cmd, "ffmpeg")?;
    Ok((tmp, format!("{codec} {kbps}k")))
}

// ============================================================================
// PDF (Ghostscript tiered DPI solver preserving crisp vector text)
// ============================================================================

fn shrink_pdf(
    src: &Path,
    out_dir: &Path,
    target_bytes: Option<u64>,
    backends: &Backends,
    opts: &ShrinkOptions,
) -> Result<(TempPath, String), String> {
    let gs = backends
        .gs
        .as_deref()
        .ok_or_else(|| "PDF shrinking requires Ghostscript ('gs')".to_string())?;

    if matches!(opts.goal, ShrinkGoal::Lossless) {
        let tmp = run_gs_pdf(gs, src, out_dir, "/prepress", None)?;
        return Ok((tmp, "gs /prepress".to_string()));
    }

    if let Some(limit) = target_bytes {
        let tiers: &[(&str, Option<u32>, &str)] = &[
            ("/prepress", Some(300), "gs 300dpi"),
            ("/printer", Some(200), "gs 200dpi"),
            ("/ebook", Some(150), "gs 150dpi"),
            ("/ebook", Some(110), "gs 110dpi"),
            ("/screen", Some(72), "gs 72dpi"),
            ("/screen", Some(50), "gs 50dpi"),
        ];
        let mut best_effort: BestCandidate<TempPath> = BestCandidate::new();
        let mut last_err: Option<String> = None;
        for &(preset, dpi, label) in tiers {
            let cand = match run_gs_pdf(gs, src, out_dir, preset, dpi) {
                Ok(c) => c,
                Err(e) => {
                    last_err = Some(e);
                    continue;
                }
            };
            let sz = fs::metadata(cand.path())
                .map(|m| m.len())
                .unwrap_or(u64::MAX);
            if sz <= limit {
                return Ok((cand, label.to_string()));
            }
            best_effort.consider(cand, sz, label);
        }
        if let Some((tmp, _, label)) = best_effort.into_inner() {
            return Ok((tmp, format!("best-effort {label}")));
        }
        return Err(last_err.unwrap_or_else(|| format!("Failed to shrink PDF {}", src.display())));
    }

    let q = match opts.goal {
        ShrinkGoal::Quality(q) => q.clamp(1, 100),
        _ => 75,
    };
    let (preset, dpi) = match q {
        85..=100 => ("/prepress", 300),
        65..=84 => ("/printer", 200),
        40..=64 => ("/ebook", 150),
        20..=39 => ("/screen", 96),
        _ => ("/screen", 72),
    };
    let tmp = run_gs_pdf(gs, src, out_dir, preset, Some(dpi))?;
    Ok((tmp, format!("gs {dpi}dpi ({preset})")))
}

fn run_gs_pdf(
    gs: &Path,
    src: &Path,
    out_dir: &Path,
    pdf_settings: &str,
    dpi: Option<u32>,
) -> Result<TempPath, String> {
    let tmp = TempPath::file(out_dir, "pdf");
    let mut cmd = Command::new(gs);
    cmd.args([
        "-sDEVICE=pdfwrite",
        "-dCompatibilityLevel=1.4",
        &format!("-dPDFSETTINGS={pdf_settings}"),
        "-dNOPAUSE",
        "-dQUIET",
        "-dBATCH",
        "-dDetectDuplicateImages=true",
        "-dCompressFonts=true",
        "-dSubsetFonts=true",
    ]);
    if let Some(d) = dpi {
        cmd.args([
            "-dDownsampleColorImages=true",
            "-dDownsampleGrayImages=true",
            "-dDownsampleMonoImages=true",
            &format!("-dColorImageResolution={d}"),
            &format!("-dGrayImageResolution={d}"),
            &format!("-dMonoImageResolution={d}"),
        ]);
    }
    let mut out_arg = std::ffi::OsString::from("-sOutputFile=");
    out_arg.push(tmp.path().as_os_str());
    cmd.arg(out_arg).arg(normalize_tool_path(src));
    run_checked(&mut cmd, "gs")?;
    Ok(tmp)
}

fn null_sink() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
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
    fn parses_human_byte_sizes() {
        assert_eq!(parse_size_bytes("10MB").unwrap(), 10_000_000);
        assert_eq!(parse_size_bytes("10 MB").unwrap(), 10_000_000);
        assert_eq!(parse_size_bytes("500kb").unwrap(), 500_000);
        assert_eq!(parse_size_bytes("2.5MiB").unwrap(), 2_621_440);
        assert_eq!(parse_size_bytes("1.5 GB").unwrap(), 1_500_000_000);
        assert_eq!(parse_size_bytes("1KiB").unwrap(), 1_024);
        assert_eq!(parse_size_bytes("1GiB").unwrap(), 1_073_741_824);
        assert_eq!(parse_size_bytes("4096").unwrap(), 4096);
        assert!(parse_size_bytes("").is_err());
        assert!(parse_size_bytes("0MB").is_err());
        assert!(parse_size_bytes("-5MB").is_err());
        assert!(parse_size_bytes("10XB").is_err());
    }

    #[test]
    fn video_bitrate_and_crf_math() {
        let (v, a, auto_h) = compute_video_bitrates(10_000_000, 60.0, true, Some(1080));
        assert_eq!(a, 96);
        assert!((1100..=1200).contains(&v), "v={v}");
        assert_eq!(auto_h, None);

        // Tight 10 MB budget over 5 minutes should auto-cap 1080p down to 480p.
        let (v2, a2, auto_h2) = compute_video_bitrates(10_000_000, 300.0, true, Some(1080));
        assert!(a2 <= 64);
        assert!(v2 < 250);
        assert_eq!(auto_h2, Some(480));

        // Moderate tight budget caps 1080p to 720p.
        let (v3, _, auto_h3) = compute_video_bitrates(5_000_000, 100.0, true, Some(1080));
        assert!((250..500).contains(&v3), "v3={v3}");
        assert_eq!(auto_h3, Some(720));

        // Huge target budgets cap cleanly to MAX_VIDEO_KBPS without overflowing maxrate/bufsize.
        let (v_cap, a_cap, auto_cap) = compute_video_bitrates(u64::MAX, 0.01, true, Some(2160));
        assert_eq!(v_cap, MAX_VIDEO_KBPS);
        assert_eq!(a_cap, 128);
        assert_eq!(auto_cap, None);
        assert!(v_cap.checked_mul(3).is_some());

        // Tiny budget and non-finite/non-positive durations stay within valid bounds.
        let (v_tiny, a_tiny, _) = compute_video_bitrates(100, 120.0, false, Some(720));
        assert_eq!(v_tiny, MIN_VIDEO_KBPS);
        assert_eq!(a_tiny, 0);
        for bad_dur in [0.0, -5.0, f64::NAN, f64::INFINITY] {
            let (vb, _, _) = compute_video_bitrates(1_000_000, bad_dur, true, None);
            assert!((MIN_VIDEO_KBPS..=MAX_VIDEO_KBPS).contains(&vb));
            let ab = compute_audio_bitrate_kbps(1_000_000, bad_dur);
            assert!((MIN_AUDIO_KBPS..=MAX_AUDIO_KBPS).contains(&ab));
        }

        // Audio bitrate clamping on tiny and huge targets.
        assert_eq!(compute_audio_bitrate_kbps(10, 60.0), MIN_AUDIO_KBPS);
        assert_eq!(compute_audio_bitrate_kbps(u64::MAX, 0.1), MAX_AUDIO_KBPS);

        assert_eq!(quality_to_crf(100), 16);
        assert_eq!(quality_to_crf(1), 42);
    }

    #[test]
    fn computes_small_file_percent_targets_safely() {
        // Small files must scale proportionally instead of being bumped up to 1024 B.
        assert_eq!(compute_percent_target(500, 50.0).unwrap(), 250);
        assert_eq!(compute_percent_target(1_500, 50.0).unwrap(), 750);
        assert_eq!(compute_percent_target(10, 1.0).unwrap(), 1);
        assert_eq!(compute_percent_target(50, 99.0).unwrap(), 49);
        assert_eq!(compute_percent_target(1, 50.0).unwrap(), 1);
        assert_eq!(compute_percent_target(0, 50.0).unwrap(), 1);
        assert_eq!(compute_percent_target(100_000, 45.0).unwrap(), 45_000);
        assert!(compute_percent_target(u64::MAX, 99.0).unwrap() < u64::MAX);

        for bad_pct in [0.0, 0.5, 99.5, 100.0, -10.0, f64::NAN, f64::INFINITY] {
            assert!(compute_percent_target(10_000, bad_pct).is_err());
        }

        // TargetBytes(0) must be rejected cleanly.
        let dir = TempPath::dir(&std::env::temp_dir()).unwrap();
        let img = dir.path().join("tiny.png");
        fs::write(&img, b"\x89PNG\r\n\x1a\n12345678").unwrap();
        let opts = ShrinkOptions {
            goal: ShrinkGoal::TargetBytes(0),
            ..Default::default()
        };
        let err = shrink_file(&img, &empty_backends(), &opts).unwrap_err();
        assert!(err.contains("greater than zero"), "unexpected error: {err}");
    }

    #[test]
    fn best_candidate_keeps_strictly_smallest_across_steps() {
        let mut tracker: BestCandidate<&str> = BestCandidate::new();
        assert_eq!(tracker.best_bytes(), None);

        tracker.consider("q50", 120_000, "q=50");
        assert_eq!(tracker.best_bytes(), Some(120_000));

        // Larger candidate must not replace a smaller one.
        tracker.consider("q75", 180_000, "q=75");
        assert_eq!(tracker.best_bytes(), Some(120_000));

        // Smaller scaled candidate replaces the full-res candidate.
        tracker.consider("scaled50", 18_000, "scaled 50% q=25");
        assert_eq!(tracker.best_bytes(), Some(18_000));

        // Equal-sized candidate preserves the earlier better-quality candidate.
        tracker.consider("scaled40", 18_000, "scaled 40% q=25");
        let (winner, bytes, label) = tracker.into_inner().unwrap();
        assert_eq!(winner, "scaled50");
        assert_eq!(bytes, 18_000);
        assert_eq!(label, "scaled 50% q=25");
    }

    #[test]
    fn parses_ffprobe_output_with_missing_and_malformed_fields() {
        let full = "\
codec_type=video\r\n\
width=1920\r\n\
height=1080\r\n\
codec_type=audio\r\n\
duration=12.345000\r\n\
bit_rate=2500000\r\n";
        let info = parse_ffprobe_output(full).unwrap();
        assert!((info.duration_secs - 12.345).abs() < 1e-6);
        assert_eq!(info.width, Some(1920));
        assert_eq!(info.height, Some(1080));
        assert_eq!(info.bit_rate, Some(2_500_000));
        assert!(info.has_audio);

        // N/A, 0, and malformed stream fields should degrade to None while valid duration succeeds.
        let partial = "\
codec_type=audio\n\
width=N/A\n\
height=0\n\
bit_rate=N/A\n\
duration=N/A\n\
duration=4.5\n";
        let audio_info = parse_ffprobe_output(partial).unwrap();
        assert!((audio_info.duration_secs - 4.5).abs() < 1e-6);
        assert_eq!(audio_info.width, None);
        assert_eq!(audio_info.height, None);
        assert_eq!(audio_info.bit_rate, None);
        assert!(audio_info.has_audio);

        // Missing, N/A, zero, negative, or non-finite duration must fail cleanly.
        for bad in [
            "",
            "codec_type=video\nwidth=640\nheight=480\n",
            "duration=N/A\n",
            "duration=0\n",
            "duration=-2.5\n",
            "duration=NaN\n",
            "duration=inf\n",
        ] {
            assert!(
                parse_ffprobe_output(bad).is_err(),
                "expected error for ffprobe output: {bad:?}"
            );
        }
    }

    #[test]
    fn dry_run_does_not_create_out_dir() {
        let dir = TempPath::dir(&std::env::temp_dir()).unwrap();
        let src = dir.path().join("photo.png");
        fs::write(&src, b"\x89PNG\r\n\x1a\n1234567890").unwrap();

        let missing_root = dir.path().join("never-created");
        let nested_out = missing_root.join("nested");
        let opts = ShrinkOptions {
            goal: ShrinkGoal::Quality(80),
            dry_run: true,
            out_dir: Some(nested_out.clone()),
            ..Default::default()
        };

        let ShrinkOutcome::DryRun { destination, .. } =
            shrink_file(&src, &empty_backends(), &opts).unwrap()
        else {
            panic!("expected DryRun outcome");
        };
        assert_eq!(destination, nested_out.join("photo.png"));
        assert!(
            !missing_root.exists(),
            "--dry-run must not create --out-dir"
        );
    }

    #[test]
    fn canonical_same_file_guard_prevents_in_place_clobber() {
        let dir = TempPath::dir(&std::env::temp_dir()).unwrap();
        let src = dir.path().join("photo.jpg");
        fs::write(&src, b"\xff\xd8\xff\xe0dummy").unwrap();

        // Pointing out_dir at the same directory via a different lexical path with overwrite=true
        // and in_place=false must NOT resolve to the source file.
        let alias_dir = dir.path().join(".");
        let opts = ShrinkOptions {
            in_place: false,
            overwrite: true,
            out_dir: Some(alias_dir.clone()),
            ..Default::default()
        };
        let dest = pick_shrink_destination(&src, Format::Jpg, Format::Jpg, &opts).unwrap();
        assert!(!paths_refer_to_same(&src, &dest));
        assert_eq!(dest.file_name().unwrap(), "photo (1).jpg");

        // Explicit --in-place without out_dir returns src directly.
        let in_place_opts = ShrinkOptions {
            in_place: true,
            ..Default::default()
        };
        let in_place_dest =
            pick_shrink_destination(&src, Format::Jpg, Format::Jpg, &in_place_opts).unwrap();
        assert_eq!(in_place_dest, src);

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let parent = TempPath::dir(&std::env::temp_dir()).unwrap();
            let link_dir = parent.path().join("alias_dir");
            symlink(dir.path(), &link_dir).unwrap();
            let sym_opts = ShrinkOptions {
                in_place: false,
                overwrite: true,
                out_dir: Some(link_dir),
                ..Default::default()
            };
            let sym_dest =
                pick_shrink_destination(&src, Format::Jpg, Format::Jpg, &sym_opts).unwrap();
            assert!(!paths_refer_to_same(&src, &sym_dest));
            assert_eq!(sym_dest.file_name().unwrap(), "photo (1).jpg");
        }
    }

    #[test]
    fn builds_jpegoptim_commands_safely() {
        let bin = Path::new("/usr/bin/jpegoptim");
        let dash_src = Path::new("-photo.jpg");

        let lossless = build_jpegoptim_command(bin, dash_src, JpegoptimMode::Lossless, true);
        let lossless_args: Vec<&str> = lossless.get_args().map(|a| a.to_str().unwrap()).collect();
        let expected_dash_src = Path::new(".").join("-photo.jpg");
        assert_eq!(
            lossless_args,
            vec![
                "--quiet",
                "--stdout",
                "--strip-all",
                "--",
                expected_dash_src.to_str().unwrap()
            ]
        );

        let max_q = build_jpegoptim_command(
            bin,
            Path::new("/tmp/pic.jpg"),
            JpegoptimMode::MaxQuality(82),
            false,
        );
        let max_q_args: Vec<&str> = max_q.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            max_q_args,
            vec!["--quiet", "--stdout", "--max=82", "--", "/tmp/pic.jpg"]
        );

        let bounded = build_jpegoptim_command(
            bin,
            Path::new("pic.jpg"),
            JpegoptimMode::TargetKilobytes(50),
            true,
        );
        let bounded_args: Vec<&str> = bounded.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(
            bounded_args,
            vec![
                "--quiet",
                "--stdout",
                "--strip-all",
                "--size=50",
                "--",
                "pic.jpg"
            ]
        );

        // Zero and oversized KB targets clamp safely to 1..=i32::MAX.
        let tiny = build_jpegoptim_command(
            bin,
            Path::new("pic.jpg"),
            JpegoptimMode::TargetKilobytes(0),
            false,
        );
        assert!(tiny.get_args().any(|a| a == "--size=1"));

        let huge = build_jpegoptim_command(
            bin,
            Path::new("pic.jpg"),
            JpegoptimMode::TargetKilobytes(u64::MAX),
            false,
        );
        let expected_max = format!("--size={}", i32::MAX);
        assert!(huge.get_args().any(|a| a == expected_max.as_str()));
    }

    #[test]
    fn shrink_profile_parse_values_and_max_dim_override() {
        let cases = [
            ("discord", ShrinkProfile::Discord, 10_000_000, None),
            ("DISCORD", ShrinkProfile::Discord, 10_000_000, None),
            (
                "discord-nitro",
                ShrinkProfile::DiscordNitro,
                50_000_000,
                None,
            ),
            ("nitro", ShrinkProfile::DiscordNitro, 50_000_000, None),
            ("email", ShrinkProfile::Email, 25_000_000, None),
            ("web", ShrinkProfile::Web, 1_000_000, Some(1920)),
            ("thumbnail", ShrinkProfile::Thumbnail, 250_000, Some(640)),
            (" thumb ", ShrinkProfile::Thumbnail, 250_000, Some(640)),
        ];
        for (input, expected, bytes, max_dim) in cases {
            let p = ShrinkProfile::parse(input)
                .unwrap_or_else(|| panic!("expected profile for {input:?}"));
            assert_eq!(p, expected);
            assert_eq!(p.target_bytes(), bytes);
            assert_eq!(p.default_max_dim(), max_dim);
            assert_eq!(ShrinkProfile::parse(p.as_str()), Some(expected));
        }

        // VideoPreset names must never collide with ShrinkProfile names.
        for speed in [
            "fast", "faster", "medium", "balanced", "slow", "high", "quality",
        ] {
            assert!(VideoPreset::parse(speed).is_some());
            assert_eq!(ShrinkProfile::parse(speed), None);
        }
        assert_eq!(ShrinkProfile::parse("unknown"), None);

        // apply_to sets default max_dim when unset, and preserves explicit max_dim.
        let mut opts = ShrinkOptions::default();
        ShrinkProfile::Web.apply_to(&mut opts);
        assert_eq!(opts.goal, ShrinkGoal::TargetBytes(1_000_000));
        assert_eq!(opts.max_dim, Some(1920));

        let mut custom = ShrinkOptions {
            max_dim: Some(1280),
            ..Default::default()
        };
        ShrinkProfile::Thumbnail.apply_to(&mut custom);
        assert_eq!(custom.goal, ShrinkGoal::TargetBytes(250_000));
        assert_eq!(custom.max_dim, Some(1280));
    }

    #[test]
    fn parses_ffprobe_sections_stream_duration_fallback_and_video_scoping() {
        // Format duration=N/A falls back to stream duration; audio stream before video
        // stream must not pollute video dimensions.
        let webm_or_gif = "\
[STREAM]
codec_type=audio
width=300
height=300
duration=7.250000
DISPOSITION:attached_pic=0
[/STREAM]
[STREAM]
codec_type=video
width=1280
height=720
duration=7.500000
DISPOSITION:attached_pic=0
[/STREAM]
[FORMAT]
duration=N/A
bit_rate=N/A
[/FORMAT]
";
        let info = parse_ffprobe_output(webm_or_gif).unwrap();
        assert!((info.duration_secs - 7.5).abs() < 1e-6);
        assert_eq!(info.width, Some(1280));
        assert_eq!(info.height, Some(720));
        assert_eq!(info.bit_rate, None);
        assert!(info.has_audio);

        // Format duration takes precedence over stream duration when both are present.
        let prefer_format = "\
[STREAM]
codec_type=video
width=1920
height=1080
duration=9.500000
DISPOSITION:attached_pic=0
[/STREAM]
[FORMAT]
duration=10.250000
bit_rate=3000000
[/FORMAT]
";
        let fmt_info = parse_ffprobe_output(prefer_format).unwrap();
        assert!((fmt_info.duration_secs - 10.25).abs() < 1e-6);
        assert_eq!(fmt_info.width, Some(1920));
        assert_eq!(fmt_info.height, Some(1080));
        assert_eq!(fmt_info.bit_rate, Some(3_000_000));
        assert!(!fmt_info.has_audio);

        // Attached cover art stream must be ignored for video dimensions and fallback duration.
        let cover_art_audio = "\
[STREAM]
codec_type=video
width=600
height=600
duration=0.040000
DISPOSITION:attached_pic=1
[/STREAM]
[STREAM]
codec_type=audio
duration=182.400000
DISPOSITION:attached_pic=0
[/STREAM]
[FORMAT]
duration=N/A
bit_rate=192000
[/FORMAT]
";
        let cover_info = parse_ffprobe_output(cover_art_audio).unwrap();
        assert!((cover_info.duration_secs - 182.4).abs() < 1e-6);
        assert_eq!(cover_info.width, None);
        assert_eq!(cover_info.height, None);
        assert_eq!(cover_info.bit_rate, Some(192_000));
        assert!(cover_info.has_audio);

        // Flat (headerless) output with audio stream before video stream still scopes width/height.
        let flat_audio_first = "\
codec_type=audio
width=111
height=222
duration=5.0
codec_type=video
width=854
height=480
duration=5.2
";
        let flat_info = parse_ffprobe_output(flat_audio_first).unwrap();
        assert!((flat_info.duration_secs - 5.2).abs() < 1e-6);
        assert_eq!(flat_info.width, Some(854));
        assert_eq!(flat_info.height, Some(480));
        assert!(flat_info.has_audio);
    }
}
