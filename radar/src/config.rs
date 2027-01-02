use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, env, fs, path::PathBuf};
use zeroize::Zeroizing;

#[derive(Debug, Deserialize, Clone)]
pub struct Settings {
    pub active_profile: String,
    pub network: NetworkConfig,
    #[serde(default)]
    pub cache: CacheConfig,
    pub profiles: HashMap<String, ProfileConfig>,
}

#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct CacheConfig {
    pub enabled: bool,
    pub encrypt_at_rest: bool,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            encrypt_at_rest: false,
        }
    }
}

#[derive(Debug, Deserialize, Clone, PartialEq, Eq, Hash)]
pub struct NetworkConfig {
    pub accept_invalid_certs: bool,
    pub timeout_seconds: u64,
    pub bypass_proxy: bool,
}

#[derive(Deserialize, Clone)]
pub struct ServiceEndpoint {
    pub url: Option<String>,
    pub api_url: Option<String>,
    /// Jenkins HTTP Basic auth; also OpenShift OAuth login username.
    pub username: Option<String>,
    #[serde(default)]
    pub token: Zeroizing<String>,
    pub openshift_oauth: Option<OpenShiftOAuth>,
    pub default_namespace: Option<String>,
    #[serde(skip)]
    pub(crate) allow_process_environment: Option<bool>,
}

#[derive(Deserialize, Clone)]
pub struct OpenShiftOAuth {
    pub authorize_url: String,
    pub password_ref: String,
    #[serde(skip)]
    resolved_password: Option<Zeroizing<String>>,
}

impl OpenShiftOAuth {
    pub fn password(&self, allow_env: bool) -> Result<Zeroizing<String>> {
        if let Some(password) = &self.resolved_password {
            return Ok(password.clone());
        }
        if self.password_ref.starts_with("KEYRING:")
            || (allow_env && self.password_ref.starts_with("ENV:"))
        {
            return resolve_secret(&self.password_ref);
        }
        bail!("OpenShift parola için ENV: veya KEYRING: referansı gerekli")
    }
}

impl std::fmt::Debug for ServiceEndpoint {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ServiceEndpoint")
            .field("url", &self.url)
            .field("api_url", &self.api_url)
            .field("username", &self.username)
            .field("token", &"<redacted>")
            .field("openshift_oauth", &self.openshift_oauth.is_some())
            .field("default_namespace", &self.default_namespace)
            .finish()
    }
}

#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DatabaseKind {
    Postgres,
    Couchbase,
}

/// Bir veritabanı bağlantısı. Varsayılan salt okunurdur: `allow_write` açık
/// olmadıkça yazma komutu/aracı reddedilir.
#[derive(Deserialize, Clone)]
pub struct DatabaseConfig {
    pub kind: DatabaseKind,
    /// Postgres sunucusu.
    pub host: Option<String>,
    pub port: Option<u16>,
    /// Postgres veritabanı adı.
    pub database: Option<String>,
    /// Couchbase sorgu servisi adresi (örn. https://host:18093).
    pub url: Option<String>,
    pub username: Option<String>,
    /// Parola; `ENV:AD` veya `KEYRING:ad` referansı önerilir.
    #[serde(default)]
    pub token: Zeroizing<String>,
    /// Postgres TLS: `prefer` (varsayılan), `require` veya `disable`.
    pub tls: Option<String>,
    #[serde(default)]
    pub allow_write: bool,
    pub max_rows: Option<usize>,
    pub timeout_seconds: Option<u64>,
    #[serde(skip)]
    pub(crate) allow_process_environment: Option<bool>,
}

impl std::fmt::Debug for DatabaseConfig {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("DatabaseConfig")
            .field("kind", &self.kind)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("database", &self.database)
            .field("url", &self.url)
            .field("username", &self.username)
            .field("token", &"<redacted>")
            .field("allow_write", &self.allow_write)
            .finish()
    }
}

impl DatabaseConfig {
    pub const DEFAULT_MAX_ROWS: usize = 1000;
    pub const DEFAULT_TIMEOUT_SECONDS: u64 = 30;

