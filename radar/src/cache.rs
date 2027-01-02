use anyhow::{anyhow, Context, Result};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("cache_entries");
const META_TABLE: TableDefinition<&str, u64> = TableDefinition::new("cache_metadata");
const GENERATION_KEY: &str = "generation";
const MAX_CACHE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 5_000;
const MAX_ENTRY_AGE_SECS: u64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheTier {
    Topology,
    Content,
    Operational,
}

impl CacheTier {
    pub fn ttl_seconds(self) -> (u64, u64) {
        match self {
            Self::Topology => (6 * 60 * 60, 24 * 60 * 60),
            Self::Content => (15 * 60, 60 * 60),
            Self::Operational => (20, 45),
        }
    }

    fn stale_while_revalidate(self) -> bool {
        matches!(self, Self::Topology | Self::Content)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    version: u8,
    profile: String,
    service: String,
    resource: String,
    tier: CacheTier,
    created_at: u64,
    last_accessed: u64,
    soft_ttl: u64,
    hard_ttl: u64,
    encrypted: bool,
    payload: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CacheHit {
    Fresh(Vec<u8>),
    Stale(Vec<u8>),
    Miss,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheStats {
    pub entries: usize,
    pub live_bytes: u64,
    pub database_bytes: u64,
}

pub struct CacheWrite<'a> {
    pub key: &'a str,
    pub profile: &'a str,
    pub service: &'a str,
    pub resource: &'a str,
    pub tier: CacheTier,
    pub payload: &'a [u8],
}

pub struct CacheStore {
    path: PathBuf,
    encryption_key: Option<Vec<u8>>,
}

fn open_locked_database(path: &Path) -> Result<(File, Database)> {
    open_locked_database_checked(path, false, &|| Ok(()))
}

fn open_locked_database_checked(
    path: &Path,
    cooperative_lock: bool,
    check: &impl Fn() -> Result<()>,
) -> Result<(File, Database)> {
    check()?;
    let mut lock_name = path.as_os_str().to_os_string();
    lock_name.push(".lock");
    let lock_path = PathBuf::from(lock_name);
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock_file = options
        .open(&lock_path)
        .with_context(|| format!("Cache kilit dosyası açılamadı: {}", lock_path.display()))?;
    secure_file_permissions(&lock_path)?;
    check()?;
    if cooperative_lock {
        // Only configured reads may substitute an interruptible wait for the
        // existing blocking lock. This runs on their owned blocking thread.
        loop {
            match fs2::FileExt::try_lock_exclusive(&lock_file) {
                Ok(()) => break,
                Err(error)
                    if error.kind() == fs2::lock_contended_error().kind()
                        && error.raw_os_error() == fs2::lock_contended_error().raw_os_error() =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    check()?;
                }
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("Cache kilidi alınamadı: {}", lock_path.display())
                    })
                }
            }
        }
    } else {
        fs2::FileExt::lock_exclusive(&lock_file)
            .with_context(|| format!("Cache kilidi alınamadı: {}", lock_path.display()))?;
    }
    check()?;
    let database = Database::create(path)
        .with_context(|| format!("Cache veritabanı açılamadı: {}", path.display()))?;
    check()?;
    Ok((lock_file, database))
}

impl CacheStore {
    pub fn open_default(encrypt_at_rest: bool) -> Result<Self> {
        let path = default_cache_path()?;
        prepare_parent(&path)?;
        secure_parent_permissions(&path)?;
        Self::open(&path, encrypt_at_rest)
    }

    pub fn open(path: &Path, encrypt_at_rest: bool) -> Result<Self> {
        Self::open_with_key(path, || {
            if encrypt_at_rest {
                Ok(Some(load_or_create_encryption_key(true)?))
            } else {
                Ok(None)
            }
        })
    }

