use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::detect::Backends;
use crate::format::{detect_format, format_from_path, sniff_magic, Family, Format};
use crate::shrink::{probe_media, validate_shrink_pair};

const MAX_HEADER_PROBE_BYTES: usize = 256 * 1024;

/// Structured metadata returned by `inspect_file` (`convto info` / `convto probe`).
#[derive(Debug, Clone, PartialEq)]
pub struct FileInfo {
    pub path: PathBuf,
    pub size_bytes: u64,
    pub extension_format: Option<Format>,
    pub sniffed_format: Option<Format>,
    pub detected_format: Option<Format>,
    pub family: Option<Family>,
    pub misnamed: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    pub bit_rate: Option<u64>,
    pub has_audio: Option<bool>,
    pub valid_targets: Vec<Format>,
    pub shrinkable: bool,
}

/// Pure-Rust binary header dimension parser for PNG, JPEG (SOF0/SOF1/SOF2+),
/// GIF, WebP (VP8, VP8L, VP8X), and BMP (12-byte core and >=40-byte DIB headers).
///
/// Returns `None` cleanly on unsupported, invalid, or truncated inputs without panicking.
pub fn probe_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if let Some(dim) = probe_png_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_jpeg_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_gif_dimensions(bytes) {
        return Some(dim);
    }
    if let Some(dim) = probe_webp_dimensions(bytes) {
        return Some(dim);
    }
    probe_bmp_dimensions(bytes)
}

fn probe_png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let ihdr_len = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if ihdr_len < 13 || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn probe_gif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 {
        return None;
    }
    if &bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a" {
        return None;
    }
    let width = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let height = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

fn probe_bmp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 22 || &bytes[0..2] != b"BM" || bytes[6..10] != [0, 0, 0, 0] {
        return None;
    }
    let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    if dib_size == 12 {
        let width = u16::from_le_bytes([bytes[18], bytes[19]]) as u32;
        let height = u16::from_le_bytes([bytes[20], bytes[21]]) as u32;
        if width == 0 || height == 0 {
            return None;
        }
        return Some((width, height));
    }
    if !matches!(dib_size, 40 | 52 | 56 | 64 | 108 | 124) || bytes.len() < 26 {
        return None;
    }
    let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    if raw_w <= 0 {
        return None;
    }
    let width = raw_w as u32;
    let height = raw_h.unsigned_abs();
    if height == 0 {
        return None;
    }
    Some((width, height))
}

fn probe_webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" => {
            if bytes.len() < 30 {
                return None;
            }
            let w_minus_1 =
                (bytes[24] as u32) | ((bytes[25] as u32) << 8) | ((bytes[26] as u32) << 16);
            let h_minus_1 =
                (bytes[27] as u32) | ((bytes[28] as u32) << 8) | ((bytes[29] as u32) << 16);
            Some((w_minus_1 + 1, h_minus_1 + 1))
        }
        b"VP8 " => {
            if bytes.len() < 30 {
                return None;
            }
            // Keyframe bit (bit 0 of 3-byte frame tag) must be 0, followed by VP8 start code.
            if (bytes[20] & 0x01) != 0 || bytes[23..26] != [0x9d, 0x01, 0x2a] {
                return None;
            }
            let width = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
            let height = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
            if width == 0 || height == 0 {
                return None;
            }
            Some((width, height))
        }
        b"VP8L" => {
            if bytes.len() < 25 || bytes[20] != 0x2f {
                return None;
            }
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let width = (bits & 0x3fff) + 1;
            let height = ((bits >> 14) & 0x3fff) + 1;
            Some((width, height))
        }
        _ => None,
    }
}

