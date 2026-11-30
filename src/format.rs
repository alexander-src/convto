use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Family {
    Image,
    Gif,
    Audio,
    Video,
    Pdf,
    Data,
    Archive,
    Document,
}

impl fmt::Display for Family {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Family::Image => "image",
            Family::Gif => "gif",
            Family::Audio => "audio",
            Family::Video => "video",
            Family::Pdf => "pdf",
            Family::Data => "data",
            Family::Archive => "archive",
            Family::Document => "document",
        };
        f.write_str(label)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    // Images
    Png,
    Jpg,
    Webp,
    Avif,
    Heic,
    Jxl,
    Gif,
    Bmp,
    Tiff,
    Ico,
    Svg,
    Tga,
    Psd,
    Qoi,
    Ppm,
    // Audio
    Mp3,
    Wav,
    Flac,
    Ogg,
    Opus,
    M4a,
    Aac,
    Wma,
    Aiff,
    Mka,
    // Video
    Mp4,
    Mkv,
    Webm,
    Mov,
    Avi,
    Flv,
    Wmv,
    Mpg,
    ThreeGp,
    // PDF & Text
    Pdf,
    Txt,
    // Documents
    Md,
    Html,
    Docx,
    Odt,
    Epub,
    Rtf,
    // Structured data
    Json,
    Jsonl,
    Yaml,
    Toml,
    Ini,
    Env,
    Xml,
    Csv,
    Tsv,
    // Archives
    Zip,
    Tar,
    TarGz,
    TarZst,
    TarXz,
    TarBz2,
    SevenZ,
    Rar,
}

impl Format {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().trim_start_matches('.').to_ascii_lowercase();
        match s.as_str() {
            "png" => Some(Self::Png),
            "jpg" | "jpeg" | "jpe" => Some(Self::Jpg),
            "webp" => Some(Self::Webp),
            "avif" => Some(Self::Avif),
            "heic" | "heif" => Some(Self::Heic),
            "jxl" => Some(Self::Jxl),
            "gif" => Some(Self::Gif),
            "bmp" => Some(Self::Bmp),
            "tif" | "tiff" => Some(Self::Tiff),
            "ico" => Some(Self::Ico),
            "svg" => Some(Self::Svg),
            "tga" => Some(Self::Tga),
            "psd" => Some(Self::Psd),
            "qoi" => Some(Self::Qoi),
            "ppm" | "pgm" | "pbm" => Some(Self::Ppm),
            "mp3" => Some(Self::Mp3),
            "wav" | "wave" => Some(Self::Wav),
            "flac" => Some(Self::Flac),
            "ogg" | "oga" => Some(Self::Ogg),
            "opus" => Some(Self::Opus),
            "m4a" => Some(Self::M4a),
            "aac" => Some(Self::Aac),
            "wma" => Some(Self::Wma),
            "aif" | "aiff" => Some(Self::Aiff),
            "mka" => Some(Self::Mka),
            "mp4" | "m4v" => Some(Self::Mp4),
            "mkv" => Some(Self::Mkv),
            "webm" => Some(Self::Webm),
            "mov" => Some(Self::Mov),
            "avi" => Some(Self::Avi),
            "flv" => Some(Self::Flv),
            "wmv" => Some(Self::Wmv),
            "mpg" | "mpeg" => Some(Self::Mpg),
            "3gp" => Some(Self::ThreeGp),
            "pdf" => Some(Self::Pdf),
            "txt" => Some(Self::Txt),
            "md" | "markdown" => Some(Self::Md),
            "html" | "htm" => Some(Self::Html),
            "docx" => Some(Self::Docx),
            "odt" => Some(Self::Odt),
            "epub" => Some(Self::Epub),
            "rtf" => Some(Self::Rtf),
            "json" => Some(Self::Json),
            "jsonl" | "ndjson" => Some(Self::Jsonl),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            "ini" => Some(Self::Ini),
            "env" | "dotenv" => Some(Self::Env),
            "xml" => Some(Self::Xml),
            "csv" => Some(Self::Csv),
            "tsv" => Some(Self::Tsv),
            "zip" => Some(Self::Zip),
            "tar" => Some(Self::Tar),
            "tar.gz" | "tgz" => Some(Self::TarGz),
            "tar.zst" | "tzst" => Some(Self::TarZst),
            "tar.xz" | "txz" => Some(Self::TarXz),
            "tar.bz2" | "tbz2" | "tbz" => Some(Self::TarBz2),
            "7z" => Some(Self::SevenZ),
            "rar" => Some(Self::Rar),
            _ => None,
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpg => "jpg",
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Heic => "heic",
            Self::Jxl => "jxl",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Ico => "ico",
            Self::Svg => "svg",
            Self::Tga => "tga",
            Self::Psd => "psd",
            Self::Qoi => "qoi",
            Self::Ppm => "ppm",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Flac => "flac",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::M4a => "m4a",
            Self::Aac => "aac",
            Self::Wma => "wma",
            Self::Aiff => "aiff",
            Self::Mka => "mka",
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Webm => "webm",
            Self::Mov => "mov",
            Self::Avi => "avi",
            Self::Flv => "flv",
            Self::Wmv => "wmv",
            Self::Mpg => "mpg",
            Self::ThreeGp => "3gp",
            Self::Pdf => "pdf",
            Self::Txt => "txt",
            Self::Md => "md",
            Self::Html => "html",
            Self::Docx => "docx",
            Self::Odt => "odt",
            Self::Epub => "epub",
            Self::Rtf => "rtf",
            Self::Json => "json",
            Self::Jsonl => "jsonl",
            Self::Yaml => "yaml",
            Self::Toml => "toml",
            Self::Ini => "ini",
            Self::Env => "env",
            Self::Xml => "xml",
            Self::Csv => "csv",
            Self::Tsv => "tsv",
            Self::Zip => "zip",
            Self::Tar => "tar",
            Self::TarGz => "tar.gz",
            Self::TarZst => "tar.zst",
            Self::TarXz => "tar.xz",
            Self::TarBz2 => "tar.bz2",
            Self::SevenZ => "7z",
            Self::Rar => "rar",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Self::Gif => Family::Gif,
            Self::Png
            | Self::Jpg
            | Self::Webp
            | Self::Avif
            | Self::Heic
            | Self::Jxl
            | Self::Bmp
            | Self::Tiff
            | Self::Ico
            | Self::Svg
            | Self::Tga
            | Self::Psd
            | Self::Qoi
            | Self::Ppm => Family::Image,
            Self::Mp3
            | Self::Wav
            | Self::Flac
            | Self::Ogg
            | Self::Opus
            | Self::M4a
            | Self::Aac
            | Self::Wma
            | Self::Aiff
            | Self::Mka => Family::Audio,
            Self::Mp4
            | Self::Mkv
            | Self::Webm
            | Self::Mov
            | Self::Avi
            | Self::Flv
            | Self::Wmv
            | Self::Mpg
            | Self::ThreeGp => Family::Video,
            Self::Pdf => Family::Pdf,
            Self::Json
            | Self::Jsonl
            | Self::Yaml
            | Self::Toml
            | Self::Ini
            | Self::Env
            | Self::Xml
            | Self::Csv
            | Self::Tsv => Family::Data,
            Self::Zip
            | Self::Tar
            | Self::TarGz
            | Self::TarZst
            | Self::TarXz
            | Self::TarBz2
            | Self::SevenZ
            | Self::Rar => Family::Archive,
            Self::Md | Self::Html | Self::Docx | Self::Odt | Self::Epub | Self::Rtf | Self::Txt => {
                Family::Document
            }
        }
    }

    pub fn is_raster_or_vector_image(self) -> bool {
        matches!(self.family(), Family::Image | Family::Gif)
    }

    pub fn valid_targets(self) -> &'static [Format] {
        match self.family() {
            Family::Image => &[
                Self::Png,
                Self::Jpg,
                Self::Webp,
                Self::Avif,
                Self::Jxl,
                Self::Gif,
                Self::Ico,
                Self::Tiff,
                Self::Bmp,
                Self::Pdf,
            ],
            Family::Gif => &[
                Self::Mp4,
                Self::Webm,
                Self::Webp,
                Self::Png,
                Self::Jpg,
                Self::Avif,
            ],
            Family::Audio => &[
                Self::Mp3,
                Self::Wav,
                Self::Flac,
                Self::Ogg,
                Self::Opus,
                Self::M4a,
            ],
            Family::Video => &[
                Self::Mp4,
                Self::Mkv,
                Self::Webm,
                Self::Mov,
                Self::Gif,
                Self::Mp3,
                Self::Wav,
                Self::Opus,
            ],
            Family::Pdf => &[Self::Png, Self::Jpg, Self::Webp, Self::Txt],
            Family::Data => &[
                Self::Json,
                Self::Jsonl,
                Self::Yaml,
                Self::Toml,
                Self::Ini,
                Self::Env,
                Self::Xml,
                Self::Csv,
                Self::Tsv,
            ],
            Family::Archive => &[
                Self::Zip,
                Self::TarGz,
                Self::TarZst,
                Self::TarXz,
                Self::TarBz2,
                Self::Tar,
                Self::SevenZ,
            ],
            Family::Document => &[
                Self::Pdf,
                Self::Html,
                Self::Md,
                Self::Docx,
                Self::Odt,
                Self::Txt,
            ],
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.ext())
    }
}