    /// Direct read may use the existing encryption authority, never create
    /// a missing key. Check that precondition before any cache file writes.
    #[cfg(feature = "configured-read")]
    #[allow(
        dead_code,
        reason = "configured library, not the feature-unified binary"
    )]
    pub(crate) fn open_default_existing_key(
        encrypt_at_rest: bool,
        check: &impl Fn() -> Result<()>,
    ) -> Result<Self> {
        check()?;
        let encryption_key = if encrypt_at_rest {
            Some(load_or_create_encryption_key(false)?)
        } else {
            None
        };
        check()?;
        let path = default_cache_path()?;
        check()?;
        prepare_parent(&path)?;
        check()?;
        secure_parent_permissions(&path)?;
        check()?;
        Self::open_with_key_checked(&path, || Ok(encryption_key), true, check)
    }

    fn open_with_key(
        path: &Path,
        resolve_key: impl FnOnce() -> Result<Option<Vec<u8>>>,
    ) -> Result<Self> {
        Self::open_with_key_checked(path, resolve_key, false, &|| Ok(()))
    }

    fn open_with_key_checked(
        path: &Path,
        resolve_key: impl FnOnce() -> Result<Option<Vec<u8>>>,
        cooperative_lock: bool,
        check: &impl Fn() -> Result<()>,
    ) -> Result<Self> {
        check()?;
        prepare_parent(path)?;
        {
            let (_file_lock, database) =
                open_locked_database_checked(path, cooperative_lock, check)?;
            let write_txn = database.begin_write()?;
            check()?;
            {
                let _table = write_txn.open_table(TABLE)?;
            }
            {
                let mut table = write_txn.open_table(META_TABLE)?;
                if table.get(GENERATION_KEY)?.is_none() {
                    table.insert(GENERATION_KEY, 0)?;
                }
            }
            check()?;
            write_txn.commit()?;
        }
        check()?;
        secure_file_permissions(path)?;
        check()?;
        let encryption_key = resolve_key()?;
        check()?;
        Ok(Self {
            path: path.to_path_buf(),
            encryption_key,
        })
    }

    fn open_locked_database(&self) -> Result<(File, Database)> {
        open_locked_database(&self.path)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn generation(&self) -> Result<u64> {
        self.generation_checked(false, &|| Ok(()))
    }

    pub(crate) fn generation_checked(
        &self,
        cooperative_lock: bool,
        check: &impl Fn() -> Result<()>,
    ) -> Result<u64> {
        let (_file_lock, database) =
            open_locked_database_checked(&self.path, cooperative_lock, check)?;
        let read_txn = database.begin_read()?;
        check()?;
        let table = read_txn.open_table(META_TABLE)?;
        let generation = table
            .get(GENERATION_KEY)?
            .map(|value| value.value())
            .unwrap_or(0);
        check()?;
        Ok(generation)
    }

    pub fn get(&self, key: &str, profile: &str) -> Result<CacheHit> {
        let now = now_seconds()?;
        let (_file_lock, database) = self.open_locked_database()?;
        let serialized = {
            let read_txn = database.begin_read()?;
            let table = read_txn.open_table(TABLE)?;
            table.get(key)?.map(|value| value.value().to_vec())
        };
        let Some(serialized) = serialized else {
            return Ok(CacheHit::Miss);
        };
        let mut entry: CacheEntry =
            bincode::deserialize(&serialized).context("Cache kaydı çözümlenemedi")?;
        let age = now.saturating_sub(entry.created_at);
        if entry.version != 1
            || entry.profile != profile
            || age > entry.hard_ttl
            || age > MAX_ENTRY_AGE_SECS
        {
            let write_txn = database.begin_write()?;
            {
                let mut table = write_txn.open_table(TABLE)?;
                table.remove(key)?;
            }
            write_txn.commit()?;
            return Ok(CacheHit::Miss);
        }
        let hit = if age <= entry.soft_ttl {
            CacheHit::Fresh(self.decode_payload(&entry)?)
        } else if entry.tier.stale_while_revalidate() {
            CacheHit::Stale(self.decode_payload(&entry)?)
        } else {
            let write_txn = database.begin_write()?;
            {
                let mut table = write_txn.open_table(TABLE)?;
                table.remove(key)?;
            }
            write_txn.commit()?;
            return Ok(CacheHit::Miss);
        };
        entry.last_accessed = now;
        let write_txn = database.begin_write()?;
        {
            let mut table = write_txn.open_table(TABLE)?;
            table.insert(key, bincode::serialize(&entry)?.as_slice())?;
        }
        write_txn.commit()?;
        Ok(hit)
    }

    pub fn put_at_generation(
        &self,
        write: CacheWrite<'_>,
        expected_generation: Option<u64>,
    ) -> Result<bool> {
        self.put_at_generation_checked(write, expected_generation, false, &|| Ok(()))
    }

    /// Cooperative read fence: recheck after synchronous encoding and lock
    /// acquisition, and immediately before the transaction commit.
    pub(crate) fn put_at_generation_checked(
        &self,
        write: CacheWrite<'_>,
        expected_generation: Option<u64>,
        cooperative_lock: bool,
        check: &impl Fn() -> Result<()>,
    ) -> Result<bool> {
        check()?;
        let now = now_seconds()?;
        let (soft_ttl, hard_ttl) = write.tier.ttl_seconds();
        let entry = CacheEntry {
            version: 1,
            profile: write.profile.to_string(),
            service: write.service.to_string(),
            resource: write.resource.to_string(),
            tier: write.tier,
            created_at: now,
            last_accessed: now,
            soft_ttl,
            hard_ttl: hard_ttl.min(MAX_ENTRY_AGE_SECS),
            encrypted: self.encryption_key.is_some(),
            payload: self.encode_payload(write.payload)?,
        };
        let serialized = bincode::serialize(&entry)?;
        check()?;
        let (_file_lock, mut database) =
            open_locked_database_checked(&self.path, cooperative_lock, check)?;
        let write_txn = database.begin_write()?;
        check()?;
        let generation = {
            let table = write_txn.open_table(META_TABLE)?;
            let generation = table
                .get(GENERATION_KEY)?
                .map(|value| value.value())
                .unwrap_or(0);
            generation
        };
        if expected_generation.is_some_and(|expected| expected != generation) {
            check()?;
            write_txn.commit()?;
            check()?;
            return Ok(false);
        }
        {
            let mut table = write_txn.open_table(TABLE)?;
            table.insert(write.key, serialized.as_slice())?;
            evict_if_needed(&mut table)?;
        }
        check()?;
        write_txn.commit()?;
        check()?;
        if std::fs::metadata(&self.path)?.len() > MAX_CACHE_BYTES {
            check()?;
            database.compact()?;
        }
        check()?;
        Ok(true)
    }

    #[cfg(test)]
    fn put(
        &self,
        key: &str,
        profile: &str,
        service: &str,
        resource: &str,
        tier: CacheTier,
        payload: &[u8],
    ) -> Result<()> {
        self.put_at_generation(
            CacheWrite {
                key,
                profile,
                service,
                resource,
                tier,
                payload,
            },
            None,
        )
        .map(|_| ())
    }

    pub fn invalidate_resource(
        &self,
        profile: &str,
        service: &str,
        resource_fragment: &str,
    ) -> Result<usize> {
        let (_file_lock, mut database) = self.open_locked_database()?;
        let write_txn = database.begin_write()?;
        bump_generation(&write_txn)?;
        let mut removed = 0;
        {
            let mut table = write_txn.open_table(TABLE)?;
            let keys: Result<Vec<String>> = table
                .iter()?
                .map(|item| {
                    let (key, value) = item?;
                    let entry: CacheEntry = bincode::deserialize(value.value())?;
                    Ok((entry.profile == profile
                        && entry.service == service
                        && (entry.resource == resource_fragment
                            || entry.resource.ends_with(&format!(":{resource_fragment}"))))
                    .then(|| key.value().to_string()))
                })
                .filter_map(|item| match item {
                    Ok(Some(key)) => Some(Ok(key)),
                    Ok(None) => None,
                    Err(err) => Some(Err(err)),
                })
                .collect();
            for key in keys? {
                table.remove(key.as_str())?;
                removed += 1;
            }
        }
        write_txn.commit()?;
        if removed > 0 {
            database.compact()?;
        }
        Ok(removed)
    }

    pub fn invalidate_service(&self, profile: &str, service: &str) -> Result<usize> {
        let (_file_lock, mut database) = self.open_locked_database()?;
        let write_txn = database.begin_write()?;
        bump_generation(&write_txn)?;
        let mut removed = 0;
        {
            let mut table = write_txn.open_table(TABLE)?;
            let keys: Result<Vec<String>> = table
                .iter()?
                .map(|item| {
                    let (key, value) = item?;
                    let entry: CacheEntry = bincode::deserialize(value.value())?;
                    Ok((entry.profile == profile && entry.service == service)
                        .then(|| key.value().to_string()))
                })
                .filter_map(|item| match item {
                    Ok(Some(key)) => Some(Ok(key)),
                    Ok(None) => None,
                    Err(err) => Some(Err(err)),
                })
                .collect();
            for key in keys? {
                table.remove(key.as_str())?;
                removed += 1;
            }
        }
        write_txn.commit()?;
        if removed > 0 {
            database.compact()?;
        }
        Ok(removed)
    }

    pub fn clear(&self) -> Result<()> {
        let (_file_lock, mut database) = self.open_locked_database()?;
        let write_txn = database.begin_write()?;
        bump_generation(&write_txn)?;
        {
            let mut table = write_txn.open_table(TABLE)?;
            let keys: Result<Vec<String>, _> = table
                .iter()?
                .map(|entry| entry.map(|(key, _)| key.value().to_string()))
                .collect();
            for key in keys? {
                table.remove(key.as_str())?;
            }
        }
        write_txn.commit()?;
        database.compact()?;
        Ok(())
    }

    pub fn stats(&self) -> Result<CacheStats> {
        let (_file_lock, database) = self.open_locked_database()?;
        let read_txn = database.begin_read()?;
        let table = read_txn.open_table(TABLE)?;
        let mut entries = 0;
        let mut live_bytes = 0;
        for item in table.iter()? {
            let (_, value) = item?;
            entries += 1;
            live_bytes += value.value().len() as u64;
        }
        let database_bytes = std::fs::metadata(&self.path)?.len();
        Ok(CacheStats {
            entries,
            live_bytes,
            database_bytes,
        })
    }

    #[cfg(test)]
    pub(crate) fn set_entry_age(&self, key: &str, age_seconds: u64) -> Result<()> {
        let now = now_seconds()?;
        let (_file_lock, database) = self.open_locked_database()?;
        let write_txn = database.begin_write()?;
        {
            let mut table = write_txn.open_table(TABLE)?;
            let serialized = table
                .get(key)?
                .map(|value| value.value().to_vec())
                .context("Test cache kaydı bulunamadı")?;
            let mut entry: CacheEntry = bincode::deserialize(&serialized)?;
            entry.created_at = now.saturating_sub(age_seconds);
            table.insert(key, bincode::serialize(&entry)?.as_slice())?;
        }
        write_txn.commit()?;
        Ok(())
    }

    fn encode_payload(&self, payload: &[u8]) -> Result<Vec<u8>> {
        let compressed = zstd::stream::encode_all(payload, 3).context("Cache sıkıştırılamadı")?;
        match &self.encryption_key {
            Some(key) => {
                let cipher = ChaCha20Poly1305::new_from_slice(key)
                    .map_err(|_| anyhow!("Cache şifreleme anahtarı geçersiz"))?;
                let mut nonce = [0_u8; 12];
                getrandom::fill(&mut nonce)
                    .map_err(|err| anyhow!("Cache nonce üretilemedi: {err}"))?;
                let encrypted = cipher
                    .encrypt(Nonce::from_slice(&nonce), compressed.as_slice())
                    .map_err(|_| anyhow!("Cache payload şifrelenemedi"))?;
                Ok([nonce.as_slice(), encrypted.as_slice()].concat())
            }
            None => Ok(compressed),
        }
    }

    fn decode_payload(&self, entry: &CacheEntry) -> Result<Vec<u8>> {
        let compressed = if entry.encrypted {
            let key = self
                .encryption_key
                .as_deref()
                .context("Cache kaydı şifreli ama encrypt_at_rest etkin değil")?;
            let (nonce, encrypted) = entry
                .payload
                .split_at_checked(12)
                .context("Şifreli cache kaydı geçersiz")?;
            ChaCha20Poly1305::new_from_slice(key)
                .map_err(|_| anyhow!("Cache şifreleme anahtarı geçersiz"))?
                .decrypt(Nonce::from_slice(nonce), encrypted)
                .map_err(|_| anyhow!("Cache kaydı doğrulanamadı; OS keyring anahtarı uyuşmuyor"))?
        } else {
            entry.payload.clone()
        };
        zstd::stream::decode_all(compressed.as_slice()).context("Cache payload açılamadı")
    }
}

