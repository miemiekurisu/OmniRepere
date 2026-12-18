//! Discovery for optional FFmpeg/FFprobe child-process tools.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub const FFMPEG_ENV: &str = "PS_FFMPEG";
pub const FFPROBE_ENV: &str = "PS_FFPROBE";

#[cfg(windows)]
const FFMPEG_NAMES: &[&str] = &["ffmpeg.exe", "ffmpeg"];
#[cfg(not(windows))]
const FFMPEG_NAMES: &[&str] = &["ffmpeg"];
#[cfg(windows)]
const FFPROBE_NAMES: &[&str] = &["ffprobe.exe", "ffprobe"];
#[cfg(not(windows))]
const FFPROBE_NAMES: &[&str] = &["ffprobe"];

#[cfg(windows)]
const FFMPEG_SYSTEM_PATHS: &[&str] = &[];
#[cfg(not(windows))]
const FFMPEG_SYSTEM_PATHS: &[&str] = &["/usr/bin/ffmpeg", "/usr/local/bin/ffmpeg"];
#[cfg(windows)]
const FFPROBE_SYSTEM_PATHS: &[&str] = &[];
#[cfg(not(windows))]
const FFPROBE_SYSTEM_PATHS: &[&str] = &["/usr/bin/ffprobe", "/usr/local/bin/ffprobe"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaTools {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
}

impl MediaTools {
    pub fn discover() -> Self {
        let exe_dir = exe_dir();
        Self {
            ffmpeg: discover_with(
                exe_dir.as_deref(),
                std::env::var_os("PATH").as_deref(),
                std::env::var_os(FFMPEG_ENV).as_deref(),
                FFMPEG_NAMES,
                FFMPEG_SYSTEM_PATHS,
            ),
            ffprobe: discover_with(
                exe_dir.as_deref(),
                std::env::var_os("PATH").as_deref(),
                std::env::var_os(FFPROBE_ENV).as_deref(),
                FFPROBE_NAMES,
                FFPROBE_SYSTEM_PATHS,
            ),
        }
    }

    #[must_use]
    pub fn ffmpeg_available(&self) -> bool {
        self.ffmpeg.is_some()
    }

    #[must_use]
    pub fn ffprobe_available(&self) -> bool {
        self.ffprobe.is_some()
    }

    #[must_use]
    pub fn both_available(&self) -> bool {
        self.ffmpeg_available() && self.ffprobe_available()
    }
}

pub fn discover_ffmpeg() -> Option<PathBuf> {
    discover_with(
        exe_dir().as_deref(),
        std::env::var_os("PATH").as_deref(),
        std::env::var_os(FFMPEG_ENV).as_deref(),
        FFMPEG_NAMES,
        FFMPEG_SYSTEM_PATHS,
    )
}

pub fn discover_ffprobe() -> Option<PathBuf> {
    discover_with(
        exe_dir().as_deref(),
        std::env::var_os("PATH").as_deref(),
        std::env::var_os(FFPROBE_ENV).as_deref(),
        FFPROBE_NAMES,
        FFPROBE_SYSTEM_PATHS,
    )
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf))
}

