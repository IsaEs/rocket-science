pub mod check;
pub mod config;
pub mod control;
#[cfg(test)]
mod e2e;
pub mod errlog;
pub mod form;
pub mod git;
pub mod jira;
pub mod live;
pub mod log_tail;
pub mod logs;
pub mod manual;
pub mod mcp;
pub mod ports;
pub mod runner;
pub mod scan;
pub mod selfupdate;
pub mod state_queue;
pub mod ted_link;
pub mod ui_api;

use clap::{Parser, Subcommand};
use config::name;
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::{Arc, Mutex};

/// Feature servislerini çalıştırır, loglarını toplar ve hatalarını özetler.
#[derive(Parser)]
#[command(
    name = "pist",
    version = selfupdate::version(),
    after_long_help = "BAŞLANGIÇ:\n  pist manual            çevrimdışı tam kılavuz\n  pist manual ayarlar    tüm pist.toml seçenekleri ve örnek\n  pist                   masaüstü penceresi\n  pist check --json      ayar/port kontrolü\n  pist list              kayıtlı feature ve servisler\n  pist errors --help     log analizinin ayrıntıları\n\nstart/stop açık pencereyi kontrol eder; worktree, fetch yapıp yerelde branch oluşturabilir."
)]
struct Cli {
    /// Komut verilmezse masaüstü penceresi açılır.
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Çevrimdışı kullanım kılavuzu; config, örnekler ve güvenlik.
    Manual {
        /// Bölüm seçin; boş bırakılırsa tüm kullanım kılavuzu.
        #[arg(value_enum)]
        topic: Option<manual::Topic>,
    },
    /// Bir servisi çalıştır ve çıktısını kaydet: pist run PROJ-1 shopping -- java -jar app.jar
    #[command(
        after_long_help = "Örnek: pist run PROJ-123 shopping -- java -jar shopping.jar\n-- işaretinden sonrası program ve ona ait parametrelerdir."
    )]
    Run {
        #[arg(value_parser = name)]
        feature: String,
        #[arg(value_parser = name)]
        service: String,
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Kayıtlı feature ve servisleri listele
    List,
    /// Başlatmadan önce ayarı denetle: aynı repo, dolu port, benzer/eski servis adları
    Check {
        #[arg(long)]
        json: bool,
    },
    /// Hataları gruplayıp özetle (her servisin son çalıştırması)
    #[command(
        after_long_help = "Örnek: pist errors PROJ-123 --service shopping --limit 10 --json\nSon çalıştırma varsayılandır; --all geçmişi, --warn uyarıları ekler."
    )]
    Errors {
        #[arg(value_parser = name)]
        feature: String,
        #[arg(short, long, value_parser = name)]
        service: Option<String>,
        /// Eski çalıştırmaları da tara
        #[arg(long)]
        all: bool,
        /// WARN satırlarını da ekle
        #[arg(long)]
        warn: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Tek bir hatanın tam stack trace'i
    Show {
        #[arg(value_parser = name)]
        feature: String,
        id: String,
    },
    /// Ham log satırları (son çalıştırma)
    Logs {
        #[arg(value_parser = name)]
        feature: String,
        #[arg(short, long, value_parser = name)]
        service: Option<String>,
        /// Yalnız bu metni içeren satırlar
        #[arg(short, long)]
        grep: Option<String>,
        /// Servis başına son satır sayısı; toplam en fazla 10.000 satır / 4 MiB
        #[arg(short = 'n', long, default_value_t = 100)]
        lines: usize,
    },
    /// Jira task'ı (profil) için servislerin worktree'lerini aç: pist worktree PROJ-123 shopping
    #[command(
        after_long_help = "Örnek: pist worktree PROJ-123 shopping --json\nAna klonda git fetch yapabilir; yeni yerel branch/worktree açar. Var olan worktree korunur.\nKatı mod: pist worktree PROJ-123 shopping --from refs/heads/release/1.4 --origin-url <url> [--branch ad]. Fallback yok: fetch/ref hatasında durur, tam o commit'te açar, push yapmaz."
    )]
    Worktree {
        #[arg(value_parser = name)]
        feature: String,
        /// Verilmezse profilde Feature işaretli servisler
        #[arg(value_parser = name)]
        services: Vec<String>,
        /// Katı mod: başlangıç noktası, tam SHA, refs/heads/<ad> veya refs/tags/<ad>. Tek servisle
        /// kullanılır; fallback yok, fetch/ref hatasında durur, push yapmaz
        #[arg(long)]
        from: Option<String>,
        /// Katı mod: beklenen `remote.origin.url` (birebir eşleşmeli)
        #[arg(long, requires = "from")]
        origin_url: Option<String>,
        /// Katı modda yeni branch adı ([worktree] branch şablonu varsayılan)
        #[arg(long, requires = "from")]
        branch: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Eski düzendeki worktree'yi (alt görev profili) ebeveyn profiline Git ile taşı; yalnız açıkça istenince
    #[command(
        after_long_help = "Örnek: pist worktree-move PROJ-12 PROJ-1 shopping --branch feature/PROJ-12 --confirm-no-resumable-session\nKaynak worktree kayıtlı ve tam bu branch'te olmalı, hedef boş olmalı; HEAD/index/izlenmeyen dosyalar korunur, hiçbir şey silinmez veya sıfırlanmaz. Aksi halde hata verir ve dokunmaz."
    )]
    WorktreeMove {
        /// Eski profil (alt görev anahtarı)
        #[arg(value_parser = name)]
        from_profile: String,
        /// Yeni profil (ebeveyn hikâye anahtarı)
        #[arg(value_parser = name)]
        to_profile: String,
        #[arg(value_parser = name)]
        service: String,
        /// Worktree'nin tam beklenen branch'i
        #[arg(long)]
        branch: String,
        /// Bu klasörü cwd olarak kullanan devam ettirilebilir ajan oturumu olmadığını onaylarım
        #[arg(long)]
        confirm_no_resumable_session: bool,
        #[arg(long)]
        json: bool,
    },
    /// Branch kaydı olmayan worktree'leri listele; yalnız --confirm ile ve seçilenleri kaydet (taşımaz, değiştirmez)
    #[command(
        after_long_help = "Örnek: pist worktree-adopt   (yalnız listeler)\n        pist worktree-adopt --only PROJ-1/shopping=feature/PROJ-12 --confirm\n        pist worktree-adopt --all --code <liste-kodu> --confirm\nListe: profil, servis, yol, gerçekte checkout edilmiş branch, repo (origin, kimlik bilgisiz), kirli mi. Kaydetmeden önce her satır yeniden denetlenir (kayıtlı worktree, aynı git dizini, symlink yok, branch listedekiyle aynı); anlaşılmayanlar nedeniyle atlanır. Yalnız CLI'dadır (MCP'de bilerek yok)."
    )]
    WorktreeAdopt {
        /// Kaydedilecek satır: `profil/servis=branch` (tekrarlanabilir; branch listedekiyle birebir aynı olmalı)
        #[arg(long = "only", value_name = "PROFİL/SERVİS=BRANCH")]
        only: Vec<String>,
        /// Yalnız bu profil/servisi incele; başka worktree taranmaz (salt okunur).
        #[arg(long, value_name = "PROFİL/SERVİS", conflicts_with_all = ["only", "all", "confirm"])]
        target: Option<String>,
        /// Listelenen ve atlanmayan tüm satırları kaydet; `--code` ile gösterilen listenin kodu gerekir
        #[arg(long, conflicts_with = "only")]
        all: bool,
        /// `--all --confirm` için: listede yazan kod (liste değiştiyse reddedilir)
        #[arg(long, requires = "all")]
        code: Option<String>,
        /// Seçilenleri gerçekten kaydet (bu bayrak olmadan hiçbir şey yazılmaz)
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        json: bool,
    },
    /// Açık penceredeki profilin servislerini başlat (servis verilmezse profildekiler)
    Start {
        #[arg(value_parser = name)]
        feature: String,
        #[arg(value_parser = name)]
        services: Vec<String>,
        /// Zorunlu branch: `servis=branch` (tekrarlanabilir). O worktree'de o branch yoksa çalışmaz
        #[arg(long = "expect", value_parser = parse_expect)]
        expect: Vec<(String, String)>,
    },
    /// Açık penceredeki servisleri durdur (servis verilmezse hepsi)
    Stop {
        #[arg(value_parser = name)]
        services: Vec<String>,
    },
    /// Açık penceredeki servislerin durumu
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Yapay zeka araçları için MCP sunucusu (stdio)
    Mcp,
    /// pist'i en son yayından günceller (pist.toml [update] ayarlarıyla)
    Update {
        /// Yalnız yeni sürüm olup olmadığını söyler, indirmez
        #[arg(long)]
        check: bool,
        /// Yerel (etiketsiz) derlemeyi de en son yayınla değiştirir
        #[arg(long)]
        force: bool,
    },
}

