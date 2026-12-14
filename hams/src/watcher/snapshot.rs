//! Deterministic directory snapshot hashing for mounted Kubernetes Secret volumes.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::WatcherError;

/// Computes a deterministic SHA-256 digest and logical file count for `watch_dir`.
///
/// Behavior:
/// - Follows symlinks (such as Kubernetes projected volume symlinks pointing into `..data`).
/// - Skips any entry whose name starts with `".."` (Kubernetes internal `..data`, `..data_tmp`,
///   and `..YYYY_MM_DD_*` housekeeping entries) so only logical mounted files are hashed.
/// - Guards against symlink cycles using canonicalized directory paths and `max_walk_depth`.
/// - Trims leading/trailing ASCII whitespace on each file's bytes before hashing so trailing
///   newlines do not trigger spurious digest changes.
/// - Retries once after `transient_retry_delay` if a transient `NotFound` error occurs mid-rotation.
pub(crate) fn compute_directory_digest(
    watch_dir: &Path,
    max_walk_depth: usize,
    transient_retry_delay: Duration,
) -> Result<([u8; 32], usize), WatcherError> {
    match scan_once(watch_dir, max_walk_depth) {
        Ok(res) => Ok(res),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            thread::sleep(transient_retry_delay);
            scan_once(watch_dir, max_walk_depth).map_err(|source| WatcherError::ScanFailed {
                path: watch_dir.to_path_buf(),
                source,
            })
        }
        Err(source) => Err(WatcherError::ScanFailed {
            path: watch_dir.to_path_buf(),
            source,
        }),
    }
}

fn scan_once(watch_dir: &Path, max_walk_depth: usize) -> Result<([u8; 32], usize), io::Error> {
    let root_canon = fs::canonicalize(watch_dir)?;
    let mut visited_dirs = HashSet::new();
    visited_dirs.insert(root_canon);

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    walk_dir(
        watch_dir,
        "",
        0,
        max_walk_depth,
        &mut visited_dirs,
        &mut files,
    )?;

    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = Sha256::new();
    for (rel_path, raw_bytes) in &files {
        hasher.update(rel_path.as_bytes());
        hasher.update(b"\0");
        hasher.update(raw_bytes.trim_ascii());
        hasher.update(b"\0");
    }

    let digest: [u8; 32] = hasher.finalize().into();
    Ok((digest, files.len()))
}

fn walk_dir(
    current_dir: &Path,
    rel_prefix: &str,
    depth: usize,
    max_walk_depth: usize,
    visited_dirs: &mut HashSet<PathBuf>,
    files: &mut Vec<(String, Vec<u8>)>,
) -> Result<(), io::Error> {
    if depth > max_walk_depth {
        return Ok(());
    }

    for entry_res in fs::read_dir(current_dir)? {
        let entry = entry_res?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();

        // Skip Kubernetes internal atomic-swap bookkeeping entries (`..data`, `..data_tmp`, `..2026_*`).
        if name.starts_with("..") {
            continue;
        }

        let rel_path = if rel_prefix.is_empty() {
            name.into_owned()
        } else {
            format!("{rel_prefix}/{name}")
        };

        let entry_path = entry.path();
        // `fs::metadata` follows symlinks (required for `persistence -> ..data/persistence`).
        let metadata = fs::metadata(&entry_path)?;

        if metadata.is_dir() {
            let canon = fs::canonicalize(&entry_path)?;
            if visited_dirs.insert(canon) {
                walk_dir(
                    &entry_path,
                    &rel_path,
                    depth + 1,
                    max_walk_depth,
                    visited_dirs,
                    files,
                )?;
            }
        } else if metadata.is_file() {
            let bytes = fs::read(&entry_path)?;
            files.push((rel_path, bytes));
        }
    }

    Ok(())
}

/// Formats the first 4 bytes (8 lowercase hex characters) of a SHA-256 digest for safe logging.
pub(crate) fn format_digest_prefix(digest: &[u8; 32]) -> String {
    format!(
        "{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3]
    )
}
