//! Same-directory, durable file replacement for project data and exports.

use anyhow::{Context as _, Result};
use std::{fs, io::Write as _, path::Path};

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Store application-owned state, creating its parent directory if necessary.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = parent(path);
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    export(path, bytes)
}

/// Commit to an existing destination directory without creating it.
pub fn export(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = parent(path);
    let mut staging = tempfile::NamedTempFile::new_in(dir)
        .with_context(|| format!("stage beside {}", path.display()))?;
    staging
        .write_all(bytes)
        .with_context(|| format!("write staging file for {}", path.display()))?;
    staging
        .as_file()
        .sync_all()
        .with_context(|| format!("sync staging file for {}", path.display()))?;
    let _file = staging
        .persist(path)
        .with_context(|| format!("replace {}", path.display()))?;
    #[cfg(unix)]
    fs::File::open(dir)
        .with_context(|| format!("open {}", dir.display()))?
        .sync_all()
        .with_context(|| format!("sync {}", dir.display()))?;
    Ok(())
}