fn log_root() -> io::Result<PathBuf> {
    Ok(config::home()?.join("logs"))
}

fn entries(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found: Vec<PathBuf> = fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<_>>()?;
    found.sort();
    Ok(found)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into()
}

/// (servis, log dosyaları). Dosya adı başlangıç zamanı olduğu için sıralıdır.
fn runs(feature: &str, only: Option<&str>, all: bool) -> io::Result<Vec<(String, Vec<PathBuf>)>> {
    let dir = log_root()?.join(feature);
    if !dir.is_dir() {
        return Err(io::Error::other(format!(
            "'{feature}' için log yok; `pist list` ile bakın"
        )));
    }
    let mut out = Vec::new();
    for service in entries(&dir)?.into_iter().filter(|p| p.is_dir()) {
        let id = file_name(&service);
        if only.is_some_and(|o| o != id) {
            continue;
        }
        let mut files = entries(&service)?;
        files.retain(|f| f.extension().is_some_and(|e| e == "log"));
        if !all {
            files = files.pop().into_iter().collect();
        }
        out.push((id, files));
    }
    if out.is_empty() {
        return Err(io::Error::other("bu servis için log yok"));
    }
    Ok(out)
}

// shortcut: Ctrl+C pist'i de kapatır, servisin kapanış logları eksik kalabilir.
fn run(feature: &str, service: &str, command: &[String]) -> io::Result<u8> {
    let file = runner::create_log(feature, service)?;
    let sink = Arc::new(Mutex::new(runner::Sink::new(
        file,
        service,
        Default::default(),
        true,
    )));
    let mut child = Command::new(&command[0])
        .args(&command[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| io::Error::other(format!("'{}' başlatılamadı: {e}", command[0])))?;
    let pumps = [
        runner::pump(child.stdout.take().expect("piped"), sink.clone()),
        runner::pump(child.stderr.take().expect("piped"), sink),
    ];
    let status = child.wait()?;
    for p in pumps {
        let _ = p.join();
    }
    Ok(status.code().map_or(1, |c| u8::try_from(c).unwrap_or(1)))
}

fn list_of(value: &serde_json::Value) -> String {
    value
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default()
}

/// Hata grupları ve hiç olay tanınamayan servisler.
fn collect(
    feature: &str,
    service: Option<&str>,
    all: bool,
    warn: bool,
    stack_id: Option<&str>,
) -> io::Result<(Vec<logs::Group>, Vec<String>)> {
    let mut groups = logs::Aggregator::default();
    let mut unknown = Vec::new();
    for (service, files) in runs(feature, service, all)? {
        let mut lines = false;
        let mut recognized = false;
        for path in files {
            let file = File::open(&path)?;
            let len = file.metadata()?.len();
            let mut reader = BufReader::with_capacity(64 * 1024, file.take(len));
            // Never include the user's absolute PIST_HOME, or raw log content.
            // Debug formatting escapes control characters in local filenames;
            // known credential patterns in the labels are masked as well.
            let location = |error: io::Error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "{error} [servis {:?}, kayıt {:?}]",
                        logs::redact(&service),
                        logs::redact(&file_name(&path))
                    ),
                )
            };
            let (any, known) = groups
                .read(&mut reader, &service, warn, stack_id)
                .map_err(location)?;
            if reader.get_ref().limit() != 0 {
                return Err(io::Error::other(
                    "Log okunurken kısaldı; eksik rapor döndürülmedi",
                ));
            }
            lines |= any;
            recognized |= known;
        }
        if lines && !recognized {
            unknown.push(service);
        }
    }
    Ok((groups.finish(), unknown))
}

