//! Abstracted filesystem operations and isolated temporary workspace management.
//!
//! Provides the [`crate::io::FileSystem`] trait alongside the production [`crate::io::StdFileSystem`] and
//! deterministic [`crate::io::InMemoryFileSystem`] so every filesystem read, write, directory scan,
//! byte-size inspection, and temporary workspace operation can be tested on both happy
//! and failure paths without OS-specific flakiness.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tempfile::TempDir;

use crate::error::{Error, Result};
use crate::types::ByteSize;

/// Metadata summary for a single entry returned when listing a directory.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct DirEntryInfo {
    /// Full path to the child entry.
    pub path: PathBuf,
    /// File or directory basename decoded as UTF-8.
    pub file_name: String,
    /// `true` when the entry refers to a directory; `false` for regular files.
    pub is_dir: bool,
}

/// Isolated scratch directory automatically cleaned up on drop when backed by OS storage.
#[derive(Debug)]
pub struct TempWorkspace {
    /// Filesystem path of the scratch directory.
    path: PathBuf,
    /// Optional RAII [`TempDir`] handle keeping real OS directories alive until drop.
    guard: Option<TempDir>,
}

impl TempWorkspace {
    /// Creates an OS-backed [`TempWorkspace`] inside `parent_dir`.
    ///
    /// # Arguments
    ///
    /// * `parent_dir` - Existing parent directory under which the temporary folder is created.
    ///
    /// # Returns
    ///
    /// Returns a new [`TempWorkspace`] whose directory is removed on drop.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `parent_dir` does not exist or directory creation fails.
    pub fn new_in(parent_dir: &Path) -> Result<Self> {
        let dir = TempDir::new_in(parent_dir)?;
        let path = dir.path().to_path_buf();
        Ok(Self {
            path,
            guard: Some(dir),
        })
    }

    /// Creates a virtual [`TempWorkspace`] backed only by a logical [`PathBuf`] (for in-memory testing).
    ///
    /// # Arguments
    ///
    /// * `virtual_path` - Logical workspace path inside an [`InMemoryFileSystem`].
    ///
    /// # Returns
    ///
    /// Returns a guard-free [`TempWorkspace`].
    #[must_use]
    pub const fn virtual_dir(virtual_path: PathBuf) -> Self {
        Self {
            path: virtual_path,
            guard: None,
        }
    }

    /// Borrows the workspace directory path.
    ///
    /// # Returns
    ///
    /// Returns `&Path` pointing to the scratch workspace root.
    #[must_use]
    pub fn path(&self) -> &Path {
        let _ = &self.guard;
        &self.path
    }
}

/// Abstracted filesystem interface used across configuration loading, scaffolding, and benchmarking.
pub trait FileSystem: core::fmt::Debug + Send + Sync {
    /// Reads the entire raw byte contents of `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - File path to read.
    ///
    /// # Returns
    ///
    /// Returns the raw file bytes as `Vec<u8>`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if reading fails.
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>>;

    /// Reads the entire UTF-8 text contents of `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - File path to read.
    ///
    /// # Returns
    ///
    /// Returns the decoded `String` content.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if reading fails.
    fn read_to_string(&self, path: &Path) -> Result<String>;

    /// Writes `content` bytes atomically/completely to `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - Destination file path.
    /// * `content` - Raw byte slice to write.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on success.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if writing fails.
    fn write_bytes(&self, path: &Path, content: &[u8]) -> Result<()>;

    /// Recursively creates `path` and all missing parent directories.
    ///
    /// # Arguments
    ///
    /// * `path` - Directory path to create.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` when the directory exists or is created.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if creation fails.
    fn create_dir_all(&self, path: &Path) -> Result<()>;

    /// Queries the byte length of `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - File path to inspect.
    ///
    /// # Returns
    ///
    /// Returns the file size wrapped in [`ByteSize`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if metadata lookup fails.
    fn file_size(&self, path: &Path) -> Result<ByteSize>;

    /// Checks whether any file or directory exists at `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - Candidate filesystem path.
    ///
    /// # Returns
    ///
    /// Returns `true` if `path` exists.
    fn exists(&self, path: &Path) -> bool;

    /// Checks whether `path` exists and refers to a directory.
    ///
    /// # Arguments
    ///
    /// * `path` - Candidate directory path.
    ///
    /// # Returns
    ///
    /// Returns `true` if `path` is an existing directory.
    fn is_dir(&self, path: &Path) -> bool;

