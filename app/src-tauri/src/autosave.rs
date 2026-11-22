use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc,
    },
};

use showcore::Project;

pub struct Snapshot {
    destination: PathBuf,
    project: Option<Project>,
    base: Option<String>,
    sequence: u64,
}

type SaveResult = Result<Option<PathBuf>, String>;

struct Job {
    snapshot: Snapshot,
    completion: Option<mpsc::Sender<SaveResult>>,
}

#[derive(Clone)]
pub struct AutosaveWorker {
    jobs: mpsc::Sender<Job>,
    sequence: Arc<AtomicU64>,
    periodic_pending: Arc<AtomicBool>,
}

impl AutosaveWorker {
    pub fn start() -> std::io::Result<Self> {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let periodic_pending = Arc::new(AtomicBool::new(false));
        let pending = periodic_pending.clone();
        std::thread::Builder::new().name("project-autosave".into()).spawn(move || {
            let mut latest = HashMap::new();
            while let Ok(Job { snapshot, completion }) = receiver.recv() {
                let Snapshot { destination, project, sequence, base } = snapshot;
                let last = latest.entry(destination.clone()).or_insert(0);
                // A command can submit a later snapshot before a tick that already
                // cloned an older one. Never let that older mirror replace it.
                let result = if sequence <= *last {
                    Ok(None)
                } else {
                    *last = sequence;
                    match project {
                        Some(project) => showcore::persist::write_autosave_based_on(
                            &destination, &project, base.as_deref(),
                        ).map(Some).map_err(|error| error.to_string()),
                        None => showcore::persist::discard_autosave(&destination)
                            .map(|()| None).map_err(|error| error.to_string()),
                    }
                };
                if let Some(complete) = completion {
                    let _ = complete.send(result);
                } else {
                    if let Err(error) = result { eprintln!("Autosave: {error}"); }
                    pending.store(false, Ordering::Release);
                }
            }
        })?;
        Ok(Self { jobs, sequence: Arc::new(AtomicU64::new(0)), periodic_pending })
    }

    /// Create snapshots in the order of the project mutex's revisions.
    pub fn snapshot(&self, destination: PathBuf, project: &Project, base: Option<&str>) -> Snapshot {
        self.snapshot_job(destination, Some(project.clone()), base.map(str::to_owned))
    }

    pub fn discard(&self, destination: PathBuf) -> Snapshot {
        self.snapshot_job(destination, None, None)
    }

    fn snapshot_job(&self, destination: PathBuf, project: Option<Project>, base: Option<String>) -> Snapshot {
        Snapshot { destination, project, base, sequence: self.sequence.fetch_add(1, Ordering::Relaxed) + 1 }
    }

    pub fn reserve_periodic(&self) -> bool {
        self.periodic_pending.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed).is_ok()
    }

    pub fn release_periodic(&self) {
        self.periodic_pending.store(false, Ordering::Release);
    }

    pub fn enqueue_periodic(&self, snapshot: Snapshot) {
        if self.jobs.send(Job { snapshot, completion: None }).is_err() {
            self.release_periodic();
        }
    }

    /// For explicit save/quit only. The caller has already released the project lock.
    pub fn write_and_wait(&self, snapshot: Snapshot) -> SaveResult {
        let (tx, rx) = mpsc::channel();
        self.jobs.send(Job { snapshot, completion: Some(tx) })
            .map_err(|_| "Autosave worker stopped".to_owned())?;
        rx.recv().map_err(|_| "Autosave worker stopped".to_owned())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn b16_discarding_a_saved_scratch_ignores_late_older_writes() {
        let worker = AutosaveWorker::start().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().to_owned();
        let older = worker.snapshot(path.clone(), &Project::new("older"), None);
        let current = worker.snapshot(path.clone(), &Project::new("current"), None);
        worker.write_and_wait(current).unwrap();
        worker.write_and_wait(worker.discard(path.clone())).unwrap();
        worker.write_and_wait(older).unwrap();
        assert!(!showcore::persist::autosave_is_newer(&path));
    }

    #[test]
    fn b07_a_late_older_snapshot_cannot_overwrite_the_latest_autosave() {
        let worker = AutosaveWorker::start().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_owned();
        let older = worker.snapshot(path.clone(), &Project::new("older"), None);
        let newer = worker.snapshot(path.clone(), &Project::new("newer"), None);
        assert!(worker.reserve_periodic());
        assert!(!worker.reserve_periodic(), "do not stack periodic writes");
        worker.enqueue_periodic(newer);
        assert!(worker.write_and_wait(older).unwrap().is_none());
        assert_eq!(showcore::persist::recover_autosave(&path).unwrap().project.name, "newer");
        assert!(worker.reserve_periodic());
    }
}
