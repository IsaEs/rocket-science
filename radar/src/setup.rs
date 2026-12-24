use crate::config::{ProfileConfig, ServiceEndpoint, Settings};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};
use zeroize::Zeroizing;

const EXAMPLE_SETTINGS: &str = include_str!("../settings.example.json");

pub fn init_settings_at(target: &Path, force: bool) -> Result<PathBuf> {
    if target.exists() && !force {
        bail!(
            "Yapılandırma dosyası zaten mevcut: {:?} (üzerine yazmak için --force kullanın)",
            target
        );
    }
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("Dizin oluşturulamadı: {:?}", parent))?;
    }
    fs::write(target, EXAMPLE_SETTINGS)
        .with_context(|| format!("settings.json yazılamadı: {:?}", target))?;
    Ok(target.to_path_buf())
}

pub fn default_init_path(global: bool) -> Result<PathBuf> {
    if global {
        let home = env::var("USERPROFILE")
            .or_else(|_| env::var("HOME"))
            .context("Kullanıcı ana dizini bulunamadı")?;
        Ok(PathBuf::from(home).join(".radar").join("settings.json"))
    } else {
        Ok(PathBuf::from("settings.json"))
    }
}

pub fn run_setup_wizard_at(target: &Path, force: bool) -> Result<PathBuf> {
    if target.exists() && !force {
        bail!(
            "Yapılandırma dosyası zaten mevcut: {:?} (düzenlemek için --force kullanın)",
            target
        );
    }

    eprintln!(
        "Radar kurulum sihirbazı — token değerleri terminalde gizlenir ve OS keyring'de saklanır."
    );
    eprintln!("Bir servisi yapılandırmadan geçmek için URL sorusunu boş bırakın.\n");
    if !io::stdin().is_terminal() {
        bail!("Kurulum sihirbazı interaktif terminal gerektirir");
    }
    let profile_name = prompt("Profil adı", "default")?;
    validate_name("Profil", &profile_name)?;
    let setup_id = random_id()?;
    let mut profile = serde_json::Map::new();

    for (service, label) in [
        ("jira", "Jira"),
        ("confluence", "Confluence"),
        ("bitbucket", "Bitbucket"),
        ("sonarqube", "SonarQube"),
        ("fortify", "Fortify"),
        ("jenkins", "Jenkins"),
    ] {
        let url = prompt(&format!("{label} URL"), "")?;
        if !url.is_empty() {
            validate_url(label, &url)?;
            let username = if service == "jenkins" {
                let name = prompt("Jenkins kullanıcı adı", "")?;
                if name.is_empty() {
                    bail!("Jenkins kullanıcı adı boş olamaz");
                }
                Some(name)
            } else {
                None
            };
            let token = prompt_secret(label)?;
            let account = keyring_account(&profile_name, service, &setup_id);
            store_keyring_secret(&account, &token)?;
            let mut entry = json!({ "url": url, "token": format!("KEYRING:{account}") });
            if let Some(username) = username {
                entry["username"] = json!(username);
            }
            profile.insert(service.to_string(), entry);
        }
    }

    let mut graylog_environments = serde_json::Map::new();
    loop {
        let name = prompt("Graylog ortam adı (bitirmek için boş)", "")?;
        if name.is_empty() {
            break;
        }
        validate_name("Graylog ortamı", &name)?;
        if graylog_environments.contains_key(&name) {
            bail!("Graylog ortamı zaten tanımlı: {name}");
        }
        let url = prompt(&format!("{name} Graylog URL"), "")?;
        validate_url("Graylog", &url)?;
        let token = prompt_secret("Graylog")?;
        let account = keyring_account(&profile_name, &format!("graylog-{name}"), &setup_id);
        store_keyring_secret(&account, &token)?;
        graylog_environments.insert(
            name,
            json!({ "url": url, "token": format!("KEYRING:{account}") }),
        );
    }
    if !graylog_environments.is_empty() {
        let names: Vec<_> = graylog_environments.keys().cloned().collect();
        let default = choose_default("Varsayılan Graylog ortamı", &names)?;
        profile.insert("graylog_default_environment".into(), json!(default));
        profile.insert("graylog_environments".into(), json!(graylog_environments));
    }

    let mut openshift_clusters = serde_json::Map::new();
    loop {
        let name = prompt("OpenShift cluster adı (bitirmek için boş)", "")?;
        if name.is_empty() {
            break;
        }
        validate_name("OpenShift cluster", &name)?;
        if openshift_clusters.contains_key(&name) {
            bail!("OpenShift cluster zaten tanımlı: {name}");
        }
        let api_url = prompt(&format!("{name} OpenShift API URL"), "")?;
        validate_url("OpenShift", &api_url)?;
        let namespace = prompt(&format!("{name} varsayılan namespace (boş olabilir)"), "")?;
        let account = keyring_account(&profile_name, &format!("openshift-{name}"), &setup_id);
        let mode = prompt("OpenShift kimlik doğrulama (token / password)", "token")?;
        let mut endpoint = json!({
            "api_url": api_url,
            "default_namespace": if namespace.is_empty() { Value::Null } else { json!(namespace) }
        });
        match mode.as_str() {
            "token" => {
                let token = prompt_secret("OpenShift")?;
                store_keyring_secret(&account, &token)?;
                endpoint["token"] = json!(format!("KEYRING:{account}"));
            }
            "password" => {
                let authorize_url = prompt(
                    "Güvenilen OpenShift OAuth HTTPS authorize URL (/oauth/authorize)",
                    "",
                )?;
                let username = prompt("OpenShift kullanıcı adı", "")?;
                let secret =
                    Zeroizing::new(rpassword::prompt_password("OpenShift parola (gizli): ")?);
                if secret.is_empty() {
                    bail!("OpenShift parola boş olamaz");
                }
                endpoint["username"] = json!(username);
                endpoint["openshift_oauth"] = json!({
                    "authorize_url": authorize_url,
                    "password_ref": format!("KEYRING:{account}")
                });
                // Validate explicit endpoints before writing the credential to the OS keyring.
                crate::tools::openshift::validate_oauth_urls(
                    endpoint["api_url"].as_str().unwrap_or_default(),
                    endpoint["openshift_oauth"]["authorize_url"]
                        .as_str()
                        .unwrap_or_default(),
                    endpoint["username"].as_str().unwrap_or_default(),
                )?;
                store_keyring_secret(&account, &secret)?;
            }
            _ => bail!("OpenShift kimlik doğrulama modu token veya password olmalı"),
        }
        openshift_clusters.insert(name, endpoint);
    }
    if !openshift_clusters.is_empty() {
        let names: Vec<_> = openshift_clusters.keys().cloned().collect();
        let default = choose_default("Varsayılan OpenShift cluster", &names)?;
        profile.insert("openshift_default_cluster".into(), json!(default));
        profile.insert("openshift_clusters".into(), json!(openshift_clusters));
    }

    let reviewers = prompt("Bitbucket varsayılan reviewer kullanıcıları (virgülle)", "")?;
    let reviewers = crate::tools::bitbucket::parse_reviewer_list(&reviewers)?;
    profile.insert("bitbucket_default_reviewers".into(), json!(reviewers));

    let mut settings: Value = serde_json::from_str(EXAMPLE_SETTINGS)?;
    settings["active_profile"] = json!(profile_name);
    settings["profiles"] = Value::Object(
        [(profile_name, Value::Object(profile))]
            .into_iter()
            .collect(),
    );
    write_settings_private(target, force, &settings)?;
    Ok(target.to_path_buf())
}