    /// Lists direct child entries of `path` in deterministic sorted order by filename.
    ///
    /// # Arguments
    ///
    /// * `path` - Directory path to enumerate.
    ///
    /// # Returns
    ///
    /// Returns sorted [`DirEntryInfo`] items for entries with valid UTF-8 filenames.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `path` cannot be opened as a directory.
    fn read_dir_entries(&self, path: &Path) -> Result<Vec<DirEntryInfo>>;

    /// Allocates a fresh isolated [`TempWorkspace`].
    ///
    /// # Returns
    ///
    /// Returns a newly created [`TempWorkspace`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if temporary directory creation fails.
    fn create_temp_dir(&self) -> Result<TempWorkspace>;
}

/// Production [`FileSystem`] backed by `std::fs` and `tempfile`.
#[derive(Debug, Clone)]
pub struct StdFileSystem {
    /// Base directory under which temporary workspaces are allocated.
    temp_parent: PathBuf,
}

impl Default for StdFileSystem {
    /// Constructs a [`StdFileSystem`] rooted at `std::env::temp_dir()`.
    ///
    /// # Returns
    ///
    /// Returns the default [`StdFileSystem`].
    fn default() -> Self {
        Self::new()
    }
}

impl StdFileSystem {
    /// Constructs a [`StdFileSystem`] using the OS temporary directory.
    ///
    /// # Returns
    ///
    /// Returns a new [`StdFileSystem`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            temp_parent: std::env::temp_dir(),
        }
    }

    /// Constructs a [`StdFileSystem`] allocating temporary directories beneath `temp_parent`.
    ///
    /// # Arguments
    ///
    /// * `temp_parent` - Parent directory for [`Self::create_temp_dir`].
    ///
    /// # Returns
    ///
    /// Returns a configured [`StdFileSystem`].
    #[must_use]
    pub const fn with_temp_parent(temp_parent: PathBuf) -> Self {
        Self { temp_parent }
    }
}

impl FileSystem for StdFileSystem {
    /// Reads raw file bytes via `std::fs::read`.
    ///
    /// # Arguments
    ///
    /// * `path` - File path to read.
    ///
    /// # Returns
    ///
    /// Returns the file's raw byte vector.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on filesystem failure.
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>> {
        fs::read(path).map_err(Error::from)
    }

    /// Reads UTF-8 file contents via `std::fs::read_to_string`.
    ///
    /// # Arguments
    ///
    /// * `path` - File path to read.
    ///
    /// # Returns
    ///
    /// Returns the file's UTF-8 text.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on filesystem failure.
    fn read_to_string(&self, path: &Path) -> Result<String> {
        fs::read_to_string(path).map_err(Error::from)
    }

    /// Writes `content` to `path` via `std::fs::write`.
    ///
    /// # Arguments
    ///
    /// * `path` - Destination file path.
    /// * `content` - Raw bytes to write.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on success.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on filesystem failure.
    fn write_bytes(&self, path: &Path, content: &[u8]) -> Result<()> {
        fs::write(path, content).map_err(Error::from)
    }

    /// Recursively creates `path` via `std::fs::create_dir_all`.
    ///
    /// # Arguments
    ///
    /// * `path` - Directory path to create.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on success.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] on filesystem failure.
    fn create_dir_all(&self, path: &Path) -> Result<()> {
        fs::create_dir_all(path).map_err(Error::from)
    }

    /// Queries byte size of `path` via `std::fs::metadata`.
    ///
    /// # Arguments
    ///
    /// * `path` - File path to inspect.
    ///
    /// # Returns
    ///
    /// Returns [`ByteSize`] of the file.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `path` does not exist or cannot be inspected.
    fn file_size(&self, path: &Path) -> Result<ByteSize> {
        fs::metadata(path)
            .map(|meta| ByteSize::new(meta.len()))
            .map_err(Error::from)
    }

