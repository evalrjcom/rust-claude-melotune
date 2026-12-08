//! Autosave and crash recovery (v1.1.0).
//!
//! Each running program owns one folder under the recovery root and holds a
//! lock on a file in it. A folder whose lock can be taken belongs to a program
//! that is gone; if it holds a recovery project, the next start offers it.

use crate::model::Project;
use crate::project;
use crate::wav::{self, Audio};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::SystemTime;

const PROJECT: &str = "recovery.mtp";
const ORIGIN: &str = "origin.txt";
const LOCK: &str = "lock";

/// Per-user folder for the program's own files, or `None` if there is no safe
/// place. A shared temporary folder is deliberately never used.
pub fn data_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")?.join("MeloTune")
    } else if cfg!(target_os = "macos") {
        var("HOME")?.join("Library/Application Support/MeloTune")
    } else {
        var("XDG_STATE_HOME").or_else(|| var("HOME").map(|h| h.join(".local/state")))?.join("melotune")
    };
    Some(base)
}

pub fn default_root() -> Option<PathBuf> {
    Some(data_dir()?.join("recovery"))
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    // Recordings are personal: no access for other users.
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

/// This program's recovery folder.
pub struct Autosave {
    dir: PathBuf,
    lock: Option<File>,
    /// Audio already copied here, so each take is written only once.
    copied: Vec<(Weak<Audio>, PathBuf)>,
    next: usize,
}

impl Autosave {
    pub fn create(root: &Path) -> io::Result<Autosave> {
        let nanos = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_nanos());
        let dir = root.join(format!("{}-{nanos}", std::process::id()));
        private_dir(&dir)?;
        let lock = File::create(dir.join(LOCK))?;
        lock.try_lock().map_err(|e| io::Error::other(e.to_string()))?;
        Ok(Autosave { dir, lock: Some(lock), copied: Vec::new(), next: 0 })
    }

    /// Writes the recovery copy. `origin` is the project file being edited.
    pub fn write(&mut self, current: &Project, origin: Option<&Path>) -> io::Result<()> {
        private_dir(&self.dir)?;
        // Paths are assigned on a clone: the live project must not change.
        let mut copy = current.clone();
        for t in &mut copy.tracks {
            if t.path.as_ref().is_some_and(|p| p.is_file()) {
                continue;
            }
            let known = self.copied.iter().find(|c| std::ptr::eq(c.0.as_ptr(), Arc::as_ptr(&t.audio)));
            let file = match known {
                Some((_, file)) if file.is_file() => file.clone(),
                _ => {
                    self.next += 1;
                    let file = self.dir.join(format!("take{}.wav", self.next));
                    wav::write(&file, &t.audio, wav::Depth::Float32)?;
                    self.copied.push((Arc::downgrade(&t.audio), file.clone()));
                    file
                }
            };
            t.path = Some(file);
        }
        // A path that is not valid text only loses the "Save" target.
        let origin = origin.and_then(Path::to_str).unwrap_or("");
        project::atomic_write(&self.dir.join(ORIGIN), |f| f.write_all(origin.as_bytes()))?;
        project::save(&mut copy, &self.dir.join(PROJECT))
    }

    /// Removes the recovery copy: the work is saved or was discarded on purpose.
    pub fn clear(&mut self) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        for e in entries.flatten().filter(|e| e.file_name() != LOCK) {
            let _ = fs::remove_file(e.path());
        }
        self.copied.clear();
    }
}

impl Drop for Autosave {
    /// A folder with nothing to recover is removed on a normal exit.
    fn drop(&mut self) {
        if !self.dir.join(PROJECT).exists() {
            drop(self.lock.take()); // Windows cannot delete an open file.
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

/// Unsaved work left behind by a program that did not exit normally.
pub struct Orphan {
    pub dir: PathBuf,
    pub when: SystemTime,
    /// Keeps other instances from offering the same folder meanwhile.
    _lock: File,
}

impl Orphan {
    pub fn project(&self) -> PathBuf {
        self.dir.join(PROJECT)
    }

    pub fn origin(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(self.dir.join(ORIGIN)).ok()?;
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    pub fn discard(self) {
        let dir = self.dir.clone();
        drop(self);
        let _ = fs::remove_dir_all(dir);
    }
}

/// Removes the folder of a long-gone program that had nothing to recover.
fn sweep(dir: &Path) {
    // Old folders only: a new one may not have taken its lock yet.
    let age = fs::metadata(dir).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
    if age.is_none_or(|a| a.as_secs() < 24 * 60 * 60) {
        return;
    }
    let Ok(lock) = File::options().write(true).open(dir.join(LOCK)) else { return };
    if lock.try_lock().is_ok() && fs::read_dir(dir).is_ok_and(|d| d.count() == 1) {
        drop(lock);
        let _ = fs::remove_file(dir.join(LOCK));
        // Not recursive, so nothing else can be lost.
        let _ = fs::remove_dir(dir);
    }
}

/// Recoverable folders, newest first.
pub fn orphans(root: &Path) -> Vec<Orphan> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut found: Vec<Orphan> = entries
        .flatten()
        // `file_type` does not follow links, so a planted link is ignored.
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| {
            let dir = e.path();
            if !dir.join(PROJECT).exists() {
                sweep(&dir);
            }
            let when = fs::metadata(dir.join(PROJECT)).ok()?.modified().ok()?;
            let lock = File::options().write(true).open(dir.join(LOCK)).ok()?;
            lock.try_lock().ok()?;
            Some(Orphan { dir, when, _lock: lock })
        })
        .collect();
    found.sort_by_key(|o| std::cmp::Reverse(o.when));
    found
}