/// `pist check` bulguları; açık pencerede çalışan servislerin portu dolu sayılmaz.
pub(crate) fn checks() -> io::Result<Vec<check::Finding>> {
    let config = config::Config::load()?;
    let state = config::State::load()?;
    let running: std::collections::BTreeSet<String> =
        match control::send(&serde_json::json!({ "op": "status" })) {
            Ok(Some(serde_json::Value::Object(map))) => map.keys().cloned().collect(),
            _ => Default::default(),
        };
    Ok(check::check(
        &config,
        &state,
        &logged()?,
        &running,
        runner::port_open,
    ))
}

/// Log klasörü olan profiller ve servisleri.
pub(crate) fn logged() -> io::Result<std::collections::BTreeMap<String, Vec<String>>> {
    let mut out = std::collections::BTreeMap::new();
    let root = log_root()?;
    if root.is_dir() {
        for feature in entries(&root)?.into_iter().filter(|p| p.is_dir()) {
            let services: Vec<_> = entries(&feature)?
                .iter()
                .filter(|p| p.is_dir())
                .map(|s| file_name(s))
                .collect();
            out.insert(file_name(&feature), services);
        }
    }
    Ok(out)
}

/// Hata özeti (toplam, tanınmayan servisler, maskelenmiş ilk `limit` grup).
pub(crate) fn report(
    feature: &str,
    service: Option<&str>,
    all: bool,
    warn: bool,
    limit: usize,
) -> io::Result<(usize, Vec<String>, Vec<logs::Group>)> {
    let (mut groups, unknown) = collect(feature, service, all, warn, None)?;
    let total = groups.len();
    groups.truncate(limit);
    groups.iter_mut().for_each(logs::Group::redact);
    logs::check_output(&(&groups, &unknown))?;
    Ok((total, unknown, groups))
}