    /// Checks whether `path` exists via `Path::exists`.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to check.
    ///
    /// # Returns
    ///
    /// Returns `true` if `path` exists.
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    /// Checks whether `path` is a directory via `Path::is_dir`.
    ///
    /// # Arguments
    ///
    /// * `path` - Path to check.
    ///
    /// # Returns
    ///
    /// Returns `true` if `path` is an existing directory.
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    /// Reads direct children of `path` sorted by filename.
    ///
    /// # Arguments
    ///
    /// * `path` - Directory path to enumerate.
    ///
    /// # Returns
    ///
    /// Returns sorted [`DirEntryInfo`] entries.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `std::fs::read_dir` fails.
    fn read_dir_entries(&self, path: &Path) -> Result<Vec<DirEntryInfo>> {
        let mut entries: Vec<DirEntryInfo> = fs::read_dir(path)?
            .filter_map(core::result::Result::ok)
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let entry_path = entry.path();
                let is_dir = entry_path.is_dir();
                DirEntryInfo {
                    path: entry_path,
                    file_name: name,
                    is_dir,
                }
            })
            .collect();
        entries.sort_by(|left, right| left.file_name.cmp(&right.file_name));
        Ok(entries)
    }

    /// Creates a new [`TempWorkspace`] inside `self.temp_parent`.
    ///
    /// # Returns
    ///
    /// Returns a fresh [`TempWorkspace`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if creating the temporary directory fails.
    fn create_temp_dir(&self) -> Result<TempWorkspace> {
        TempWorkspace::new_in(&self.temp_parent)
    }
}

/// Mutable internal state for [`InMemoryFileSystem`].
#[derive(Debug, Default)]
struct InMemoryState {
    /// Virtual file map from path to raw bytes.
    files: BTreeMap<PathBuf, Vec<u8>>,
    /// Virtual directory set.
    dirs: BTreeSet<PathBuf>,
    /// Monotonic counter for allocating distinct virtual temp directories.
    temp_counter: u64,
    /// Optional countdown `(remaining_ok_ops, error_message)` for deterministic error injection.
    scheduled_error: Option<(usize, String)>,
}

/// Deterministic in-memory [`FileSystem`] supporting error injection for unit testing.
#[derive(Debug, Default)]
pub struct InMemoryFileSystem {
    /// Synchronized virtual filesystem state.
    state: Mutex<InMemoryState>,
}

impl InMemoryFileSystem {
    /// Constructs an empty [`InMemoryFileSystem`].
    ///
    /// # Returns
    ///
    /// Returns a new [`InMemoryFileSystem`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Arms a one-shot simulated `std::io::Error` returned by the next fallible operation.
    ///
    /// # Arguments
    ///
    /// * `message` - Diagnostic message attached to the simulated [`Error::Io`].
    pub fn fail_next_operation(&self, message: impl Into<String>) {
        self.fail_after_operations(0, message);
    }

    /// Schedules a simulated `std::io::Error` after `ok_operations` fallible operations succeed.
    ///
    /// # Arguments
    ///
    /// * `ok_operations` - Number of fallible operations to allow before returning an error (`0` fails immediately).
    /// * `message` - Diagnostic message attached to the simulated [`Error::Io`].
    pub fn fail_after_operations(&self, ok_operations: usize, message: impl Into<String>) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.scheduled_error = Some((ok_operations, message.into()));
    }

    /// Acquires the internal lock and advances or triggers any scheduled simulated I/O error.
    ///
    /// # Returns
    ///
    /// Returns the locked [`InMemoryState`] guard when no simulated error triggers on this call.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] when a scheduled error reaches zero remaining operations.
    fn lock_checked(&self) -> Result<std::sync::MutexGuard<'_, InMemoryState>> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((remaining, msg)) = guard.scheduled_error.take() {
            if remaining == 0 {
                return Err(Error::Io(std::io::Error::other(msg)));
            }
            guard.scheduled_error = Some((remaining - 1, msg));
        }
        Ok(guard)
    }

    /// Registers `maybe_dir` and all of its non-empty ancestor paths inside `dirs`.
    ///
    /// # Arguments
    ///
    /// * `dirs` - Mutable set of virtual directories.
    /// * `maybe_dir` - Optional starting directory path whose ancestors should be recorded.
    fn insert_dir_chain(dirs: &mut BTreeSet<PathBuf>, maybe_dir: Option<&Path>) {
        let mut cursor = maybe_dir;
        while let Some(current) = cursor {
            if current.as_os_str().is_empty() {
                break;
            }
            dirs.insert(current.to_path_buf());
            cursor = current.parent();
        }
    }
}