/// Strip known compound extensions (`.tar.gz`, `.tar.zst`, `.tar.xz`, `.tar.bz2`) or single extension.
pub fn stem_without_format(path: &Path) -> String {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("output");
    let lower = name.to_ascii_lowercase();
    for compound in [".tar.gz", ".tar.zst", ".tar.xz", ".tar.bz2"] {
        if lower.ends_with(compound) && name.len() > compound.len() {
            return name[..name.len() - compound.len()].to_string();
        }
    }
    // Preserve `.env.<variant>` stems (e.g. `.env.local` -> `.env.local.json`) unless the
    // trailing extension is already a known target format (e.g. `.env.json` -> `.env`).
    if lower.starts_with(".env.") && lower.len() > 5 {
        let ext_is_known = path
            .extension()
            .and_then(|e| e.to_str())
            .and_then(Format::parse)
            .is_some();
        if !ext_is_known {
            return name.to_string();
        }
    }
    match path.file_stem().and_then(|s| s.to_str()) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => name.to_string(),
    }
}

pub fn format_from_path(path: &Path) -> Option<Format> {
    let name = path.file_name()?.to_str()?;
    let lower = name.to_ascii_lowercase();
    for (suffix, fmt) in [
        (".tar.gz", Format::TarGz),
        (".tar.zst", Format::TarZst),
        (".tar.xz", Format::TarXz),
        (".tar.bz2", Format::TarBz2),
    ] {
        if lower.ends_with(suffix) {
            return Some(fmt);
        }
    }
    if lower == ".env" {
        return Some(Format::Env);
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if let Some(fmt) = Format::parse(ext) {
            return Some(fmt);
        }
    }
    if lower.starts_with(".env.") && lower.len() > 5 {
        return Some(Format::Env);
    }
    None
}