/// Tek hatanın maskelenmiş stack trace'i.
pub(crate) fn stack(feature: &str, id: &str) -> io::Result<Vec<String>> {
    let (groups, _) = collect(feature, None, true, true, Some(id))?;
    let group = groups
        .into_iter()
        .find(|g| g.id == id)
        .ok_or_else(|| io::Error::other(format!("'{id}' bulunamadı")))?;
    let stack: Vec<_> = group.stack.iter().map(|l| logs::redact(l)).collect();
    logs::check_output(&stack)?;
    Ok(stack)
}

/// Son çalıştırmanın maskelenmiş ham satırları, `[servis] satır` biçiminde.
pub(crate) fn tail(
    feature: &str,
    service: Option<&str>,
    grep: Option<&str>,
    lines: usize,
) -> io::Result<Vec<String>> {
    log_tail::validate(lines, grep)?;
    let mut out = Vec::new();
    let mut budget = log_tail::Budget::default();
    for (service, files) in runs(feature, service, false)? {
        for path in files {
            out.extend(log_tail::read(
                File::open(path)?,
                &service,
                grep,
                lines,
                &mut budget,
            )?);
        }
    }
    Ok(out)
}

/// Servis başına worktree hazırlama sonucu. Servis verilmezse profilde Feature olanlar.
pub(crate) fn prepare(
    feature: &str,
    services: Vec<String>,
    strict: Option<git::Strict>,
) -> io::Result<Vec<(String, Result<git::Prepared, String>)>> {
    let config = config::Config::load()?;
    if strict.is_some() && services.is_empty() {
        return Err(io::Error::other(
            "katı mod servis adını açıkça ister; profil varsayılanı kullanılmaz",
        ));
    }
    let mut services = services;
    if services.is_empty() {
        let state = config::State::load()?;
        services = state
            .profiles
            .get(feature)
            .into_iter()
            .flatten()
            .filter(|(_, source)| **source == config::Source::Feature)
            .map(|(id, _)| id.clone())
            .collect();
    }
    if services.is_empty() {
        return Err(io::Error::other(format!(
            "'{feature}' profilinde Feature servis yok; servis adlarını verin"
        )));
    }
    for id in &services {
        if !config.services.contains_key(id) && !config.libs.contains_key(id) {
            return Err(io::Error::other(format!("'{id}' pist.toml içinde yok")));
        }
    }
    if strict.is_some() && services.len() != 1 {
        return Err(io::Error::other(
            "katı mod (from) tam olarak bir servisle kullanılır: başlangıç SHA'sı repoya özeldir",
        ));
    }
    Ok(services
        .into_iter()
        .map(|id| {
            let result = match &strict {
                Some(spec) => git::prepare_strict(&config, feature, &id, spec),
                None => git::prepare(&config, feature, &id),
            }
            .map_err(|e| e.to_string());
            (id, result)
        })
        .collect())
}

/// `worktree-move` işi (CLI ve MCP ortak): servis ayarda olmalı.
pub(crate) fn move_worktree(
    from_profile: &str,
    to_profile: &str,
    service: &str,
    branch: &str,
    confirmed_no_resumable_session: bool,
) -> io::Result<git::Prepared> {
    if !confirmed_no_resumable_session {
        return Err(io::Error::other(
            "taşıma, eski klasörü cwd olarak kullanan devam ettirilebilir bir ajan oturumu olmadığı açıkça onaylanmadan yapılmaz (--confirm-no-resumable-session)",
        ));
    }
    let config = config::Config::load()?;
    if !config.services.contains_key(service) && !config.libs.contains_key(service) {
        return Err(io::Error::other(format!(
            "'{service}' pist.toml içinde yok"
        )));
    }
    git::move_worktree(&config, from_profile, to_profile, service, branch)
}