pub fn default_cache_path() -> Result<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA tanımlı değil")?;
        Ok(PathBuf::from(base).join("radar").join("cache.redb"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(base) = std::env::var_os("XDG_CACHE_HOME") {
            return Ok(PathBuf::from(base).join("radar").join("cache.redb"));
        }
        let home = std::env::var_os("HOME").context("HOME tanımlı değil")?;
        Ok(PathBuf::from(home)
            .join(".cache")
            .join("radar")
            .join("cache.redb"))
    }
}

pub fn cache_policy(method: &str, path: &str) -> Option<(CacheTier, String)> {
    if method != "GET" {
        return None;
    }
    let segments: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    if path.contains("/search/universal/") || path.ends_with("/log") || path.ends_with("/worklog") {
        return None;
    }
    if path.contains("/rest/api/content/") && !path.contains("/search") {
        return segments
            .last()
            .map(|id| (CacheTier::Content, format!("confluence:page:{id}")));
    }
    if path.ends_with("/transitions") && path.contains("/rest/api/2/issue/") {
        let key = segments.iter().find(|segment| segment.contains('-'))?;
        return Some((CacheTier::Topology, format!("jira:transitions:{key}")));
    }
    if path.contains("/rest/api/2/issue/") {
        let key = segments.iter().find(|segment| segment.contains('-'))?;
        return Some((CacheTier::Operational, format!("jira:issue:{key}")));
    }
    if path.contains("/rest/api/2/search")
        || path.contains("/pull-requests")
        || path.contains("/build-status/")
        || path.contains("/api/v1/namespaces/") && path.ends_with("/pods")
        || path.contains("/api/qualitygates/project_status")
        || path.contains("/api/measures/component")
    {
        let resource = if path.contains("/api/v1/namespaces/") && path.ends_with("/pods") {
            let namespace = segments
                .iter()
                .position(|part| *part == "namespaces")
                .and_then(|index| segments.get(index + 1))
                .copied()
                .unwrap_or("unknown");
            format!("openshift:pods:{namespace}")
        } else {
            format!("{}:{}", service_from_path(path), path)
        };
        return Some((CacheTier::Operational, resource));
    }
    if path.ends_with("/api/v1/namespaces") || path.ends_with("/api/v1/projects/search") {
        return Some((CacheTier::Topology, format!("topology:{path}")));
    }
    None
}

