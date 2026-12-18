use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::models::{
    AcquiredImage, ImageFormat, Job, JobStatus, Profile, Projection, PublishedOutput, Settings,
    Source, SourceProgressStatus,
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("filesystem error: {0}")]
    Io(#[from] std::io::Error),
    #[error("database lock was poisoned")]
    LockPoisoned,
    #[error("invalid stored data: {0}")]
    Corrupt(String),
}

pub struct Store {
    root: PathBuf,
    connection: Mutex<Connection>,
}

impl Store {
    pub fn open(root: impl AsRef<Path>) -> Result<Self, StoreError> {
        let root = root.as_ref().to_path_buf();
        fs::create_dir_all(&root)?;
        let connection = Connection::open(root.join("manager.sqlite"))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS records (
                 kind TEXT NOT NULL,
                 id TEXT NOT NULL,
                 body TEXT NOT NULL,
                 PRIMARY KEY(kind,id)
             );",
        )?;
        let store = Self {
            root,
            connection: Mutex::new(connection),
        };
        store.initialize()?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn initialize(&self) -> Result<(), StoreError> {
        if self.get::<Settings>("settings", "main")?.is_none() {
            self.put("settings", "main", &Settings::default())?;
        }

        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        for mut job in self.list::<Job>("jobs")? {
            if matches!(job.status, JobStatus::Queued | JobStatus::Running) {
                job.status = JobStatus::Interrupted;
                job.finished_at = Some(now.clone());
                job.message = "Manager stopped before this job completed.".into();
                if let Some(sources) = &mut job.sources {
                    for source in sources {
                        if matches!(
                            source.status,
                            SourceProgressStatus::Waiting | SourceProgressStatus::Fetching
                        ) {
                            source.status = SourceProgressStatus::Skipped;
                            source.message =
                                Some("Manager stopped before this input was ready.".into());
                        }
                    }
                }
                self.put("jobs", &job.id, &job)?;
            }
        }

        if self.get::<bool>("meta", "seeded")? != Some(true) {
            self.seed()?;
        }
        self.remove_obsolete_placeholders()?;
        self.apply_elektro_handover()?;
        Ok(())
    }

    fn seed(&self) -> Result<(), StoreError> {
        for (id, name, projection) in [
            ("map", "Global map", Projection::Map),
            ("globe", "Pacific globe", Projection::Globe),
        ] {
            self.put(
                "profiles",
                id,
                &Profile {
                    id: id.into(),
                    name: name.into(),
                    enabled: false,
                    source_ids: Vec::new(),
                    optional_source_ids: Vec::new(),
                    projection,
                    longitude: 180.0,
                    resolution: 4.0,
                    format: ImageFormat::Jpg,
                    tolerance_minutes: 30,
                    underlay: "world.200412.3x21600x10800.jpg".into(),
                    brightness: 1.0,
                    saturation: 0.7,
                    tint: "1b3f66".into(),
                    haze: 0.6,
                },
            )?;
        }
        self.put("meta", "seeded", &true)
    }

    fn remove_obsolete_placeholders(&self) -> Result<(), StoreError> {
        const OBSOLETE: [&str; 5] = ["goes-east", "goes-west", "himawari", "meteosat", "iodc"];
        for source in self.list::<Source>("sources")? {
            if OBSOLETE.contains(&source.id.as_str())
                && !source.enabled
                && source.location.is_empty()
                && source.bucket.is_empty()
            {
                self.delete("sources", &source.id)?;
            }
        }
        for mut profile in self.list::<Profile>("profiles")? {
            let original_len = profile.source_ids.len();
            profile
                .source_ids
                .retain(|source_id| !OBSOLETE.contains(&source_id.as_str()));
            if profile.source_ids.len() != original_len {
                self.put("profiles", &profile.id, &profile)?;
            }
        }
        Ok(())
    }

    fn apply_elektro_handover(&self) -> Result<(), StoreError> {
        if self.get::<bool>("meta", "elektro-handover-2026")? == Some(true) {
            return Ok(());
        }
        self.delete("sources", "electro-l2")?;
        for mut profile in self.list::<Profile>("profiles")? {
            profile
                .source_ids
                .retain(|source_id| source_id != "electro-l2");
            profile
                .optional_source_ids
                .retain(|source_id| source_id != "electro-l2");
            self.put("profiles", &profile.id, &profile)?;
        }
        if let Some(mut replacement) = self.get::<Source>("sources", "electro-l3")? {
            if replacement.longitude == 76.0 {
                replacement.longitude = -14.5;
                replacement.validation = None;
                self.put("sources", &replacement.id, &replacement)?;
            }
        }
        self.put("meta", "elektro-handover-2026", &true)
    }

    pub fn settings(&self) -> Result<Settings, StoreError> {
        self.get("settings", "main")?
            .ok_or_else(|| StoreError::Corrupt("settings/main is missing".into()))
    }

    pub fn sources(&self) -> Result<Vec<Source>, StoreError> {
        self.list("sources")
    }

    pub fn profiles(&self) -> Result<Vec<Profile>, StoreError> {
        self.list("profiles")
    }

