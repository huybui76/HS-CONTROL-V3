use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone)]
pub(super) struct SessionFiles(PathBuf);

impl SessionFiles {
    pub(super) fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    pub(super) fn scratch(&self) -> PathBuf {
        self.0.join("Recovery").join("Untitled.showproj")
    }

    fn recent_file(&self) -> PathBuf {
        self.0.join("last-project.json")
    }

    pub(super) fn remembered_at(&self) -> Option<SystemTime> {
        self.recent_file().metadata().ok()?.modified().ok()
    }

    pub(super) fn remember(&self, path: &Path) -> io::Result<()> {
        let path = path.canonicalize()?;
        std::fs::create_dir_all(&self.0)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        serde_json::to_writer(file.as_file_mut(), &path)?;
        file.flush()?;
        file.as_file().sync_all()?;
        file.persist(self.recent_file()).map_err(|e| e.error)?;
        #[cfg(unix)]
        std::fs::File::open(&self.0)?.sync_all()?;
        Ok(())
    }

    pub(super) fn reopen(&self) -> Result<Option<(PathBuf, showcore::Project)>, String> {
        let data = match std::fs::read(self.recent_file()) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let path: PathBuf = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        showcore::load_package(&path)
            .map(|loaded| Some((path, loaded.project)))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fresh_session_reopens_the_latest_named_save_without_promoting_its_autosave() {
        let directory = tempfile::tempdir().unwrap();
        let session = SessionFiles::new(directory.path().join("App Data"));
        let first = directory.path().join("First.showproj");
        let last = directory.path().join("Latest.showproj");
        let project = showcore::Project::new("Latest");

        assert!(session.reopen().unwrap().is_none());
        showcore::save_package(&first, &showcore::Project::new("First")).unwrap();
        showcore::save_package(&last, &project).unwrap();
        session.remember(&first).unwrap();
        session.remember(&last).unwrap();
        showcore::persist::write_autosave(&last, &showcore::Project::new("Uncommitted edit"))
            .unwrap();

        let restarted = SessionFiles::new(directory.path().join("App Data"));
        let (path, loaded) = restarted.reopen().unwrap().unwrap();
        assert_eq!(path, last.canonicalize().unwrap());
        assert_eq!(loaded, project);
        assert!(showcore::persist::autosave_is_newer(&path));
    }

    #[test]
    fn an_unavailable_last_project_leaves_a_recovery_location() {
        let directory = tempfile::tempdir().unwrap();
        let session = SessionFiles::new(directory.path().join("App Data"));
        let path = directory.path().join("Moved.showproj");
        showcore::save_package(&path, &showcore::Project::new("Moved")).unwrap();
        session.remember(&path).unwrap();
        std::fs::rename(&path, directory.path().join("Renamed.showproj")).unwrap();
        assert!(session.reopen().is_err());

        let scratch = session.scratch();
        showcore::persist::write_autosave(&scratch, &showcore::Project::new("Draft")).unwrap();
        assert_eq!(
            showcore::persist::recover_autosave(&scratch)
                .unwrap()
                .project
                .name,
            "Draft"
        );
    }
}