/// `--expect servis=branch`
fn parse_expect(value: &str) -> Result<(String, String), String> {
    let (service, branch) = value
        .split_once('=')
        .ok_or("servis=branch biçiminde olmalı")?;
    if !git::is_ref(branch) {
        return Err("geçersiz branch adı".into());
    }
    Ok((name(service)?, branch.to_string()))
}

/// Açık pencereye istek; pencere yoksa anlaşılır hata.
fn window(request: serde_json::Value) -> io::Result<serde_json::Value> {
    control::send(&request)?.ok_or_else(|| {
        io::Error::other("pist penceresi açık değil; önce `pist` ile aç (veya `pist mcp` kullan)")
    })
}

fn execute(command: Cmd) -> io::Result<u8> {
    let mut out = io::stdout().lock();
    match command {
        Cmd::Manual { topic } => write!(out, "{}", manual::render(topic))?,
        Cmd::Run {
            feature,
            service,
            command,
        } => {
            drop(out);
            return run(&feature, &service, &command);
        }
        Cmd::Check { json } => {
            let found = checks()?;
            let errors = found
                .iter()
                .filter(|f| f.level == check::Level::Error)
                .count();
            if json {
                writeln!(out, "{}", serde_json::to_string_pretty(&found)?)?;
            } else if found.is_empty() {
                writeln!(out, "Sorun bulunmadı.")?;
            } else {
                for f in &found {
                    let level = match f.level {
                        check::Level::Error => "HATA ",
                        check::Level::Warning => "uyarı",
                    };
                    writeln!(
                        out,
                        "{level} {}: {}",
                        f.service.as_deref().unwrap_or("-"),
                        f.message
                    )?;
                }
            }
            if errors > 0 {
                return Ok(1);
            }
        }
        Cmd::List => {
            for (feature, services) in logged()? {
                writeln!(out, "{feature}: {}", services.join(", "))?;
            }
        }
        Cmd::Errors {
            feature,
            service,
            all,
            warn,
            limit,
            json,
        } => {
            let (total, unknown, groups) = report(&feature, service.as_deref(), all, warn, limit)?;
            for s in &unknown {
                eprintln!("uyarı: {s} logunun biçimi tanınmadı; `pist logs` ile bakın");
            }
            if json {
                let value = serde_json::json!({
                    "feature": feature,
                    "total": total,
                    "unrecognized": unknown,
                    "errors": groups,
                });
                writeln!(out, "{value}")?;
            } else {
                writeln!(out, "{feature}: {total} farklı hata")?;
                for g in groups {
                    let mut block = format!(
                        "\n[{}] {} {} x{}  {} -> {}\n  mesaj: {}\n",
                        g.id, g.service, g.level, g.count, g.first, g.last, g.message
                    );
                    for (label, value) in [
                        ("exception", g.exception),
                        ("kök neden", g.root_cause),
                        ("yer", g.location),
                    ] {
                        if let Some(value) = value {
                            block.push_str(&format!("  {label}: {value}\n"));
                        }
                    }
                    write!(out, "{block}")?;
                }
            }
        }
        Cmd::Show { feature, id } => {
            for line in stack(&feature, &id)? {
                writeln!(out, "{line}")?;
            }
        }
        Cmd::Logs {
            feature,
            service,
            grep,
            lines,
        } => {
            for line in tail(&feature, service.as_deref(), grep.as_deref(), lines)? {
                writeln!(out, "{line}")?;
            }
        }
        Cmd::Worktree {
            feature,
            services,
            from,
            branch,
            origin_url,
            json,
        } => {
            let strict = match (&from, &origin_url) {
                (Some(from), Some(origin_url)) => Some(git::Strict {
                    from,
                    origin_url,
                    branch: branch.as_deref(),
                }),
                (Some(_), None) => {
                    return Err(io::Error::other("--from ile --origin-url zorunlu birlikte"))
                }
                _ => None,
            };
            let results = prepare(&feature, services, strict)?;
            let failed = results.iter().filter(|(_, r)| r.is_err()).count();
            if json {
                let value: serde_json::Map<String, serde_json::Value> = results
                    .into_iter()
                    .map(|(id, r)| {
                        let v = match r {
                            Ok(p) => serde_json::json!(p),
                            Err(e) => serde_json::json!({ "error": e }),
                        };
                        (id, v)
                    })
                    .collect();
                writeln!(out, "{}", serde_json::Value::Object(value))?;
            } else {
                for (id, result) in results {
                    match result {
                        Ok(p) => {
                            let how = match p.how {
                                "found" => "zaten vardı",
                                "existing" => "var olan branch açıldı",
                                _ => "yeni branch",
                            };
                            writeln!(out, "{id}: {} ⎇ {} ({how})", p.dir.display(), p.branch)?;
                            if let Some(w) = &p.warning {
                                writeln!(out, "{id}: UYARI {w}")?;
                            }
                        }
                        Err(e) => writeln!(out, "{id}: HATA {e}")?,
                    }
                }
            }
            if failed > 0 {
                return Ok(1);
            }
        }
        Cmd::WorktreeMove {
            from_profile,
            to_profile,
            service,
            branch,
            confirm_no_resumable_session,
            json,
        } => {
            let moved = move_worktree(
                &from_profile,
                &to_profile,
                &service,
                &branch,
                confirm_no_resumable_session,
            )?;
            if json {
                writeln!(out, "{}", serde_json::json!(moved))?;
            } else {
                writeln!(
                    out,
                    "{service}: {} ⎇ {} (taşındı{})",
                    moved.dir.display(),
                    moved.branch,
                    if moved.dirty { ", kirli" } else { "" }
                )?;
            }
        }
        Cmd::WorktreeAdopt {
            only,
            target,
            all,
            code,
            confirm,
            json,
        } => {
            let config = config::Config::load()?;
            let mut picks: Vec<(String, String, String)> = Vec::new();
            for item in &only {
                let parsed = item.split_once('=').and_then(|(left, branch)| {
                    let (p, svc) = left.split_once('/')?;
                    Some((p.to_string(), svc.to_string(), branch.to_string()))
                });
                let Some(pick) = parsed.filter(|(p, s, b)| {
                    config::name(p).is_ok() && config::name(s).is_ok() && git::is_ref(b)
                }) else {
                    return Err(io::Error::other(format!(
                        "--only '{item}': profil/servis=branch biçiminde olmalı"
                    )));
                };
                if picks.contains(&pick) {
                    return Err(io::Error::other(format!("--only '{item}' birden fazla")));
                }
                picks.push(pick);
            }
            // A selected target must never trigger inspection of unrelated worktrees.
            let rows = if let Some(target) = target {
                let (profile, service) = target
                    .split_once('/')
                    .filter(|(p, s)| config::name(p).is_ok() && config::name(s).is_ok())
                    .ok_or_else(|| io::Error::other("--target profil/servis biçiminde olmalı"))?;
                vec![git::selected_unbound_row(&config, profile, service)]
            } else if !picks.is_empty() {
                picks
                    .iter()
                    .map(|(p, s, _)| git::selected_unbound_row(&config, p, s))
                    .collect()
            } else {
                git::list_unbound(&config)?
            };
            if all {
                picks = rows
                    .iter()
                    .filter(|r| r.skip.is_none())
                    .filter_map(|r| Some((r.profile.clone(), r.service.clone(), r.branch.clone()?)))
                    .collect();
            }
            let list_code = git::list_code(&rows);
            let stale = all && confirm && code.as_deref() != Some(list_code.as_str());
            if stale {
                picks.clear();
            }
            if confirm && picks.is_empty() && !stale {
                return Err(io::Error::other(
                    "--confirm için --only profil/servis=branch veya --all verin; hiçbir şey kaydedilmedi",
                ));
            }
            let mut results = Vec::new();
            let mut failed = 0;
            if confirm {
                for (profile, service, branch) in &picks {
                    let done = git::adopt_unbound(&config, profile, service, branch)
                        .map(|_| ())
                        .map_err(|e| e.to_string());
                    failed += usize::from(done.is_err());
                    results.push((format!("{profile}/{service}"), branch.clone(), done));
                }
            }
            if json {
                writeln!(out, "{}", {
                    let recorded: Vec<String> = results
                        .iter()
                        .filter(|r| r.2.is_ok())
                        .map(|r| format!("{}={}", r.0, r.1))
                        .collect();
                    let failed: Vec<_> = results
                        .iter()
                        .filter_map(|r| {
                            r.2.as_ref().err().map(|e| {
                                serde_json::json!({
                                    "target": r.0,
                                    "error": e,
                                    "rollback_incomplete": e.contains(git::ROLLBACK_INCOMPLETE),
                                })
                            })
                        })
                        .collect();
                    let unknown = failed.iter().any(|f| f["rollback_incomplete"] == true);
                    serde_json::json!({
                        "listed": rows,
                        "code": list_code,
                        "recorded": recorded,
                        "failed": failed,
                        // Yalnız gerçekten kaydedilen varsa true; kalıntı bilinmiyorsa ayrıca işaretlenir.
                        "changed": !recorded.is_empty(),
                        "residue_unknown": unknown,
                    })
                })?;
            } else {
                if rows.is_empty() {
                    writeln!(out, "Kayıtsız worktree yok.")?;
                }
                for r in &rows {
                    match (&r.skip, &r.branch) {
                        (None, Some(b)) => writeln!(
                            out,
                            "{}/{} {} ⎇ {b} repo={}{}",
                            r.profile,
                            r.service,
                            r.path.display(),
                            r.repository.as_deref().unwrap_or("?"),
                            if r.dirty { " (kirli)" } else { "" }
                        )?,
                        (why, _) => writeln!(
                            out,
                            "{}/{} {} ATLANDI: {}",
                            r.profile,
                            r.service,
                            r.path.display(),
                            why.as_deref().unwrap_or("?")
                        )?,
                    }
                }
                for (target, branch, done) in &results {
                    match done {
                        Ok(()) => writeln!(out, "{target}: kaydedildi ⎇ {branch}")?,
                        Err(e) => writeln!(out, "{target}: HATA {e}")?,
                    }
                }
                if !rows.is_empty() {
                    writeln!(
                        out,
                        "Liste kodu: {list_code}\nNot: kayıt branch adını bağlar; worktree'nin doğru tabandan başladığını kanıtlamaz."
                    )?;
                }
                if !confirm && rows.iter().any(|r| r.skip.is_none()) {
                    writeln!(
                        out,
                        "Hiçbir şey değiştirilmedi. Kaydetmek için: --only profil/servis=branch --confirm veya --all --code <liste kodu> --confirm"
                    )?;
                }
            }
            if stale {
                return Err(io::Error::other(format!(
                    "--all için güncel liste kodu gerekir (--code {list_code}); gösterilen liste bununla aynı olmalı, hiçbir şey kaydedilmedi"
                )));
            }
            if failed > 0 {
                return Ok(1);
            }
        }
        Cmd::Start {
            feature,
            services,
            expect,
        } => {
            let mut seen = std::collections::BTreeSet::new();
            if let Some((service, _)) = expect.iter().find(|(s, _)| !seen.insert(s.clone())) {
                return Err(io::Error::other(format!(
                    "--expect: '{service}' birden fazla kez verildi"
                )));
            }
            let expect: serde_json::Map<String, serde_json::Value> = expect
                .into_iter()
                .map(|(service, branch)| (service, serde_json::json!(branch)))
                .collect();
            let mut request = serde_json::json!({
                "op": "start", "profile": feature, "services": services
            });
            if !expect.is_empty() {
                request["expect"] = serde_json::Value::Object(expect);
            }
            let result = window(request)?;
            writeln!(out, "başlatılıyor: {}", list_of(&result["started"]))?;
        }
        Cmd::Stop { services } => {
            let result = window(serde_json::json!({ "op": "stop", "services": services }))?;
            writeln!(out, "durduruluyor: {}", list_of(&result["stopped"]))?;
        }
        Cmd::Status { json } => {
            let result = window(serde_json::json!({ "op": "status" }))?;
            if json {
                writeln!(out, "{result}")?;
            } else if let Some(map) = result.as_object() {
                for (id, s) in map {
                    let detail = s["detail"].as_str().unwrap_or_default();
                    writeln!(
                        out,
                        "{id}: {} {} :{} {}",
                        s["state"].as_str().unwrap_or_default(),
                        s["profile"].as_str().unwrap_or_default(),
                        s["port"],
                        detail
                    )?;
                }
            }
        }
        Cmd::Mcp => {
            drop(out);
            mcp::serve()?;
        }
        Cmd::Update { check, force } => {
            drop(out);
            return update(check, force);
        }
    }
    Ok(0)
}

