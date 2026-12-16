//! Repo klasörünü tarayıp pist.toml için servis satırları önerir.

use crate::config::{self, Config};
use regex::Regex;
use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

fn resource_files(module: &Path) -> Vec<String> {
    let resources = module.join("src/main/resources");
    let mut names = vec!["application-local", "application"]
        .into_iter()
        .flat_map(|n| ["yml", "yaml", "properties"].map(|e| format!("{n}.{e}")))
        .collect::<Vec<_>>();
    names.retain(|n| resources.join(n).is_file());
    names
        .iter()
        .filter_map(|n| fs::read_to_string(resources.join(n)).ok())
        .collect()
}

/// `server.port=8081`, `port: ${PORT:8081}` gibi yazımlardan sayıyı alır.
fn server_port(text: &str) -> Option<u16> {
    let property = Regex::new(r"(?m)^\s*server\.port\s*[=:]\s*(.+)$").expect("sabit desen");
    // YAML: `server:` bloğunun içindeki girintili `port:` satırı.
    let yaml = Regex::new(r"(?m)^server:\s*\n(?:[ \t]+.*\n|\s*\n)*?[ \t]+port:\s*(.+)$")
        .expect("sabit desen");
    let value = property
        .captures(text)
        .or_else(|| yaml.captures(text))?
        .get(1)?
        .as_str();
    let number = Regex::new(r"\d+").expect("sabit desen");
    number.find(value)?.as_str().parse().ok()
}

/// Spring Boot uygulamasının bulunduğu modül ("" = repo kökü).
fn boot_module(repo: &Path) -> io::Result<Option<String>> {
    let mut modules = vec![String::new()];
    for entry in fs::read_dir(repo)? {
        let entry = entry?;
        if entry.path().join("pom.xml").is_file() {
            modules.push(entry.file_name().to_string_lossy().into_owned());
        }
    }
    modules.sort();
    let has_resources = |m: &String| !resource_files(&repo.join(m)).is_empty();
    let has_plugin = |m: &String| {
        repo.join(m).join("src/main/java").is_dir()
            && fs::read_to_string(repo.join(m).join("pom.xml"))
                .is_ok_and(|pom| pom.contains("spring-boot-maven-plugin"))
    };
    Ok(modules
        .iter()
        .find(|m| has_resources(m))
        .or_else(|| modules.iter().find(|m| has_plugin(m)))
        .cloned())
}

fn table(kind: &str, name: &str) -> String {
    if name.contains('.') {
        format!("[{kind}.\"{name}\"]")
    } else {
        format!("[{kind}.{name}]")
    }
}

/// Ayarda olmayan repolar için eklenecek TOML; bulunan yoksa boş.
pub fn scan(config: &Config) -> io::Result<String> {
    let root = config.repos_dir();
    let mut repos: Vec<_> = fs::read_dir(&root)
        .map_err(|e| {
            config::err(format!(
                "{} okunamadı: {e}. Ayarlar'da repos satırına ana klonlarının klasörünü yaz.",
                root.display()
            ))
        })?
        .collect::<io::Result<_>>()?;
    repos.sort_by_key(|e| e.file_name());

    let mut ports: BTreeSet<u16> = config.services.values().map(|s| s.port).collect();
    let mut out = String::new();
    for entry in repos {
        let repo = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if !repo.join(".git").is_dir()
            || config::name(&name).is_err()
            || config.services.contains_key(&name)
            || config.libs.contains_key(&name)
        {
            continue;
        }
        let (found, fallback, mut lines) = if repo.join("pom.xml").is_file() {
            match boot_module(&repo)? {
                None => {
                    out.push_str(&format!("\n{}\n", table("libs", &name)));
                    continue;
                }
                Some(module) => {
                    let port = resource_files(&repo.join(&module))
                        .iter()
                        .find_map(|t| server_port(t));
                    let lines = if module.is_empty() {
                        String::new()
                    } else {
                        format!("jar_dir = \"{module}/target\"\n")
                    };
                    (port, 8080, lines)
                }
            }
        } else if repo.join("package.json").is_file() {
            let npm = if cfg!(windows) { "npm.cmd" } else { "npm" };
            let lines = format!(
                "run = \"{npm} run dev -- --port {{port}} --strictPort\"\nbuild = \"{npm} ci\"\n"
            );
            (None, 5173, lines)
        } else {
            continue;
        };
        let port = match found.filter(|p| *p != 0 && !ports.contains(p)) {
            Some(port) => port,
            None => {
                lines = format!("# port okunamadı veya çakışıyor, kontrol et\n{lines}");
                (fallback..u16::MAX)
                    .find(|p| !ports.contains(p))
                    .ok_or_else(|| config::err("boş port yok"))?
            }
        };
        ports.insert(port);
        out.push_str(&format!(
            "\n{}\nport = {port}\n{lines}",
            table("services", &name)
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_services_and_libraries_that_parse() {
        let root = std::env::temp_dir().join(format!("pist-scan-{}", std::process::id()));
        let write = |path: &str, content: &str| {
            let path = root.join("repos").join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        for repo in ["gateway", "shop.api", "lib", "web", "notes"] {
            write(&format!("{repo}/.git/HEAD"), "x");
        }
        write("gateway/pom.xml", "<project/>");
        write(
            "gateway/src/main/resources/application.yml",
            "spring:\n  application:\n    name: g\nserver:\n  compression: true\n  port: ${PORT:8090}\n",
        );
        write("shop.api/pom.xml", "<project/>");
        write("shop.api/app/pom.xml", "<project/>");
        write(
            "shop.api/app/src/main/resources/application.properties",
            "server.port=8090\n",
        );
        write("lib/pom.xml", "<project/>");
        write("web/package.json", "{}");
        write("web-feature/.git", "gitdir: x");
        write("web-feature/package.json", "{}");

        let base = format!("workspace = '{}'\n", root.display());
        let added = scan(&Config::parse(&base).unwrap()).unwrap();
        let config = Config::parse(&format!("{base}{added}")).unwrap();
        assert_eq!(config.services["gateway"].port, 8090);
        // Çakışan port boş olana kaydırılır.
        assert_eq!(config.services["shop.api"].port, 8080);
        assert!(config.services["shop.api"].jar_dir.is_some());
        assert!(config.services["web"].run.is_some());
        assert!(config.libs.contains_key("lib"));
        assert!(!config.services.contains_key("notes"));
        assert_eq!(scan(&config).unwrap(), "");
        assert!(!config.services.contains_key("web-feature"));
        fs::remove_dir_all(root).unwrap();
    }
}