    pub fn max_rows(&self) -> usize {
        self.max_rows.unwrap_or(Self::DEFAULT_MAX_ROWS).max(1)
    }

    pub fn timeout_seconds(&self) -> u64 {
        self.timeout_seconds
            .unwrap_or(Self::DEFAULT_TIMEOUT_SECONDS)
            .max(1)
    }

    pub fn resolved_password(&self) -> Result<Zeroizing<String>> {
        if self.allow_process_environment == Some(false) && self.token.starts_with("ENV:") {
            let name = self.token.strip_prefix("ENV:").unwrap_or_default();
            bail!("Ortam değişkeni tanımlı değil: {name}");
        }
        resolve_secret(&self.token)
    }
}

#[derive(Debug, Deserialize, Clone)]
pub struct ProfileConfig {
    pub jira: Option<ServiceEndpoint>,
    pub confluence: Option<ServiceEndpoint>,
    /// Explicit opt-in for bounded local mirror agent reads (separate from remote Confluence).
    pub confluence_local: Option<ConfluenceLocalConfig>,
    pub bitbucket: Option<ServiceEndpoint>,
    #[serde(default)]
    pub bitbucket_default_reviewers: Vec<String>,
    pub sonarqube: Option<ServiceEndpoint>,
    pub fortify: Option<ServiceEndpoint>,
    pub graylog: Option<ServiceEndpoint>,
    pub openshift: Option<ServiceEndpoint>,
    pub jenkins: Option<ServiceEndpoint>,
    #[serde(default)]
    pub graylog_environments: HashMap<String, ServiceEndpoint>,
    pub graylog_default_environment: Option<String>,
    #[serde(default)]
    pub openshift_clusters: HashMap<String, ServiceEndpoint>,
    pub openshift_default_cluster: Option<String>,
    #[serde(default)]
    pub release_gate: ReleaseGateConfig,
    /// Graylog mesaj parçalarını birleştirme ayarı (`radar payload join`)
    #[serde(default)]
    pub graylog_chunks: ChunkConfig,
    /// Adlandırılmış veritabanı bağlantıları (Postgres, Couchbase).
    #[serde(default)]
    pub databases: HashMap<String, DatabaseConfig>,
    pub default_database: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ConfluenceLocalConfig {
    #[serde(default)]
    pub enabled: bool,
    pub root: Option<PathBuf>,
}

/// Graylog'da parçalı (chunk) yazılan mesajların birleştirilmesi. Hepsi isteğe bağlıdır.
#[derive(Debug, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ChunkConfig {
    /// Parça sırasını tutan sayısal alan (örn. chunkId)
    pub chunk_field: Option<String>,
    /// Aynı mesaja ait parçaları eşleyen alanlar
    pub chunk_key: Vec<String>,
    /// Mesaj metnini taşıyan alanlar (ilk dolu olan alınır)
    pub message_fields: Vec<String>,
    /// Varsayılanlara ek olarak maskelenecek alan adı parçaları
    pub mask_keys: Vec<String>,
    /// Maskeleme (varsayılan: açık). `false` ise yük değerleri AI'a maskesiz gider.
    pub mask: Option<bool>,
    /// Graylog ortamına göre maskeleme açma/kapama (örn. {"test": false}); `mask`'ı ezer
    pub mask_environments: HashMap<String, bool>,
}

impl ChunkConfig {
    /// Verilen Graylog ortamı için maskeleme açık mı? Ortam ayarı > genel ayar > açık.
    pub fn mask_enabled(&self, environment: Option<&str>) -> bool {
        environment
            .and_then(|e| self.mask_environments.get(e).copied())
            .or(self.mask)
            .unwrap_or(true)
    }
}

/// `radar release-check` kapı kuralları. Her alan CLI/MCP parametresiyle ezilebilir.
#[derive(Debug, Deserialize, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct ReleaseGateConfig {
    pub min_pr_approvals: u32,
    pub jira_statuses: Vec<String>,
    pub require_sonar_pass: bool,
    pub max_fortify_critical: u64,
    pub max_fortify_high: Option<u64>,
}