/// Sniff unambiguous binary magic bytes so misnamed downloads (such as WebP saved as `.jpg`)
/// still detect accurately.
pub fn sniff_magic(bytes: &[u8]) -> Option<Format> {
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(Format::Png);
    }
    if bytes.len() >= 3 && bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return Some(Format::Jpg);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(Format::Webp);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return Some(Format::Wav);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"AVI " {
        return Some(Format::Avi);
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(Format::Gif);
    }
    if bytes.len() >= 18
        && &bytes[0..2] == b"BM"
        && bytes[6..10] == [0, 0, 0, 0]
        && matches!(
            u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]),
            12 | 40 | 52 | 56 | 64 | 108 | 124
        )
    {
        return Some(Format::Bmp);
    }
    if bytes.len() >= 4 && ((&bytes[0..4] == b"II*\0") || (&bytes[0..4] == b"MM\0*")) {
        return Some(Format::Tiff);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"qoif" {
        return Some(Format::Qoi);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"8BPS" {
        return Some(Format::Psd);
    }
    if bytes.len() >= 12 && &bytes[0..12] == b"\x00\x00\x00\x0cJXL \r\n\x87\n"
        || (bytes.len() >= 2 && bytes[0] == 0xff && bytes[1] == 0x0a)
    {
        return Some(Format::Jxl);
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let brand = &bytes[8..12];
        if brand == b"avif" || brand == b"avis" {
            return Some(Format::Avif);
        }
        if matches!(brand, b"mif1" | b"msf1") {
            let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
            let compat_end = if box_size == 0 {
                bytes.len()
            } else {
                box_size.min(bytes.len())
            };
            if compat_end > 16
                && bytes[16..compat_end]
                    .chunks_exact(4)
                    .any(|b| b == b"avif" || b == b"avis")
            {
                return Some(Format::Avif);
            }
            return Some(Format::Heic);
        }
        if matches!(brand, b"heic" | b"heix" | b"hevc") {
            return Some(Format::Heic);
        }
        if brand == b"M4A " {
            return Some(Format::M4a);
        }
        if brand == b"qt  " {
            return Some(Format::Mov);
        }
        if matches!(
            brand,
            b"isom" | b"iso2" | b"mp41" | b"mp42" | b"M4V " | b"avc1" | b"dash" | b"mp71"
        ) {
            return Some(Format::Mp4);
        }
        if matches!(brand, b"3gp4" | b"3gp5" | b"3gp6" | b"3g2a") {
            return Some(Format::ThreeGp);
        }
    }
    if bytes.len() >= 6
        && &bytes[0..4] == b"\x00\x00\x01\x00"
        && u16::from_le_bytes([bytes[4], bytes[5]]) >= 1
    {
        return Some(Format::Ico);
    }
    if bytes.len() >= 5 && &bytes[0..5] == b"%PDF-" {
        return Some(Format::Pdf);
    }
    if bytes.len() >= 5 && &bytes[0..5] == b"{\\rtf" {
        return Some(Format::Rtf);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"fLaC" {
        return Some(Format::Flac);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"OggS" {
        if bytes.len() >= 36 && &bytes[28..36] == b"OpusHead" {
            return Some(Format::Opus);
        }
        if bytes.len() >= 27 {
            let payload_start = 27 + bytes[26] as usize;
            if bytes.get(payload_start..payload_start + 8) == Some(b"OpusHead".as_slice()) {
                return Some(Format::Opus);
            }
        }
        return Some(Format::Ogg);
    }
    if bytes.len() >= 4 && matches!(&bytes[0..4], b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08") {
        return Some(Format::Zip);
    }
    if bytes.len() >= 6 && &bytes[0..6] == b"7z\xbc\xaf\x27\x1c" {
        return Some(Format::SevenZ);
    }
    if bytes.len() >= 7 && &bytes[0..7] == b"Rar!\x1a\x07\x00"
        || (bytes.len() >= 8 && &bytes[0..8] == b"Rar!\x1a\x07\x01\x00")
    {
        return Some(Format::Rar);
    }
    if bytes.len() >= 3 && &bytes[0..3] == b"\x1f\x8b\x08" {
        return Some(Format::TarGz);
    }
    if bytes.len() >= 4
        && &bytes[0..3] == b"BZh"
        && matches!(bytes[3], b'1'..=b'9')
        && (bytes.len() < 10
            || &bytes[4..10] == b"1AY&SY"
            || &bytes[4..10] == b"\x17\x72\x45\x38\x50\x90")
    {
        return Some(Format::TarBz2);
    }
    if bytes.len() >= 4
        && &bytes[0..4] == b"\x28\xb5\x2f\xfd"
        && (bytes.len() < 5 || (bytes[4] & 0x08) == 0)
    {
        return Some(Format::TarZst);
    }
    if bytes.len() >= 6
        && &bytes[0..6] == b"\xfd7zXZ\x00"
        && (bytes.len() < 8 || (bytes[6] == 0 && (bytes[7] & 0xf0) == 0))
    {
        return Some(Format::TarXz);
    }
    if bytes.len() >= 512
        && (&bytes[257..263] == b"ustar\0" || &bytes[257..263] == b"ustar ")
        && tar_header_checksum_valid(&bytes[..512])
    {
        return Some(Format::Tar);
    }
    None
}

/// Validate the 512-byte POSIX/GNU TAR header octal checksum (offset 148..156).
pub(crate) fn tar_header_checksum_valid(block: &[u8]) -> bool {
    if block.len() < 512 {
        return false;
    }
    let field = &block[148..156];
    let nul_end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let Ok(s) = std::str::from_utf8(&field[..nul_end]) else {
        return false;
    };
    let s = s.trim();
    if s.is_empty() {
        return false;
    }
    let Ok(expected) = u32::from_str_radix(s, 8) else {
        return false;
    };
    let mut unsigned_sum: u32 = 0;
    let mut signed_sum: i32 = 0;
    for (idx, &b) in block[..512].iter().enumerate() {
        let v = if (148..156).contains(&idx) { b' ' } else { b };
        unsigned_sum += v as u32;
        signed_sum += (v as i8) as i32;
    }
    unsigned_sum == expected || (signed_sum >= 0 && signed_sum as u32 == expected)
}

/// Detect the file's real format using an already-read leading byte prefix
/// (magic bytes first for unambiguous binary formats), falling back to the
/// filename extension.
pub fn detect_format_from_prefix(path: &Path, prefix: &[u8]) -> Option<Format> {
    let ext_fmt = format_from_path(path);
    if !prefix.is_empty() {
        if let Some(sniffed) = sniff_magic(prefix) {
            // Keep ZIP-based document extensions (docx/odt/epub), container-specific
            // audio extensions (opus in Ogg, m4a in MP4), and specific archive extensions intact.
            if let Some(ext) = ext_fmt {
                if ext.family() == Family::Document && sniffed == Format::Zip {
                    return Some(ext);
                }
                if ext == Format::Opus && sniffed == Format::Ogg {
                    return Some(ext);
                }
                if ext == Format::M4a && sniffed == Format::Mp4 {
                    return Some(ext);
                }
                if ext.family() == Family::Archive && sniffed.family() == Family::Archive {
                    return Some(ext);
                }
            }
            return Some(sniffed);
        }
    }
    ext_fmt
}

/// Detect the file's real format using magic bytes first (for unambiguous binary formats),
/// falling back to the filename extension.
pub fn detect_format(path: &Path) -> Option<Format> {
    if let Ok(mut f) = File::open(path) {
        let mut buf = [0u8; 512];
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..]) {
                Ok(0) => break,
                Ok(k) => n += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        return detect_format_from_prefix(path, &buf[..n]);
    }
    format_from_path(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let pid = std::process::id();
            let path = std::env::temp_dir().join(format!("convto-format-test-{label}-{pid}-{seq}"));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp test dir");
            Self { path }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    const ALL_FORMATS: &[Format] = &[
        Format::Png,
        Format::Jpg,
        Format::Webp,
        Format::Avif,
        Format::Heic,
        Format::Jxl,
        Format::Gif,
        Format::Bmp,
        Format::Tiff,
        Format::Ico,
        Format::Svg,
        Format::Tga,
        Format::Psd,
        Format::Qoi,
        Format::Ppm,
        Format::Mp3,
        Format::Wav,
        Format::Flac,
        Format::Ogg,
        Format::Opus,
        Format::M4a,
        Format::Aac,
        Format::Wma,
        Format::Aiff,
        Format::Mka,
        Format::Mp4,
        Format::Mkv,
        Format::Webm,
        Format::Mov,
        Format::Avi,
        Format::Flv,
        Format::Wmv,
        Format::Mpg,
        Format::ThreeGp,
        Format::Pdf,
        Format::Txt,
        Format::Md,
        Format::Html,
        Format::Docx,
        Format::Odt,
        Format::Epub,
        Format::Rtf,
        Format::Json,
        Format::Jsonl,
        Format::Yaml,
        Format::Toml,
        Format::Ini,
        Format::Env,
        Format::Xml,
        Format::Csv,
        Format::Tsv,
        Format::Zip,
        Format::Tar,
        Format::TarGz,
        Format::TarZst,
        Format::TarXz,
        Format::TarBz2,
        Format::SevenZ,
        Format::Rar,
    ];

    fn make_bmp_header(dib_size: u32, reserved: [u8; 4]) -> Vec<u8> {
        let mut buf = vec![0u8; 26];
        buf[0..2].copy_from_slice(b"BM");
        buf[2..6].copy_from_slice(&54u32.to_le_bytes());
        buf[6..10].copy_from_slice(&reserved);
        buf[10..14].copy_from_slice(&54u32.to_le_bytes());
        buf[14..18].copy_from_slice(&dib_size.to_le_bytes());
        buf
    }

    fn make_ftyp(box_size: Option<u32>, major: &[u8; 4], compat: &[&[u8; 4]]) -> Vec<u8> {
        let size = box_size.unwrap_or((16 + compat.len() * 4) as u32);
        let mut buf = Vec::with_capacity(16 + compat.len() * 4);
        buf.extend_from_slice(&size.to_be_bytes());
        buf.extend_from_slice(b"ftyp");
        buf.extend_from_slice(major);
        buf.extend_from_slice(&0u32.to_be_bytes());
        for brand in compat {
            buf.extend_from_slice(*brand);
        }
        buf
    }

    fn make_ogg_header(page_segments: u8, payload: &[u8]) -> Vec<u8> {
        let mut buf = vec![0u8; 27 + page_segments as usize + payload.len()];
        buf[0..4].copy_from_slice(b"OggS");
        buf[5] = 0x02;
        buf[26] = page_segments;
        if page_segments >= 1 {
            buf[27] = payload.len() as u8;
        }
        let start = 27 + page_segments as usize;
        buf[start..start + payload.len()].copy_from_slice(payload);
        buf
    }

    #[test]
    fn parses_compound_and_alias_extensions() {
        assert_eq!(Format::parse("JPEG"), Some(Format::Jpg));
        assert_eq!(Format::parse("jpe"), Some(Format::Jpg));
        assert_eq!(Format::parse("heif"), Some(Format::Heic));
        assert_eq!(Format::parse("tif"), Some(Format::Tiff));
        assert_eq!(Format::parse("pgm"), Some(Format::Ppm));
        assert_eq!(Format::parse("pbm"), Some(Format::Ppm));
        assert_eq!(Format::parse("wave"), Some(Format::Wav));
        assert_eq!(Format::parse("oga"), Some(Format::Ogg));
        assert_eq!(Format::parse("aif"), Some(Format::Aiff));
        assert_eq!(Format::parse("m4v"), Some(Format::Mp4));
        assert_eq!(Format::parse("mpeg"), Some(Format::Mpg));
        assert_eq!(Format::parse("markdown"), Some(Format::Md));
        assert_eq!(Format::parse("htm"), Some(Format::Html));
        assert_eq!(Format::parse("yml"), Some(Format::Yaml));
        assert_eq!(Format::parse("ini"), Some(Format::Ini));
        assert_eq!(Format::parse(".INI"), Some(Format::Ini));
        assert_eq!(
            format_from_path(Path::new("/tmp/settings.ini")),
            Some(Format::Ini)
        );
        assert_eq!(Format::parse("env"), Some(Format::Env));
        assert_eq!(Format::parse("dotenv"), Some(Format::Env));
        assert_eq!(Format::parse(".ENV"), Some(Format::Env));
        assert_eq!(format_from_path(Path::new("/tmp/.env")), Some(Format::Env));
        assert_eq!(
            format_from_path(Path::new("/tmp/.env.local")),
            Some(Format::Env)
        );
        assert_eq!(
            format_from_path(Path::new("/tmp/.env.production")),
            Some(Format::Env)
        );
        assert_eq!(
            format_from_path(Path::new("/tmp/app.env")),
            Some(Format::Env)
        );
        assert_eq!(
            format_from_path(Path::new("/tmp/app.dotenv")),
            Some(Format::Env)
        );
        assert_eq!(
            format_from_path(Path::new("/tmp/.env.json")),
            Some(Format::Json)
        );
        assert_eq!(Format::parse("xml"), Some(Format::Xml));
        assert_eq!(Format::parse(".XML"), Some(Format::Xml));
        assert_eq!(
            format_from_path(Path::new("/tmp/catalog.xml")),
            Some(Format::Xml)
        );
        assert_eq!(stem_without_format(Path::new("/tmp/.env")), ".env");
        assert_eq!(
            stem_without_format(Path::new("/tmp/.env.local")),
            ".env.local"
        );
        assert_eq!(stem_without_format(Path::new("/tmp/.env.json")), ".env");
        assert_eq!(stem_without_format(Path::new("/tmp/app.env")), "app");
        assert_eq!(Format::parse("jsonl"), Some(Format::Jsonl));
        assert_eq!(Format::parse("ndjson"), Some(Format::Jsonl));
        assert_eq!(Format::parse(".NDJSON"), Some(Format::Jsonl));
        assert_eq!(
            format_from_path(Path::new("/tmp/events.ndjson")),
            Some(Format::Jsonl)
        );
        assert_eq!(
            format_from_path(Path::new("/tmp/events.jsonl")),
            Some(Format::Jsonl)
        );
        assert_eq!(Format::parse("  .webp  "), Some(Format::Webp));
        assert_eq!(Format::parse("tar.zst"), Some(Format::TarZst));
        assert_eq!(Format::parse("tzst"), Some(Format::TarZst));
        assert_eq!(Format::parse("tgz"), Some(Format::TarGz));
        assert_eq!(Format::parse("txz"), Some(Format::TarXz));
        assert_eq!(Format::parse("tbz2"), Some(Format::TarBz2));
        assert_eq!(Format::parse("tbz"), Some(Format::TarBz2));
        assert_eq!(Format::parse("unknown"), None);
        assert_eq!(Format::parse(""), None);
        assert_eq!(
            format_from_path(Path::new("/tmp/a.tar.gz")),
            Some(Format::TarGz)
        );
        assert_eq!(
            format_from_path(Path::new("/tmp/A.TAR.BZ2")),
            Some(Format::TarBz2)
        );
        assert_eq!(format_from_path(Path::new("/tmp/.hidden")), None);
        assert_eq!(
            stem_without_format(Path::new("/tmp/backup.tar.zst")),
            "backup"
        );
        assert_eq!(stem_without_format(Path::new("/tmp/photo.webp")), "photo");
    }

    #[test]
    fn roundtrips_parse_ext_display_and_path_for_all_formats() {
        let mut seen = HashSet::new();
        for &fmt in ALL_FORMATS {
            assert!(seen.insert(fmt), "duplicate format in ALL_FORMATS: {fmt:?}");
            // Compile-time exhaustiveness check: adding a Format variant forces updating ALL_FORMATS.
            let _exhaustive = match fmt {
                Format::Png
                | Format::Jpg
                | Format::Webp
                | Format::Avif
                | Format::Heic
                | Format::Jxl
                | Format::Gif
                | Format::Bmp
                | Format::Tiff
                | Format::Ico
                | Format::Svg
                | Format::Tga
                | Format::Psd
                | Format::Qoi
                | Format::Ppm
                | Format::Mp3
                | Format::Wav
                | Format::Flac
                | Format::Ogg
                | Format::Opus
                | Format::M4a
                | Format::Aac
                | Format::Wma
                | Format::Aiff
                | Format::Mka
                | Format::Mp4
                | Format::Mkv
                | Format::Webm
                | Format::Mov
                | Format::Avi
                | Format::Flv
                | Format::Wmv
                | Format::Mpg
                | Format::ThreeGp
                | Format::Pdf
                | Format::Txt
                | Format::Md
                | Format::Html
                | Format::Docx
                | Format::Odt
                | Format::Epub
                | Format::Rtf
                | Format::Json
                | Format::Jsonl
                | Format::Yaml
                | Format::Toml
                | Format::Ini
                | Format::Env
                | Format::Xml
                | Format::Csv
                | Format::Tsv
                | Format::Zip
                | Format::Tar
                | Format::TarGz
                | Format::TarZst
                | Format::TarXz
                | Format::TarBz2
                | Format::SevenZ
                | Format::Rar => true,
            };
            assert!(_exhaustive);

            let ext = fmt.ext();
            assert!(!ext.is_empty());
            assert_eq!(Format::parse(ext), Some(fmt));
            assert_eq!(
                Format::parse(&format!(".{}", ext.to_ascii_uppercase())),
                Some(fmt)
            );
            assert_eq!(fmt.to_string(), ext);

            let path = PathBuf::from(format!("/tmp/sample.{ext}"));
            assert_eq!(format_from_path(&path), Some(fmt));
            assert_eq!(
                fmt.is_raster_or_vector_image(),
                matches!(fmt.family(), Family::Image | Family::Gif)
            );
        }
        assert_eq!(seen.len(), ALL_FORMATS.len());
    }

    #[test]
    fn valid_targets_cover_every_family() {
        let mut families_seen = HashSet::new();
        for &fmt in ALL_FORMATS {
            let family = fmt.family();
            families_seen.insert(family);
            let targets = fmt.valid_targets();
            assert!(!targets.is_empty(), "{fmt} should have valid targets");
            assert!(!family.to_string().is_empty());
        }
        assert_eq!(families_seen.len(), 8);

        assert!(Format::Png.valid_targets().contains(&Format::Pdf));
        assert!(Format::Png.valid_targets().contains(&Format::Ico));
        assert!(Format::Gif.valid_targets().contains(&Format::Mp4));
        assert!(Format::Gif.valid_targets().contains(&Format::Avif));
        assert!(Format::Wav.valid_targets().contains(&Format::Opus));
        assert!(Format::Mp4.valid_targets().contains(&Format::Gif));
        assert!(Format::ThreeGp.valid_targets().contains(&Format::Mp4));
        assert!(Format::Pdf.valid_targets().contains(&Format::Txt));
        assert!(Format::Json.valid_targets().contains(&Format::Ini));
        assert!(Format::Ini.valid_targets().contains(&Format::Json));
        assert!(Format::Ini.valid_targets().contains(&Format::Toml));
        assert!(Format::Json.valid_targets().contains(&Format::Env));
        assert!(Format::Json.valid_targets().contains(&Format::Xml));
        assert!(Format::Env.valid_targets().contains(&Format::Json));
        assert!(Format::Xml.valid_targets().contains(&Format::Yaml));
        assert!(Format::Json.valid_targets().contains(&Format::Jsonl));
        assert!(Format::Json.valid_targets().contains(&Format::Toml));
        assert!(Format::Jsonl.valid_targets().contains(&Format::Json));
        assert!(Format::Jsonl.valid_targets().contains(&Format::Csv));
        assert!(Format::TarGz.valid_targets().contains(&Format::SevenZ));
        assert!(Format::Docx.valid_targets().contains(&Format::Pdf));
        assert!(Format::Rtf.valid_targets().contains(&Format::Html));
    }

    #[test]
    fn stem_without_format_handles_compound_multi_dot_and_dotfiles() {
        assert_eq!(stem_without_format(Path::new("/tmp/a.tar.gz")), "a");
        assert_eq!(stem_without_format(Path::new("/tmp/a.tar.zst")), "a");
        assert_eq!(stem_without_format(Path::new("/tmp/a.tar.xz")), "a");
        assert_eq!(stem_without_format(Path::new("/tmp/a.tar.bz2")), "a");
        assert_eq!(
            stem_without_format(Path::new("/tmp/ARCHIVE.TAR.GZ")),
            "ARCHIVE"
        );
        assert_eq!(stem_without_format(Path::new("/tmp/café.tar.xz")), "café");
        assert_eq!(
            stem_without_format(Path::new("/tmp/release.v1.2.3.tar.bz2")),
            "release.v1.2.3"
        );
        assert_eq!(
            stem_without_format(Path::new("/tmp/my.photo.final.png")),
            "my.photo.final"
        );
        assert_eq!(stem_without_format(Path::new("/tmp/.hidden")), ".hidden");
        assert_eq!(
            stem_without_format(Path::new("/tmp/.hidden.json")),
            ".hidden"
        );
        assert_eq!(stem_without_format(Path::new("/tmp/.tar.gz")), ".tar");
        assert_eq!(stem_without_format(Path::new("/tmp/README")), "README");
        assert_eq!(stem_without_format(Path::new("/")), "output");
    }

    #[test]
    fn sniffs_misnamed_webp_and_png() {
        let mut webp = [0u8; 16];
        webp[0..4].copy_from_slice(b"RIFF");
        webp[8..12].copy_from_slice(b"WEBP");
        assert_eq!(sniff_magic(&webp), Some(Format::Webp));
        assert_eq!(sniff_magic(b"\x89PNG\r\n\x1a\nxxxx"), Some(Format::Png));
        assert_eq!(sniff_magic(b"\x00\x00\x00\x1cftypavif"), Some(Format::Avif));
        assert_eq!(sniff_magic(b"%PDF-1.7\n"), Some(Format::Pdf));
    }

    #[test]
    fn bmp_magic_rejects_text_and_accepts_valid_headers() {
        assert_eq!(sniff_magic(b"BM"), None);
        assert_eq!(sniff_magic(b"BM,123\n"), None);
        assert_eq!(sniff_magic(b"BM: true\n"), None);
        assert_eq!(sniff_magic(b"BM = \"benchmark\"\n"), None);
        assert_eq!(
            sniff_magic(b"BM markdown heading longer than eighteen bytes\n"),
            None
        );

        // Short header (< 18 bytes) with zero reserved bytes must not match.
        let short_bmp = make_bmp_header(40, [0, 0, 0, 0]);
        assert_eq!(sniff_magic(&short_bmp[..17]), None);

        // Non-zero reserved bytes or invalid DIB header size must not match.
        assert_eq!(sniff_magic(&make_bmp_header(40, [0, 1, 0, 0])), None);
        assert_eq!(sniff_magic(&make_bmp_header(0, [0, 0, 0, 0])), None);
        assert_eq!(sniff_magic(&make_bmp_header(16, [0, 0, 0, 0])), None);
        assert_eq!(sniff_magic(&make_bmp_header(256, [0, 0, 0, 0])), None);

        // All valid DIB header sizes should detect as BMP.
        for dib_size in [12u32, 40, 52, 56, 64, 108, 124] {
            let bmp = make_bmp_header(dib_size, [0, 0, 0, 0]);
            assert_eq!(
                sniff_magic(&bmp),
                Some(Format::Bmp),
                "expected BMP for DIB header size {dib_size}"
            );
        }
    }

    #[test]
    fn sniffs_iso_bmff_brands_and_mif1_avif_compat() {
        assert_eq!(
            sniff_magic(&make_ftyp(None, b"avif", &[])),
            Some(Format::Avif)
        );
        assert_eq!(
            sniff_magic(&make_ftyp(None, b"avis", &[])),
            Some(Format::Avif)
        );

        // mif1/msf1 with avif or avis compatible brand must resolve to Avif, not Heic.
        assert_eq!(
            sniff_magic(&make_ftyp(None, b"mif1", &[b"miaf", b"avif", b"MA1B"])),
            Some(Format::Avif)
        );
        assert_eq!(
            sniff_magic(&make_ftyp(None, b"mif1", &[b"miaf", b"avis"])),
            Some(Format::Avif)
        );
        assert_eq!(
            sniff_magic(&make_ftyp(None, b"msf1", &[b"miaf", b"avis"])),
            Some(Format::Avif)
        );
        // Zero box_size (extends to EOF) and avif located past byte 32.
        assert_eq!(
            sniff_magic(&make_ftyp(
                Some(0),
                b"mif1",
                &[b"miaf", b"MA1B", b"iso8", b"mp41", b"avif"]
            )),
            Some(Format::Avif)
        );

        // mif1 without avif/avis stays Heic, even if "avif" appears after the ftyp box ends.
        let mut heic_with_trailing = make_ftyp(Some(24), b"mif1", &[b"miaf", b"heic"]);
        heic_with_trailing.extend_from_slice(b"metaavif");
        assert_eq!(sniff_magic(&heic_with_trailing), Some(Format::Heic));
        assert_eq!(sniff_magic(b"\x00\x00\x00\x1cftypmif1"), Some(Format::Heic));
        for brand in [b"heic", b"heix", b"hevc"] {
            assert_eq!(
                sniff_magic(&make_ftyp(None, brand, &[])),
                Some(Format::Heic)
            );
        }

        assert_eq!(
            sniff_magic(&make_ftyp(None, b"M4A ", &[])),
            Some(Format::M4a)
        );
        assert_eq!(
            sniff_magic(&make_ftyp(None, b"qt  ", &[])),
            Some(Format::Mov)
        );

        for brand in [
            b"isom", b"iso2", b"mp41", b"mp42", b"M4V ", b"avc1", b"dash", b"mp71",
        ] {
            assert_eq!(
                sniff_magic(&make_ftyp(None, brand, &[])),
                Some(Format::Mp4),
                "expected Mp4 for brand {:?}",
                std::str::from_utf8(brand)
            );
        }

        for brand in [b"3gp4", b"3gp5", b"3gp6", b"3g2a"] {
            assert_eq!(
                sniff_magic(&make_ftyp(None, brand, &[])),
                Some(Format::ThreeGp),
                "expected ThreeGp for brand {:?}",
                std::str::from_utf8(brand)
            );
        }
    }

    #[test]
    fn sniffs_ogg_and_opus_headers() {
        let opus = make_ogg_header(1, b"OpusHead\x01\x02");
        assert_eq!(sniff_magic(&opus), Some(Format::Opus));

        // Multi-segment first page where OpusHead starts at 27 + page_segments.
        let opus_two_seg = make_ogg_header(2, b"OpusHead\x01\x06");
        assert_eq!(sniff_magic(&opus_two_seg), Some(Format::Opus));

        // Synthetic buffer with OpusHead directly at offset 28.
        let mut opus_offset28 = [0u8; 40];
        opus_offset28[0..4].copy_from_slice(b"OggS");
        opus_offset28[28..36].copy_from_slice(b"OpusHead");
        assert_eq!(sniff_magic(&opus_offset28), Some(Format::Opus));

        let vorbis = make_ogg_header(1, b"\x01vorbis\x00\x00");
        assert_eq!(sniff_magic(&vorbis), Some(Format::Ogg));
        assert_eq!(sniff_magic(b"OggS\x00\x02"), Some(Format::Ogg));
    }

    #[test]
    fn sniffs_archives_ico_rtf_and_other_binary_headers() {
        assert_eq!(sniff_magic(b"PK\x03\x04rest"), Some(Format::Zip));
        assert_eq!(sniff_magic(b"PK\x05\x06rest"), Some(Format::Zip));
        assert_eq!(sniff_magic(b"PK\x07\x08rest"), Some(Format::Zip));

        assert_eq!(
            sniff_magic(b"\x1f\x8b\x08\x00\x00\x00"),
            Some(Format::TarGz)
        );
        assert_eq!(sniff_magic(b"BZh91AY&SY"), Some(Format::TarBz2));
        assert_eq!(
            sniff_magic(b"BZh9\x17\x72\x45\x38\x50\x90\x00\x00\x00\x00"),
            Some(Format::TarBz2)
        );
        assert_eq!(sniff_magic(b"BZh1"), Some(Format::TarBz2));
        assert_eq!(sniff_magic(b"BZh0"), None);
        assert_eq!(sniff_magic(b"BZhello"), None);
        assert_eq!(sniff_magic(b"BZh9notabzip2stream"), None);
        assert_eq!(sniff_magic(b"\x28\xb5\x2f\xfd\x08"), None);
        assert_eq!(sniff_magic(b"\xfd7zXZ\x00\x01\x04"), None);
        assert_eq!(sniff_magic(b"\x00asm\x01\x00\x00\x00"), None);
        assert_eq!(sniff_magic(b"PAR1xxxx\x04\x00\x00\x00PAR1"), None);

        assert_eq!(
            sniff_magic(b"\x00\x00\x01\x00\x01\x00\x10\x10"),
            Some(Format::Ico)
        );
        assert_eq!(sniff_magic(b"\x00\x00\x01\x00\x00\x00"), None);
        assert_eq!(sniff_magic(b"{\\rtf1\\ansi\\deff0}"), Some(Format::Rtf));

        assert_eq!(sniff_magic(b"\xff\xd8\xff\xe0"), Some(Format::Jpg));
        assert_eq!(sniff_magic(b"RIFF\x24\x00\x00\x00WAVE"), Some(Format::Wav));
        assert_eq!(sniff_magic(b"RIFF\x24\x00\x00\x00AVI "), Some(Format::Avi));
        assert_eq!(sniff_magic(b"GIF87a"), Some(Format::Gif));
        assert_eq!(sniff_magic(b"GIF89a"), Some(Format::Gif));
        assert_eq!(sniff_magic(b"II*\0"), Some(Format::Tiff));
        assert_eq!(sniff_magic(b"MM\0*"), Some(Format::Tiff));
        assert_eq!(sniff_magic(b"qoif"), Some(Format::Qoi));
        assert_eq!(sniff_magic(b"8BPS"), Some(Format::Psd));
        assert_eq!(sniff_magic(b"\xff\x0a"), Some(Format::Jxl));
        assert_eq!(
            sniff_magic(b"\x00\x00\x00\x0cJXL \r\n\x87\n"),
            Some(Format::Jxl)
        );
        assert_eq!(sniff_magic(b"fLaC\x00"), Some(Format::Flac));
        assert_eq!(sniff_magic(b"7z\xbc\xaf\x27\x1c"), Some(Format::SevenZ));
        assert_eq!(sniff_magic(b"Rar!\x1a\x07\x00"), Some(Format::Rar));
        assert_eq!(sniff_magic(b"Rar!\x1a\x07\x01\x00"), Some(Format::Rar));
        assert_eq!(sniff_magic(b"\x28\xb5\x2f\xfd"), Some(Format::TarZst));
        assert_eq!(sniff_magic(b"\xfd7zXZ\x00"), Some(Format::TarXz));
    }

    #[test]
    fn detect_format_handles_zip_docs_misnamed_files_and_fallbacks() {
        let dir = TempDirGuard::new("detect");

        // ZIP-based documents must keep their Document format despite ZIP magic.
        for (name, expected) in [
            ("report.docx", Format::Docx),
            ("notes.odt", Format::Odt),
            ("book.epub", Format::Epub),
        ] {
            let path = dir.join(name);
            fs::write(&path, b"PK\x03\x04\x14\x00\x00\x00").unwrap();
            assert_eq!(detect_format(&path), Some(expected));
        }

        // Misnamed ZIP, MP4, and WebP files must sniff to their real binary format.
        let misnamed_zip = dir.join("disguised.jpg");
        fs::write(&misnamed_zip, b"PK\x03\x04\x14\x00\x00\x00").unwrap();
        assert_eq!(detect_format(&misnamed_zip), Some(Format::Zip));

        let noext_zip = dir.join("archive_no_ext");
        fs::write(&noext_zip, b"PK\x05\x06\x00\x00").unwrap();
        assert_eq!(detect_format(&noext_zip), Some(Format::Zip));

        let misnamed_mp4 = dir.join("clip.png");
        fs::write(&misnamed_mp4, make_ftyp(None, b"isom", &[b"iso2", b"mp41"])).unwrap();
        assert_eq!(detect_format(&misnamed_mp4), Some(Format::Mp4));

        // Audio-only M4A files with an ISO MP4 major brand keep Format::M4a.
        let m4a_isom = dir.join("podcast.m4a");
        fs::write(&m4a_isom, make_ftyp(None, b"isom", &[b"iso2"])).unwrap();
        assert_eq!(detect_format(&m4a_isom), Some(Format::M4a));

        let misnamed_webp = dir.join("photo.jpg");
        fs::write(&misnamed_webp, b"RIFF\x20\x00\x00\x00WEBPVP8 ").unwrap();
        assert_eq!(detect_format(&misnamed_webp), Some(Format::Webp));

        // Compatible brand past byte 32 exercises the 64-byte header read.
        let misnamed_avif = dir.join("image.heic");
        fs::write(
            &misnamed_avif,
            make_ftyp(
                None,
                b"mif1",
                &[b"miaf", b"MA1B", b"iso8", b"mp41", b"avif"],
            ),
        )
        .unwrap();
        assert_eq!(detect_format(&misnamed_avif), Some(Format::Avif));

        // Plain text starting with "BM" must not be misdetected as BMP.
        let bm_csv = dir.join("metrics.csv");
        fs::write(&bm_csv, b"BM,123\nfoo,456\n").unwrap();
        assert_eq!(detect_format(&bm_csv), Some(Format::Csv));

        let bm_yaml = dir.join("config.yaml");
        fs::write(&bm_yaml, b"BM: true\n").unwrap();
        assert_eq!(detect_format(&bm_yaml), Some(Format::Yaml));

        let real_bmp = dir.join("sprite.png");
        fs::write(&real_bmp, make_bmp_header(40, [0, 0, 0, 0])).unwrap();
        assert_eq!(detect_format(&real_bmp), Some(Format::Bmp));

        // Opus vs Ogg detection, plus preserving .opus when only OggS is sniffed.
        let real_opus = dir.join("voice.ogg");
        fs::write(&real_opus, make_ogg_header(1, b"OpusHead\x01\x01")).unwrap();
        assert_eq!(detect_format(&real_opus), Some(Format::Opus));

        let short_opus = dir.join("truncated.opus");
        fs::write(&short_opus, b"OggS\x00\x02").unwrap();
        assert_eq!(detect_format(&short_opus), Some(Format::Opus));

        let real_ogg = dir.join("music.ogg");
        fs::write(&real_ogg, make_ogg_header(1, b"\x01vorbis\x00")).unwrap();
        assert_eq!(detect_format(&real_ogg), Some(Format::Ogg));

        // Missing files fall back to the filename extension.
        assert_eq!(
            detect_format(&dir.join("missing.tar.gz")),
            Some(Format::TarGz)
        );
        assert_eq!(detect_format(&dir.join("missing.webp")), Some(Format::Webp));
        assert_eq!(detect_format(&dir.join("missing.unknown")), None);

        // detect_format_from_prefix works purely in memory without opening the file.
        assert_eq!(
            detect_format_from_prefix(Path::new("virtual.jpg"), b"RIFF\x20\x00\x00\x00WEBPVP8 "),
            Some(Format::Webp)
        );
        assert_eq!(
            detect_format_from_prefix(Path::new("virtual.docx"), b"PK\x03\x04\x14\x00\x00\x00"),
            Some(Format::Docx)
        );
        assert_eq!(
            detect_format_from_prefix(Path::new("virtual.yaml"), b""),
            Some(Format::Yaml)
        );
    }
}
