//! In-memory undo for individual, fully captured local modifications.
//! IDs never change when an older entry is restored or evicted.
use super::change_diff::{sanitize_terminal_text, ChangeSnapshot, SnapshotEntry};
use std::{
    collections::VecDeque,
    io,
    path::{Component, Path, PathBuf},
};

const CAPACITY: usize = 32;
const MAX_FILE: usize = 128 * 1024;

#[derive(Default)]
pub(super) struct Undo {
    next: usize,
    entries: VecDeque<Edit>,
}

struct Edit {
    id: usize,
    root: PathBuf,
    path: PathBuf,
    before: String,
    after: String,
}

fn exact(entry: &SnapshotEntry) -> bool {
    entry.existed && entry.verbatim && entry.bytes <= MAX_FILE && entry.text.len() == entry.bytes
}

fn safe(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|s| !s.is_empty() && !s.contains('\n') && sanitize_terminal_text(s) == s)
        && path.components().all(
            |part| matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")),
        )
}

impl Undo {
    pub(super) fn capture(&mut self, before: &ChangeSnapshot, after: &ChangeSnapshot) {
        if before.root != after.root
            || !before.root.is_absolute()
            || before.stats.timed_out
            || after.stats.timed_out
            || before.stats.incomplete
            || after.stats.incomplete
        {
            return;
        }
        for (path, old) in &before.entries {
            let Some(new) = after.entries.get(path) else {
                continue;
            };
            if old.text == new.text || !exact(old) || !exact(new) || !safe(path) {
                continue;
            }
            let Some(id) = self.next.checked_add(1) else {
                return;
            };
            self.next = id;
            if self.entries.len() == CAPACITY {
                self.entries.pop_front();
            }
            self.entries.push_back(Edit {
                id,
                root: before.root.clone(),
                path: path.clone(),
                before: old.text.clone(),
                after: new.text.clone(),
            });
        }
    }

    pub(super) fn list(&self) -> String {
        if self.entries.is_empty() {
            return "No restorable modifications.".into();
        }
        self.entries
            .iter()
            .rev()
            .map(|edit| format!("  {}  {}", edit.id, edit.label()))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn label(&self, id: usize) -> Option<String> {
        self.entries.iter().find(|e| e.id == id).map(Edit::label)
    }
    pub(super) fn restore(&mut self, id: usize) -> Result<String, String> {
        let pos = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or("Unknown or expired edit ID")?;
        let edit = &self.entries[pos];
        let label = edit.label();
        replace(edit).map_err(|err| format!("Cannot restore {label} — {err}"))?;
        self.entries.remove(pos);
        Ok(format!("Restored {label}"))
    }
}

impl Edit {
    fn label(&self) -> String {
        sanitize_terminal_text(&self.path.to_string_lossy()).replace('\n', "?")
    }
}

#[cfg(not(unix))]
fn replace(_: &Edit) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Safe restore requires Unix",
    ))
}