impl Default for ReleaseGateConfig {
    fn default() -> Self {
        Self {
            min_pr_approvals: 2,
            jira_statuses: vec!["Approved".to_string(), "Ready for Release".to_string()],
            require_sonar_pass: true,
            max_fortify_critical: 0,
            max_fortify_high: None,
        }
    }
}

impl ProfileConfig {
    pub fn resolve_secrets(
        &mut self,
        env_overrides: &HashMap<String, Zeroizing<String>>,
        allow_process_environment: bool,
    ) -> Result<()> {
        for endpoint in [
            self.jira.as_mut(),
            self.confluence.as_mut(),
            self.bitbucket.as_mut(),
            self.sonarqube.as_mut(),
            self.fortify.as_mut(),
            self.graylog.as_mut(),
            self.openshift.as_mut(),
            self.jenkins.as_mut(),
        ]
        .into_iter()
        .flatten()
        .chain(self.graylog_environments.values_mut())
        .chain(self.openshift_clusters.values_mut())
        {
            endpoint.bind_request_environment(env_overrides, allow_process_environment);
        }
        for db in self.databases.values_mut() {
            db.allow_process_environment = Some(allow_process_environment);
            if let Some(name) = db.token.strip_prefix("ENV:") {
                let value = env_overrides
                    .get(name)
                    .map(|value| value.to_string())
                    .or_else(|| {
                        allow_process_environment
                            .then(|| env::var(name).ok())
                            .flatten()
                    });
                if let Some(value) = value {
                    db.token = Zeroizing::new(value);
                }
            }
        }
        Ok(())
    }

    /// Seçilen, varsayılan veya tek tanımlı veritabanı bağlantısı.
    pub fn database(&self, name: Option<&str>) -> Result<(&str, &DatabaseConfig)> {
        if let Some(name) = name.or(self.default_database.as_deref()) {
            return self
                .databases
                .get_key_value(name)
                .map(|(key, db)| (key.as_str(), db))
                .with_context(|| format!("Veritabanı '{name}' bulunamadı"));
        }
        let mut all = self.databases.iter();
        match (all.next(), all.next()) {
            (None, _) => bail!("settings.json içinde 'databases' yapılandırması yok"),
            (Some((key, db)), None) => Ok((key.as_str(), db)),
            _ => bail!(
                "Birden çok veritabanı tanımlı: --db ile seçin veya default_database ayarlayın"
            ),
        }
    }

    pub fn graylog_endpoint(&self, name: Option<&str>) -> Result<Option<&ServiceEndpoint>> {
        select_endpoint(
            "graylog",
            name,
            self.graylog_default_environment.as_deref(),
            &self.graylog_environments,
            self.graylog.as_ref(),
        )
    }

    pub fn openshift_endpoint(&self, name: Option<&str>) -> Result<Option<&ServiceEndpoint>> {
        select_endpoint(
            "openshift",
            name,
            self.openshift_default_cluster.as_deref(),
            &self.openshift_clusters,
            self.openshift.as_ref(),
        )
    }
}

fn select_endpoint<'a>(
    service: &str,
    selected: Option<&str>,
    default: Option<&str>,
    endpoints: &'a HashMap<String, ServiceEndpoint>,
    legacy: Option<&'a ServiceEndpoint>,
) -> Result<Option<&'a ServiceEndpoint>> {
    if let Some(name) = selected.or(default) {
        return endpoints
            .get(name)
            .map(Some)
            .with_context(|| format!("{service} için '{name}' bulunamadı"));
    }
    if legacy.is_some() {
        return Ok(legacy);
    }
    match endpoints.len() {
        0 => Ok(None),
        1 => Ok(endpoints.values().next()),
        _ => bail!("{service} için bir seçim veya varsayılan tanımlanmalı"),
    }
}

