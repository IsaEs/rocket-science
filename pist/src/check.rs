//! `pist check`: başlatmadan önce ayarı ve makineyi denetler. Hiçbir şey değiştirmez.
//!
//! Hata: iki servisin aynı repoyu göstermesi. Uyarı: dolu port, `{port}`
//! kullanmayan run komutu, olmayan repo klasörü, birbirine çok benzeyen servis adları
//! ve ayarda olmadığı halde durumda/loglarda geçen servisler (eski veya yanlış ad).

use crate::config::{Config, State};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warning,
}

#[derive(Debug, Serialize)]
pub struct Finding {
    pub level: Level,
    pub service: Option<String>,
    pub message: String,
}

fn finding(level: Level, service: Option<&str>, message: String) -> Finding {
    Finding {
        level,
        service: service.map(str::to_string),
        message,
    }
}

fn normalized(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// `a` başka bir adın ön ekli/son ekli hali mi (`x-shopping` / `shopping`)?
fn similar(a: &str, b: &str) -> bool {
    if normalized(a) == normalized(b) {
        return true;
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    ["-", "_", "."].iter().any(|sep| {
        long.ends_with(&format!("{sep}{short}")) || long.starts_with(&format!("{short}{sep}"))
    })
}

/// `running`: pencerede çalışan servisler (portları dolu olması normal).
/// `port_busy`: portu dinleyen bir süreç var mı.
pub fn check(
    config: &Config,
    state: &State,
    logged: &BTreeMap<String, Vec<String>>,
    running: &BTreeSet<String>,
    port_busy: impl Fn(u16) -> bool,
) -> Vec<Finding> {
    let mut out = Vec::new();

    // Aynı repoyu gösteren servis/kütüphaneler.
    let mut repos: BTreeMap<std::path::PathBuf, Vec<&str>> = BTreeMap::new();
    for id in config.services.keys().chain(config.libs.keys()) {
        repos.entry(config.repo(id)).or_default().push(id);
    }
    for (repo, ids) in &repos {
        if ids.len() > 1 {
            out.push(finding(
                Level::Error,
                Some(ids[0]),
                format!(
                    "{} aynı repoyu gösteriyor ({}); biri yanlış eşlenmiş olabilir",
                    ids.join(", "),
                    repo.display()
                ),
            ));
        }
    }

    let ids: Vec<&String> = config.services.keys().collect();
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            if similar(a, b) {
                out.push(finding(
                    Level::Warning,
                    Some(a),
                    format!("'{a}' ve '{b}' adları çok benziyor; aynı servis mi?"),
                ));
            }
        }
    }

    for (id, service) in &config.services {
        let port = service.port;
        if port < 1024 {
            out.push(finding(
                Level::Warning,
                Some(id),
                format!("port {port} ayrıcalıklı aralıkta (<1024)"),
            ));
        }
        if !running.contains(id) && port_busy(port) {
            out.push(finding(
                Level::Warning,
                Some(id),
                format!("port {port} şu an başka bir süreç tarafından kullanılıyor; başlatma başarısız olur"),
            ));
        }
        if let Some(run) = &service.run {
            let uses_port =
                run.contains("{port}") || service.env.values().any(|v| v.contains("{port}"));
            if !uses_port {
                out.push(finding(
                    Level::Warning,
                    Some(id),
                    format!("run komutu {{port}} kullanmıyor; servis {port} dışında bir portta açılabilir"),
                ));
            }
        }
        let repo = config.repo(id);
        if !repo.is_dir() {
            out.push(finding(
                Level::Warning,
                Some(id),
                format!("repo klasörü yok: {}", repo.display()),
            ));
        }
    }

    // Ayarda olmayan ama durumda veya loglarda geçen adlar.
    let known = |id: &str| config.services.contains_key(id) || config.libs.contains_key(id);
    let mut stale: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (profile, members) in &state.profiles {
        for id in members.keys().filter(|id| !known(id)) {
            stale
                .entry(id.clone())
                .or_default()
                .insert(format!("profil {profile}"));
        }
    }
    for (group, members) in &state.groups {
        for id in members.iter().filter(|id| !known(id)) {
            stale
                .entry(id.clone())
                .or_default()
                .insert(format!("grup {group}"));
        }
    }
    for (profile, services) in logged {
        for id in services.iter().filter(|id| !known(id)) {
            stale
                .entry(id.clone())
                .or_default()
                .insert(format!("{profile} logları"));
        }
    }
    for (id, places) in stale {
        let hint = config
            .services
            .keys()
            .find(|s| similar(s, &id))
            .map(|s| format!("; '{s}' ile aynı servis olabilir"))
            .unwrap_or_default();
        out.push(finding(
            Level::Warning,
            Some(&id),
            format!(
                "'{id}' pist.toml'da yok ama {} içinde geçiyor{hint}",
                places.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Source;

    #[test]
    fn reports_conflicts_busy_ports_and_stale_names() {
        let root = std::env::temp_dir().join(format!("pist-check-{}", std::process::id()));
        std::fs::create_dir_all(root.join("repos/shopping")).unwrap();
        let config = Config::parse(&format!(
            r#"
workspace = '{}'
[services.shopping]
port = 8081
[services.x-shopping]
port = 8082
repo = "repos/shopping"
[services.web]
port = 5173
run = "npm run dev"
[services.api]
port = 8083
"#,
            root.display()
        ))
        .unwrap();
        let mut state = State::default();
        state.profiles.insert(
            "canli".into(),
            [("old-shop".to_string(), Source::Live)].into(),
        );
        let logged = [(
            "canli".to_string(),
            vec!["shopping".to_string(), "x-shop".to_string()],
        )]
        .into();
        let running: BTreeSet<String> = ["api".to_string()].into();
        let busy = |p: u16| p == 8081 || p == 8083;
        let found = check(&config, &state, &logged, &running, busy);
        let has = |level: Level, service: &str, text: &str| {
            found.iter().any(|f| {
                f.level == level
                    && f.service.as_deref() == Some(service)
                    && f.message.contains(text)
            })
        };
        assert!(has(Level::Error, "shopping", "aynı repoyu"), "{found:#?}");
        assert!(has(Level::Warning, "shopping", "çok benziyor"));
        assert!(has(Level::Warning, "shopping", "8081"));
        assert!(
            !found.iter().any(|f| f.message.contains("8083")),
            "running in pist"
        );
        assert!(has(Level::Warning, "web", "{port}"));
        assert!(has(Level::Warning, "web", "repo klasörü yok"));
        assert!(has(Level::Warning, "old-shop", "profil canli"));
        assert!(has(Level::Warning, "x-shop", "canli logları"));
        assert!(!found
            .iter()
            .any(|f| f.service.as_deref() == Some("shopping")
                && f.message.contains("pist.toml'da yok")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn similar_names() {
        assert!(similar("shopping", "x-shopping"));
        assert!(similar("Order_Api", "order-api"));
        assert!(similar("order", "order.api"));
        assert!(!similar("order", "border"));
        assert!(!similar("shop", "shopping"));
    }
}