fn probe_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut pos = 2usize;
    while pos < bytes.len() {
        if bytes[pos] != 0xff {
            return None;
        }
        // Skip one or more 0xFF fill bytes before the marker code.
        while pos < bytes.len() && bytes[pos] == 0xff {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;

        match marker {
            // Stuffed zero, SOI, TEM, and RST0..RST7 carry no length field.
            0x00 | 0x01 | 0xd0..=0xd8 => continue,
            // EOI or Start of Scan reached before any SOF marker.
            0xd9 | 0xda => return None,
            _ => {}
        }

        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 {
            return None;
        }

        // SOF markers (SOF0 baseline, SOF1 extended, SOF2 progressive, and other frame headers).
        if matches!(
            marker,
            0xc0 | 0xc1
                | 0xc2
                | 0xc3
                | 0xc5
                | 0xc6
                | 0xc7
                | 0xc9
                | 0xca
                | 0xcb
                | 0xcd
                | 0xce
                | 0xcf
        ) {
            if seg_len < 7 || pos + 7 > bytes.len() {
                return None;
            }
            let height = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let width = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            if width == 0 || height == 0 {
                return None;
            }
            return Some((width, height));
        }

        pos = pos.checked_add(seg_len)?;
    }
    None
}

/// Return true when a file's extension format disagrees with its binary magic bytes,
/// while treating legitimate container overlaps (ZIP-based Office/EPUB documents,
/// Ogg/Opus, MP4/M4A/MOV/3GP, and MKV/WebM/MKA) as matching.
pub fn is_misnamed_pair(ext_fmt: Option<Format>, sniffed_fmt: Option<Format>) -> bool {
    let (Some(ext), Some(sniffed)) = (ext_fmt, sniffed_fmt) else {
        return false;
    };
    if ext == sniffed {
        return false;
    }
    if ext.family() == Family::Document && sniffed == Format::Zip {
        return false;
    }
    if matches!(ext, Format::Opus | Format::Ogg) && matches!(sniffed, Format::Opus | Format::Ogg) {
        return false;
    }
    if matches!(
        ext,
        Format::M4a | Format::Mp4 | Format::Mov | Format::ThreeGp
    ) && matches!(
        sniffed,
        Format::M4a | Format::Mp4 | Format::Mov | Format::ThreeGp
    ) {
        return false;
    }
    if matches!(ext, Format::Mkv | Format::Webm | Format::Mka)
        && matches!(sniffed, Format::Mkv | Format::Webm | Format::Mka)
    {
        return false;
    }
    true
}