fn prompt(label: &str, default: &str) -> Result<String> {
    if default.is_empty() {
        eprint!("{label}: ");
    } else {
        eprint!("{label} [{default}]: ");
    }
    io::stderr().flush()?;
    let mut value = String::new();
    if io::stdin().read_line(&mut value)? == 0 {
        bail!("Kurulum girdisi beklenmedik şekilde sona erdi");
    }
    let value = value.trim().to_string();
    Ok(if value.is_empty() {
        default.to_string()
    } else {
        value
    })
}

fn prompt_secret(service: &str) -> Result<Zeroizing<String>> {
    let token = Zeroizing::new(rpassword::prompt_password(format!(
        "{service} token (gizli): "
    ))?);
    if token.trim().is_empty() {
        bail!("{service} token boş olamaz");
    }
    Ok(token)
}

fn validate_name(label: &str, name: &str) -> Result<()> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        bail!("{label} adı harf, rakam, nokta, tire veya alt çizgi içermeli");
    }
    Ok(())
}

fn validate_url(service: &str, value: &str) -> Result<()> {
    let url = reqwest::Url::parse(value).with_context(|| format!("{service} URL geçersiz"))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        bail!("{service} URL http:// veya https:// ile başlamalı");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("{service} URL kullanıcı adı veya parola içermemeli");
    }
    Ok(())
}

