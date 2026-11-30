use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default)]
pub struct Backends {
    pub magick: Option<PathBuf>,
    pub convert: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub rsvg_convert: Option<PathBuf>,
    pub pdftoppm: Option<PathBuf>,
    pub pdftotext: Option<PathBuf>,
    pub gs: Option<PathBuf>,
    pub pngquant: Option<PathBuf>,
    pub jpegoptim: Option<PathBuf>,
    pub tar: Option<PathBuf>,
    pub bsdtar: Option<PathBuf>,
    pub seven_z: Option<PathBuf>,
    pub zip: Option<PathBuf>,
    pub unzip: Option<PathBuf>,
    pub unrar: Option<PathBuf>,
    pub zstd: Option<PathBuf>,
    pub gzip: Option<PathBuf>,
    pub bzip2: Option<PathBuf>,
    pub xz: Option<PathBuf>,
    pub pandoc: Option<PathBuf>,
    pub libreoffice: Option<PathBuf>,
    pub notify_send: Option<PathBuf>,
    pub kbuildsycoca6: Option<PathBuf>,
    pub kbuildsycoca5: Option<PathBuf>,
    pub python3: Option<PathBuf>,
    pub kdialog: Option<PathBuf>,
    pub zenity: Option<PathBuf>,
}

impl Backends {
    pub fn probe() -> Self {
        let path_var = env::var_os("PATH").unwrap_or_default();
        Self::probe_in_path(&path_var)
    }

    pub fn probe_in_path(path_var: &OsStr) -> Self {
        Self {
            magick: find_in_path_list("magick", path_var),
            convert: find_in_path_list("convert", path_var),
            ffmpeg: find_in_path_list("ffmpeg", path_var),
            ffprobe: find_in_path_list("ffprobe", path_var),
            rsvg_convert: find_in_path_list("rsvg-convert", path_var),
            pdftoppm: find_in_path_list("pdftoppm", path_var),
            pdftotext: find_in_path_list("pdftotext", path_var),
            gs: find_in_path_list("gs", path_var),
            pngquant: find_in_path_list("pngquant", path_var),
            jpegoptim: find_in_path_list("jpegoptim", path_var),
            tar: find_in_path_list("tar", path_var),
            bsdtar: find_in_path_list("bsdtar", path_var),
            seven_z: find_in_path_list("7z", path_var)
                .or_else(|| find_in_path_list("7zz", path_var)),
            zip: find_in_path_list("zip", path_var),
            unzip: find_in_path_list("unzip", path_var),
            unrar: find_in_path_list("unrar", path_var),
            zstd: find_in_path_list("zstd", path_var),
            gzip: find_in_path_list("gzip", path_var),
            bzip2: find_in_path_list("bzip2", path_var),
            xz: find_in_path_list("xz", path_var),
            pandoc: find_in_path_list("pandoc", path_var),
            libreoffice: find_in_path_list("libreoffice", path_var)
                .or_else(|| find_in_path_list("soffice", path_var)),
            notify_send: find_in_path_list("notify-send", path_var),
            kbuildsycoca6: find_in_path_list("kbuildsycoca6", path_var),
            kbuildsycoca5: find_in_path_list("kbuildsycoca5", path_var),
            python3: find_in_path_list("python3", path_var),
            kdialog: find_in_path_list("kdialog", path_var),
            zenity: find_in_path_list("zenity", path_var),
        }
    }

    pub fn image_tool(&self) -> Option<&Path> {
        self.magick.as_deref().or(self.convert.as_deref())
    }

    pub fn has_images(&self) -> bool {
        self.image_tool().is_some()
    }

    pub fn has_audio_video(&self) -> bool {
        self.ffmpeg.is_some()
    }

    pub fn has_pdf(&self) -> bool {
        self.pdftoppm.is_some()
            || self.pdftotext.is_some()
            || self.gs.is_some()
            || self.image_tool().is_some()
    }

    pub fn has_archives(&self) -> bool {
        self.tar.is_some() || self.bsdtar.is_some() || self.seven_z.is_some()
    }

    pub fn has_documents(&self) -> bool {
        self.pandoc.is_some() || self.libreoffice.is_some()
    }
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.contains(std::path::MAIN_SEPARATOR) || name.contains('/') {
        let p = Path::new(name);
        return is_executable(p).then(|| p.to_path_buf());
    }
    let path_var = env::var_os("PATH")?;
    find_in_path_list(name, &path_var)
}