pub fn cache_key(profile: &str, service: &str, uri: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(profile.as_bytes());
    digest.update([0]);
    digest.update(service.as_bytes());
    digest.update([0]);
    digest.update(uri.as_bytes());
    format!("{:x}", digest.finalize())
}

fn service_from_path(path: &str) -> &str {
    if path.contains("/rest/api/1.0/") {
        "bitbucket"
    } else if path.contains("/qualitygates/") || path.contains("/measures/") {
        "sonarqube"
    } else if path.contains("/ssc/api/") {
        "fortify"
    } else if path.contains("/namespaces/") {
        "openshift"
    } else {
        "jira"
    }
}

pub fn service_id(service: &str) -> &str {
    let service = service.to_ascii_lowercase();
    if service.contains("graylog") {
        "graylog"
    } else if service.contains("openshift") {
        "openshift"
    } else if service.contains("confluence") {
        "confluence"
    } else if service.contains("bitbucket") {
        "bitbucket"
    } else if service.contains("sonar") {
        "sonarqube"
    } else if service.contains("fortify") {
        "fortify"
    } else if service.contains("jenkins") {
        "jenkins"
    } else {
        "jira"
    }
}

pub fn invalidation_target(method: &str, path: &str) -> Option<(&'static str, String)> {
    if method == "GET" || method == "HEAD" || method == "OPTIONS" {
        return None;
    }
    let segments: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    if path.contains("/rest/tempo-timesheets/") && !path.ends_with("/search") {
        return Some(("jira", String::from("*")));
    }
    if path.ends_with("/rest/api/2/issue") {
        return Some(("jira", String::from("*")));
    }
    if path.contains("/rest/api/2/issue/") {
        return Some(("jira", String::from("*")));
    }
    if path.contains("/rest/api/content/") {
        let id = segments
            .iter()
            .position(|part| *part == "content")
            .and_then(|index| segments.get(index + 1))?;
        return Some(("confluence", (*id).to_string()));
    }
    if path.ends_with("/rest/api/content") {
        return Some(("confluence", String::from("*")));
    }
    if path.contains("/rest/api/1.0/projects/") && path.contains("/pull-requests") {
        return Some(("bitbucket", String::from("*")));
    }
    if path.contains("/namespaces/") && path.contains("/deployments/") {
        let namespace = segments
            .iter()
            .position(|part| *part == "namespaces")
            .and_then(|index| segments.get(index + 1))?;
        return Some(("openshift", format!("openshift:pods:{namespace}")));
    }
    None
}

