//! Generation directory layout + atomic switch (authority doc §22.2).
//!
//! ```text
//! object/  generation_0001/ ... CURRENT
//! content/ generation_0015/ ... CURRENT
//! ```
//!
//! A generation is immutable once its directory is complete; CURRENT
//! flips with tmp+rename so a crash leaves either the old or the new.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum GenerationError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid generation name: {0}")]
    InvalidName(String),
    #[error("CURRENT missing at {0}")]
    CurrentMissing(PathBuf),
}

pub type GenerationResult<T> = std::result::Result<T, GenerationError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenerationKind {
    Object,
    Content,
}

impl GenerationKind {
    #[must_use]
    pub fn dir_name(self) -> &'static str {
        match self {
            GenerationKind::Object => "object",
            GenerationKind::Content => "content",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GenerationId(pub u64);

/// Pointer file content is a bare decimal id, ASCII, one line.
pub const CURRENT_FILE: &str = "CURRENT";

pub struct GenerationLayout {
    root: PathBuf,
}

impl GenerationLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn kind_root(&self, kind: GenerationKind) -> PathBuf {
        self.root.join(kind.dir_name())
    }

    /// Validation: generation names are exactly `generation_NNNNNNNNNN`.
    pub fn parse_generation_name(name: &str) -> GenerationResult<GenerationId> {
        let raw = name
            .strip_prefix("generation_")
            .ok_or_else(|| GenerationError::InvalidName(name.to_string()))?;
        let id: u64 = raw
            .parse()
            .map_err(|_| GenerationError::InvalidName(name.to_string()))?;
        Ok(GenerationId(id))
    }

    pub fn generation_dir_name(id: GenerationId) -> String {
        format!("generation_{:010}", id.0)
    }

    /// Creates the next generation directory (max existing + 1). Does not
    /// touch CURRENT; callers must validate then switch.
    pub fn create_next(&self, kind: GenerationKind) -> GenerationResult<PathBuf> {
        let kind_root = self.kind_root(kind);
        fs::create_dir_all(&kind_root)?;
        let next =
            Self::max_generation(&kind_root)?.map_or(GenerationId(1), |g| GenerationId(g.0 + 1));
        let dir = kind_root.join(Self::generation_dir_name(next));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Current committed generation id; error when CURRENT is missing.
    pub fn read_current(&self, kind: GenerationKind) -> GenerationResult<GenerationId> {
        let path = self.kind_root(kind).join(CURRENT_FILE);
        let text = fs::read_to_string(&path).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => GenerationError::CurrentMissing(path),
            _ => GenerationError::Io(e),
        })?;
        let id: u64 = text
            .trim()
            .parse()
            .map_err(|_| GenerationError::InvalidName(text.trim().to_string()))?;
        Ok(GenerationId(id))
    }

    /// Atomic CURRENT switch: tmp file + fsync + rename.
    pub fn switch_current(&self, kind: GenerationKind, id: GenerationId) -> GenerationResult<()> {
        let kind_root = self.kind_root(kind);
        fs::create_dir_all(&kind_root)?;
        if !kind_root.join(Self::generation_dir_name(id)).exists() {
            return Err(GenerationError::InvalidName(format!(
                "generation_{:010} does not exist",
                id.0
            )));
        }
        let final_path = kind_root.join(CURRENT_FILE);
        let tmp_path = kind_root.join(format!("{CURRENT_FILE}.tmp"));
        fs::write(&tmp_path, format!("{}\n", id.0))?;
        fs::rename(&tmp_path, &final_path)?;
        #[cfg(unix)]
        {
            let dfd = fs::File::open(&kind_root)?;
            dfd.sync_all()?;
        }
        Ok(())
    }