fn read_prefix(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut f = File::open(path).map_err(|e| format!("Failed to open {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    while buf.len() < max_bytes {
        let remaining = max_bytes - buf.len();
        let to_read = remaining.min(chunk.len());
        match f.read(&mut chunk[..to_read]) {
            Ok(0) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Failed to read {}: {e}", path.display())),
        }
    }
    Ok(buf)
}

/// Inspect a file's size, extension vs magic-byte format, dimensions, media metadata,
/// valid conversion targets, and shrinkability.
pub fn inspect_file(path: &Path, backends: &Backends) -> Result<FileInfo, String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }
    if path.is_dir() {
        return Err(format!("Cannot inspect directory: {}", path.display()));
    }

    let size_bytes = fs::metadata(path)
        .map_err(|e| format!("Failed to stat {}: {e}", path.display()))?
        .len();
    let extension_format = format_from_path(path);
    let probe_limit = (size_bytes as usize).min(MAX_HEADER_PROBE_BYTES);
    let prefix = if probe_limit > 0 {
        read_prefix(path, probe_limit)?
    } else {
        Vec::new()
    };

    let sniffed_format = if prefix.is_empty() {
        None
    } else {
        sniff_magic(&prefix)
    };
    let detected_format = detect_format(path);
    let family = detected_format.map(Format::family);
    let misnamed = is_misnamed_pair(extension_format, sniffed_format);

    let (mut width, mut height) = match probe_image_dimensions(&prefix) {
        Some((w, h)) => (Some(w), Some(h)),
        None => (None, None),
    };
    let mut duration_secs = None;
    let mut bit_rate = None;
    let mut has_audio = None;

    if matches!(family, Some(Family::Video | Family::Audio | Family::Gif))
        && backends.ffprobe.is_some()
    {
        if let Ok(media) = probe_media(path, backends) {
            duration_secs = Some(media.duration_secs);
            bit_rate = media.bit_rate;
            has_audio = Some(media.has_audio);
            if width.is_none() {
                width = media.width;
            }
            if height.is_none() {
                height = media.height;
            }
        }
    }

    let valid_targets = match detected_format {
        Some(fmt) => fmt
            .valid_targets()
            .iter()
            .copied()
            .filter(|&t| t != fmt)
            .collect(),
        None => Vec::new(),
    };

    let shrinkable = match detected_format {
        Some(fmt) => {
            validate_shrink_pair(fmt, fmt).is_ok()
                || matches!(
                    fmt.family(),
                    Family::Image | Family::Gif | Family::Audio | Family::Video | Family::Pdf
                )
        }
        None => false,
    };

    Ok(FileInfo {
        path: path.to_path_buf(),
        size_bytes,
        extension_format,
        sniffed_format,
        detected_format,
        family,
        misnamed,
        width,
        height,
        duration_secs,
        bit_rate,
        has_audio,
        valid_targets,
        shrinkable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static INFO_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = INFO_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("convto-info-{label}-{}-{id}", std::process::id()));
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

    fn make_png_header(w: u32, h: u32) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        buf.extend_from_slice(&13u32.to_be_bytes());
        buf.extend_from_slice(b"IHDR");
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&h.to_be_bytes());
        buf.extend_from_slice(&[8, 6, 0, 0, 0]);
        buf
    }

    fn make_jpeg_header(sof_marker: u8, w: u16, h: u16) -> Vec<u8> {
        let mut buf = vec![0xff, 0xd8];
        // APP0 segment with payload (length = 6, includes 2-byte length + 4 bytes).
        buf.extend_from_slice(&[0xff, 0xe0, 0x00, 0x06, b'J', b'F', b'I', b'F']);
        // Extra 0xFF fill padding and a standalone RST0 marker before SOF.
        buf.extend_from_slice(&[0xff, 0xff, 0xd0]);
        // SOF segment: len=11, precision=8, height, width, 1 component.
        buf.extend_from_slice(&[0xff, 0xff, sof_marker, 0x00, 0x0b, 0x08]);
        buf.extend_from_slice(&h.to_be_bytes());
        buf.extend_from_slice(&w.to_be_bytes());
        buf.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
        // SOS + EOI.
        buf.extend_from_slice(&[0xff, 0xda, 0x00, 0x02, 0xff, 0xd9]);
        buf
    }

    fn make_gif_header(sig: &[u8; 6], w: u16, h: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(sig);
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&[0x80, 0x00, 0x00]);
        buf
    }

    fn make_bmp_v3_header(w: i32, h: i32) -> Vec<u8> {
        let mut buf = vec![0u8; 54];
        buf[0..2].copy_from_slice(b"BM");
        buf[2..6].copy_from_slice(&54u32.to_le_bytes());
        buf[10..14].copy_from_slice(&54u32.to_le_bytes());
        buf[14..18].copy_from_slice(&40u32.to_le_bytes());
        buf[18..22].copy_from_slice(&w.to_le_bytes());
        buf[22..26].copy_from_slice(&h.to_le_bytes());
        buf
    }

    fn make_bmp_core_header(w: u16, h: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 26];
        buf[0..2].copy_from_slice(b"BM");
        buf[2..6].copy_from_slice(&26u32.to_le_bytes());
        buf[10..14].copy_from_slice(&26u32.to_le_bytes());
        buf[14..18].copy_from_slice(&12u32.to_le_bytes());
        buf[18..20].copy_from_slice(&w.to_le_bytes());
        buf[20..22].copy_from_slice(&h.to_le_bytes());
        buf
    }

    fn make_webp_vp8(w: u16, h: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 30];
        buf[0..4].copy_from_slice(b"RIFF");
        buf[4..8].copy_from_slice(&22u32.to_le_bytes());
        buf[8..12].copy_from_slice(b"WEBP");
        buf[12..16].copy_from_slice(b"VP8 ");
        buf[16..20].copy_from_slice(&10u32.to_le_bytes());
        buf[20..23].copy_from_slice(&[0x10, 0x00, 0x00]); // keyframe bit 0 == 0
        buf[23..26].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        buf[26..28].copy_from_slice(&(w | 0x4000).to_le_bytes());
        buf[28..30].copy_from_slice(&(h | 0x8000).to_le_bytes());
        buf
    }

    fn make_webp_vp8l(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 25];
        buf[0..4].copy_from_slice(b"RIFF");
        buf[4..8].copy_from_slice(&17u32.to_le_bytes());
        buf[8..12].copy_from_slice(b"WEBP");
        buf[12..16].copy_from_slice(b"VP8L");
        buf[16..20].copy_from_slice(&5u32.to_le_bytes());
        buf[20] = 0x2f;
        let packed = ((w - 1) & 0x3fff) | (((h - 1) & 0x3fff) << 14);
        buf[21..25].copy_from_slice(&packed.to_le_bytes());
        buf
    }

    fn make_webp_vp8x(w: u32, h: u32) -> Vec<u8> {
        let mut buf = vec![0u8; 30];
        buf[0..4].copy_from_slice(b"RIFF");
        buf[4..8].copy_from_slice(&22u32.to_le_bytes());
        buf[8..12].copy_from_slice(b"WEBP");
        buf[12..16].copy_from_slice(b"VP8X");
        buf[16..20].copy_from_slice(&10u32.to_le_bytes());
        let wm1 = w - 1;
        let hm1 = h - 1;
        buf[24] = (wm1 & 0xff) as u8;
        buf[25] = ((wm1 >> 8) & 0xff) as u8;
        buf[26] = ((wm1 >> 16) & 0xff) as u8;
        buf[27] = (hm1 & 0xff) as u8;
        buf[28] = ((hm1 >> 8) & 0xff) as u8;
        buf[29] = ((hm1 >> 16) & 0xff) as u8;
        buf
    }

    #[test]
    fn probes_png_jpeg_gif_webp_and_bmp_dimensions() {
        assert_eq!(
            probe_image_dimensions(&make_png_header(1920, 1080)),
            Some((1920, 1080))
        );
        assert_eq!(
            probe_image_dimensions(&make_jpeg_header(0xc0, 800, 600)),
            Some((800, 600))
        );
        assert_eq!(
            probe_image_dimensions(&make_jpeg_header(0xc1, 1024, 768)),
            Some((1024, 768))
        );
        assert_eq!(
            probe_image_dimensions(&make_jpeg_header(0xc2, 4032, 3024)),
            Some((4032, 3024))
        );
        assert_eq!(
            probe_image_dimensions(&make_gif_header(b"GIF87a", 320, 240)),
            Some((320, 240))
        );
        assert_eq!(
            probe_image_dimensions(&make_gif_header(b"GIF89a", 640, 360)),
            Some((640, 360))
        );
        assert_eq!(
            probe_image_dimensions(&make_webp_vp8(1280, 720)),
            Some((1280, 720))
        );
        assert_eq!(
            probe_image_dimensions(&make_webp_vp8l(512, 256)),
            Some((512, 256))
        );
        assert_eq!(
            probe_image_dimensions(&make_webp_vp8x(3840, 2160)),
            Some((3840, 2160))
        );
        assert_eq!(
            probe_image_dimensions(&make_bmp_core_header(128, 64)),
            Some((128, 64))
        );
        assert_eq!(
            probe_image_dimensions(&make_bmp_v3_header(640, 480)),
            Some((640, 480))
        );
        // Top-down BMP with negative signed height.
        assert_eq!(
            probe_image_dimensions(&make_bmp_v3_header(640, -480)),
            Some((640, 480))
        );
    }

    #[test]
    fn handles_truncated_and_malformed_image_headers_without_panicking() {
        let samples = [
            make_png_header(100, 100),
            make_jpeg_header(0xc0, 100, 100),
            make_gif_header(b"GIF89a", 100, 100),
            make_webp_vp8(100, 100),
            make_webp_vp8l(100, 100),
            make_webp_vp8x(100, 100),
            make_bmp_v3_header(100, 100),
            make_bmp_core_header(100, 100),
        ];
        // Truncate every sample at every possible prefix length: must never panic.
        for sample in &samples {
            for cut in 0..sample.len() {
                let _ = probe_image_dimensions(&sample[..cut]);
            }
        }

        // Explicitly malformed inputs must return None.
        assert_eq!(probe_image_dimensions(b""), None);
        assert_eq!(probe_image_dimensions(b"BM hello world plain text"), None);
        assert_eq!(probe_image_dimensions(&make_png_header(0, 100)), None);
        assert_eq!(probe_image_dimensions(&make_bmp_v3_header(-10, 10)), None);
        assert_eq!(probe_image_dimensions(&make_bmp_v3_header(10, 0)), None);
        // Malformed JPEG with seg_len == 0 or seg_len == 1 must terminate cleanly.
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x00]),
            None
        );
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0xff, 0xe0, 0x00, 0x01]),
            None
        );
        // Malformed JPEG with non-0xFF framing byte before SOF.
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0x12, 0x34, 0xff, 0xc0]),
            None
        );
        // Malformed JPEG with huge length exceeding slice.
        assert_eq!(
            probe_image_dimensions(&[0xff, 0xd8, 0xff, 0xe1, 0xff, 0xff, 0x00]),
            None
        );
    }

    #[test]
    fn detects_misnamed_files_while_respecting_valid_container_pairs() {
        // Genuine mismatches.
        assert!(is_misnamed_pair(Some(Format::Jpg), Some(Format::Webp)));
        assert!(is_misnamed_pair(Some(Format::Png), Some(Format::Jpg)));
        assert!(is_misnamed_pair(Some(Format::Gif), Some(Format::Png)));
        assert!(is_misnamed_pair(Some(Format::TarGz), Some(Format::Zip)));

        // Valid matches and legitimate container overlaps.
        assert!(!is_misnamed_pair(Some(Format::Png), Some(Format::Png)));
        assert!(!is_misnamed_pair(Some(Format::Json), None));
        assert!(!is_misnamed_pair(None, Some(Format::Png)));
        assert!(!is_misnamed_pair(Some(Format::Docx), Some(Format::Zip)));
        assert!(!is_misnamed_pair(Some(Format::Odt), Some(Format::Zip)));
        assert!(!is_misnamed_pair(Some(Format::Epub), Some(Format::Zip)));
        assert!(!is_misnamed_pair(Some(Format::Opus), Some(Format::Ogg)));
        assert!(!is_misnamed_pair(Some(Format::Ogg), Some(Format::Opus)));
        assert!(!is_misnamed_pair(Some(Format::M4a), Some(Format::Mp4)));
        assert!(!is_misnamed_pair(Some(Format::Mov), Some(Format::Mp4)));
        assert!(!is_misnamed_pair(Some(Format::Mkv), Some(Format::Webm)));

        // End-to-end inspect_file on a misnamed WebP saved with .jpg extension.
        let dir = TempDir::new("misnamed");
        let fake_jpg = dir.path.join("downloaded.jpg");
        fs::write(&fake_jpg, make_webp_vp8x(800, 450)).unwrap();

        let info = inspect_file(&fake_jpg, &Backends::default()).unwrap();
        assert_eq!(info.size_bytes, 30);
        assert_eq!(info.extension_format, Some(Format::Jpg));
        assert_eq!(info.sniffed_format, Some(Format::Webp));
        assert_eq!(info.detected_format, Some(Format::Webp));
        assert_eq!(info.family, Some(Family::Image));
        assert!(info.misnamed);
        assert_eq!(info.width, Some(800));
        assert_eq!(info.height, Some(450));
        assert!(info.shrinkable);
        assert!(info.valid_targets.contains(&Format::Png));
        assert!(!info.valid_targets.contains(&Format::Webp));
    }
}