fn random_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes)
        .map_err(|err| anyhow::anyhow!("Rastgele kimlik oluşturulamadı: {err}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn keyring_account(profile: &str, service: &str, setup_id: &str) -> String {
    format!("{profile}/{setup_id}/{service}")
}

fn store_keyring_secret(account: &str, secret: &str) -> Result<()> {
    keyring::Entry::new("radar", account)
        .with_context(|| format!("OS keyring girdisi oluşturulamadı: {account}"))?
        .set_password(secret)
        .with_context(|| format!("Token OS keyring'e kaydedilemedi: {account}"))
}

fn choose_default(label: &str, values: &[String]) -> Result<String> {
    let default = values.first().map(String::as_str).unwrap_or_default();
    let selected = prompt(label, default)?;
    if !values.iter().any(|value| value == &selected) {
        bail!("'{selected}' listede tanımlı değil");
    }
    Ok(selected)
}

fn write_settings_private(target: &Path, force: bool, settings: &Value) -> Result<()> {
    if target.exists() && !force {
        bail!("Yapılandırma zaten mevcut: {:?}", target);
    }
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("Dizin oluşturulamadı: {:?}", parent))?;
    }
    let temporary = target.with_extension(format!("json.tmp-{}", random_id()?));
    let contents = serde_json::to_vec_pretty(settings)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .with_context(|| format!("Geçici yapılandırma oluşturulamadı: {:?}", temporary))?;
    let result = (|| -> io::Result<()> {
        file.write_all(&contents)?;
        file.sync_all()?;
        drop(file);
        if force {
            fs::rename(&temporary, target)?;
        } else {
            fs::hard_link(&temporary, target)?;
            fs::remove_file(&temporary)?;
        }
        Ok(())
    })()
    .with_context(|| format!("settings.json yazılamadı: {:?}", target));
    if result.is_err() && temporary.exists() {
        fs::remove_file(&temporary)
            .with_context(|| format!("Geçici yapılandırma temizlenemedi: {:?}", temporary))?;
    }
    result
}

pub fn inspect_profile(settings: &Settings, profile_override: Option<&str>) -> Result<Value> {
    let active = profile_override.unwrap_or(&settings.active_profile);
    let profile = settings.profile(profile_override)?;
    let services = collect_service_checks(profile);

    Ok(json!({
        "status": "ok",
        "active_profile": active,
        "network": {
            "accept_invalid_certs": settings.network.accept_invalid_certs,
            "timeout_seconds": settings.network.timeout_seconds,
            "bypass_proxy": settings.network.bypass_proxy
        },
        "services": services
    }))
}

pub fn run_doctor(profile_override: Option<&str>) -> Result<Value> {
    let settings = match Settings::load_optional()? {
        Some(s) => s,
        None => {
            return Ok(json!({
                "status": "missing_config",
                "message": "settings.json bulunamadı. Başlamak için `radar init` çalıştırın.",
                "services": []
            }));
        }
    };
    inspect_profile(&settings, profile_override)
}