/// pist.toml yoksa ya da okunamıyorsa varsayılan ayarlar.
fn update_settings() -> config::Update {
    config::Config::load().map(|c| c.update).unwrap_or_default()
}

fn update_source(settings: &config::Update) -> io::Result<selfupdate::Source> {
    selfupdate::Source::resolve(
        settings.repo.as_deref(),
        settings.base.as_deref(),
        settings.proxy.as_deref(),
    )
    .map_err(config::err)
}

/// `pist update`: en son yayını bulur, gerekirse indirip çalışan dosyanın yerine koyar.
static UPDATE_BLOCK: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Bir ön sürüm derlemesi kendini normal sürümle değiştirmesin diye `update` komutunu kapatır.
pub fn block_update(message: &'static str) {
    let _ = UPDATE_BLOCK.set(message);
}

fn update(check_only: bool, force: bool) -> io::Result<u8> {
    if let Some(message) = UPDATE_BLOCK.get() {
        return Err(config::err(*message));
    }
    let source = update_source(&update_settings())?;
    let exe = std::env::current_exe()?;
    selfupdate::cleanup(&exe);
    let (current, latest) = match selfupdate::check(&source).map_err(config::err)? {
        selfupdate::Status::UpToDate(tag) => {
            println!("pist güncel ({tag}).");
            return Ok(0);
        }
        selfupdate::Status::Available { current, latest } => (current, latest),
    };
    let from = current.as_deref().unwrap_or("yerel derleme");
    if check_only {
        println!("Yeni sürüm var: {from} -> {latest}. Kurmak için: pist update");
    } else if current.is_none() && !force {
        println!(
            "Bu yerel bir derleme (sürüm etiketi yok); en son yayın {latest}. Yine de kurmak için: pist update --force"
        );
    } else {
        selfupdate::install(&source, "pist", &latest, &exe).map_err(config::err)?;
        println!("pist {from} -> {latest} güncellendi; pencereyi yeniden açınca geçerli olur.");
    }
    Ok(0)
}