fn evict_if_needed(table: &mut redb::Table<'_, &'static str, &'static [u8]>) -> Result<()> {
    let now = now_seconds()?;
    let mut entries = Vec::new();
    for item in table.iter()? {
        let (key, value) = item?;
        let entry: CacheEntry = bincode::deserialize(value.value())?;
        let age = now.saturating_sub(entry.created_at);
        entries.push((
            key.value().to_string(),
            entry.last_accessed,
            value.value().len() as u64,
            age > entry.hard_ttl || age > MAX_ENTRY_AGE_SECS,
        ));
    }
    let live_bytes: u64 = entries.iter().map(|item| item.2).sum();
    let over_capacity = entries.len() > MAX_CACHE_ENTRIES || live_bytes > MAX_CACHE_BYTES;
    let mut remove: Vec<_> = entries
        .iter()
        .filter(|item| item.3)
        .map(|item| item.0.clone())
        .collect();
    if over_capacity {
        entries.sort_by_key(|item| item.1);
        let count = (entries.len() / 4).max(1);
        remove.extend(entries.iter().take(count).map(|item| item.0.clone()));
    }
    remove.sort();
    remove.dedup();
    for key in remove {
        table.remove(key.as_str())?;
    }
    Ok(())
}

fn bump_generation(transaction: &redb::WriteTransaction) -> Result<()> {
    let mut table = transaction.open_table(META_TABLE)?;
    let current = table
        .get(GENERATION_KEY)?
        .map(|value| value.value())
        .unwrap_or(0);
    table.insert(GENERATION_KEY, current.saturating_add(1))?;
    Ok(())
}

fn prepare_parent(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .with_context(|| format!("Cache dizini oluşturulamadı: {}", parent.display()))?;
    Ok(())
}

#[cfg(unix)]
fn secure_parent_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let parent = path.parent().context("Cache dizini bulunamadı")?;
    std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))
        .with_context(|| format!("Cache dizini izinleri ayarlanamadı: {}", parent.display()))
}

#[cfg(not(unix))]
fn secure_parent_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn secure_file_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("Cache dosyası izinleri ayarlanamadı: {}", path.display()))
}

#[cfg(not(unix))]
fn secure_file_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

fn now_seconds() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("Sistem saati Unix epoch öncesinde")?
        .as_secs())
}

fn load_or_create_encryption_key(allow_create: bool) -> Result<Vec<u8>> {
    let entry = keyring::Entry::new("radar", "cache-encryption-key")
        .context("İşletim sistemi keyring girdisi açılamadı")?;
    existing_or_create_encryption_key(entry.get_secret(), allow_create, || {
        let mut key = vec![0_u8; 32];
        getrandom::fill(&mut key)
            .map_err(|err| anyhow!("Cache şifreleme anahtarı üretilemedi: {err}"))?;
        entry
            .set_secret(&key)
            .context("Cache anahtarı OS keyring'e yazılamadı")?;
        Ok(key)
    })
}

#[derive(Debug)]
pub(crate) struct ExistingCacheKeyUnavailable;
impl std::fmt::Display for ExistingCacheKeyUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mevcut cache şifreleme anahtarı bulunamadı")
    }
}
impl std::error::Error for ExistingCacheKeyUnavailable {}

