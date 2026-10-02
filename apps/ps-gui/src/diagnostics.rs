//! Privacy-safe GUI diagnostics snapshots.
//!
//! The export deliberately contains only machine shape and service state:
//! no queries, no history, no note bodies, no selected results and no
//! settings contents. A bounded TOML file is written next to other local
//! application data, using temporary-file + rename so an interrupted export
//! can never leave a partly readable report with the final name.

use chrono::Local;
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const MAX_DIAGNOSTICS_BYTES: u64 = 64 * 1024;
const MAX_NAME_ATTEMPTS: u32 = 999;
const TMP_SUFFIX: &str = ".tmp";

#[derive(Debug, Serialize)]
struct DiagnosticsSnapshot<'a> {
    format_version: u32,
    exported_at: String,
    app_version: &'a str,
    backend_connected: bool,
    ipc_endpoint: &'a str,
    data_dir: &'a str,
    index_summary: &'a str,
    backend_capabilities: &'a [String],
    autostart_supported: bool,
    autostart_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedDiagnostics {
    pub path: PathBuf,
    pub bytes: usize,
}

#[derive(Debug)]
struct DiagnosticsInputs<'a> {
    backend_connected: bool,
    ipc_endpoint: &'a str,
    index_summary: &'a str,
    backend_capabilities: &'a [String],
    autostart_supported: bool,
    autostart_active: bool,
    timestamp: &'a chrono::DateTime<Local>,
}

#[derive(Debug)]
pub enum DiagnosticsError {
    Io(String),
    NameConflict,
    TooLarge(u64),
}

impl std::fmt::Display for DiagnosticsError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(formatter, "I/O 错误: {message}"),
            Self::NameConflict => write!(formatter, "诊断文件名冲突过多，请稍后重试"),
            Self::TooLarge(limit) => {
                write!(formatter, "诊断文件超过大小上限 {limit} 字节")
            }
        }
    }
}

pub fn export(
    data_dir: &Path,
    backend_connected: bool,
    ipc_endpoint: &str,
    index_summary: &str,
    backend_capabilities: &[String],
    autostart_supported: bool,
    autostart_active: bool,
) -> Result<ExportedDiagnostics, DiagnosticsError> {
    let inputs = DiagnosticsInputs {
        backend_connected,
        ipc_endpoint,
        index_summary,
        backend_capabilities,
        autostart_supported,
        autostart_active,
        timestamp: &Local::now(),
    };
    export_at(data_dir, &inputs)
}

fn export_at(
    data_dir: &Path,
    inputs: &DiagnosticsInputs<'_>,
) -> Result<ExportedDiagnostics, DiagnosticsError> {
    let DiagnosticsInputs {
        backend_connected,
        ipc_endpoint,
        index_summary,
        backend_capabilities,
        autostart_supported,
        autostart_active,
        timestamp,
    } = inputs;
    let diagnostics_dir = data_dir.join("diagnostics");
    fs::create_dir_all(&diagnostics_dir).map_err(|err| DiagnosticsError::Io(err.to_string()))?;
    let snapshot = DiagnosticsSnapshot {
        format_version: 1,
        exported_at: timestamp.format("%Y-%m-%d %H:%M:%S %:z").to_string(),
        app_version: env!("CARGO_PKG_VERSION"),
        backend_connected: *backend_connected,
        ipc_endpoint,
        data_dir: &data_dir.to_string_lossy(),
        index_summary,
        backend_capabilities,
        autostart_supported: *autostart_supported,
        autostart_active: *autostart_active,
    };
    let text =
        toml::to_string_pretty(&snapshot).map_err(|err| DiagnosticsError::Io(err.to_string()))?;
    if text.len() as u64 > MAX_DIAGNOSTICS_BYTES {
        return Err(DiagnosticsError::TooLarge(MAX_DIAGNOSTICS_BYTES));
    }

    let base_name = timestamped_name(timestamp);
    for suffix in 0..=MAX_NAME_ATTEMPTS {
        let path = if suffix == 0 {
            diagnostics_dir.join(&base_name)
        } else {
            diagnostics_dir.join(format!("{}-{suffix}", base_name))
        };
        if path.exists() {
            continue;
        }
        let temporary_path = path.with_extension(format!("toml{TMP_SUFFIX}"));
        match fs::write(&temporary_path, &text) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(DiagnosticsError::Io(err.to_string())),
        }
        // Prefer hard-link publication: it fails when the final name already
        // exists, so a concurrent exporter can never cause us to replace a
        // report. Rename is the fallback on filesystems without hard links.
        let published = match fs::hard_link(&temporary_path, &path) {
            Ok(()) => true,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&temporary_path);
                continue;
            }
            Err(_) => {
                if let Err(err) = fs::rename(&temporary_path, &path) {
                    let _ = fs::remove_file(&temporary_path);
                    return Err(DiagnosticsError::Io(err.to_string()));
                }
                true
            }
        };
        if published && let Err(err) = fs::remove_file(&temporary_path) {
            return Err(DiagnosticsError::Io(err.to_string()));
        }
        return Ok(ExportedDiagnostics {
            bytes: text.len(),
            path,
        });
    }
    Err(DiagnosticsError::NameConflict)
}