fn collect_service_checks(profile: &ProfileConfig) -> Vec<Value> {
    let entries: [(&str, Option<&ServiceEndpoint>); 6] = [
        ("jira", profile.jira.as_ref()),
        ("confluence", profile.confluence.as_ref()),
        ("bitbucket", profile.bitbucket.as_ref()),
        ("sonarqube", profile.sonarqube.as_ref()),
        ("fortify", profile.fortify.as_ref()),
        ("jenkins", profile.jenkins.as_ref()),
    ];

    let mut checks: Vec<Value> = entries
        .into_iter()
        .map(|(name, cfg)| check_service(name, cfg))
        .collect();
    for (name, legacy, endpoints, selected) in [
        (
            "openshift",
            profile.openshift.as_ref(),
            &profile.openshift_clusters,
            profile.openshift_endpoint(None),
        ),
        (
            "graylog",
            profile.graylog.as_ref(),
            &profile.graylog_environments,
            profile.graylog_endpoint(None),
        ),
    ] {
        if legacy.is_some() || endpoints.is_empty() {
            checks.push(check_service(name, legacy));
        }
        let mut names: Vec<_> = endpoints.keys().collect();
        names.sort();
        for instance in names {
            let mut check = check_service(name, endpoints.get(instance));
            check["instance"] = json!(instance);
            checks.push(check);
        }
        if let Err(err) = selected {
            checks.push(
                json!({ "service": name, "status": "invalid_selection", "error": err.to_string() }),
            );
        }
    }
    let mut db_names: Vec<_> = profile.databases.keys().collect();
    db_names.sort();
    for name in db_names {
        checks.push(check_database(name, &profile.databases[name]));
    }
    checks
}

/// Ağ yok: yalnızca zorunlu alanları ve parola kaynağını denetler.
fn check_database(name: &str, db: &crate::config::DatabaseConfig) -> Value {
    use crate::config::DatabaseKind;
    let missing: Vec<&str> = match db.kind {
        DatabaseKind::Postgres => [
            ("host", db.host.is_none()),
            ("database", db.database.is_none()),
            ("username", db.username.is_none()),
        ],
        DatabaseKind::Couchbase => [
            ("url", db.url.is_none()),
            ("username", db.username.is_none()),
            ("", false),
        ],
    }
    .into_iter()
    .filter_map(|(field, absent)| absent.then_some(field))
    .collect();
    let kind = match db.kind {
        DatabaseKind::Postgres => "postgres",
        DatabaseKind::Couchbase => "couchbase",
    };
    let mut check = json!({
        "service": "database",
        "instance": name,
        "kind": kind,
        "read_only": !db.allow_write,
    });
    if !missing.is_empty() {
        check["status"] = json!("missing_fields");
        check["error"] = json!(format!("Eksik alan: {}", missing.join(", ")));
    } else if let Err(e) = db.resolved_password() {
        check["status"] = json!("missing_token");
        check["error"] = json!(e.to_string());
    } else {
        check["status"] = json!("ready");
    }
    check
}