pub fn find_in_path_list(name: &str, path_var: &OsStr) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.contains(std::path::MAIN_SEPARATOR) || name.contains('/') {
        let p = Path::new(name);
        return is_executable(p).then(|| p.to_path_buf());
    }
    for dir in env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match path.metadata() {
        Ok(meta) => meta.is_file() && (meta.permissions().mode() & 0o111 != 0),
        Err(_) => false,
    }
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static DETECT_SEQ: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DETECT_SEQ.fetch_add(1, Ordering::Relaxed);
            let path =
                env::temp_dir().join(format!("convto-detect-{label}-{}-{id}", std::process::id()));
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

    fn make_file(path: &Path, executable: bool) {
        fs::write(path, "#!/bin/sh\nexit 0\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = if executable { 0o755 } else { 0o644 };
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = executable;
    }

    #[test]
    fn find_in_path_list_skips_empty_entries_dirs_and_non_executables() {
        let dir1 = TempDir::new("d1");
        let dir2 = TempDir::new("d2");
        let dir3 = TempDir::new("d3");

        // dir1 has a directory with the same name as the tool.
        fs::create_dir_all(dir1.path.join("mytool")).unwrap();
        // dir2 has a non-executable regular file with the same name.
        make_file(&dir2.path.join("mytool"), false);
        // dir3 has a real executable file.
        let real_bin = dir3.path.join("mytool");
        make_file(&real_bin, true);

        let joined = env::join_paths([
            PathBuf::new(),
            dir1.path.clone(),
            dir2.path.clone(),
            dir3.path.clone(),
        ])
        .unwrap();

        #[cfg(unix)]
        assert_eq!(find_in_path_list("mytool", &joined), Some(real_bin.clone()));
        #[cfg(not(unix))]
        assert!(find_in_path_list("mytool", &joined).is_some());

        // Empty PATH and empty tool name return None (never resolving CWD).
        assert_eq!(find_in_path_list("mytool", OsStr::new("")), None);
        assert_eq!(find_in_path_list("mytool", OsStr::new(":::")), None);
        assert_eq!(find_in_path_list("", &joined), None);
        assert_eq!(find_in_path_list("nonexistent_convto_tool", &joined), None);

        // Explicit path works directly regardless of PATH.
        assert_eq!(
            find_in_path_list(real_bin.to_str().unwrap(), OsStr::new("")),
            Some(real_bin)
        );
    }

    #[test]
    fn backends_probe_in_path_prefers_magick_and_resolves_aliases() {
        // Empty PATH yields all-None backends.
        let none = Backends::probe_in_path(OsStr::new(""));
        assert!(none.image_tool().is_none());
        assert!(!none.has_images());
        assert!(!none.has_audio_video());
        assert!(!none.has_pdf());
        assert!(!none.has_archives());
        assert!(!none.has_documents());

        // Only convert -> image_tool() returns convert.
        let d_conv = TempDir::new("convert_only");
        let conv_bin = d_conv.path.join("convert");
        make_file(&conv_bin, true);
        let b_conv = Backends::probe_in_path(d_conv.path.as_os_str());
        assert_eq!(b_conv.image_tool(), Some(conv_bin.as_path()));
        assert!(b_conv.has_images());
        assert!(b_conv.has_pdf());

        // Both magick and convert -> image_tool() prefers magick.
        let d_both = TempDir::new("both");
        let magick_bin = d_both.path.join("magick");
        let convert_bin = d_both.path.join("convert");
        let seven_zz = d_both.path.join("7zz");
        let soffice = d_both.path.join("soffice");
        make_file(&magick_bin, true);
        make_file(&convert_bin, true);
        make_file(&seven_zz, true);
        make_file(&soffice, true);

        let path_var: OsString = env::join_paths([d_both.path.clone()]).unwrap();
        let b_both = Backends::probe_in_path(&path_var);
        assert_eq!(b_both.image_tool(), Some(magick_bin.as_path()));
        assert_eq!(b_both.seven_z.as_deref(), Some(seven_zz.as_path()));
        assert_eq!(b_both.libreoffice.as_deref(), Some(soffice.as_path()));
        assert!(b_both.has_archives());
        assert!(b_both.has_documents());
    }
}