impl ServiceEndpoint {
    /// Shared request-scoped ENV binding. The configured Jira reader uses
    /// this only for its selected endpoint; the legacy profile resolver
    /// retains its existing loop across configured services.
    pub(crate) fn bind_request_environment(
        &mut self,
        env_overrides: &HashMap<String, Zeroizing<String>>,
        allow_process_environment: bool,
    ) {
        self.allow_process_environment = Some(allow_process_environment);
        if let Some(oauth) = self.openshift_oauth.as_mut() {
            if let Some(name) = oauth.password_ref.strip_prefix("ENV:") {
                oauth.resolved_password = env_overrides.get(name).cloned();
            }
        }
        if let Some(name) = self.token.strip_prefix("ENV:") {
            let value = env_overrides
                .get(name)
                .map(|value| value.to_string())
                .or_else(|| {
                    allow_process_environment
                        .then(|| env::var(name).ok())
                        .flatten()
                });
            if let Some(value) = value {
                self.token = Zeroizing::new(value);
            }
        }
    }

    /// Returns the trimmed base URL from either `url` or `api_url`.
    pub fn base_url(&self, service_name: &str) -> Result<String> {
        let raw = self
            .url
            .as_deref()
            .or(self.api_url.as_deref())
            .with_context(|| format!("{service_name} için URL veya api_url tanımlı değil"))?;
        Ok(raw.trim_end_matches('/').to_string())
    }

    /// Resolves a token from the process environment, OS keyring, or inline settings.
    pub fn resolved_token(&self) -> Result<Zeroizing<String>> {
        if self.allow_process_environment == Some(false) && self.token.starts_with("ENV:") {
            let name = self.token.strip_prefix("ENV:").unwrap_or_default();
            bail!("Ortam değişkeni tanımlı değil: {name}");
        }
        let token = resolve_secret(&self.token)?;
        if token.trim().is_empty() {
            bail!("Token boş olamaz");
        }
        Ok(token)
    }
}

impl Settings {
    pub fn load() -> Result<Self> {
        let cwd = env::current_dir().context("Current working directory bulunamadı")?;
        Self::load_path(&Self::resolve_path(&cwd)?)
    }

    pub fn load_from(cwd: &std::path::Path) -> Result<Self> {
        if matches!(env::current_dir(), Ok(ref current) if current.as_path() == cwd) {
            Self::load()
        } else {
            Self::load_path(&Self::resolve_path(cwd)?)
        }
    }

    pub fn load_path(path: &std::path::Path) -> Result<Self> {
        let raw = Zeroizing::new(
            fs::read_to_string(path)
                .with_context(|| format!("settings.json okunamadı: {:?}", path))?,
        );
        let settings: Settings = serde_json::from_str(&raw)
            .with_context(|| format!("settings.json ayrıştırılamadı: {:?}", path))?;
        Ok(settings)
    }

    pub fn load_optional() -> Result<Option<Self>> {
        let cwd = env::current_dir().context("Current working directory bulunamadı")?;
        let path = Self::resolve_path(&cwd)?;
        if !path.exists() {
            return Ok(None);
        }
        let raw = Zeroizing::new(
            fs::read_to_string(path.as_path())
                .with_context(|| format!("settings.json okunamadı: {:?}", path))?,
        );
        let settings: Settings = serde_json::from_str(&raw)
            .with_context(|| format!("settings.json ayrıştırılamadı: {:?}", path))?;
        Ok(Some(settings))
    }

    pub fn resolve_path(cwd: &std::path::Path) -> Result<PathBuf> {
        let local_path = cwd.join("settings.json");
        if local_path.exists() {
            return Ok(local_path);
        }
        let home = env::var("USERPROFILE")
            .or_else(|_| env::var("HOME"))
            .context("Kullanıcı ana dizini bulunamadı")?;
        Ok(PathBuf::from(home).join(".radar").join("settings.json"))
    }

    pub fn profile(&self, override_name: Option<&str>) -> Result<&ProfileConfig> {
        let name = override_name.unwrap_or(&self.active_profile);
        self.profiles
            .get(name)
            .with_context(|| format!("Profil bulunamadı: {name}"))
    }