fn timestamped_name(timestamp: &chrono::DateTime<Local>) -> String {
    format!(
        "ps-gui-diagnostics-{}.toml",
        timestamp.format("%Y%m%d-%H%M%S")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn tmp_dir(test_name: &str) -> PathBuf {
        let run = format!(
            "{test_name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-gui-diagnostics")
            .join(run)
    }

    #[test]
    fn export_writes_sanitized_snapshot() {
        let data_dir = tmp_dir("writes_sanitized_snapshot");
        let capabilities = vec!["stream".to_owned(), "clear-notes".to_owned()];
        let exported = export_at(
            &data_dir,
            &DiagnosticsInputs {
                backend_connected: true,
                ipc_endpoint: "test-ipc",
                index_summary: "索引 运行中 · 对象 2",
                backend_capabilities: &capabilities,
                autostart_supported: cfg!(windows),
                autostart_active: true,
                timestamp: &fixed_timestamp(),
            },
        )
        .expect("export succeeds");

        assert!(exported.path.starts_with(data_dir.join("diagnostics")));
        assert!(exported.path.is_file());
        let text = fs::read_to_string(&exported.path).expect("read diagnostics");
        assert!(text.contains("backend_connected = true"));
        assert!(text.contains("ipc_endpoint = \"test-ipc\""));
        assert!(text.contains("index_summary = \"索引 运行中 · 对象 2\""));
        assert!(text.contains("\"stream\""));
        assert!(text.contains("autostart_active = true"));
        assert!(exported.bytes > 0);

        let _ = fs::remove_dir_all(data_dir);
    }

    #[test]
    fn export_reuses_timestamp_when_first_name_is_taken() {
        let data_dir = tmp_dir("reuses_timestamp");
        fs::create_dir_all(data_dir.join("diagnostics")).expect("create diagnostics dir");
        let timestamp = fixed_timestamp();
        let name = timestamped_name(&timestamp);
        let original = data_dir.join("diagnostics").join(&name);
        fs::write(&original, "existing").expect("create collision");

        let exported = export_at(
            &data_dir,
            &DiagnosticsInputs {
                backend_connected: false,
                ipc_endpoint: "",
                index_summary: "",
                backend_capabilities: &[],
                autostart_supported: false,
                autostart_active: false,
                timestamp: &fixed_timestamp(),
            },
        )
        .expect("collision gets a bounded suffix");
        assert_eq!(
            exported.path.file_name(),
            Some(std::ffi::OsStr::new(&format!("{}-1", name)))
        );
        assert_eq!(
            fs::read_to_string(&original).expect("existing file stays intact"),
            "existing"
        );

        let _ = fs::remove_dir_all(data_dir);
    }

    #[test]
    fn export_does_not_leave_temporary_after_publication() {
        let data_dir = tmp_dir("cleans_temporary_file");
        let diagnostics_dir = data_dir.join("diagnostics");
        fs::create_dir_all(&diagnostics_dir).expect("create diagnostics dir");
        let exported = export_at(
            &data_dir,
            &DiagnosticsInputs {
                backend_connected: false,
                ipc_endpoint: "",
                index_summary: "",
                backend_capabilities: &[],
                autostart_supported: false,
                autostart_active: false,
                timestamp: &fixed_timestamp(),
            },
        )
        .expect("export succeeds");
        assert!(exported.path.is_file());
        let leftovers = fs::read_dir(&diagnostics_dir)
            .expect("read diagnostics dir")
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.to_string_lossy().ends_with(TMP_SUFFIX))
            })
            .count();
        assert_eq!(leftovers, 0, "temporary diagnostics files must be removed");

        let _ = fs::remove_dir_all(data_dir);
    }

    #[test]
    fn export_is_bounded_after_all_names_are_taken() {
        let data_dir = tmp_dir("bounded_name_attempts");
        let diagnostics_dir = data_dir.join("diagnostics");
        fs::create_dir_all(&diagnostics_dir).expect("create diagnostics dir");
        let base_name = timestamped_name(&fixed_timestamp());
        fs::write(diagnostics_dir.join(&base_name), b"taken").expect("create first name");
        for suffix in 1..=MAX_NAME_ATTEMPTS {
            fs::write(
                diagnostics_dir.join(format!("{}-{suffix}", base_name)),
                b"taken",
            )
            .expect("create colliding name");
        }

        assert!(matches!(
            export_at(
                &data_dir,
                &DiagnosticsInputs {
                    backend_connected: false,
                    ipc_endpoint: "",
                    index_summary: "",
                    backend_capabilities: &[],
                    autostart_supported: false,
                    autostart_active: false,
                    timestamp: &fixed_timestamp(),
                },
            ),
            Err(DiagnosticsError::NameConflict)
        ));

        let _ = fs::remove_dir_all(data_dir);
    }

    #[test]
    fn export_rejects_oversized_snapshot_before_writing() {
        let data_dir = tmp_dir("rejects_oversized_snapshot");
        let capabilities = vec!["x".repeat(128); MAX_DIAGNOSTICS_BYTES as usize / 128 + 1];

        assert!(matches!(
            export_at(
                &data_dir,
                &DiagnosticsInputs {
                    backend_connected: false,
                    ipc_endpoint: "",
                    index_summary: "",
                    backend_capabilities: &capabilities,
                    autostart_supported: false,
                    autostart_active: false,
                    timestamp: &fixed_timestamp(),
                },
            ),
            Err(DiagnosticsError::TooLarge(MAX_DIAGNOSTICS_BYTES))
        ));

        let _ = fs::remove_dir_all(data_dir);
    }

    fn fixed_timestamp() -> chrono::DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
            .single()
            .expect("valid fixed timestamp")
    }
}