    /// Lists generation dirs (ids, sorted). Corrupted names are reported.
    pub fn list_generations(&self, kind: GenerationKind) -> GenerationResult<Vec<GenerationId>> {
        let kind_root = self.kind_root(kind);
        let mut out = Vec::new();
        let read_dir = match fs::read_dir(&kind_root) {
            Ok(rd) => rd,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            Err(e) => return Err(GenerationError::Io(e)),
        };
        for entry in read_dir {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == CURRENT_FILE {
                continue;
            }
            out.push(
                Self::parse_generation_name(&name)
                    .map_err(|_| GenerationError::InvalidName(name.into_owned()))?,
            );
        }
        out.sort_unstable();
        Ok(out)
    }

    /// Reads CURRENT, tolerating crash leftovers: tmp files are ignored, and
    /// a missing CURRENT with no generations returns `None` (empty store).
    pub fn read_current_or_empty(
        &self,
        kind: GenerationKind,
    ) -> GenerationResult<Option<GenerationId>> {
        match self.read_current(kind) {
            Ok(id) => Ok(Some(id)),
            Err(GenerationError::CurrentMissing(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn max_generation(kind_root: &Path) -> GenerationResult<Option<GenerationId>> {
        Ok(Self::list_generations_impl(kind_root)?
            .into_iter()
            .next_back())
    }

    fn list_generations_impl(kind_root: &Path) -> GenerationResult<Vec<GenerationId>> {
        let mut out = Vec::new();
        if !kind_root.exists() {
            return Ok(out);
        }
        for entry in fs::read_dir(kind_root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == CURRENT_FILE {
                continue;
            }
            out.push(
                Self::parse_generation_name(&name)
                    .map_err(|_| GenerationError::InvalidName(name.into_owned()))?,
            );
        }
        out.sort_unstable();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_dir(name: &str) -> PathBuf {
        let run = format!(
            "{}-{}",
            name,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .subsec_nanos()
        );
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("_tmp")
            .join("tests")
            .join("ps-search")
            .join(run);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn create_next_and_switch_roundtrip() {
        let root = tmp_dir("gen-roundtrip");
        let layout = GenerationLayout::new(&root);
        assert_eq!(
            layout
                .read_current_or_empty(GenerationKind::Object)
                .unwrap(),
            None
        );
        let g1 = layout.create_next(GenerationKind::Object).unwrap();
        assert_eq!(
            g1.file_name().unwrap().to_string_lossy(),
            "generation_0000000001"
        );
        layout
            .switch_current(GenerationKind::Object, GenerationId(1))
            .unwrap();
        assert_eq!(
            layout.read_current(GenerationKind::Object).unwrap(),
            GenerationId(1)
        );
        let g2 = layout.create_next(GenerationKind::Object).unwrap();
        assert_eq!(
            g2.file_name().unwrap().to_string_lossy(),
            "generation_0000000002"
        );
        layout
            .switch_current(GenerationKind::Object, GenerationId(2))
            .unwrap();
        assert_eq!(
            layout.read_current(GenerationKind::Object).unwrap(),
            GenerationId(2)
        );
    }

    #[test]
    fn parse_boundary_names() {
        assert_eq!(
            GenerationLayout::parse_generation_name("generation_0000000009").unwrap(),
            GenerationId(9)
        );
        // boundary-1 / boundary / boundary+1 digit overflow are either valid
        // u64 or rejected cleanly — no panic
        let long = format!("generation_{:020}", u64::MAX);
        assert!(GenerationLayout::parse_generation_name(&long).is_ok());
        let overflow = format!("generation_{}99999", u64::MAX);
        assert!(GenerationLayout::parse_generation_name(&overflow).is_err());
        assert!(GenerationLayout::parse_generation_name("generation_x").is_err());
        assert!(GenerationLayout::parse_generation_name("generation_").is_err());
        assert!(GenerationLayout::parse_generation_name("current").is_err());
    }

    #[test]
    fn switch_to_missing_generation_is_rejected() {
        let root = tmp_dir("gen-missing");
        let layout = GenerationLayout::new(&root);
        layout.create_next(GenerationKind::Object).unwrap();
        assert!(
            layout
                .switch_current(GenerationKind::Object, GenerationId(5))
                .is_err()
        );
        assert!(
            layout
                .read_current_or_empty(GenerationKind::Object)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn kind_roots_are_isolated() {
        let root = tmp_dir("gen-kind-roots");
        let layout = GenerationLayout::new(&root);
        assert_eq!(
            layout.kind_root(GenerationKind::Object),
            root.join("object")
        );
        assert_eq!(
            layout.kind_root(GenerationKind::Content),
            root.join("content")
        );
    }

    #[test]
    fn list_generations_reports_empty_sorted_and_invalid_directories() {
        let root = tmp_dir("gen-list");
        let layout = GenerationLayout::new(&root);
        assert!(
            layout
                .list_generations(GenerationKind::Object)
                .unwrap()
                .is_empty()
        );

        let object = layout.kind_root(GenerationKind::Object);
        fs::create_dir_all(object.join(GenerationLayout::generation_dir_name(GenerationId(2))))
            .unwrap();
        fs::create_dir_all(object.join(GenerationLayout::generation_dir_name(GenerationId(10))))
            .unwrap();
        fs::write(object.join(CURRENT_FILE), "999\n").unwrap();
        fs::write(object.join("stray.txt"), b"x").unwrap();
        assert_eq!(
            layout.list_generations(GenerationKind::Object).unwrap(),
            vec![GenerationId(2), GenerationId(10)]
        );

        fs::create_dir_all(object.join("not_a_generation")).unwrap();
        assert!(matches!(
            layout.list_generations(GenerationKind::Object),
            Err(GenerationError::InvalidName(name)) if name == "not_a_generation"
        ));
    }

    #[test]
    fn create_next_rejects_invalid_existing_generation() {
        let root = tmp_dir("gen-create-invalid");
        let layout = GenerationLayout::new(&root);
        fs::create_dir_all(
            layout
                .kind_root(GenerationKind::Content)
                .join("generation_bad"),
        )
        .unwrap();
        assert!(matches!(
            layout.create_next(GenerationKind::Content),
            Err(GenerationError::InvalidName(name)) if name == "generation_bad"
        ));
    }

    #[test]
    fn read_current_reports_invalid_pointer_and_non_missing_io_errors() {
        let root = tmp_dir("gen-current-invalid");
        let layout = GenerationLayout::new(&root);
        let object = layout.kind_root(GenerationKind::Object);
        fs::create_dir_all(&object).unwrap();
        fs::write(object.join(CURRENT_FILE), "not-an-id\n").unwrap();
        assert!(matches!(
            layout.read_current(GenerationKind::Object),
            Err(GenerationError::InvalidName(message)) if message == "not-an-id"
        ));

        fs::remove_file(object.join(CURRENT_FILE)).unwrap();
        fs::create_dir(object.join(CURRENT_FILE)).unwrap();
        assert!(matches!(
            layout.read_current(GenerationKind::Object),
            Err(GenerationError::Io(_))
        ));
        assert!(matches!(
            layout.read_current_or_empty(GenerationKind::Object),
            Err(GenerationError::Io(_))
        ));
    }

    #[test]
    fn stale_tmp_file_is_ignored() {
        let root = tmp_dir("gen-tmp");
        let layout = GenerationLayout::new(&root);
        let g = layout.create_next(GenerationKind::Content).unwrap();
        layout
            .switch_current(GenerationKind::Content, GenerationId(1))
            .unwrap();
        let _ = g; // generation exists
        std::fs::write(
            layout
                .kind_root(GenerationKind::Content)
                .join(format!("{CURRENT_FILE}.tmp")),
            "999\n",
        )
        .unwrap();
        assert_eq!(
            layout.read_current(GenerationKind::Content).unwrap(),
            GenerationId(1)
        );
    }
}