    pub fn images(&self) -> Result<Vec<AcquiredImage>, StoreError> {
        self.list("images")
    }

    pub fn outputs(&self) -> Result<Vec<PublishedOutput>, StoreError> {
        self.list("outputs")
    }

    pub fn output_history(&self) -> Result<Vec<PublishedOutput>, StoreError> {
        self.list("outputHistory")
    }

    pub fn get<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| StoreError::LockPoisoned)?;
        let body = connection
            .query_row(
                "SELECT body FROM records WHERE kind=?1 AND id=?2",
                params![kind, id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        body.map(|json| serde_json::from_str(&json).map_err(StoreError::from))
            .transpose()
    }

    pub fn list<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>, StoreError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| StoreError::LockPoisoned)?;
        let mut statement = connection.prepare("SELECT body FROM records WHERE kind=?1")?;
        let rows = statement.query_map([kind], |row| row.get::<_, String>(0))?;
        rows.map(|row| {
            let json = row?;
            Ok(serde_json::from_str(&json)?)
        })
        .collect()
    }

    pub fn put<T: Serialize>(&self, kind: &str, id: &str, value: &T) -> Result<(), StoreError> {
        let body = serde_json::to_string(value)?;
        let connection = self
            .connection
            .lock()
            .map_err(|_| StoreError::LockPoisoned)?;
        connection.execute(
            "INSERT OR REPLACE INTO records (kind,id,body) VALUES (?1,?2,?3)",
            params![kind, id, body],
        )?;
        Ok(())
    }

    pub fn delete(&self, kind: &str, id: &str) -> Result<(), StoreError> {
        let connection = self
            .connection
            .lock()
            .map_err(|_| StoreError::LockPoisoned)?;
        connection.execute(
            "DELETE FROM records WHERE kind=?1 AND id=?2",
            params![kind, id],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
    #[serde(rename_all = "camelCase")]
    struct Record {
        id: String,
        profile_id: String,
    }

    #[test]
    fn reads_and_writes_the_existing_records_schema() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        let original = Record {
            id: "job-1".into(),
            profile_id: "pacific-raw".into(),
        };

        store.put("jobs", &original.id, &original).unwrap();
        assert_eq!(
            store.get::<Record>("jobs", "job-1").unwrap(),
            Some(original)
        );
        assert_eq!(store.get::<Record>("jobs", "missing").unwrap(), None);
        assert_eq!(store.list::<Record>("jobs").unwrap().len(), 1);

        store.delete("jobs", "job-1").unwrap();
        assert!(store.list::<Record>("jobs").unwrap().is_empty());
    }

    #[test]
    fn initializes_defaults_and_seeds_default_profiles() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();

        assert_eq!(store.settings().unwrap(), Settings::default());
        let profiles = store.profiles().unwrap();
        assert_eq!(profiles.len(), 2);
        assert!(profiles.iter().any(|profile| profile.id == "map"));
        assert!(profiles.iter().any(|profile| profile.id == "globe"));
    }

    #[test]
    fn marks_interrupted_jobs_and_inputs_on_startup() {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path()).unwrap();
        store
            .put(
                "jobs",
                "interrupted-job",
                &Job {
                    batch_id: None,
                    batch_day: None,
                    id: "interrupted-job".into(),
                    profile_id: "map".into(),
                    profile_name: "Map".into(),
                    target_time: "2026-01-01T00:00:00.000Z".into(),
                    started_at: "2026-01-01T00:00:00.000Z".into(),
                    finished_at: None,
                    status: JobStatus::Running,
                    message: "Working".into(),
                    logs: String::new(),
                    stage: None,
                    stage_started_at: None,
                    last_activity_at: None,
                    sources: Some(vec![crate::models::JobSourceProgress {
                        source_id: "source".into(),
                        name: "Source".into(),
                        optional: false,
                        status: SourceProgressStatus::Fetching,
                        observation_time: None,
                        image_id: None,
                        message: None,
                    }]),
                },
            )
            .unwrap();
        drop(store);

        let store = Store::open(directory.path()).unwrap();
        let job: Job = store.get("jobs", "interrupted-job").unwrap().unwrap();
        assert_eq!(job.status, JobStatus::Interrupted);
        assert_eq!(
            job.sources.unwrap()[0].status,
            SourceProgressStatus::Skipped
        );
        assert!(job.finished_at.is_some());
    }

    #[test]
    fn opens_records_created_with_the_existing_sqlite_layout() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("manager.sqlite");
        let connection = Connection::open(path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE records (
                    kind TEXT NOT NULL,
                    id TEXT NOT NULL,
                    body TEXT NOT NULL,
                    PRIMARY KEY(kind,id)
                );
                INSERT INTO records VALUES ('fixtures','map',
                    '{\"id\":\"map\",\"profileId\":\"global\"}');",
            )
            .unwrap();
        drop(connection);

        let store = Store::open(directory.path()).unwrap();
        assert_eq!(
            store.get::<Record>("fixtures", "map").unwrap(),
            Some(Record {
                id: "map".into(),
                profile_id: "global".into(),
            })
        );
    }
}
