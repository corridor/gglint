//! The files git tracks, read straight from git's index file instead of from `git ls-files`.
//! Starting git costs more than reading the index of a large repository, and the full scan of
//! `gglint secrets` only needs the list of names. Anything this doesn't read exactly as git
//! does, it gives up on, and the caller runs git instead: a split or sparse index, an object
//! format other than SHA-1, or `GIT_DIR` and its kin set in the environment.
//!
//! The format: <https://git-scm.com/docs/index-format>.

use std::path::{Path, PathBuf};

/// The size of an entry before its name: stat data, mode, sizes, a SHA-1 and the flags.
const ENTRY_FIXED: usize = 62;
/// A directory's mode, which only a sparse index has an entry for.
const DIRECTORY_MODE: u32 = 0o040000;

/// The working tree that holds `root`, and the git directory of that working tree.
fn repository(root: &Path) -> Option<(PathBuf, PathBuf)> {
    let root = root.canonicalize().ok()?;
    root.ancestors().find_map(|top| {
        let dot_git = top.join(".git");
        if dot_git.is_dir() {
            return Some((top.to_path_buf(), dot_git));
        }
        // A linked worktree or a submodule: `.git` is a file naming the git directory.
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let gitdir = text.strip_prefix("gitdir: ")?.trim_end();
        Some((top.to_path_buf(), top.join(gitdir)))
    })
}

/// Whether the repository's objects are named by SHA-1, the length an entry is read with.
fn uses_sha1(gitdir: &Path) -> bool {
    // A linked worktree keeps its config in the main git directory.
    let common = std::fs::read_to_string(gitdir.join("commondir"))
        .map(|common| gitdir.join(common.trim_end()))
        .unwrap_or_else(|_| gitdir.to_path_buf());
    std::fs::read_to_string(common.join("config"))
        .map(|config| !config.to_ascii_lowercase().contains("objectformat"))
        .unwrap_or(false)
}

/// Reads a big-endian `u32` at `at`.
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// Reads git's variable-length offset at `at`, as index version 4 writes how much of the
/// previous name to drop. Returns it and where it ends.
fn varint_at(bytes: &[u8], mut at: usize) -> Option<(usize, usize)> {
    let mut byte = *bytes.get(at)?;
    at += 1;
    let mut value = usize::from(byte & 0x7f);
    while byte & 0x80 != 0 {
        byte = *bytes.get(at)?;
        at += 1;
        value = value.checked_add(1)?.checked_shl(7)? | usize::from(byte & 0x7f);
    }
    Some((value, at))
}

/// Calls `each` with the name of every entry in an index file, as git stores it: from the
/// top of the working tree. A name with a merge conflict, which has an entry for each side,
/// comes once, as git lists it. `None` for an index this module doesn't read.
fn for_each_name(index: &[u8], mut each: impl FnMut(&[u8])) -> Option<()> {
    if index.get(..4)? != b"DIRC" {
        return None;
    }
    let version = u32_at(index, 4)?;
    if !(2..=4).contains(&version) {
        return None;
    }
    let count = usize::try_from(u32_at(index, 8)?).ok()?;
    // Version 4 writes each name as a change to the one before, so it's built here.
    let mut name: Vec<u8> = Vec::new();
    let mut previous: Vec<u8> = Vec::new();
    let mut at = 12;
    for _ in 0..count {
        let start = at;
        if u32_at(index, start + 24)? == DIRECTORY_MODE {
            return None;
        }
        let flags = u16::from_be_bytes(index.get(start + 60..start + 62)?.try_into().ok()?);
        at = start + ENTRY_FIXED + if flags & 0x4000 != 0 { 2 } else { 0 };
        let current: &[u8] = if version == 4 {
            let (drop, after) = varint_at(index, at)?;
            let end = after + memchr::memchr(0, index.get(after..)?)?;
            name.truncate(name.len().checked_sub(drop)?);
            name.extend_from_slice(&index[after..end]);
            at = end + 1;
            &name
        } else {
            let end = at + memchr::memchr(0, index.get(at..)?)?;
            let current = &index[at..end];
            // Padded with NULs to a multiple of 8 bytes, at least one.
            at = start + ((end - start + 8) & !7);
            current
        };
        if current != previous.as_slice() {
            each(current);
            previous.clear();
            previous.extend_from_slice(current);
        }
    }
    // The extensions after the entries: a split index keeps its entries in another file, and
    // a sparse index leaves out whole folders.
    let checksum = index.len().checked_sub(20)?;
    while at + 8 <= checksum {
        let signature = index.get(at..at + 4)?;
        if signature == b"link" || signature == b"sdir" {
            return None;
        }
        at += 8 + usize::try_from(u32_at(index, at + 4)?).ok()?;
    }
    Some(())
}

/// The files git tracks under `root` that `keep` accepts, relative to `root` and written with
/// `/`, as `git ls-files` lists them. `None` where git should be asked instead.
pub fn tracked_files(root: &Path, keep: impl Fn(&str) -> bool) -> Option<Vec<String>> {
    let overridden = ["GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE", "GIT_COMMON_DIR"];
    if overridden.iter().any(|name| std::env::var_os(name).is_some()) {
        return None;
    }
    let (top, gitdir) = repository(root)?;
    if !uses_sha1(&gitdir) {
        return None;
    }
    let index = std::fs::read(gitdir.join("index")).ok()?;
    let below = root.canonicalize().ok()?;
    let prefix = below.strip_prefix(&top).ok()?.to_str()?.replace('\\', "/");
    let prefix = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}/")
    };
    let mut kept = Vec::new();
    for_each_name(&index, |name| {
        if let Some(relative) = std::str::from_utf8(name)
            .ok()
            .and_then(|name| name.strip_prefix(prefix.as_str()))
            && keep(relative)
        {
            kept.push(relative.to_string());
        }
    })?;
    Some(kept)
}