fn discover_with(
    exe_dir: Option<&Path>,
    path_var: Option<&OsStr>,
    override_path: Option<&OsStr>,
    names: &[&str],
    system_paths: &[&str],
) -> Option<PathBuf> {
    if let Some(raw) = override_path {
        let candidate = PathBuf::from(raw);
        if is_executable(&candidate) {
            return Some(candidate);
        }
        if candidate.is_dir() {
            for name in names {
                let candidate = candidate.join(name);
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    if let Some(dir) = exe_dir {
        let tpa = dir.join("tpa");
        for name in names {
            let candidate = tpa.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(path) = path_var {
        for dir in std::env::split_paths(path) {
            if dir.as_os_str().is_empty() {
                continue;
            }
            for name in names {
                let candidate = dir.join(name);
                if is_executable(&candidate) {
                    return Some(candidate);
                }
            }
        }
    }
    for path in system_paths {
        let candidate = PathBuf::from(path);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.is_file()
            && std::fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_ID: AtomicU64 = AtomicU64::new(0);

    fn scratch(name: &str) -> PathBuf {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let root = PathBuf::from("_tmp/tests/ps-media/tools").join(format!("{name}-{id}"));
        std::fs::create_dir_all(&root).expect("scratch dir");
        root
    }

    fn write_file(path: &Path, executable: bool) -> PathBuf {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent dir");
        }
        std::fs::write(path, b"stub").expect("write stub");
        #[cfg(unix)]
        if executable {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
                .expect("chmod stub");
        }
        #[cfg(not(unix))]
        let _ = executable;
        path.to_path_buf()
    }

    fn tool_name() -> &'static str {
        FFMPEG_NAMES[0]
    }

    #[test]
    fn tpa_directory_preferred_over_path() {
        let root = scratch("tpa-first");
        let exe_dir = root.join("app");
        let tpa = write_file(&exe_dir.join("tpa").join(tool_name()), true);
        let path_dir = root.join("path");
        write_file(&path_dir.join(tool_name()), true);
        let found = discover_with(
            Some(&exe_dir),
            Some(path_dir.as_os_str()),
            None,
            FFMPEG_NAMES,
            &[],
        );
        assert_eq!(found.as_deref(), Some(tpa.as_path()));
    }

    #[test]
    fn tpa_is_not_scanned_recursively() {
        let root = scratch("tpa-flat");
        let exe_dir = root.join("app");
        write_file(&exe_dir.join("tpa").join("bin").join(tool_name()), true);
        let found = discover_with(Some(&exe_dir), None, None, FFMPEG_NAMES, &[]);
        assert_eq!(found, None);
    }

    #[test]
    fn env_override_file_wins_over_tpa() {
        let root = scratch("env-file");
        let exe_dir = root.join("app");
        write_file(&exe_dir.join("tpa").join(tool_name()), true);
        let custom = write_file(&root.join("custom").join("my-tool.exe"), true);
        let found = discover_with(
            Some(&exe_dir),
            None,
            Some(custom.as_os_str()),
            FFMPEG_NAMES,
            &[],
        );
        assert_eq!(found.as_deref(), Some(custom.as_path()));
    }

    #[test]
    fn env_override_directory_is_searched_one_level() {
        let root = scratch("env-dir");
        let override_dir = root.join("override");
        let tool = write_file(&override_dir.join(tool_name()), true);
        write_file(&override_dir.join("nested").join(tool_name()), true);
        let found = discover_with(
            None,
            None,
            Some(override_dir.as_os_str()),
            FFMPEG_NAMES,
            &[],
        );
        assert_eq!(found.as_deref(), Some(tool.as_path()));
    }

    #[test]
    fn env_override_missing_falls_through_to_tpa() {
        let root = scratch("env-missing");
        let exe_dir = root.join("app");
        let tpa = write_file(&exe_dir.join("tpa").join(tool_name()), true);
        let missing = root.join("does-not-exist");
        let found = discover_with(
            Some(&exe_dir),
            None,
            Some(missing.as_os_str()),
            FFMPEG_NAMES,
            &[],
        );
        assert_eq!(found.as_deref(), Some(tpa.as_path()));
    }

    #[test]
    fn path_beats_fixed_system_paths() {
        let root = scratch("path-order");
        let path_dir = root.join("path");
        let in_path = write_file(&path_dir.join(tool_name()), true);
        let system = write_file(&root.join("system").join(tool_name()), true);
        let system_paths = [system.to_string_lossy().into_owned()];
        let refs: Vec<&str> = system_paths.iter().map(String::as_str).collect();
        let found = discover_with(None, Some(path_dir.as_os_str()), None, FFMPEG_NAMES, &refs);
        assert_eq!(found.as_deref(), Some(in_path.as_path()));
    }

    #[test]
    fn fixed_system_paths_are_last_resort() {
        let root = scratch("system-last");
        let system = write_file(&root.join("system").join(tool_name()), true);
        let system_paths = [system.to_string_lossy().into_owned()];
        let refs: Vec<&str> = system_paths.iter().map(String::as_str).collect();
        let found = discover_with(None, None, None, FFMPEG_NAMES, &refs);
        assert_eq!(found.as_deref(), Some(system.as_path()));
    }

    #[test]
    fn directory_named_like_tool_is_rejected() {
        let root = scratch("dir-rejected");
        let exe_dir = root.join("app");
        std::fs::create_dir_all(exe_dir.join("tpa").join(tool_name())).expect("fake tool dir");
        let found = discover_with(Some(&exe_dir), None, None, FFMPEG_NAMES, &[]);
        assert_eq!(found, None);
    }

    #[cfg(unix)]
    #[test]
    fn unix_requires_executable_bit() {
        let root = scratch("no-exec-bit");
        let exe_dir = root.join("app");
        write_file(&exe_dir.join("tpa").join(tool_name()), false);
        let found = discover_with(Some(&exe_dir), None, None, FFMPEG_NAMES, &[]);
        assert_eq!(found, None);
    }

    #[test]
    fn empty_path_entry_is_skipped() {
        let found = discover_with(
            None,
            Some(std::ffi::OsStr::new("")),
            None,
            FFMPEG_NAMES,
            &[],
        );
        assert_eq!(found, None, "an empty PATH entry must not search the cwd");
    }

    #[test]
    fn availability_flags_cover_all_combinations() {
        let none = MediaTools::default();
        assert!(!none.ffmpeg_available());
        assert!(!none.ffprobe_available());
        assert!(!none.both_available());

        let ffmpeg_only = MediaTools {
            ffmpeg: Some(PathBuf::from("ffmpeg")),
            ffprobe: None,
        };
        assert!(ffmpeg_only.ffmpeg_available());
        assert!(!ffmpeg_only.ffprobe_available());
        assert!(!ffmpeg_only.both_available());

        let ffprobe_only = MediaTools {
            ffmpeg: None,
            ffprobe: Some(PathBuf::from("ffprobe")),
        };
        assert!(!ffprobe_only.ffmpeg_available());
        assert!(ffprobe_only.ffprobe_available());
        assert!(!ffprobe_only.both_available());

        let both = MediaTools {
            ffmpeg: Some(PathBuf::from("ffmpeg")),
            ffprobe: Some(PathBuf::from("ffprobe")),
        };
        assert!(both.both_available());
    }
}