fn existing_or_create_encryption_key(
    existing: std::result::Result<Vec<u8>, keyring::Error>,
    allow_create: bool,
    create: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Vec<u8>> {
    match existing {
        Ok(key) if key.len() == 32 => Ok(key),
        Ok(_) => Err(anyhow!(
            "OS keyring içindeki cache anahtarının uzunluğu geçersiz"
        )),
        Err(keyring::Error::NoEntry) if allow_create => create(),
        Err(keyring::Error::NoEntry) => Err(ExistingCacheKeyUnavailable.into()),
        Err(err) => Err(err).context("Cache anahtarı OS keyring'den okunamadı"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configured_cache_lock_contention_checks_deadline_without_waiting_for_unlock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache.redb");
        let cache = CacheStore::open(&path, false).unwrap();
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let held = OpenOptions::new()
            .read(true)
            .write(true)
            .open(PathBuf::from(lock_name))
            .unwrap();
        fs2::FileExt::lock_exclusive(&held).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(60);
        let result = cache.generation_checked(true, &|| {
            anyhow::ensure!(
                std::time::Instant::now() < deadline,
                "synthetic lock deadline"
            );
            Ok(())
        });
        fs2::FileExt::unlock(&held).unwrap();
        assert_eq!(result.unwrap_err().to_string(), "synthetic lock deadline");
        assert_eq!(cache.generation().unwrap(), 0);
    }

    #[test]
    fn cooperative_fence_before_commit_preserves_prior_cache_value() {
        let dir = tempfile::tempdir().unwrap();
        let cache = CacheStore::open(&dir.path().join("cache.redb"), false).unwrap();
        let key = cache_key("fixture", "jira", "DEMO-1");
        cache
            .put(
                &key,
                "fixture",
                "jira",
                "DEMO-1",
                CacheTier::Content,
                b"original",
            )
            .unwrap();
        let generation = cache.generation().unwrap();
        let calls = std::cell::Cell::new(0);
        // Guard sequence: entry, encoded, lock entry, before lock, after lock,
        // opened DB, begun transaction, before commit. Refuse only the last
        // checkpoint after tentative writes; redb rolls back on transaction drop.
        let error = cache
            .put_at_generation_checked(
                CacheWrite {
                    key: &key,
                    profile: "fixture",
                    service: "jira",
                    resource: "DEMO-1",
                    tier: CacheTier::Content,
                    payload: b"cancelled replacement",
                },
                Some(generation),
                true,
                &|| {
                    calls.set(calls.get() + 1);
                    anyhow::ensure!(calls.get() != 8, "synthetic cancelled before commit");
                    Ok(())
                },
            )
            .unwrap_err();
        assert_eq!(error.to_string(), "synthetic cancelled before commit");
        assert_eq!(calls.get(), 8);
        assert_eq!(cache.generation().unwrap(), generation);
        assert!(
            matches!(cache.get(&key, "fixture").unwrap(), CacheHit::Fresh(bytes) if bytes == b"original")
        );
    }

    #[test]
    fn direct_cache_key_mode_never_creates_missing_or_invalid_key() {
        assert!(
            existing_or_create_encryption_key(Err(keyring::Error::NoEntry), false, || panic!(
                "direct read must not create a key"
            ))
            .is_err()
        );
        assert!(
            existing_or_create_encryption_key(Ok(vec![0; 31]), false, || panic!(
                "direct read must not replace a key"
            ))
            .is_err()
        );
        let existing = vec![7; 32];
        assert_eq!(
            existing_or_create_encryption_key(Ok(existing.clone()), false, || panic!("no new key"))
                .unwrap(),
            existing
        );
        assert_eq!(
            existing_or_create_encryption_key(Err(keyring::Error::NoEntry), true, || Ok(vec![
                9;
                32
            ]))
            .unwrap(),
            vec![9; 32]
        );
    }

    fn temporary_cache_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "radar-cache-{name}-{}-{}.redb",
            std::process::id(),
            now_seconds().unwrap()
        ))
    }

    fn remove_cache_files(path: &Path) {
        let _ = std::fs::remove_file(path);
        let mut lock_name = path.as_os_str().to_os_string();
        lock_name.push(".lock");
        let _ = std::fs::remove_file(PathBuf::from(lock_name));
    }

    #[test]
    fn cache_policies_exclude_logs_writes_and_classify_safe_reads() {
        assert_eq!(
            cache_policy("GET", "/rest/api/content/123"),
            Some((CacheTier::Content, "confluence:page:123".into()))
        );
        assert_eq!(
            cache_policy("GET", "/api/v1/namespaces/prod/pods")
                .unwrap()
                .0,
            CacheTier::Operational
        );
        assert!(cache_policy("GET", "/api/search/universal/relative").is_none());
        assert!(cache_policy("GET", "/api/v1/namespaces/prod/pods/pay-1/log").is_none());
        assert!(cache_policy("PATCH", "/apis/apps/v1/deployments/pay").is_none());
    }

    #[test]
    fn cache_keys_include_profile_and_secretless_request_identity() {
        let prod = cache_key(
            "prod",
            "jira",
            "https://jira.local/search?jql=project%3DCORE",
        );
        let uat = cache_key(
            "uat",
            "jira",
            "https://jira.local/search?jql=project%3DCORE",
        );
        assert_ne!(prod, uat);
        assert!(!prod.contains("project"));
        assert_eq!(
            cache_key("prod", "jira", "uri"),
            cache_key("prod", "jira", "uri")
        );
    }

    #[test]
    fn cache_tiers_and_hard_expiration_are_enforced() {
        assert_eq!(CacheTier::Topology.ttl_seconds(), (21_600, 86_400));
        assert_eq!(CacheTier::Content.ttl_seconds(), (900, 3_600));
        assert_eq!(CacheTier::Operational.ttl_seconds(), (20, 45));

        let path = temporary_cache_path("ttl");
        let store = CacheStore::open(&path, false).unwrap();
        let key = cache_key("prod", "confluence", "page:42");
        store
            .put(
                &key,
                "prod",
                "confluence",
                "page:42",
                CacheTier::Content,
                b"cached",
            )
            .unwrap();
        assert_eq!(
            store.get(&key, "prod").unwrap(),
            CacheHit::Fresh(b"cached".to_vec())
        );
        assert_eq!(store.get(&key, "uat").unwrap(), CacheHit::Miss);
        drop(store);
        remove_cache_files(&path);
    }

    #[test]
    fn encrypted_payloads_are_authenticated_and_cache_permissions_are_private() {
        let directory = std::env::temp_dir().join(format!(
            "radar-cache-private-{}-{}",
            std::process::id(),
            now_seconds().unwrap()
        ));
        std::fs::create_dir(&directory).unwrap();
        let path = directory.join("cache.redb");
        secure_parent_permissions(&path).unwrap();
        let mut store = CacheStore::open(&path, false).unwrap();
        store.encryption_key = Some(vec![7; 32]);
        let key = cache_key("prod", "confluence", "page:42");
        store
            .put(
                &key,
                "prod",
                "confluence",
                "page:42",
                CacheTier::Content,
                b"confidential page",
            )
            .unwrap();
        assert_eq!(
            store.get(&key, "prod").unwrap(),
            CacheHit::Fresh(b"confidential page".to_vec())
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&directory).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        drop(store);
        let without_key = CacheStore::open(&path, false).unwrap();
        assert!(without_key.get(&key, "prod").is_err());
        drop(without_key);
        remove_cache_files(&path);
        std::fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn topology_and_content_allow_stale_but_operational_entries_expire_at_soft_ttl() {
        let path = temporary_cache_path("stale");
        let store = CacheStore::open(&path, false).unwrap();
        let topology_key = cache_key("prod", "jira", "transitions:CORE-1");
        let content_key = cache_key("prod", "confluence", "page:42");
        let operational_key = cache_key("prod", "openshift", "pods:prod");
        store
            .put(
                &topology_key,
                "prod",
                "jira",
                "transitions:CORE-1",
                CacheTier::Topology,
                b"topology",
            )
            .unwrap();
        store
            .put(
                &content_key,
                "prod",
                "confluence",
                "page:42",
                CacheTier::Content,
                b"content",
            )
            .unwrap();
        store
            .put(
                &operational_key,
                "prod",
                "openshift",
                "pods:prod",
                CacheTier::Operational,
                b"pods",
            )
            .unwrap();
        store
            .set_entry_age(&topology_key, CacheTier::Topology.ttl_seconds().0 + 1)
            .unwrap();
        store
            .set_entry_age(&content_key, CacheTier::Content.ttl_seconds().0 + 1)
            .unwrap();
        store
            .set_entry_age(&operational_key, CacheTier::Operational.ttl_seconds().0 + 1)
            .unwrap();

        assert_eq!(
            store.get(&topology_key, "prod").unwrap(),
            CacheHit::Stale(b"topology".to_vec())
        );
        assert_eq!(
            store.get(&content_key, "prod").unwrap(),
            CacheHit::Stale(b"content".to_vec())
        );
        assert_eq!(store.get(&operational_key, "prod").unwrap(), CacheHit::Miss);
        store
            .set_entry_age(&content_key, CacheTier::Content.ttl_seconds().1 + 1)
            .unwrap();
        assert_eq!(store.get(&content_key, "prod").unwrap(), CacheHit::Miss);
        drop(store);
        remove_cache_files(&path);
    }

    #[test]
    fn capacity_eviction_removes_the_oldest_quarter_of_entries() {
        let path = temporary_cache_path("eviction");
        let store = CacheStore::open(&path, false).unwrap();
        let now = now_seconds().unwrap();
        let (_file_lock, database) = store.open_locked_database().unwrap();
        let write_txn = database.begin_write().unwrap();
        {
            let mut table = write_txn.open_table(TABLE).unwrap();
            for index in 0..=MAX_CACHE_ENTRIES {
                let key = format!("key-{index:04}");
                let entry = CacheEntry {
                    version: 1,
                    profile: "prod".into(),
                    service: "jira".into(),
                    resource: key.clone(),
                    tier: CacheTier::Operational,
                    created_at: now,
                    last_accessed: now + index as u64,
                    soft_ttl: 20,
                    hard_ttl: 45,
                    encrypted: false,
                    payload: zstd::stream::encode_all(&[0; 8][..], 3).unwrap(),
                };
                table
                    .insert(key.as_str(), bincode::serialize(&entry).unwrap().as_slice())
                    .unwrap();
            }
            evict_if_needed(&mut table).unwrap();
        }
        write_txn.commit().unwrap();
        drop(database);
        drop(_file_lock);

        assert_eq!(store.stats().unwrap().entries, 3_751);
        assert_eq!(store.get("key-0000", "prod").unwrap(), CacheHit::Miss);
        assert_eq!(
            store.get("key-5000", "prod").unwrap(),
            CacheHit::Fresh(vec![0; 8])
        );
        drop(store);
        remove_cache_files(&path);
    }

    #[test]
    fn cache_clear_and_resource_invalidation_remove_matching_profile_only() {
        let path = temporary_cache_path("invalidation");
        let store = CacheStore::open(&path, false).unwrap();
        for (profile, resource) in [
            ("prod", "jira:issue:CORE-1"),
            ("uat", "jira:issue:CORE-1"),
            ("prod", "jira:issue:CORE-2"),
        ] {
            let key = cache_key(profile, "jira", resource);
            store
                .put(
                    &key,
                    profile,
                    "jira",
                    resource,
                    CacheTier::Operational,
                    b"value",
                )
                .unwrap();
        }
        assert_eq!(
            store.invalidate_resource("prod", "jira", "CORE-1").unwrap(),
            1
        );
        assert_eq!(store.stats().unwrap().entries, 2);
        store.clear().unwrap();
        assert_eq!(store.stats().unwrap().entries, 0);
        drop(store);
        remove_cache_files(&path);
    }

    #[test]
    fn successful_writes_invalidate_only_related_service_resources() {
        assert_eq!(
            invalidation_target("POST", "/rest/api/2/issue/CORE-1/comment"),
            Some(("jira", "*".into()))
        );
        assert_eq!(
            invalidation_target("PUT", "/rest/api/content/42"),
            Some(("confluence", "42".into()))
        );
        assert_eq!(
            invalidation_target("POST", "/rest/api/content"),
            Some(("confluence", "*".into()))
        );
        assert_eq!(
            invalidation_target("POST", "/rest/api/2/issue"),
            Some(("jira", "*".into()))
        );
        assert_eq!(
            invalidation_target(
                "POST",
                "/rest/api/1.0/projects/CORE/repos/pay/pull-requests/7/comments"
            ),
            Some(("bitbucket", "*".into()))
        );
        assert_eq!(
            invalidation_target("PATCH", "/apis/apps/v1/namespaces/payments/deployments/api"),
            Some(("openshift", "openshift:pods:payments".into()))
        );
        assert_eq!(invalidation_target("GET", "/rest/api/2/issue/CORE-1"), None);
        assert_eq!(
            invalidation_target("POST", "/rest/tempo-timesheets/4/worklogs"),
            Some(("jira", String::from("*")))
        );
        assert_eq!(
            invalidation_target("POST", "/rest/tempo-timesheets/4/worklogs/search"),
            None
        );
        assert_eq!(
            cache_policy("GET", "/rest/api/2/issue/CORE-1/worklog"),
            None
        );
    }

    #[test]
    fn simultaneous_cache_handles_share_database_safely() {
        let path = temporary_cache_path("multi-handle");
        let first = std::sync::Arc::new(CacheStore::open(&path, false).unwrap());
        let second = std::sync::Arc::new(CacheStore::open(&path, false).unwrap());
        let first_writer = std::sync::Arc::clone(&first);
        let second_writer = std::sync::Arc::clone(&second);
        let first_task = std::thread::spawn(move || {
            for index in 0..10 {
                let resource = format!("shared:first:{index}");
                first_writer
                    .put(
                        &cache_key("prod", "jira", &resource),
                        "prod",
                        "jira",
                        &resource,
                        CacheTier::Operational,
                        b"shared value",
                    )
                    .unwrap();
            }
        });
        let second_task = std::thread::spawn(move || {
            for index in 0..10 {
                let resource = format!("shared:second:{index}");
                second_writer
                    .put(
                        &cache_key("prod", "jira", &resource),
                        "prod",
                        "jira",
                        &resource,
                        CacheTier::Operational,
                        b"shared value",
                    )
                    .unwrap();
            }
        });
        first_task.join().unwrap();
        second_task.join().unwrap();
        assert_eq!(first.stats().unwrap().entries, 20);
        let generation = first.generation().unwrap();
        first.invalidate_service("prod", "jira").unwrap();
        let reopened = CacheStore::open(&path, false).unwrap();
        assert!(reopened.generation().unwrap() > generation);
        assert!(!reopened
            .put_at_generation(
                CacheWrite {
                    key: &cache_key("prod", "jira", "stale-refresh"),
                    profile: "prod",
                    service: "jira",
                    resource: "stale-refresh",
                    tier: CacheTier::Content,
                    payload: b"stale",
                },
                Some(generation),
            )
            .unwrap());
        assert_eq!(second.stats().unwrap().entries, 0);
        drop((first, second, reopened));
        remove_cache_files(&path);
    }
}