#[cfg(unix)]
fn replace(edit: &Edit) -> io::Result<()> {
    use nix::libc;
    use std::{
        ffi::{CStr, CString},
        fs::File,
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
    };

    // All paths after "/" are single components resolved against pinned
    // directory descriptors. Never follow a replaced parent or leaf symlink.
    fn open(dir: &File, name: &CStr, flags: i32) -> io::Result<File> {
        // SAFETY: valid descriptor and NUL-terminated component. New files
        // start private, with permissions applied only after a complete write.
        let fd = unsafe {
            libc::openat(
                dir.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY,
                0o600 as libc::c_int,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openat returns a fresh descriptor owned by this File.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    let path = edit.root.join(&edit.path);
    let mut dir = File::open("/")?;
    for part in path
        .parent()
        .ok_or(io::ErrorKind::InvalidInput)?
        .components()
    {
        let name = match part {
            Component::RootDir => continue,
            Component::Normal(name) => CString::new(name.as_bytes())?,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        dir = open(&dir, &name, libc::O_DIRECTORY | libc::O_RDONLY)?;
    }
    let name = CString::new(
        path.file_name()
            .ok_or(io::ErrorKind::InvalidInput)?
            .as_bytes(),
    )?;
    let check = || -> io::Result<_> {
        let src = open(&dir, &name, libc::O_RDONLY)?;
        let stat = src.metadata()?;
        if !stat.is_file() || stat.nlink() != 1 || stat.mode() & 0o7000 != 0 {
            return Err(io::Error::other("requires a regular, unshared file"));
        }
        let mut bytes = Vec::new();
        src.take(MAX_FILE as u64 + 1).read_to_end(&mut bytes)?;
        if bytes != edit.after.as_bytes() {
            return Err(io::Error::other("file changed since this edit"));
        }
        Ok(stat)
    };
    let original = check()?;
    let temp = CString::new(format!(".bashcrab-{}", uuid::Uuid::new_v4()))?;
    let mut dst = open(&dir, &temp, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL)?;
    let result = (|| {
        let staged = dst.metadata()?;
        if staged.uid() != original.uid() || staged.gid() != original.gid() {
            return Err(io::Error::other("cannot preserve file ownership"));
        }
        dst.write_all(edit.before.as_bytes())?;
        dst.set_permissions(original.permissions())?;
        dst.sync_all()?;
        let current = check()?;
        if current.ino() != original.ino()
            || current.dev() != original.dev()
            || current.mode() != original.mode()
            || current.uid() != original.uid()
            || current.gid() != original.gid()
        {
            return Err(io::Error::other("file replaced during restore"));
        }
        let candidate = open(&dir, &temp, libc::O_RDONLY)?.metadata()?;
        if candidate.ino() != staged.ino()
            || candidate.dev() != staged.dev()
            || candidate.nlink() != 1
        {
            return Err(io::Error::other("staged file replaced during restore"));
        }
        // SAFETY: both names are single components within the pinned parent.
        if unsafe {
            libc::renameat(
                dir.as_raw_fd(),
                temp.as_ptr(),
                dir.as_raw_fd(),
                name.as_ptr(),
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if result.is_err() {
        // SAFETY: only remove the temporary name created in this directory.
        unsafe {
            libc::unlinkat(dir.as_raw_fd(), temp.as_ptr(), 0);
        }
    }
    result
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, PermissionsExt},
    };

    fn snapshot(root: &Path, path: &str, text: &str) -> ChangeSnapshot {
        ChangeSnapshot {
            root: root.canonicalize().unwrap(),
            entries: [(
                PathBuf::from(path),
                SnapshotEntry {
                    text: text.into(),
                    bytes: text.len(),
                    existed: true,
                    verbatim: true,
                },
            )]
            .into(),
            skipped: Default::default(),
            stats: Default::default(),
        }
    }

    #[test]
    fn selective_restore_checks_current_bytes_and_preserves_mode() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("script");
        fs::write(&path, "later").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o751)).unwrap();
        let mut undo = Undo::default();
        undo.capture(
            &snapshot(root.path(), "script", "prior\n"),
            &snapshot(root.path(), "script", "new\n"),
        );
        assert!(undo.list().contains("script"));
        assert!(undo.restore(1).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"later");
        fs::write(&path, "new\n").unwrap();
        undo.restore(1).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"prior\n");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o751
        );
        assert!(undo.restore(1).is_err());
    }

    #[test]
    fn later_edit_must_be_restored_first() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("example");
        fs::write(&path, "three").unwrap();
        let mut undo = Undo::default();
        let snap = |v| snapshot(root.path(), "example", v);
        undo.capture(&snap("one"), &snap("two"));
        undo.capture(&snap("two"), &snap("three"));
        assert!(undo.restore(1).is_err());
        undo.restore(2).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
        undo.restore(1).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one");
    }

    #[test]
    fn links_and_escapes_are_never_written() {
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let original = other.path().join("source");
        fs::write(&original, "new").unwrap();
        symlink(&original, root.path().join("leaf")).unwrap();
        symlink(other.path(), root.path().join("parent")).unwrap();
        fs::hard_link(&original, root.path().join("linked")).unwrap();
        for path in [
            "leaf",
            "parent/source",
            "../outside",
            "/absolute",
            "linked",
            ".git/config",
        ] {
            let mut undo = Undo::default();
            undo.capture(
                &snapshot(root.path(), path, "old"),
                &snapshot(root.path(), path, "new"),
            );
            assert!(undo.restore(1).is_err(), "{path}");
        }
        assert_eq!(fs::read(&original).unwrap(), b"new");
    }

    #[test]
    fn incomplete_and_evicted_entries_are_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let mut old = snapshot(root.path(), "a", "old");
        let new = snapshot(root.path(), "a", "new");
        let mut undo = Undo::default();
        old.entries.get_mut(Path::new("a")).unwrap().verbatim = false;
        undo.capture(&old, &new);
        assert!(undo.entries.is_empty());
        old.entries.get_mut(Path::new("a")).unwrap().verbatim = true;
        old.stats.incomplete = true;
        undo.capture(&old, &new);
        assert!(undo.entries.is_empty());
        old.stats.incomplete = false;
        for _ in 0..=CAPACITY {
            undo.capture(&old, &new);
        }
        assert_eq!(undo.entries.len(), CAPACITY);
        assert_eq!(undo.entries.front().unwrap().id, 2);
    }
}
