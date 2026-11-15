use super::*;
use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use sqlx::{Row, Sqlite, SqlitePool, Transaction};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Clone)]
pub struct InstallationStore {
    pub(super) pool: SqlitePool,
    pub root: PathBuf,
    pub paths: PortablePaths,
}

fn decode<T: DeserializeOwned>(row: sqlx::sqlite::SqliteRow) -> Result<T> {
    Ok(serde_json::from_str(row.try_get::<&str, _>("body")?)?)
}

pub async fn create_schema(pool: &SqlitePool) -> Result<()> {
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(pool)
        .await?;
    Ok(())
}

impl InstallationStore {
    pub fn new(pool: SqlitePool, data_home: PathBuf, exe_dir: PathBuf) -> Self {
        Self {
            pool,
            root: data_home.join("installers"),
            paths: PortablePaths { exe_dir },
        }
    }

    pub(super) async fn migrate_node_file(&self) -> Result<()> {
        use serde::Deserialize;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Legacy {
            default_id: Option<String>,
            items: Vec<LegacyEnvironment>,
        }
        #[derive(Deserialize)]
        struct LegacyEnvironment {
            id: String,
            name: String,
            path: String,
            version: String,
        }
        let done: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM installation_meta WHERE key = 'node_json_imported'",
        )
        .fetch_one(&self.pool)
        .await?;
        if done != 0 {
            return Ok(());
        }
        let path = self
            .root
            .parent()
            .context("Missing data directory")?
            .join("node-environments.json");
        let legacy: Option<Legacy> = match tokio::fs::read(path).await {
            Ok(bytes) => Some(
                serde_json::from_slice(&bytes)
                    .context("Cannot import existing Node environments")?,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let mut tx = self.pool.begin().await?;
        if let Some(legacy) = legacy {
            let mut selected = None;
            for old in legacy.items {
                let directory = self.paths.resolve(&old.path)?;
                let root = if directory.file_name().is_some_and(|name| name == "bin") {
                    directory
                        .parent()
                        .context("Invalid Node directory")?
                        .to_owned()
                } else {
                    directory.clone()
                };
                let identity = package::identity(
                    &ResourceTarget::Environment {
                        runtime: RuntimeKind::Node,
                        root: root.to_string_lossy().into_owned(),
                    },
                    &self.paths,
                )?;
                let existing: Option<String> =
                    sqlx::query_scalar("SELECT id FROM installed_resources WHERE identity = ?")
                        .bind(&identity)
                        .fetch_optional(&mut *tx)
                        .await?;
                let id = if let Some(id) = existing {
                    id
                } else {
                    let commands = ["node", "npm", "npx"]
                        .into_iter()
                        .map(|command| {
                            let filename = if cfg!(windows) {
                                format!(
                                    "{command}.{}",
                                    if command == "node" { "exe" } else { "cmd" }
                                )
                            } else {
                                command.into()
                            };
                            (
                                command.into(),
                                directory
                                    .join(filename)
                                    .strip_prefix(&root)
                                    .unwrap()
                                    .to_string_lossy()
                                    .replace('\\', "/"),
                            )
                        })
                        .collect();
                    let resource = InstalledResource {
                        id: uuid::Uuid::now_v7().to_string(),
                        job_id: None,
                        created_at: chrono::Utc::now().timestamp(),
                        spec: ResourceSpec {
                            key: identity.clone(),
                            name: old.name,
                            data: ResourceData::Environment {
                                runtime: RuntimeKind::Node,
                                root: self.paths.store(&root),
                                version: old.version,
                                commands,
                                env: Default::default(),
                            },
                        },
                    };
                    insert_resource(&mut tx, &resource, &self.paths).await?;
                    sqlx::query("INSERT INTO resource_claims (resource_key, identity, resource_id, lifetime) VALUES (?, ?, ?, 'registered')").bind(&resource.spec.key).bind(identity).bind(&resource.id).execute(&mut *tx).await?;
                    resource.id
                };
                if legacy.default_id.as_ref() == Some(&old.id) {
                    selected = Some(id);
                }
            }
            if let Some(id) = selected {
                sqlx::query("INSERT OR IGNORE INTO environment_defaults (runtime, resource_id) VALUES ('node', ?)").bind(id).execute(&mut *tx).await?;
            }
            invalidate(&mut tx, None).await?;
        }
        sqlx::query("INSERT OR IGNORE INTO installation_meta (key, value) VALUES ('node_json_imported', '1')").execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn packages(&self) -> Result<Vec<InstallerPackage>> {
        sqlx::query("SELECT body FROM installer_packages ORDER BY installer_id, version")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(decode)
            .collect()
    }

    pub async fn package(&self, digest: &str) -> Result<InstallerPackage> {
        decode(
            sqlx::query("SELECT body FROM installer_packages WHERE digest = ?")
                .bind(digest)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn register_package(&self, package: &InstallerPackage) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        // Version identities survive removal from the visible catalog.
        sqlx::query("INSERT OR IGNORE INTO installer_versions (installer_id, version, digest) VALUES (?, ?, ?)")
            .bind(&package.manifest.id).bind(&package.manifest.version).bind(&package.digest).execute(&mut *tx).await?;
        let digest: String = sqlx::query_scalar(
            "SELECT digest FROM installer_versions WHERE installer_id = ? AND version = ?",
        )
        .bind(&package.manifest.id)
        .bind(&package.manifest.version)
        .fetch_one(&mut *tx)
        .await?;
        if digest != package.digest {
            bail!(
                "This installer version was already imported; modified packages need a new version"
            )
        }
        if package.builtin {
            // Plans/jobs retain their manifest and content-addressed files. Only
            // replace older app-owned entries in the visible installer catalog.
            sqlx::query("DELETE FROM installer_packages WHERE installer_id = ? AND digest != ? AND json_extract(body, '$.builtin') = 1")
                .bind(&package.manifest.id).bind(&package.digest).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO installer_packages (digest, installer_id, version, body) VALUES (?, ?, ?, ?) ON CONFLICT(digest) DO UPDATE SET body = CASE WHEN json_extract(excluded.body, '$.builtin') = 1 THEN excluded.body ELSE installer_packages.body END")
            .bind(&package.digest).bind(&package.manifest.id).bind(&package.manifest.version).bind(serde_json::to_string(package)?)
            .execute(&mut *tx).await.context("This installer version is already imported; modified packages need a new version")?;
        invalidate(&mut tx, None).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn retain_builtins(&self, ids: &[&str]) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let retired: Vec<String> = sqlx::query_scalar("SELECT DISTINCT installer_id FROM installer_packages WHERE json_extract(body, '$.builtin') = 1")
            .fetch_all(&mut *tx).await?;
        let mut changed = false;
        for id in retired.iter().filter(|id| !ids.contains(&id.as_str())) {
            sqlx::query("DELETE FROM installer_packages WHERE installer_id = ? AND json_extract(body, '$.builtin') = 1")
                .bind(id).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM installation_meta WHERE key = ?")
                .bind(format!("builtin:{id}"))
                .execute(&mut *tx)
                .await?;
            changed = true;
        }
        if changed {
            invalidate(&mut tx, None).await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub(super) async fn cached_builtin(
        &self,
        id: &str,
        archive_digest: &str,
    ) -> Result<Option<InstallerPackage>> {
        let cached: Option<String> =
            sqlx::query_scalar("SELECT value FROM installation_meta WHERE key = ?")
                .bind(format!("builtin:{id}"))
                .fetch_optional(&self.pool)
                .await?;
        let Some(digest) = cached
            .as_deref()
            .and_then(|value| value.strip_prefix(&format!("{archive_digest}:")))
        else {
            return Ok(None);
        };
        let row = sqlx::query("SELECT body FROM installer_packages WHERE digest = ?")
            .bind(digest)
            .fetch_optional(&self.pool)
            .await?;
        let package: Option<InstallerPackage> = row.map(decode).transpose()?;
        Ok(package.filter(|package| package.builtin && package.manifest.id == id))
    }

    pub(super) async fn cache_builtin(
        &self,
        id: &str,
        archive_digest: &str,
        digest: &str,
    ) -> Result<()> {
        sqlx::query("INSERT INTO installation_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value")
            .bind(format!("builtin:{id}")).bind(format!("{archive_digest}:{digest}")).execute(&self.pool).await?;
        Ok(())
    }

    pub async fn remove_package(&self, digest: &str) -> Result<()> {
        let package = self.package(digest).await?;
        if package.builtin {
            bail!("Built-in installers cannot be removed")
        }
        // Files are content-addressed and retained for pinned plans/jobs and verification.
        let mut tx = self.pool.begin().await?;
        sqlx::query("DELETE FROM installer_packages WHERE digest = ?")
            .bind(digest)
            .execute(&mut *tx)
            .await?;
        invalidate(&mut tx, None).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn create_plan(
        &self,
        digest: &str,
        inputs: BTreeMap<String, String>,
    ) -> Result<InstallPlan> {
        let plan = package::plan(self.package(digest).await?, inputs, &self.paths)?;
        for output in &plan.outputs {
            let exists: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM resource_claims WHERE resource_key = ? OR identity = ?",
            )
            .bind(&output.key)
            .bind(package::identity(&output.target, &self.paths)?)
            .fetch_one(&self.pool)
            .await?;
            if exists != 0 {
                bail!("Resource is already installed or reserved: {}", output.key)
            }
        }
        sqlx::query("INSERT INTO install_plans (id, body) VALUES (?, ?)")
            .bind(&plan.id)
            .bind(serde_json::to_string(&plan)?)
            .execute(&self.pool)
            .await?;
        Ok(plan)
    }

    /// Claims every key and creates the job atomically, before execution is possible.
    /// A retried start for the same immutable plan returns the existing job.
    pub async fn claim(&self, plan_id: &str) -> Result<(InstallJob, bool)> {
        let plan: InstallPlan = decode(
            sqlx::query("SELECT body FROM install_plans WHERE id = ?")
                .bind(plan_id)
                .fetch_one(&self.pool)
                .await?,
        )?;
        let mut tx = self.pool.begin().await?;
        // Acquire the SQLite writer before reading to avoid deferred-transaction upgrade races.
        sqlx::query("UPDATE install_plans SET id = id WHERE id = ?")
            .bind(plan_id)
            .execute(&mut *tx)
            .await?;
        if let Some(row) = sqlx::query("SELECT body FROM install_jobs WHERE plan_id = ?")
            .bind(plan_id)
            .fetch_optional(&mut *tx)
            .await?
        {
            return Ok((decode(row)?, false));
        }
        if plan.expires_at < chrono::Utc::now().timestamp() {
            bail!("Installation plan expired; create a new plan")
        }
        // Plans are immutable, but their filesystem targets can change before
        // Start. Reject conflicts before creating a job or reserving any keys.
        let now = chrono::Utc::now().timestamp();
        let job = InstallJob {
            id: uuid::Uuid::now_v7().to_string(),
            plan,
            state: InstallState::Queued,
            message: "Queued".into(),
            log: String::new(),
            created_at: now,
            updated_at: now,
        };
        sqlx::query(
            "INSERT INTO install_jobs (id, plan_id, state, body) VALUES (?, ?, 'queued', ?)",
        )
        .bind(&job.id)
        .bind(&job.plan.id)
        .bind(serde_json::to_string(&job)?)
        .execute(&mut *tx)
        .await?;
        for output in &job.plan.outputs {
            sqlx::query("INSERT INTO resource_claims (resource_key, identity, job_id, lifetime) VALUES (?, ?, ?, ?)")
                .bind(&output.key).bind(package::identity(&output.target, &self.paths)?).bind(&job.id).bind(if output.lifetime == KeyLifetime::Forever { "forever" } else { "registered" })
                .execute(&mut *tx).await.with_context(|| format!("Resource is already installed or reserved: {}", output.key))?;
        }
        invalidate(&mut tx, Some(&job.id)).await?;
        tx.commit().await?;
        Ok((job, true))
    }

    pub async fn job(&self, id: &str) -> Result<InstallJob> {
        decode(
            sqlx::query("SELECT body FROM install_jobs WHERE id = ?")
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn jobs(&self) -> Result<Vec<InstallJob>> {
        sqlx::query("SELECT body FROM install_jobs ORDER BY rowid DESC LIMIT 100")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(decode)
            .collect()
    }

    pub async fn change_job(
        &self,
        id: &str,
        change: impl FnOnce(&mut InstallJob) -> Result<()>,
    ) -> Result<InstallJob> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE install_jobs SET id = id WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let mut job: InstallJob = decode(
            sqlx::query("SELECT body FROM install_jobs WHERE id = ?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?,
        )?;
        change(&mut job)?;
        job.updated_at = chrono::Utc::now().timestamp();
        write_job(&mut tx, &job).await?;
        tx.commit().await?;
        Ok(job)
    }

    pub async fn recover(&self) -> Result<()> {
        // Examine all unfinished jobs, not just the page displayed by the client.
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM install_jobs WHERE state IN ('running', 'queued')")
                .fetch_all(&self.pool)
                .await?;
        for id in ids {
            self.change_job(&id, |job| {
                job.state = InstallState::NeedsAttention;
                job.message =
                    "Host stopped during installation. Verify existing results before retrying."
                        .into();
                Ok(())
            })
            .await?;
        }
        Ok(())
    }

    pub async fn finish(&self, id: &str, result: InstallerResult) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE install_jobs SET id = id WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let mut job: InstallJob = decode(
            sqlx::query("SELECT body FROM install_jobs WHERE id = ?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?,
        )?;
        if job.state != InstallState::Running {
            bail!("Job is no longer running")
        }
        validate_result(&job.plan, &result, &self.paths)?;
        for spec in result.resources {
            let resource = InstalledResource {
                id: uuid::Uuid::now_v7().to_string(),
                job_id: Some(id.into()),
                created_at: chrono::Utc::now().timestamp(),
                spec,
            };
            insert_resource(&mut tx, &resource, &self.paths).await?;
            let changed = sqlx::query("UPDATE resource_claims SET resource_id = ? WHERE resource_key = ? AND job_id = ? AND resource_id IS NULL")
                .bind(&resource.id).bind(&resource.spec.key).bind(id).execute(&mut *tx).await?.rows_affected();
            if changed != 1 {
                bail!("Resource claim no longer belongs to this job")
            }
        }
        job.state = InstallState::Succeeded;
        job.message = "Installed and verified".into();
        job.updated_at = chrono::Utc::now().timestamp();
        // Resources, terminal job state and invalidation are one commit.
        write_job(&mut tx, &job).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn resources(&self) -> Result<Vec<InstalledResource>> {
        sqlx::query("SELECT body FROM installed_resources ORDER BY rowid")
            .fetch_all(&self.pool)
            .await?
            .into_iter()
            .map(decode)
            .collect()
    }

    pub async fn resource(&self, id: &str) -> Result<InstalledResource> {
        decode(
            sqlx::query("SELECT body FROM installed_resources WHERE id = ?")
                .bind(id)
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn adopt(&self, spec: ResourceSpec) -> Result<InstalledResource> {
        let resource = InstalledResource {
            id: uuid::Uuid::now_v7().to_string(),
            job_id: None,
            created_at: chrono::Utc::now().timestamp(),
            spec,
        };
        let mut tx = self.pool.begin().await?;
        insert_resource(&mut tx, &resource, &self.paths).await?;
        sqlx::query("INSERT INTO resource_claims (resource_key, identity, resource_id, lifetime) VALUES (?, ?, ?, 'registered')")
            .bind(&resource.spec.key).bind(package::identity(&resource.spec.data.target(), &self.paths)?).bind(&resource.id).execute(&mut *tx).await.context("Resource already installed or reserved")?;
        invalidate(&mut tx, Some(&resource.id)).await?;
        tx.commit().await?;
        Ok(resource)
    }

    pub async fn defaults(&self) -> Result<BTreeMap<String, String>> {
        Ok(
            sqlx::query("SELECT runtime, resource_id FROM environment_defaults")
                .fetch_all(&self.pool)
                .await?
                .into_iter()
                .map(|row| (row.get("runtime"), row.get("resource_id")))
                .collect(),
        )
    }

    pub async fn set_default(&self, runtime: RuntimeKind, id: &str) -> Result<()> {
        let resource = self.resource(id).await?;
        if !matches!(resource.spec.data, ResourceData::Environment { runtime: actual, .. } if actual == runtime)
        {
            bail!("Resource does not provide the selected runtime")
        }
        environment::verify_resource(&resource.spec, &self.paths).await?;
        let mut tx = self.pool.begin().await?;
        sqlx::query("INSERT INTO environment_defaults (runtime, resource_id) VALUES (?, ?) ON CONFLICT(runtime) DO UPDATE SET resource_id=excluded.resource_id")
            .bind(runtime.as_str()).bind(id).execute(&mut *tx).await?;
        invalidate(&mut tx, Some(id)).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn remove_resource(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        // Successful once-only receipts survive removal of the registration.
        sqlx::query(
            "DELETE FROM resource_claims WHERE resource_id = ? AND lifetime = 'registered'",
        )
        .bind(id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE resource_claims SET resource_id = NULL WHERE resource_id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM installed_resources WHERE id = ?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        invalidate(&mut tx, Some(id)).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn rename_resource(&self, id: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.len() > 256 {
            bail!("Resource name must contain between 1 and 256 bytes")
        }
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE installed_resources SET id=id WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let mut resource: InstalledResource = decode(
            sqlx::query("SELECT body FROM installed_resources WHERE id=?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?,
        )?;
        resource.spec.name = name.into();
        sqlx::query("UPDATE installed_resources SET body=? WHERE id=?")
            .bind(serde_json::to_string(&resource)?)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        invalidate(&mut tx, Some(id)).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn abandon(&self, id: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("UPDATE install_jobs SET id=id WHERE id=?")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        let mut job: InstallJob = decode(
            sqlx::query("SELECT body FROM install_jobs WHERE id = ?")
                .bind(id)
                .fetch_one(&mut *tx)
                .await?,
        )?;
        if job.state.active() || job.state == InstallState::Succeeded {
            bail!("Cannot abandon an active or successful job")
        }
        sqlx::query("DELETE FROM resource_claims WHERE job_id = ? AND resource_id IS NULL")
            .bind(id)
            .execute(&mut *tx)
            .await?;
        job.state = InstallState::Abandoned;
        job.message = "Registration abandoned. Installation files were retained.".into();
        write_job(&mut tx, &job).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn flush_notifications(&self) -> Result<bool> {
        let rows =
            sqlx::query("SELECT seq, entity_id FROM installation_outbox ORDER BY seq LIMIT 256")
                .fetch_all(&self.pool)
                .await?;
        let mut last = None;
        for row in rows {
            let id: Option<String> = row.try_get("entity_id")?;
            crate::events::notify::service_notify(
                crate::events::notify::ServiceNotification::DataChanged(
                    crate::events::event::DataChangedEvent::Installation { id },
                ),
            );
            last = Some(row.get::<i64, _>("seq"));
        }
        if let Some(last) = last {
            sqlx::query("DELETE FROM installation_outbox WHERE seq <= ?")
                .bind(last)
                .execute(&self.pool)
                .await?;
        }
        Ok(last.is_some())
    }
}

pub fn validate_result(
    plan: &InstallPlan,
    result: &InstallerResult,
    paths: &PortablePaths,
) -> Result<()> {
    if result.protocol != 1
        || result.resources.is_empty()
        || result.resources.len() != plan.outputs.len()
    {
        bail!("Installer must return exactly the nonempty output set declared in its plan")
    }
    let mut seen = std::collections::BTreeSet::new();
    for resource in &result.resources {
        let output = plan
            .outputs
            .iter()
            .find(|output| output.key == resource.key)
            .context("Unreserved output key")?;
        if resource.name.trim().is_empty()
            || !seen.insert(&resource.key)
            || output.kind() != resource.data.kind()
            || package::identity(&output.target, paths)?
                != package::identity(&resource.data.target(), paths)?
        {
            bail!("Installer result does not match reserved output keys, types and identities")
        }
    }
    Ok(())
}

async fn insert_resource(
    tx: &mut Transaction<'_, Sqlite>,
    resource: &InstalledResource,
    paths: &PortablePaths,
) -> Result<()> {
    let runtime = match &resource.spec.data {
        ResourceData::Environment { runtime, .. } => Some(runtime.as_str()),
        ResourceData::BrowserExtension { .. } => None,
    };
    let identity = package::identity(&resource.spec.data.target(), paths)?;
    sqlx::query("INSERT INTO installed_resources (id, resource_key, runtime, identity, body) VALUES (?, ?, ?, ?, ?)")
        .bind(&resource.id).bind(&resource.spec.key).bind(runtime).bind(identity).bind(serde_json::to_string(resource)?)
        .execute(&mut **tx).await.context("Resource identity is already registered")?;
    Ok(())
}

async fn invalidate(tx: &mut Transaction<'_, Sqlite>, id: Option<&str>) -> Result<()> {
    sqlx::query("INSERT INTO installation_outbox (entity_id) VALUES (?)")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn write_job(tx: &mut Transaction<'_, Sqlite>, job: &InstallJob) -> Result<()> {
    sqlx::query("UPDATE install_jobs SET state = ?, body = ? WHERE id = ?")
        .bind(
            serde_json::to_value(job.state)?
                .as_str()
                .unwrap_or_default(),
        )
        .bind(serde_json::to_string(job)?)
        .bind(&job.id)
        .execute(&mut **tx)
        .await?;
    invalidate(tx, Some(&job.id)).await
}