fn check_service(name: &str, cfg: Option<&ServiceEndpoint>) -> Value {
    let Some(ep) = cfg else {
        return json!({
            "service": name,
            "status": "not_configured"
        });
    };

    if name == "jenkins" && ep.username.is_none() {
        return json!({ "service": name, "status": "missing_username" });
    }

    if name == "openshift" && ep.openshift_oauth.is_some() {
        return match crate::tools::openshift::validate_oauth_config(ep) {
            Ok(()) => json!({"service": name, "status": "ready", "auth_mode": "password_oauth"}),
            Err(_) => {
                json!({"service": name, "status": "invalid_oauth", "auth_mode": "password_oauth",
                "error": "OpenShift OAuth HTTPS URL, kullanıcı adı veya parola referansı eksik/geçersiz"})
            }
        };
    }
    let url_res = ep.base_url(name);
    let token_res = ep.resolved_token();
    let token_source = if let Some(var_name) = ep.token.strip_prefix("ENV:") {
        format!("ENV:{var_name}")
    } else if ep.token.starts_with("KEYRING:") {
        String::from("OS keyring")
    } else {
        String::from("inline")
    };

    match (url_res, token_res) {
        (Ok(url), Ok(_secret)) => json!({
            "service": name,
            "status": "ready",
            "url": url,
            "token_source": token_source
        }),
        (Err(e), _) => json!({
            "service": name,
            "status": "invalid_url",
            "error": e.to_string(),
            "token_source": token_source
        }),
        (Ok(url), Err(e)) => json!({
            "service": name,
            "status": "missing_token",
            "url": url,
            "token_source": token_source,
            "error": e.to_string()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn doctor_reports_database_connections_without_network() {
        let ok: crate::config::DatabaseConfig = serde_json::from_str(
            r#"{"kind":"postgres","host":"h","database":"d","username":"u","token":"p"}"#,
        )
        .unwrap();
        let check = check_database("main", &ok);
        assert_eq!(check["status"], "ready");
        assert_eq!(check["read_only"], true);
        let bad: crate::config::DatabaseConfig =
            serde_json::from_str(r#"{"kind":"couchbase","token":"p"}"#).unwrap();
        let check = check_database("cb", &bad);
        assert_eq!(check["status"], "missing_fields");
        assert!(check["error"].as_str().unwrap().contains("url, username"));
    }

    #[test]
    fn init_settings_creates_file_and_respects_force() {
        let mut dir = env::temp_dir();
        dir.push(format!("radar-init-test-{}", std::process::id()));
        let target = dir.join("settings.json");

        let created = init_settings_at(&target, false).unwrap();
        assert!(created.exists());
        assert!(init_settings_at(&target, false).is_err());
        assert!(init_settings_at(&target, true).is_ok());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wizard_settings_write_private_keyring_references_only() {
        let dir = env::temp_dir().join(format!(
            "radar-wizard-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let target = dir.join("settings.json");
        let value = json!({
            "active_profile": "default",
            "profiles": {
                "default": {
                    "jira": {
                        "url": "https://jira.example.test",
                        "token": "KEYRING:default/jira"
                    }
                }
            }
        });
        write_settings_private(&target, false, &value).unwrap();
        let serialized = fs::read_to_string(&target).unwrap();
        assert!(serialized.contains("KEYRING:default/jira"));
        assert!(!serialized.contains("secret-token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&target).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert!(write_settings_private(&target, false, &value).is_err());
        let replacement = json!({"active_profile": "new"});
        write_settings_private(&target, true, &replacement).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&target).unwrap()).unwrap(),
            replacement
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn keyring_account_names_are_profile_and_service_scoped() {
        assert_eq!(
            keyring_account("dev", "graylog-test", "setup-id"),
            "dev/setup-id/graylog-test"
        );
        assert_ne!(random_id().unwrap(), random_id().unwrap());
        assert!(validate_url("Jira", "https://user:secret@example.test").is_err());
    }

    #[test]
    fn inspect_profile_reports_ready_and_missing_tokens_without_leaking_secrets() {
        let raw = include_str!("../settings.example.json");
        let mut settings: Settings = serde_json::from_str(raw).unwrap();
        let var_name = "RADAR_DOCTOR_TEST_TOKEN";
        env::set_var(var_name, "super-secret-do-not-print");

        if let Some(jira) = settings
            .profiles
            .get_mut("default")
            .and_then(|p| p.jira.as_mut())
        {
            jira.token = zeroize::Zeroizing::new(format!("ENV:{var_name}"));
        }

        let report = inspect_profile(&settings, None).unwrap();
        let serialized = report.to_string();
        assert!(!serialized.contains("super-secret-do-not-print"));

        let services = report["services"].as_array().unwrap();
        let jira = services.iter().find(|s| s["service"] == "jira").unwrap();
        assert_eq!(jira["status"], "ready");
        assert_eq!(jira["token_source"], format!("ENV:{var_name}"));

        let confluence = services
            .iter()
            .find(|s| s["service"] == "confluence")
            .unwrap();
        assert_eq!(confluence["status"], "missing_token");

        env::remove_var(var_name);
    }

    #[test]
    fn doctor_reports_each_named_instance_and_bad_default() {
        let mut settings: Settings =
            serde_json::from_str(include_str!("../settings.example.json")).unwrap();
        let profile = settings.profiles.get_mut("default").unwrap();
        profile.openshift_default_cluster = Some("missing".into());
        let report = inspect_profile(&settings, None).unwrap();
        let services = report["services"].as_array().unwrap();
        for (service, instance) in [
            ("openshift", "prod"),
            ("openshift", "test"),
            ("graylog", "prod"),
            ("graylog", "test"),
        ] {
            assert!(services
                .iter()
                .any(|entry| entry["service"] == service && entry["instance"] == instance));
        }
        assert!(
            services
                .iter()
                .any(|entry| entry["service"] == "openshift"
                    && entry["status"] == "invalid_selection")
        );
    }
}
