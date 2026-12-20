//! Compiled per-project runtime: blueprint, routes, chaos, JWT secret, expiry.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use core_types::{ChaosConfig, ProjectBlueprint};
use storage::{PgPool, StorageError};
use time::OffsetDateTime;

use crate::matching::CompiledRoutes;

pub struct ProjectRuntime {
    pub project_id: String,
    pub version: i32,
    pub blueprint: Arc<ProjectBlueprint>,
    pub routes: CompiledRoutes,
    pub chaos: ChaosConfig,
    pub jwt_secret: Vec<u8>,
    pub expires_at: OffsetDateTime,
}

impl ProjectRuntime {
    pub fn is_expired(&self, now: OffsetDateTime) -> bool {
        self.expires_at <= now
    }

    /// Screen node IDs that reference the given endpoint.
    pub fn screen_ids_for(&self, endpoint_id: &str) -> Vec<String> {
        self.blueprint
            .screens
            .iter()
            .filter(|screen| screen.endpoint_ids.iter().any(|id| id == endpoint_id))
            .map(|screen| screen.id.clone())
            .collect()
    }
}

/// In-memory runtime cache keyed by project ID. Invalidated on version or chaos changes.
#[derive(Default)]
pub struct RuntimeCache {
    entries: RwLock<HashMap<String, Arc<ProjectRuntime>>>,
}

impl RuntimeCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, project_id: &str) -> Option<Arc<ProjectRuntime>> {
        let entries = self.read_entries();
        entries.get(project_id).cloned()
    }

    pub fn insert(&self, runtime: Arc<ProjectRuntime>) {
        let mut entries = self.write_entries();
        entries.insert(runtime.project_id.clone(), runtime);
    }

    pub fn invalidate(&self, project_id: &str) {
        let mut entries = self.write_entries();
        entries.remove(project_id);
    }

    pub fn len(&self) -> usize {
        self.read_entries().len()
    }

    pub fn is_empty(&self) -> bool {
        self.read_entries().is_empty()
    }

    /// Returns the cached runtime or loads project, current blueprint, and secrets from Postgres.
    pub async fn get_or_load(
        &self,
        pool: &PgPool,
        project_id: &str,
    ) -> Result<Option<Arc<ProjectRuntime>>, StorageError> {
        if let Some(runtime) = self.get(project_id) {
            return Ok(Some(runtime));
        }
        let Some(project) = storage::projects::get_project(pool, project_id).await? else {
            return Ok(None);
        };
        if project.expires_at <= OffsetDateTime::now_utc() {
            return Ok(None);
        }
        let Some(current) = storage::versions::get_current_blueprint(pool, project_id).await?
        else {
            return Ok(None);
        };
        let Some(secrets) = storage::projects::get_project_secrets(pool, project_id).await? else {
            return Ok(None);
        };
        let blueprint = Arc::new(current.blueprint);
        let routes = CompiledRoutes::compile(&blueprint);
        let runtime = Arc::new(ProjectRuntime {
            project_id: project.id.clone(),
            version: current.version,
            blueprint,
            routes,
            chaos: project.chaos,
            jwt_secret: secrets.jwt_secret,
            expires_at: project.expires_at,
        });
        self.insert(runtime.clone());
        Ok(Some(runtime))
    }

    fn read_entries(&self) -> std::sync::RwLockReadGuard<'_, HashMap<String, Arc<ProjectRuntime>>> {
        match self.entries.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn write_entries(
        &self,
    ) -> std::sync::RwLockWriteGuard<'_, HashMap<String, Arc<ProjectRuntime>>> {
        match self.entries.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}
