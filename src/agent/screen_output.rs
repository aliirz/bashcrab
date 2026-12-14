//! Retained screen copies: private files, with a fixed seven-day lifetime.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const RETENTION: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Default)]
pub(super) struct ScreenOutputStore {
    directory: Option<PathBuf>,
}

impl ScreenOutputStore {
    pub(super) fn new() -> Self {
        let directory = crate::global_config::global_config_dir().join("screen-output");
        Self {
            directory: prepare(&directory, SystemTime::now())
                .ok()
                .map(|()| directory),
        }
    }

    pub(super) fn save(&mut self, output: &str) -> std::io::Result<PathBuf> {
        let directory = match &self.directory {
            Some(directory) => directory,
            None => {
                let directory = crate::global_config::global_config_dir().join("screen-output");
                prepare(&directory, SystemTime::now())?;
                self.directory.insert(directory)
            }
        };
        let mut file = tempfile::Builder::new()
            .prefix("output-")
            .tempfile_in(directory)?;
        file.write_all(output.as_bytes())?;
        file.flush()?;
        // NamedTempFile is private (0600). Keep the advertised pointer usable
        // after exit; a later UI prunes it once it is older than RETENTION.
        file.into_temp_path().keep().map_err(|error| error.error)
    }
}

fn prepare(directory: &Path, now: SystemTime) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(directory)?;
    if !std::fs::symlink_metadata(directory)?.is_dir() {
        return Err(std::io::Error::other("screen-output must be a directory"));
    }
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_name().to_string_lossy().starts_with("output-") {
            continue;
        }
        let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if metadata.is_file()
            && metadata
                .modified()
                .ok()
                .and_then(|time| now.duration_since(time).ok())
                .is_some_and(|age| age > RETENTION)
        {
            // Another process may already have pruned it; never follow links
            // or recursively delete directories (including model paging data).
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prunes_only_expired_screen_files_and_keeps_recent_copies() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("screen-output");
        let now = SystemTime::now();
        prepare(&directory, now).unwrap();
        let old = directory.join("output-old");
        let recent = directory.join("output-recent");
        let unrelated = directory.join("other");
        for path in [&old, &recent, &unrelated] {
            std::fs::write(path, "bytes").unwrap();
        }
        let times =
            std::fs::FileTimes::new().set_modified(now - RETENTION - Duration::from_secs(1));
        for path in [&old, &unrelated] {
            std::fs::File::open(path).unwrap().set_times(times).unwrap();
        }
        let subdirectory = directory.join("output-directory");
        std::fs::create_dir(&subdirectory).unwrap();
        prepare(&directory, now).unwrap();
        assert!(!old.exists());
        assert!(recent.exists());
        assert!(unrelated.exists());
        assert!(subdirectory.exists());
        let mut store = ScreenOutputStore {
            directory: Some(directory),
        };
        let path = store.save("full bytes\n").unwrap();
        drop(store);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "full bytes\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