impl FileSystem for InMemoryFileSystem {
    /// Reads raw bytes from the virtual file table.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual file path to read.
    ///
    /// # Returns
    ///
    /// Returns the stored raw byte vector.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if missing or if a simulated failure was armed.
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>> {
        let guard = self.lock_checked()?;
        guard.files.get(path).cloned().ok_or_else(|| {
            Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "not found",
            ))
        })
    }

    /// Reads UTF-8 text from the virtual file table.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual file path to read.
    ///
    /// # Returns
    ///
    /// Returns the decoded UTF-8 file content.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if missing/queued-error or [`Error::Utf8`] if invalid UTF-8.
    fn read_to_string(&self, path: &Path) -> Result<String> {
        let bytes = self.read_bytes(path)?;
        String::from_utf8(bytes).map_err(Error::from)
    }

    /// Writes `content` into the virtual file table and records parent directories.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual file path.
    /// * `content` - Raw byte slice to store.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on success.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if a simulated failure was armed.
    fn write_bytes(&self, path: &Path, content: &[u8]) -> Result<()> {
        let mut guard = self.lock_checked()?;
        Self::insert_dir_chain(&mut guard.dirs, path.parent());
        guard.files.insert(path.to_path_buf(), content.to_vec());
        drop(guard);
        Ok(())
    }

    /// Records `path` and its ancestors in the virtual directory set.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual directory path to create.
    ///
    /// # Returns
    ///
    /// Returns `Ok(())` on success.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if a simulated failure was armed.
    fn create_dir_all(&self, path: &Path) -> Result<()> {
        let mut guard = self.lock_checked()?;
        Self::insert_dir_chain(&mut guard.dirs, Some(path));
        drop(guard);
        Ok(())
    }

    /// Looks up the byte length of `path` in the virtual file table.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    ///
    /// Returns [`ByteSize`] of the stored byte vector.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `path` is missing or a simulated failure was armed.
    fn file_size(&self, path: &Path) -> Result<ByteSize> {
        let len = {
            let guard = self.lock_checked()?;
            guard
                .files
                .get(path)
                .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "file not found"))?
                .len() as u64
        };
        Ok(ByteSize::new(len))
    }

    /// Checks whether `path` exists as either a virtual file or directory.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual path to check.
    ///
    /// # Returns
    ///
    /// Returns `true` if `path` is present.
    fn exists(&self, path: &Path) -> bool {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.files.contains_key(path) || guard.dirs.contains(path)
    }

    /// Checks whether `path` is recorded in the virtual directory set.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual directory path to check.
    ///
    /// # Returns
    ///
    /// Returns `true` if `path` is a virtual directory.
    fn is_dir(&self, path: &Path) -> bool {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.dirs.contains(path)
    }

    /// Enumerates direct child files and subdirectories of `path`.
    ///
    /// # Arguments
    ///
    /// * `path` - Virtual directory path to inspect.
    ///
    /// # Returns
    ///
    /// Returns sorted [`DirEntryInfo`] entries directly beneath `path`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if `path` is not a virtual directory or a simulated error was armed.
    fn read_dir_entries(&self, path: &Path) -> Result<Vec<DirEntryInfo>> {
        let guard = self.lock_checked()?;
        if !guard.dirs.contains(path) {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "directory not found",
            )));
        }
        let mut by_name: BTreeMap<String, DirEntryInfo> = BTreeMap::new();
        for dir_path in &guard.dirs {
            if dir_path.parent() == Some(path) {
                let name = dir_path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                by_name.insert(
                    name.clone(),
                    DirEntryInfo {
                        path: dir_path.clone(),
                        file_name: name,
                        is_dir: true,
                    },
                );
            }
        }
        for file_path in guard.files.keys() {
            if file_path.parent() == Some(path) {
                let name = file_path
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                by_name.insert(
                    name.clone(),
                    DirEntryInfo {
                        path: file_path.clone(),
                        file_name: name,
                        is_dir: false,
                    },
                );
            }
        }
        drop(guard);
        Ok(by_name.into_values().collect())
    }

    /// Allocates a unique virtual temporary directory `/virtual-tmp/work-<n>`.
    ///
    /// # Returns
    ///
    /// Returns a virtual [`TempWorkspace`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Io`] if a simulated failure was armed.
    fn create_temp_dir(&self) -> Result<TempWorkspace> {
        let mut guard = self.lock_checked()?;
        guard.temp_counter += 1;
        let path = PathBuf::from(format!("/virtual-tmp/work-{}", guard.temp_counter));
        Self::insert_dir_chain(&mut guard.dirs, Some(&path));
        drop(guard);
        Ok(TempWorkspace::virtual_dir(path))
    }
}