    pub fn resolve_profile_secrets(
        &mut self,
        profile_name: &str,
        env_overrides: &HashMap<String, Zeroizing<String>>,
        allow_process_environment: bool,
    ) -> Result<()> {
        self.profiles
            .get_mut(profile_name)
            .with_context(|| format!("Profil bulunamadı: {profile_name}"))?
            .resolve_secrets(env_overrides, allow_process_environment)
    }
}

pub fn resolve_secret(value: &str) -> Result<Zeroizing<String>> {
    if let Some(var_name) = value.strip_prefix("ENV:") {
        env::var(var_name)
            .map(Zeroizing::new)
            .with_context(|| format!("Ortam değişkeni tanımlı değil: {}", var_name))
    } else if let Some(account) = value.strip_prefix("KEYRING:") {
        let entry = keyring::Entry::new("radar", account)
            .with_context(|| format!("OS keyring girdisi açılamadı: {account}"))?;
        entry
            .get_password()
            .map(Zeroizing::new)
            .with_context(|| format!("OS keyring içinde token bulunamadı: {account}"))
    } else {
        Ok(Zeroizing::new(value.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_secret_literal_and_env() {
        assert_eq!(resolve_secret("raw-token").unwrap().as_str(), "raw-token");
        let var_name = "RADAR_TEST_SECRET_TOKEN_XYZ";
        env::set_var(var_name, "env-secret-123");
        assert_eq!(
            resolve_secret(&format!("ENV:{var_name}")).unwrap().as_str(),
            "env-secret-123"
        );
        env::remove_var(var_name);
        assert!(resolve_secret("ENV:RADAR_DEFINITELY_MISSING_VAR").is_err());
    }

    #[test]
    fn profile_secret_overrides_are_zeroized_and_redacted_from_debug() {
        let stale_env_name = "RADAR_TEST_STALE_TOKEN_XYZ";
        env::set_var(stale_env_name, "stale-token");
        let mut profile = ProfileConfig {
            jira: Some(ServiceEndpoint {
                url: Some("https://jira.example.test".into()),
                api_url: None,
                username: None,
                token: Zeroizing::new("ENV:RADAR_TEST_TOKEN".into()),
                default_namespace: None,
                openshift_oauth: None,
                allow_process_environment: None,
            }),
            confluence: None,
            confluence_local: None,
            bitbucket: None,
            bitbucket_default_reviewers: Vec::new(),
            sonarqube: Some(ServiceEndpoint {
                url: Some("https://sonar.example.test".into()),
                api_url: None,
                username: None,
                token: Zeroizing::new(format!("ENV:{stale_env_name}")),
                default_namespace: None,
                openshift_oauth: None,
                allow_process_environment: None,
            }),
            fortify: None,
            graylog: None,
            openshift: None,
            jenkins: None,
            graylog_environments: HashMap::new(),
            graylog_default_environment: None,
            openshift_clusters: HashMap::new(),
            openshift_default_cluster: None,
            release_gate: Default::default(),
            graylog_chunks: Default::default(),
            databases: HashMap::new(),
            default_database: None,
        };
        let overrides = HashMap::from([(
            String::from("RADAR_TEST_TOKEN"),
            Zeroizing::new(String::from("secret-value")),
        )]);

        profile.resolve_secrets(&overrides, false).unwrap();
        let endpoint = profile.jira.as_ref().unwrap();
        assert_eq!(endpoint.resolved_token().unwrap().as_str(), "secret-value");
        assert_eq!(
            profile.sonarqube.as_ref().unwrap().token.as_str(),
            format!("ENV:{stale_env_name}")
        );
        assert!(profile
            .sonarqube
            .as_ref()
            .unwrap()
            .resolved_token()
            .is_err());
        env::remove_var(stale_env_name);
        assert!(!format!("{profile:?}").contains("secret-value"));
    }

    #[test]
    fn service_endpoint_base_url_prefers_url_and_trims() {
        let ep = ServiceEndpoint {
            url: Some("https://jira.company.local/".to_string()),
            api_url: None,
            username: None,
            token: Zeroizing::new("t".to_string()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
        };
        assert_eq!(ep.base_url("Jira").unwrap(), "https://jira.company.local");

        let ocp = ServiceEndpoint {
            url: None,
            api_url: Some("https://api.ocp.local:6443/".to_string()),
            username: None,
            token: Zeroizing::new("t".to_string()),
            default_namespace: Some("prod".to_string()),
            openshift_oauth: None,
            allow_process_environment: None,
        };
        assert_eq!(
            ocp.base_url("OpenShift").unwrap(),
            "https://api.ocp.local:6443"
        );
    }

    #[test]
    fn parses_example_settings_json() {
        let raw = include_str!("../settings.example.json");
        let parsed: Settings =
            serde_json::from_str(raw).expect("settings.example.json geçerli olmalı");
        assert_eq!(parsed.active_profile, "default");
        assert!(parsed.network.bypass_proxy);
        let prof = parsed.profile(None).unwrap();
        assert!(prof.jira.is_some());
        assert!(prof.confluence.is_some());
        assert!(prof.bitbucket.is_some());
        assert!(prof.sonarqube.is_some());
        assert!(prof.fortify.is_some());
        assert!(prof.jenkins.as_ref().unwrap().username.is_some());
        assert!(prof.graylog_endpoint(None).unwrap().is_some());
        assert!(prof.openshift_endpoint(None).unwrap().is_some());
    }

    #[test]
    fn older_settings_without_cache_use_safe_defaults() {
        let mut value: serde_json::Value =
            serde_json::from_str(include_str!("../settings.example.json")).unwrap();
        value.as_object_mut().unwrap().remove("cache");
        let settings: Settings = serde_json::from_value(value).unwrap();
        assert!(settings.cache.enabled);
        assert!(!settings.cache.encrypt_at_rest);
        assert!(settings
            .profile(None)
            .unwrap()
            .bitbucket_default_reviewers
            .is_empty());
    }

    #[test]
    fn selects_named_endpoints_without_falling_back_on_errors() {
        let settings: Settings =
            serde_json::from_str(include_str!("../settings.example.json")).unwrap();
        let mut profile = settings.profile(None).unwrap().clone();
        assert!(profile
            .graylog_endpoint(None)
            .unwrap()
            .unwrap()
            .url
            .as_deref()
            .unwrap()
            .contains("graylog.company"));
        assert_eq!(
            profile
                .openshift_endpoint(Some("test"))
                .unwrap()
                .unwrap()
                .default_namespace
                .as_deref(),
            Some("test-core")
        );
        assert!(profile.graylog_endpoint(Some("missing")).is_err());
        profile.openshift_default_cluster = Some("missing".into());
        assert!(profile.openshift_endpoint(None).is_err());
        profile.graylog_default_environment = None;
        assert!(profile.graylog_endpoint(None).is_err());
        profile.graylog = profile.graylog_environments.get("prod").cloned();
        assert!(profile.graylog_endpoint(None).unwrap().is_some());
        profile.graylog = None;
        profile.graylog_environments.remove("prod");
        assert!(profile
            .graylog_endpoint(None)
            .unwrap()
            .unwrap()
            .url
            .as_deref()
            .unwrap()
            .contains("graylog-test"));
        profile.graylog_environments.clear();
        assert!(profile.graylog_endpoint(None).unwrap().is_none());
        assert!(profile.graylog_endpoint(Some("test")).is_err());
    }

    #[test]
    fn resolves_and_loads_settings_from_request_working_directory() {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = env::temp_dir().join(format!(
            "radar-settings-context-{}-{unique}",
            std::process::id()
        ));
        let cwd = root.join("project");
        fs::create_dir_all(&cwd).unwrap();
        fs::write(
            cwd.join("settings.json"),
            include_str!("../settings.example.json"),
        )
        .unwrap();

        let path = Settings::resolve_path(&cwd).unwrap();
        assert_eq!(path, cwd.join("settings.json"));
        assert_eq!(
            Settings::load_path(&path).unwrap().active_profile,
            "default"
        );

        fs::remove_dir_all(root).unwrap();
    }
}