/// Pencere açılınca arka planda: eski dosyaları temizler, yeni yayın varsa kurar.
/// Etiketsiz (yerel) derlemeler ve `[update] auto = false` dokunulmaz.
pub fn background_update() {
    if UPDATE_BLOCK.get().is_some() {
        return;
    }
    std::thread::spawn(|| {
        let Ok(exe) = std::env::current_exe() else {
            return;
        };
        selfupdate::cleanup(&exe);
        let settings = update_settings();
        if !settings.auto || selfupdate::current_tag().is_none() {
            return;
        }
        let result = update_source(&settings)
            .and_then(|source| Ok((selfupdate::check(&source).map_err(config::err)?, source)))
            .and_then(|(status, source)| match status {
                selfupdate::Status::Available { latest, .. } => {
                    selfupdate::install(&source, "pist", &latest, &exe)
                        .map(|_| Some(latest))
                        .map_err(config::err)
                }
                selfupdate::Status::UpToDate(_) => Ok(None),
            });
        match result {
            Ok(Some(tag)) => eprintln!("pist: {tag} kuruldu; bir sonraki açılışta geçerli"),
            Ok(None) => {}
            Err(e) => eprintln!("pist: güncelleme denetlenemedi: {e}"),
        }
    });
}

/// Çift tıklamayla açıldıysa (konsol yalnız bize aitse) konsol penceresini kapat.
/// Tek exe hem CLI hem pencere olsun diye; açılışta konsol bir an görünebilir.
fn detach_own_console() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        extern "system" {
            fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
            fn FreeConsole() -> i32;
        }
        let mut list = [0u32; 2];
        // SAFETY: tampon boyutu doğru veriliyor; iki çağrı da başka bellek almaz.
        unsafe {
            if GetConsoleProcessList(list.as_mut_ptr(), 2) == 1 {
                FreeConsole();
            }
        }
    }
}

/// `pist` komut satırı. Komut verilmezse `window` çağrılır (Tauri veya GPUI pencere arayüzü).
pub fn cli_main(window: fn() -> io::Result<()>) -> ExitCode {
    errlog::install_panic_hook();
    let result = match Cli::parse().command {
        Some(command) => execute(command),
        None => {
            detach_own_console();
            window().map(|()| 0)
        }
    };
    match result {
        Ok(code) => ExitCode::from(code),
        // `pist logs ... | head` gibi erken kapanan boru hata değildir.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            errlog::record_error(&errlog::chain_of(&e));
            eprintln!("pist: {e}");
            ExitCode::FAILURE
        }
    }
}
