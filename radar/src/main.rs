mod cache;
mod capabilities;
mod client;
mod config;
mod correlation;
#[cfg(test)]
mod e2e_tests;
mod errlog;
mod exceptions;
mod ipc;
mod live;
mod manual;
mod mcp;
mod mirror;
mod mirror_agent;
mod mirror_graph;
#[cfg(test)]
mod mirror_managed_candidate;
mod mirror_md;
mod mirror_sync_preview;
mod mirror_wiki;
mod output;
mod path_segment;
mod payload;
mod payload_cmd;
#[allow(
    dead_code,
    reason = "configured-read control constructors are for the library owner"
)]
mod read_control;
mod release_check;
mod selfupdate;
mod setup;
mod tools;
mod trace;

#[cfg(all(feature = "mimalloc", any(target_os = "linux", target_os = "windows")))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::{CacheConfig, Settings};
use correlation::{diagnose_issue, service_health, DiagnoseOptions, ServiceHealthOptions};
use release_check::{release_check, ExitStatus, ReleaseCheckOptions};
use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, IsTerminal};
use std::path::PathBuf;
use tools::bitbucket::{format_diff_compact, format_diff_text, BitbucketClient};
use tools::confluence::ConfluenceClient;
use tools::fortify::FortifyClient;
use tools::graylog::GraylogClient;
use tools::jenkins::JenkinsClient;
use tools::jira::JiraClient;
use tools::openshift::OpenShiftClient;
use tools::sonarqube::SonarQubeClient;
use tools::tempo::{parse_attribute_pairs, AddTempoWorklog, TempoClient, WorklogSearch};
use tools::worktime::{format_seconds, jira_started, parse_duration_seconds};
use zeroize::Zeroizing;

macro_rules! print {
    ($($arg:tt)*) => {{
        $crate::output::stdout(format_args!($($arg)*)).expect("stdout yazılamadı")
    }};
}

macro_rules! println {
    () => {{
        $crate::output::stdout(format_args!("\n")).expect("stdout yazılamadı")
    }};
    ($($arg:tt)*) => {{
        $crate::output::stdout(format_args!($($arg)*)).expect("stdout yazılamadı");
        $crate::output::stdout(format_args!("\n")).expect("stdout yazılamadı")
    }};
}

#[derive(Parser)]
#[command(
    name = "radar",
    version = selfupdate::version(),
    about = "Kurumsal Data Center CLI & MCP Sunucusu",
    after_long_help = "BAŞLANGIÇ:\n  radar manual                çevrimdışı tam kılavuz\n  radar manual ayarlar        tüm config seçenekleri ve örnek\n  radar init                  örnek settings.json\n  radar setup                 etkileşimli kurulum\n  radar doctor                profil ve token teşhisi\n  radar jira search --help    komutun ayrıntıları\n  radar --json capabilities   araçların makine-okunur read/write/local sınıfları\n\n--fresh: cache okumalarını atlar; sürekli kullanmak istek yükünü artırır.\nYazma işlemleri için radar manual guvenlik bölümünü okuyun."
)]
struct Cli {
    /// Çıktıyı ajan/otomasyon tüketimi için ham JSON olarak basar
    #[arg(long, global = true)]
    json: bool,

    /// settings.json içindeki aktif profili geçersiz kılar
    #[arg(long, global = true)]
    profile: Option<String>,

    /// Cache okumalarını atlar, başarılı yanıtları cache'e yazar
    #[arg(long, global = true)]
    fresh: bool,

    /// Daemon IPC kullanmadan komutu çalıştırır
    #[arg(long, global = true)]
    no_daemon: bool,

    /// Kullanılacak Graylog ortamı
    #[arg(long, global = true)]
    graylog_environment: Option<String>,

    /// Kullanılacak OpenShift cluster
    #[arg(long, global = true)]
    cluster: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Çevrimdışı kullanım kılavuzu; config, örnekler ve güvenlik.
    Manual {
        /// Bölüm seçin; boş bırakılırsa tüm kullanım kılavuzu.
        #[arg(value_enum)]
        topic: Option<manual::Topic>,
    },
    /// Jira Data Center işlemleri
    #[command(
        after_long_help = r#"Örnek: radar jira search --jql "assignee = currentUser()" --limit 20
Issue için: radar jira view PROJ-123
comment, transition, create ve update gibi eylemler dış sistemde yazma yapar."#
    )]
    Jira {
        #[command(subcommand)]
        action: JiraAction,
    },
    /// Confluence Data Center işlemleri
    Confluence {
        #[command(subcommand)]
        action: ConfluenceAction,
    },
    /// Bitbucket Data Center işlemleri
    #[command(visible_alias = "bitbucket")]
    Bb {
        #[command(subcommand)]
        action: BitbucketAction,
    },
    /// OpenShift / Kubernetes REST API işlemleri
    #[command(visible_alias = "openshift")]
    #[command(after_long_help = r#"Örnek: radar --cluster test oc pods -n app-test
radar --cluster test oc logs app-pod -n app-test --tail 100
rollout-restart gerçek Deployment değişikliğidir."#)]
    Oc {
        #[command(subcommand)]
        action: OpenShiftAction,
    },
    /// Log mesajındaki XML/JSON yükünü parça parça incelemek için (harita, alan çekme, birleştirme)
    Payload {
        #[command(subcommand)]
        action: PayloadAction,
    },
    /// Graylog log arama işlemleri
    #[command(
        after_long_help = r#"Örnek: radar --graylog-environment test graylog search --query "level:3" --range 3600 --limit 50
Aralık saniyedir; ortam adı settings.json içindeki bir anahtar olmalı."#
    )]
    Graylog {
        #[command(subcommand)]
        action: GraylogAction,
    },
    /// SonarQube Server kod kalitesi işlemleri
    Sonar {
        #[command(subcommand)]
        action: SonarAction,
    },
    /// Fortify SSC güvenlik bulguları işlemleri
    Fortify {
        #[command(subcommand)]
        action: FortifyAction,
    },
    /// Jenkins job, build ve konsol logu işlemleri
    #[command(after_long_help = r#"Örnek: radar jenkins job --job team/app
radar jenkins build --job team/app --build 42 --summary
radar jenkins log --job team/app --build 42 --lines 100
Job klasörünü veya tüm build geçmişini sürekli sorgulamayın."#)]
    Jenkins {
        #[command(subcommand)]
        action: JenkinsAction,
    },
    /// Postgres / Couchbase sorguları (varsayılan salt okunur)
    #[command(after_long_help = r#"Örnek: radar db list
radar db query "select id, name from users limit 10"
radar db --db orders query "select count(*) from orders"
Bağlantılar settings.json içindeki "databases" bölümünde tanımlanır ve varsayılan
olarak salt okunurdur. `db exec` yalnızca bağlantıda allow_write: true ise çalışır.
Asıl güvence veritabanında yalnızca okuma yetkisi olan bir kullanıcıdır."#)]
    Db {
        /// Bağlantı adı (tek bağlantı veya default_database varsa gerekmez)
        #[arg(long = "db", global = true)]
        db: Option<String>,
        #[command(subcommand)]
        action: DbAction,
    },
    /// Tempo Timesheets worklog işlemleri (Jira bağlantısını kullanır)
    #[command(
        after_long_help = r#"Örnek: radar tempo worklogs --from 2026-01-01 --to 2026-01-01
worklog-add yazma işlemidir. --dry-run ve --idempotency-key seçeneklerini inceleyin."#
    )]
    Tempo {
        #[command(subcommand)]
        action: TempoAction,
    },
    /// Bir Jira issue için tüm sistemlerden paralel tanı raporu toplar
    Diagnose {
        /// Jira issue anahtarı (örn. PROJ-123)
        issue_key: String,
        #[arg(long)]
        project: Option<String>,
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        sonar_project: Option<String>,
        #[arg(short = 'n', long)]
        namespace: Option<String>,
        #[arg(long)]
        graylog_query: Option<String>,
        #[arg(long, default_value_t = 3600)]
        range: u32,
    },
    /// Bir servisin OpenShift, Graylog, SonarQube ve Fortify sağlığını paralel denetler
    ServiceHealth {
        /// Servis adı (örn. payment-service)
        service_name: String,
        #[arg(short = 'n', long)]
        namespace: Option<String>,
        #[arg(long)]
        sonar_project: Option<String>,
        #[arg(long)]
        fortify_version: Option<String>,
        #[arg(long, default_value_t = 900)]
        range: u32,
    },
    /// Correlation/trace id'yi Graylog ve OpenShift pod loglarında arar, tek zaman çizelgesi çıkarır
    Trace {
        /// Correlation id, trace id veya aranacak benzersiz metin
        id: String,
        #[arg(short = 'n', long)]
        namespace: Option<String>,
        /// Yalnız adında bu metin geçen pod'ları tara (örn. servis adı)
        #[arg(long)]
        pod_filter: Option<String>,
        /// Graylog arama süresi (saniye)
        #[arg(long, default_value_t = 3600)]
        range: u32,
        /// Graylog en fazla mesaj
        #[arg(long, default_value_t = 200)]
        limit: u32,
        /// Pod başına okunacak son satır
        #[arg(long, default_value_t = 2000)]
        tail: u32,
        /// Pod loglarını atla, yalnız Graylog ara
        #[arg(long)]
        skip_pods: bool,
    },
    /// Bir PR'ın canlıya çıkışa hazır olup olmadığını denetler (GO: çıkış 0, NO-GO: çıkış 2)
    ReleaseCheck {
        /// Bitbucket proje anahtarı
        #[arg(long)]
        project: String,
        /// Bitbucket repository slug
        #[arg(long)]
        repo: String,
        /// Pull Request ID
        #[arg(long)]
        pr: u64,
        /// Jira issue anahtarı (varsayılan: PR başlığı veya branch adından çıkarılır)
        #[arg(long)]
        issue: Option<String>,
        /// SonarQube proje anahtarı (verilmezse kontrol atlanır)
        #[arg(long)]
        sonar_project: Option<String>,
        /// Fortify Application Version ID (verilmezse kontrol atlanır)
        #[arg(long)]
        fortify_version: Option<String>,
        /// Gereken en az reviewer onayı (varsayılan: release_gate.min_pr_approvals veya 2)
        #[arg(long)]
        min_approvals: Option<u32>,
        /// Kabul edilen Jira statüleri, virgülle ayrılmış
        #[arg(long, value_delimiter = ',')]
        jira_status: Option<Vec<String>>,
        /// İzin verilen en fazla Fortify Critical bulgu (varsayılan: 0)
        #[arg(long)]
        max_fortify_critical: Option<u64>,
        /// İzin verilen en fazla Fortify High bulgu (varsayılan: kontrol edilmez)
        #[arg(long)]
        max_fortify_high: Option<u64>,
        /// Atlanan kontrolleri de NO-GO say
        #[arg(long)]
        strict: bool,
    },
    /// Tüm sistemleri MCP (Model Context Protocol) tool olarak STDIO üzerinden sunar
    Mcp {
        /// settings.json çözümlemesi için mevcut mutlak çalışma dizini (varsayılan: süreç dizini).
        #[arg(long)]
        cwd: Option<std::path::PathBuf>,
        /// Yalnız seçili profilin birebir mutlak kökü ile yerel ayna ajan okumalarını etkinleştir.
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        allow_local_mirror: Option<PathBuf>,
        /// Ek olarak bir Confluence endpoint doğrula. Yalnız salt-okuma uzak ayna önizlemesi.
        #[arg(
            long,
            value_name = "CONFIRMED_ENDPOINT",
            requires = "allow_local_mirror"
        )]
        allow_mirror_remote_preview: Option<String>,
    },
    /// Örnek settings.json yapılandırma dosyasını oluşturur
    Init {
        /// ~/.radar/settings.json konumuna oluşturur
        #[arg(long)]
        global: bool,
        /// Varolan settings.json dosyasının üzerine yazar
        #[arg(long)]
        force: bool,
    },
    /// Ortamları ve token'ları interaktif olarak yapılandırır
    Setup {
        /// ~/.radar/settings.json konumuna yazar
        #[arg(long)]
        global: bool,
        /// Varolan yapılandırmayı değiştirir
        #[arg(long)]
        force: bool,
    },
    /// settings.json ve ENV token yapılandırmalarını denetler (gizli değerleri yazdırmaz)
    Doctor,
    /// radar'ı en son yayından günceller (yayın etiketiyle derlenmiş sürümler için)
    Update {
        /// Yalnız yeni sürüm olup olmadığını söyler, indirmez
        #[arg(long)]
        check: bool,
        /// Yerel (etiketsiz) derlemeyi de en son yayınla değiştirir
        #[arg(long)]
        force: bool,
        /// Yayın kaynağı, sahip/repo (varsayılan: bu sürümü yayınlayan repo)
        #[arg(long, env = "RADAR_UPDATE_REPO")]
        repo: Option<String>,
        /// GitHub ya da aynı yol düzenini kullanan bir ayna (varsayılan https://github.com)
        #[arg(long, env = "RADAR_UPDATE_BASE")]
        base: Option<String>,
        /// curl için proxy, ör. http://proxy:8080
        #[arg(long)]
        proxy: Option<String>,
    },
    /// Bu radar sürümünün komut ve MCP araçlarını okuma/yazma sınıfıyla JSON olarak verir (şema sürümlü)
    Capabilities,
    /// Canlıda çalışan sürümler (servis -> tag/branch); pist ve ted ile ortak dosya
    Live {
        #[command(subcommand)]
        action: Option<LiveAction>,
    },
    /// Yerel cache durumunu görüntüler veya cache'i temizler
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },
    /// Güvenli yerel IPC daemon'ını yönetir
    Daemon {
        #[command(subcommand)]
        action: Option<DaemonAction>,
        #[arg(long, hide = true)]
        internal: bool,
    },
}

#[derive(Subcommand)]
enum DaemonAction {
    /// Daemon'ı başlatır
    Start,
    /// Daemon durumunu gösterir
    Status,
    /// Daemon'ı güvenli biçimde durdurur
    Stop,
}

#[derive(Subcommand)]
enum LiveAction {
    /// Listeyi gösterir (varsayılan)
    List,
    /// Servisin canlı sürümünü yazar
    Set {
        /// Servis adı
        service: String,
        /// Tag veya branch, ör. origin/release/PROJ-1
        reference: String,
    },
    /// Servisi listeden çıkarır
    Unset {
        /// Servis adı
        service: String,
    },
    /// Dosyanın yolunu yazdırır
    Path,
}

#[derive(Subcommand)]
enum CacheAction {
    /// Cache kayıt ve dosya boyutlarını gösterir
    Status,
    /// Tüm profillerin yerel cache kayıtlarını siler
    Clear,
}

#[derive(Subcommand)]
enum JiraAction {
    /// JQL ile issue arar
    Search {
        #[arg(
            short,
            long,
            default_value = "assignee = currentUser() AND resolution = Unresolved"
        )]
        jql: String,
        /// En fazla sonuç (100'den büyükse sayfalar halinde alınır, en fazla 5000)
        #[arg(short, long, default_value_t = 10)]
        limit: u32,
        /// Başlangıç sırası (Jira startAt); devam için önceki çıktının next_start değeri
        #[arg(long, default_value_t = 0)]
        start: u32,
        /// Tüm sonuçları sayfalayarak getirir (en fazla 5000)
        #[arg(long, conflicts_with = "limit")]
        all: bool,
        /// Döndürülecek alanlar (virgülle ayrılmış)
        #[arg(long)]
        fields: Option<String>,
    },
    /// Issue detaylarını ve son yorumları gösterir
    View {
        /// Issue anahtarı (örn. PROJ-123)
        key: String,
        /// Varsayılan alanlara ek olarak istenecek alan ID'leri
        #[arg(long)]
        extra_fields: Option<String>,
    },
    /// Issue kaydına yorum ekler
    Comment {
        /// Issue anahtarı
        key: String,
        #[arg(short, long)]
        text: String,
    },
    /// Issue statüsünü hedef duruma geçirir
    Transition {
        /// Issue anahtarı
        key: String,
        #[arg(
            long,
            conflicts_with = "transition_id",
            required_unless_present = "transition_id"
        )]
        to: Option<String>,
        #[arg(long, conflicts_with = "to", required_unless_present = "to")]
        transition_id: Option<String>,
        /// Jira fields JSON nesnesi
        #[arg(long)]
        fields: Option<String>,
        /// Jira update JSON nesnesi
        #[arg(long)]
        update: Option<String>,
    },
    /// Yeni Jira issue oluşturur
    Create {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        summary: String,
        #[arg(long, conflicts_with = "description_file")]
        description: Option<String>,
        #[arg(long)]
        description_file: Option<PathBuf>,
        #[arg(long, default_value = "Task")]
        issue_type: String,
        #[arg(long)]
        priority: Option<String>,
        #[arg(long, value_delimiter = ',')]
        labels: Vec<String>,
        #[arg(long)]
        parent: Option<String>,
        #[arg(long)]
        assignee: Option<String>,
        /// Ek Jira alanları JSON nesnesi (örn. '{"customfield_10010": 5}')
        #[arg(long, conflicts_with = "fields_file")]
        fields: Option<String>,
        /// Ek Jira alanlarını içeren JSON dosyası
        #[arg(long)]
        fields_file: Option<PathBuf>,
        /// Oluşturmadan gövdeyi ve eksik zorunlu / bilinmeyen alanları gösterir
        #[arg(long)]
        dry_run: bool,
    },
    /// Jira issue alanlarını günceller
    Update {
        key: String,
        #[arg(long)]
        summary: Option<String>,
        #[arg(long, conflicts_with = "description_file")]
        description: Option<String>,
        #[arg(long)]
        description_file: Option<PathBuf>,
        #[arg(long)]
        priority: Option<String>,
        #[arg(long, value_delimiter = ',')]
        labels: Option<Vec<String>>,
        #[arg(long)]
        assignee: Option<String>,
        /// Ek Jira alanları JSON nesnesi (örn. '{"customfield_10010": 5}')
        #[arg(long, conflicts_with = "fields_file")]
        fields: Option<String>,
        /// Ek Jira alanlarını içeren JSON dosyası
        #[arg(long)]
        fields_file: Option<PathBuf>,
        /// Yazmadan gövdeyi ve issue'da düzenlenemeyen alanları gösterir
        #[arg(long)]
        dry_run: bool,
    },
    /// Jira issue'yu kullanıcı adına atar
    Assign {
        key: String,
        #[arg(long)]
        username: String,
    },
    /// Issue alt görevlerini listeler
    Subtasks { key: String },
    /// Issue için geçerli statü geçişlerini listeler
    Transitions { key: String },
    /// Issue'nun statü değişikliği geçmişini gösterir
    StatusHistory { key: String },
    /// Issue düzenlenebilir alanlarını gösterir
    Editmeta {
        key: String,
        #[arg(long)]
        search: Option<String>,
    },
    /// Jira öncelik seçeneklerini listeler
    Priorities,
    /// Jira Data Center kullanıcı adını arar
    User { username: String },
    /// Issue'ya bağlı Bitbucket commit'lerini listeler (Jira development paneli)
    Commits {
        key: String,
        /// Başlangıç günü (YYYY-MM-DD, dahil)
        #[arg(long)]
        from: Option<String>,
        /// Bitiş günü (YYYY-MM-DD, dahil)
        #[arg(long)]
        to: Option<String>,
    },
    /// Issue'ya bağlı Bitbucket pull request'lerini listeler (Jira development paneli)
    Prs { key: String },
    /// Issue worklog kayıtlarını listeler
    Worklogs {
        key: String,
        /// Başlangıç günü (YYYY-MM-DD, dahil)
        #[arg(long)]
        from: Option<String>,
        /// Bitiş günü (YYYY-MM-DD, dahil)
        #[arg(long)]
        to: Option<String>,
    },
    /// Exact authenticated Jira worklog destination (for TED preview).
    WorklogContext,
    /// Read exact positive worklog evidence. Immutable payload JSON via bounded stdin.
    WorklogProof {
        #[arg(long)]
        token: String,
        #[arg(long)]
        id: String,
    },
    /// Mevcut worklog kaydını günceller (id: `jira worklogs` çıktısından); yalnız verilen alanlar değişir
    WorklogUpdate {
        key: String,
        /// Worklog id
        id: String,
        /// Yeni gün (YYYY-MM-DD); verilirse başlangıç saati de yeniden yazılır
        #[arg(long)]
        date: Option<String>,
        /// Başlangıç saati (HH:MM, --date ile)
        #[arg(long, default_value = "09:00")]
        start: String,
        /// Başlangıç saatinin UTC farkı (örn. +03:00)
        #[arg(long, default_value = "+00:00", allow_hyphen_values = true)]
        utc_offset: String,
        /// Yeni süre (örn. 90m, 1h30m)
        #[arg(long)]
        time: Option<String>,
        #[arg(long)]
        comment: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Worklog kaydını siler (kalan tahmin değişmez)
    WorklogDelete {
        key: String,
        /// Worklog id
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Issue'ya worklog ekler (kalan tahmin değişmez)
    WorklogAdd {
        key: String,
        /// Gün (YYYY-MM-DD)
        #[arg(long)]
        date: String,
        /// Başlangıç saati (HH:MM)
        #[arg(long, default_value = "09:00")]
        start: String,
        /// Başlangıç saatinin UTC farkı (örn. +03:00)
        #[arg(long, default_value = "+00:00", allow_hyphen_values = true)]
        utc_offset: String,
        /// Süre (örn. 90m, 1h30m)
        #[arg(long)]
        time: String,
        #[arg(long)]
        comment: Option<String>,
        #[arg(long)]
        dry_run: bool,
        /// TED exact destination JSON, paired with the preview payload token.
        #[arg(long, requires = "exact_token", conflicts_with = "dry_run")]
        exact_context: Option<String>,
        #[arg(long, requires = "exact_context")]
        exact_token: Option<String>,
    },
}

#[derive(Subcommand)]
enum DbAction {
    /// Yapılandırılmış bağlantıları listeler; ağ ve parola kullanmaz
    List,
    /// Salt okunur sorgu (Postgres: tek SQL ifadesi, Couchbase: N1QL)
    Query {
        /// Sorgu metni
        sql: String,
        /// En fazla satır (bağlantıdaki max_rows değerini aşamaz)
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Yazabilen komut; bağlantıda allow_write: true gerekir
    Exec {
        /// Komut metni
        sql: String,
        #[arg(long)]
        limit: Option<usize>,
    },
}

#[derive(Subcommand)]
enum TempoAction {
    /// Read exact unique existing worklog marker evidence. Immutable payload JSON via bounded stdin.
    WorklogProof {
        #[arg(long)]
        token: String,
    },
    /// Tarih aralığındaki Tempo worklog kayıtlarını listeler (varsayılan: token sahibi)
    Worklogs {
        /// Başlangıç günü (YYYY-MM-DD)
        #[arg(long)]
        from: String,
        /// Bitiş günü (YYYY-MM-DD); verilmezse --from ile aynı gün
        #[arg(long)]
        to: Option<String>,
        /// Jira kullanıcı anahtarları (virgülle ayrılmış)
        #[arg(long, value_delimiter = ',')]
        worker: Vec<String>,
        /// Issue anahtarları (virgülle ayrılmış)
        #[arg(long, value_delimiter = ',')]
        issue: Vec<String>,
        /// Proje anahtarları (virgülle ayrılmış)
        #[arg(long, value_delimiter = ',')]
        project: Vec<String>,
    },
    /// Mevcut Tempo worklog kaydını günceller (id: `tempo worklogs` çıktısındaki tempoWorklogId); yalnız verilen alanlar değişir
    WorklogUpdate {
        id: String,
        /// Yeni gün (YYYY-MM-DD); verilirse başlangıç saati de yeniden yazılır
        #[arg(long)]
        date: Option<String>,
        /// Başlangıç saati (HH:MM, --date ile)
        #[arg(long, default_value = "09:00")]
        start: String,
        /// Yeni süre (örn. 90m, 1h30m)
        #[arg(long)]
        time: Option<String>,
        #[arg(long)]
        comment: Option<String>,
        /// Değişecek Tempo iş özniteliği, anahtar=değer (tekrarlanabilir)
        #[arg(long = "attr")]
        attributes: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Tempo worklog kaydını siler (id: `tempo worklogs` çıktısındaki tempoWorklogId)
    WorklogDelete {
        id: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Tempo'ya worklog yazar
    WorklogAdd {
        /// Jira issue anahtarı
        issue: String,
        /// Gün (YYYY-MM-DD)
        #[arg(long)]
        date: String,
        /// Başlangıç saati (HH:MM, Jira sunucusunun saat diliminde)
        #[arg(long, default_value = "09:00")]
        start: String,
        /// Süre (örn. 90m, 1h30m)
        #[arg(long)]
        time: String,
        #[arg(long)]
        comment: Option<String>,
        /// Tempo iş özniteliği, anahtar=değer (tekrarlanabilir)
        #[arg(long = "attr")]
        attributes: Vec<String>,
        /// Jira kullanıcı anahtarı (varsayılan: token sahibi)
        #[arg(long)]
        worker: Option<String>,
        /// Yoruma eklenen benzersiz işaret; aynı gün ve issue'da varsa yeniden yazılmaz
        #[arg(long)]
        idempotency_key: Option<String>,
        #[arg(long)]
        dry_run: bool,
        /// TED exact destination JSON, paired with the preview payload token.
        #[arg(long, requires = "exact_token", conflicts_with = "dry_run")]
        exact_context: Option<String>,
        #[arg(long, requires = "exact_context")]
        exact_token: Option<String>,
        /// Recheck an existing marker only; never create a worklog.
        #[arg(long, requires = "exact_context", conflicts_with = "dry_run")]
        exact_observe_only: bool,
    },
    /// Tempo iş özniteliklerini listeler
    Attributes,
}

#[derive(Subcommand)]
enum ConfluenceAction {
    /// CQL ile Confluence sayfalarını arar
    Search {
        #[arg(short, long)]
        cql: String,
        #[arg(short, long, default_value_t = 10)]
        limit: u32,
    },
    /// Sayfa içeriğini Markdown olarak okur
    Read {
        /// Sayfa ID
        page_id: String,
        /// Ham storage formatını JSON çıktısında dahil et
        #[arg(long)]
        storage: bool,
    },
    /// Space listesini getirir
    Spaces {
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
    },
    /// Space ayrıntılarını anahtarla getirir
    Space { key: String },
    /// Storage formatında Confluence sayfası oluşturur
    CreatePage {
        #[arg(long)]
        space: String,
        #[arg(long)]
        title: String,
        #[arg(
            long,
            conflicts_with = "content_file",
            required_unless_present = "content_file"
        )]
        content: Option<String>,
        #[arg(
            long,
            alias = "storage-file",
            conflicts_with = "content",
            required_unless_present = "content"
        )]
        content_file: Option<PathBuf>,
        #[arg(long)]
        parent_id: Option<String>,
    },
    /// Confluence sayfası içeriğini yeni bir versiyonla günceller
    UpdatePage {
        page_id: String,
        #[arg(
            long,
            conflicts_with = "content_file",
            required_unless_present = "content_file"
        )]
        content: Option<String>,
        #[arg(
            long,
            alias = "storage-file",
            conflicts_with = "content",
            required_unless_present = "content"
        )]
        content_file: Option<PathBuf>,
        #[arg(long)]
        title: Option<String>,
    },
    /// Sayfayı (ve alt ağacını) yerel markdown aynasına çeker
    Pull {
        /// Kök sayfa ID
        page_id: String,
        /// Ayna klasörü (yoksa RADAR_MIRROR_DIR)
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        /// Alt sayfaları çekme
        #[arg(long)]
        no_children: bool,
        /// En fazla alt sayfa derinliği
        #[arg(long, default_value_t = 10)]
        depth: u32,
        /// Yerel değişikliği olan sayfaların üstüne yaz
        #[arg(long)]
        overwrite_dirty: bool,
    },
    /// Aynadaki tüm kaynakları (.radar-mirror listesi) alt ağaçlarıyla yeniden çeker;
    /// taşınan sayfaları yeni yerine götürür, silinenleri _stale/ altına alır
    Sync {
        /// Ayna klasörü (yoksa RADAR_MIRROR_DIR)
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        /// En fazla alt sayfa derinliği
        #[arg(long, default_value_t = 10)]
        depth: u32,
        /// Yerel değişikliği olan sayfaların üstüne yaz
        #[arg(long)]
        overwrite_dirty: bool,
    },
    /// Aynada yerel değişikliği olan sayfaları listeler
    Status {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        /// Confluence'taki sürümle de karşılaştır (ağ gerekir)
        #[arg(long)]
        remote: bool,
    },
    /// Eski biçimdeki aynayı radar biçimine taşır (varsayılan: önizleme)
    Migrate {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        /// Gerçekten uygula
        #[arg(long)]
        apply: bool,
    },
    /// Aynadan deterministik graf üretir ve sorgular
    Graph {
        #[command(subcommand)]
        action: GraphAction,
    },
    /// Aynanın üstündeki wiki/zihinsel model katmanı (ajan yazar, radar denetler)
    Wiki {
        #[command(subcommand)]
        action: WikiAction,
    },
    /// Aynadaki sayfalarda arar
    Find {
        term: String,
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        #[arg(short, long, default_value_t = 50)]
        limit: usize,
    },
    /// Aynadaki tek sayfayı yerel olarak gösterir (meta, alt sayfalar, Markdown)
    Show {
        /// Sayfa ID veya sayfa klasörü
        target: String,
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// Opt-in yerel ayna ajan araması: sayfa/versiyon/hash ve sınırlı satır alıntıları.
    LocalSearch {
        term: String,
        #[arg(long, default_value_t = mirror_agent::DEFAULT_HITS)]
        limit: usize,
        /// Profildeki mutlak kökün aynısı; alternatif kök seçmez.
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
    },
    /// Opt-in yerel ayna ajan okuması: kesin sayısal ID ve sınırlı satır aralığı.
    LocalPage {
        page_id: String,
        #[arg(long, default_value_t = 1)]
        start_line: usize,
        #[arg(long, default_value_t = mirror_agent::DEFAULT_LINES)]
        line_count: usize,
        /// Profildeki mutlak kökün aynısı; alternatif kök seçmez.
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
    },
    /// Observe one legacy page bundle locally; no remote access or apply.
    LocalBundleReadiness {
        page_id: String,
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
        #[arg(long, value_name = "SHA256")]
        expected_revision: Option<String>,
    },
    /// Compare one exact page ID with a separately confirmed endpoint; no sync/write.
    SyncPreview {
        page_id: String,
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
        #[arg(long, value_name = "CONFIRMED_ENDPOINT")]
        confirm_endpoint: String,
    },
    /// Opt-in yerel bağlam: kesin sayfa/sürüm/hash ve sınırlı satır aralıkları.
    LocalContext {
        /// ID:VERSION:SHA256:START:COUNT (en çok 8 bölüm, toplam 100 satır)
        #[arg(long, required = true, value_name = "ID:VERSION:SHA256:START:COUNT")]
        section: Vec<mirror_agent::ContextSection>,
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
    },
    /// Opt-in yerel türetilmiş graf adayları (sayısal ID, doğrulanmamış önbellek).
    LocalGraphNeighbors {
        page_id: String,
        #[arg(long, default_value_t = 1)]
        depth: u32,
        #[arg(long, default_value_t = 50)]
        limit: usize,
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
    },
    /// Opt-in türetilmiş wiki kaynakları: yerel sürüm/hash gözlemi, yazma yok.
    LocalWikiProvenance {
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        confirm_root: PathBuf,
    },
    /// page.md ile son çekilen sürüm arasındaki farkı gösterir (ağ gerekmez)
    Diff {
        /// Sayfa ID veya sayfa klasörü
        target: String,
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// Aynadaki page.md değişikliğini sürüm kontrolüyle Confluence'a gönderir
    Push {
        /// Sayfa ID veya sayfa klasörü
        target: String,
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        /// Göndermeden XHTML üretir ve özet verir
        #[arg(long)]
        dry_run: bool,
        /// Uzak sürüm çakışmasını aş
        #[arg(long)]
        force: bool,
        /// Silinen ham blokları (makro, resim) onayla
        #[arg(long)]
        allow_removals: bool,
        /// --dry-run ile üretilen XHTML'i dosyaya yaz
        #[arg(long)]
        outfile: Option<PathBuf>,
        /// Yalnız bu önizleme ile birebir eşleşen içeriği gönder (TED onay akışı).
        #[arg(long, conflicts_with_all = ["dry_run", "force", "allow_removals"])]
        expected_preview_sha256: Option<String>,
    },
}

#[derive(Subcommand)]
enum GraphAction {
    /// _graph/nodes.jsonl ve edges.jsonl üretir
    Build {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
        /// Yalnız bu Jira proje anahtarlarını say (virgülle); boşsa genel desen
        #[arg(long, value_delimiter = ',')]
        jira_projects: Vec<String>,
    },
    /// Bir düğümün komşuları
    Neighbors {
        id: String,
        #[arg(long, default_value_t = 1)]
        depth: u32,
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// İki düğüm arasındaki en kısa yol
    Path {
        from: String,
        to: String,
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// Hiçbir sayfayla bağlantısı olmayan sayfalar
    Orphans {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// Aynada olmayan sayfaya giden bağlantılar
    BrokenLinks {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum WikiAction {
    /// _wiki iskeletini ve ajan kurallarını (SCHEMA.md) oluşturur
    Init {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// Kaynak, bağlantı ve geçerlilik denetimi
    Lint {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
    /// Kaynağı ilerlemiş (bayat) notlar
    Stale {
        #[arg(long, alias = "out", short = 'm')]
        mirror: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum BitbucketAction {
    /// Repository commit listesini getirir
    Commits {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long = "ref")]
        reference: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: u32,
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
    },
    /// Repository içinde klasörü listeler veya dosyayı satır satır getirir
    Browse {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        /// Klasör veya dosya yolu (boş = kök)
        #[arg(default_value = "")]
        path: String,
        /// Branch, tag veya commit
        #[arg(long = "ref")]
        reference: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: u32,
        #[arg(short, long, default_value_t = 100)]
        limit: u32,
    },
    /// Dosyanın ham içeriğini yazdırır
    Raw {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        path: String,
        #[arg(long = "ref")]
        reference: Option<String>,
    },
    /// Kod araması (Bitbucket Data Center arama servisi)
    Search {
        query: String,
        #[arg(short, long)]
        project: Option<String>,
        #[arg(short, long)]
        repo: Option<String>,
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
    },
    /// Repository branch listesini getirir
    Branches {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        filter: Option<String>,
        /// `modification` (en son değişen önce) veya `alphabetical`
        #[arg(long, value_parser = ["modification", "alphabetical"])]
        order_by: Option<String>,
        #[arg(long, default_value_t = 0)]
        start: u32,
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
        /// displayId'si tam bu ada eşit tek branch'i bulur (tüm sayfalar taranır)
        #[arg(long, conflicts_with_all = ["filter", "order_by", "start"])]
        exact: Option<String>,
    },
    /// Pull Request listesini getirir
    Prs {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(short, long, default_value = "OPEN")]
        state: String,
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
    },
    /// Token sahibinin tüm repolardaki PR'larını getirir
    DashboardPrs {
        /// AUTHOR, REVIEWER veya PARTICIPANT (boşsa hepsi)
        #[arg(long)]
        role: Option<String>,
        #[arg(short, long, default_value = "OPEN")]
        state: String,
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
    },
    /// Pull Request diff içeriğini getirir
    Diff {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        #[arg(long)]
        path: Option<String>,
        #[arg(long, default_value_t = 10)]
        context_lines: u32,
        #[arg(long)]
        whitespace: Option<String>,
        #[arg(long, default_value = "text")]
        format: String,
    },
    /// Commit için CI/CD build statülerini getirir
    Builds {
        /// Git commit hash
        commit: String,
        /// Tüm sayfaları okuyup tam listeyi döndürür (start 0, size, isLastPage true)
        #[arg(long)]
        all: bool,
    },
    /// Pull request ayrıntılarını ve değişen dosyaları getirir
    ViewPr {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
    },
    /// Bitbucket merge ön kontrolü (`canMerge`, `conflicted`, `vetoes`); yalnız okur, merge etmez
    MergeStatus {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
    },
    /// Pull request yorum ve review aktivitelerini listeler
    PrComments {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        /// Exact complete fresh activities for TED gate; reject partial paging.
        #[arg(long)]
        complete: bool,
    },
    /// Pull request oluşturur
    CreatePr {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        from_ref: String,
        #[arg(long)]
        to_ref: String,
        #[arg(short, long)]
        title: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, value_delimiter = ',')]
        reviewers: Vec<String>,
        /// Draft PR oluşturur (Bitbucket Data Center 8.18+)
        #[arg(long)]
        draft: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Pull request'e yorum veya yanıt ekler
    CommentPr {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        #[arg(
            long,
            conflicts_with = "text_file",
            required_unless_present = "text_file"
        )]
        text: Option<String>,
        #[arg(long, conflicts_with = "text", required_unless_present = "text")]
        text_file: Option<PathBuf>,
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        line: Option<u32>,
        #[arg(long)]
        line_type: Option<String>,
        #[arg(long)]
        file_type: Option<String>,
        #[arg(long)]
        diff_type: Option<String>,
        #[arg(long)]
        from_hash: Option<String>,
        #[arg(long)]
        to_hash: Option<String>,
        #[arg(long)]
        source_path: Option<String>,
        #[arg(long)]
        severity: Option<String>,
        #[arg(long)]
        parent_id: Option<u64>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Pull request yorumunu siler
    DeletePrComment {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        #[arg(long)]
        comment_id: u64,
        #[arg(long)]
        version: Option<u64>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Pull request katılımcı review durumunu günceller
    ReviewStatus {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        #[arg(long)]
        user_slug: String,
        #[arg(long)]
        status: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Pull request'i ön kontrollerle onaylar (durum, yazar, conflict, build)
    Approve {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        /// Boşsa token sahibinin kullanıcı adı kullanılır
        #[arg(long)]
        user_slug: Option<String>,
        /// Başarısız ön kontrollere rağmen onaylar
        #[arg(long)]
        force: bool,
        #[arg(long)]
        dry_run: bool,
        /// Exact TED contract: manual or automatic, with all expected refs.
        #[arg(long, value_parser = ["manual", "automatic"], requires_all = ["expected_source", "expected_target", "expected_from", "expected_to", "user_slug"], conflicts_with = "force")]
        exact_mode: Option<String>,
        #[arg(long, requires = "exact_mode")]
        expected_source: Option<String>,
        #[arg(long, requires = "exact_mode")]
        expected_target: Option<String>,
        #[arg(long, requires = "exact_mode")]
        expected_from: Option<String>,
        #[arg(long, requires = "exact_mode")]
        expected_to: Option<String>,
    },
    /// Açık pull request'i reddeder (decline)
    Decline {
        #[arg(short, long)]
        project: String,
        #[arg(short, long)]
        repo: String,
        #[arg(long)]
        pr: u64,
        /// Decline öncesi PR'a eklenecek gerekçe yorumu
        #[arg(long)]
        comment: Option<String>,
        /// PR versiyonu (boşsa güncel versiyon okunur)
        #[arg(long)]
        version: Option<u64>,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum OpenShiftAction {
    /// Namespace içindeki pod'ları listeler
    Pods {
        #[arg(short = 'n', long)]
        namespace: Option<String>,
    },
    /// Pod loglarını getirir
    Logs {
        /// Pod adı
        pod: String,
        #[arg(short = 'n', long)]
        namespace: Option<String>,
        #[arg(long, default_value_t = 100)]
        tail: u32,
        #[arg(short, long)]
        container: Option<String>,
    },
    /// Pod loglarındaki exception'ları gruplar (ad öneki verilen birden çok servis)
    Exceptions {
        /// Pod ad önekleri (servis adları)
        #[arg(required = true)]
        services: Vec<String>,
        #[arg(short = 'n', long)]
        namespace: Option<String>,
        #[arg(long, default_value_t = 500)]
        tail: u32,
        #[arg(long)]
        grep: Option<String>,
        #[arg(long, default_value_t = 20)]
        top: usize,
    },
    /// Deployment üzerinde sıfır kesintili rollout restart tetikler
    RolloutRestart {
        /// Deployment adı
        deployment: String,
        #[arg(short = 'n', long)]
        namespace: Option<String>,
    },
}

#[derive(Subcommand)]
enum PayloadAction {
    /// Yükün yapı haritasını verir (içerik değil yapı; tekrarlar ×N olarak özetlenir)
    Outline {
        /// Dosya yolu veya stdin için `-`
        input: String,
        /// Haritanın derinliği
        #[arg(long, default_value_t = 3)]
        depth: usize,
        /// Mesajda birden çok yük varsa kaçıncısı (0'dan başlar)
        #[arg(long)]
        payload: Option<usize>,
        /// Maskelemeyi kapat
        #[arg(long)]
        no_mask: bool,
        /// Ek maskelenecek alan adı parçaları (virgülle)
        #[arg(long)]
        mask_keys: Option<String>,
    },
    /// Yoldan alan çeker: `Error/Code`, `Offer[3]/Price`, `**/Code`, `Offer/@id`, `a.b[0].c`
    Get {
        input: String,
        /// Yol; `[i]` 0'dan başlar, `*` tek seviye, `**` her derinlik, `@ad` öznitelik
        path: String,
        #[arg(long)]
        payload: Option<usize>,
        /// Kaçıncı eşleşmeden başlansın
        #[arg(long, default_value_t = 0)]
        offset: usize,
        /// En fazla eşleşme sayısı
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Tek değer için en fazla karakter
        #[arg(long, default_value_t = 500)]
        max_chars: usize,
        #[arg(long)]
        no_mask: bool,
        #[arg(long)]
        mask_keys: Option<String>,
    },
    /// Metni yerelde saklar ve tutamaç (handle) yazar; sonra `@tutamaç` girdi olarak kullanılır
    Store {
        /// Dosya yolu veya stdin için `-`
        input: String,
    },
    /// Graylog arama çıktısındaki (--json) parçalı mesajları birleştirir; ayar: graylog_chunks
    Join {
        /// `radar --json graylog search ...` çıktısı (dosya veya `-`)
        input: String,
        /// Parça sırası alanı (ayarı ezer)
        #[arg(long)]
        chunk_field: Option<String>,
        /// Eşleştirme alanları, virgülle (ayarı ezer)
        #[arg(long)]
        chunk_key: Option<String>,
        /// Mesaj metni alanları, virgülle (ayarı ezer)
        #[arg(long)]
        message_fields: Option<String>,
        /// Yalnız bu numaralı birleşik mesajın metnini yazdır
        #[arg(long)]
        index: Option<usize>,
    },
}

#[derive(Subcommand)]
enum GraylogAction {
    /// Local configured-source digest for report evidence; no network or credentials.
    SourceId,
    /// Göreli zaman aralığında log arar
    Search {
        #[arg(short, long)]
        query: String,
        #[arg(short, long, default_value_t = 900)]
        range: u32,
        #[arg(short, long, default_value_t = 50)]
        limit: u32,
        /// Başlangıç timestamp'i (mutlak aramada --to ile birlikte)
        #[arg(long)]
        from: Option<String>,
        /// Bitiş timestamp'i (mutlak aramada --from ile birlikte)
        #[arg(long)]
        to: Option<String>,
        /// Döndürülecek alanlar (virgülle ayrılmış)
        #[arg(long)]
        fields: Option<String>,
        /// Aramayı belirtilen stream ile sınırla
        #[arg(long)]
        stream_id: Option<String>,
        /// Explicit absolute stream evidence: no stale cache or redirects.
        #[arg(long)]
        provenance: bool,
    },
    /// Graylog stream listesini getirir
    Streams {
        #[arg(short, long, default_value_t = 25)]
        limit: u32,
    },
    /// Hata kayıtlarını exception sınıfı ve normalleştirilmiş mesaja göre gruplar
    Exceptions {
        /// Ek Lucene sorgusu (varsayılan: tümü)
        #[arg(short, long)]
        query: Option<String>,
        /// En düşük önem: error, warn, ... veya syslog 0-7
        #[arg(long, default_value = "error")]
        min_level: String,
        /// Düzey alanının adı
        #[arg(long, default_value = "level")]
        level_field: String,
        /// Geriye dönük süre: 15m, 2h, 1d
        #[arg(long, default_value = "1h")]
        since: String,
        /// Yalnız bu metni içeren kayıtlar
        #[arg(long)]
        grep: Option<String>,
        /// Gösterilecek en sık grup sayısı
        #[arg(long, default_value_t = 20)]
        top: usize,
        /// Çekilecek en fazla kayıt (üst sınır 300)
        #[arg(short, long, default_value_t = 300)]
        limit: u32,
        /// Servis adı alanı (kaynak olarak kullanılır)
        #[arg(long, default_value = "source")]
        source_field: String,
        #[arg(long)]
        stream_id: Option<String>,
    },
}

#[derive(Subcommand)]
enum SonarAction {
    /// Quality Gate ve metrikleri getirir
    Status {
        #[arg(short, long)]
        project: String,
        /// Branch analizi (SonarQube Developer Edition ve üstü)
        #[arg(long)]
        branch: Option<String>,
    },
}

#[derive(Subcommand)]
enum FortifyAction {
    /// Application Version için güvenlik bulgularını getirir
    Issues {
        #[arg(short, long)]
        project: String,
        #[arg(short, long, default_value = "critical_high")]
        severity: String,
        #[arg(short, long, default_value_t = 50)]
        limit: u32,
    },
}

#[derive(Subcommand)]
enum JenkinsAction {
    /// Aktif profilin Jenkins ana adresi; ağ veya token çözümleme yok.
    Endpoint,
    /// Job/klasör bilgisi ve yalnız son build (job verilmezse kök liste)
    Job {
        #[arg(short, long)]
        job: Option<String>,
    },
    /// Build sonucu, tetikleyen ve commit'ler
    Build {
        #[arg(short, long)]
        job: String,
        #[arg(short, long, default_value = "lastBuild")]
        build: String,
        /// Lightweight result only; do not request change sets or causes.
        #[arg(long)]
        summary: bool,
    },
    /// Konsol çıktısının son satırları
    Log {
        #[arg(short, long)]
        job: String,
        #[arg(short, long, default_value = "lastBuild")]
        build: String,
        #[arg(short, long, default_value_t = 200)]
        lines: u32,
    },
}

/// Exit code when a paged read stopped part way (results printed are incomplete).
const PARTIAL_EXIT_CODE: u8 = 3;

/// One stderr line when a search result is not the whole set.
fn search_note(data: &Value) -> Option<String> {
    if data["complete"].as_bool() == Some(true) {
        return None;
    }
    let returned = data["returned"].as_u64().unwrap_or(0);
    let total = data["total"]
        .as_u64()
        .map_or_else(|| "?".to_string(), |t| t.to_string());
    let next = data["next_start"].as_u64();
    Some(match (data["error"].as_str(), next) {
        (Some(e), Some(n)) => format!(
            "UYARI: kısmi sonuç ({returned}/{total}); sayfa hatası: {e}. Devam: --start {n}"
        ),
        (Some(e), None) => format!("UYARI: kısmi sonuç ({returned}/{total}); sayfa hatası: {e}"),
        (None, Some(n)) => format!(
            "{returned}/{total} sonuç gösterildi. Devamı için --start {n} veya --all kullanın."
        ),
        (None, None) => format!("{returned}/{total} sonuç gösterildi."),
    })
}

fn print_pull_report(data: &Value) {
    let count = |key: &str| data[key].as_array().map_or(0, Vec::len);
    println!(
        "Çekildi: {}, atlandı (yerel değişiklik): {}, taşındı: {}, _stale: {}, hata: {}",
        count("pulled"),
        count("skipped"),
        count("moved"),
        count("stale"),
        count("failed")
    );
    let text = |v: &Value| v.as_str().unwrap_or("-").to_string();
    for item in data["skipped"].as_array().into_iter().flatten() {
        println!(
            "  atlandı: {} ({})",
            text(&item["title"]),
            text(&item["id"])
        );
    }
    for item in data["moved"].as_array().into_iter().flatten() {
        println!(
            "  taşındı: {} -> {}",
            text(&item["from"]),
            text(&item["to"])
        );
    }
    for item in data["stale"].as_array().into_iter().flatten() {
        println!(
            "  _stale ({}{}): {} -> {}",
            text(&item["reason"]),
            if item["dirty"] == true {
                ", yerel değişiklik var"
            } else {
                ""
            },
            text(&item["from"]),
            text(&item["to"])
        );
    }
    for item in data["failed"].as_array().into_iter().flatten() {
        println!(
            "  hata: {} {}",
            text(&item["id"]),
            item["reason"].as_str().unwrap_or("")
        );
    }
}

fn print_mirror_status(data: &Value, json: bool) -> Result<()> {
    if json {
        return print_json(data);
    }
    for page in data["pages"].as_array().into_iter().flatten() {
        let dirty = page["dirty"] == true;
        let ahead = page["remote_ahead"] == true;
        let unknown = page.get("dirty").is_some_and(Value::is_null);
        if dirty || ahead || unknown {
            println!(
                "{}{} {} (id {}, v{})",
                if unknown {
                    "?"
                } else if dirty {
                    "M"
                } else {
                    " "
                },
                if ahead { "U" } else { " " },
                page["path"].as_str().unwrap_or("-"),
                page["id"].as_str().unwrap_or("-"),
                page["version"]
            );
        }
    }
    if data["remote_checked"] == false {
        println!(
            "{} sayfa, {} yerelde değişmiş (M), {} _stale altında; uzak sürüm denetlenmedi",
            data["total"], data["dirty"], data["stale"]
        );
    } else {
        println!(
            "{} sayfa, {} yerelde değişmiş (M), {} Confluence'ta daha yeni (U), {} _stale altında",
            data["total"], data["dirty"], data["remote_ahead"], data["stale"]
        );
    }
    if data["complete"] == false {
        println!(
            "{} sayfanın değişiklik durumu bilinmiyor (?)",
            data["dirty_unknown"]
        );
        print_local_mirror_partial(data);
    }
    Ok(())
}

fn print_local_mirror_partial(data: &Value) {
    if data["complete"] == false {
        println!("KISMİ SONUÇ: Sayılar/sonuçlar tam olmayabilir; eksiksiz veya temiz olduğu varsayılmamalı.");
        if data["limit_reached"] == true {
            println!("Arama sonuç sınırına ulaşıldı; başka eşleşmeler olabilir.");
        }
        if data["output_limited"] == true {
            println!("Arama çıktı bayt sınırına ulaşıldı; başka eşleşmeler olabilir.");
        }
        if data["too_large"] == true {
            println!("Fark hesaplama sınırını aştı.");
        }
        if data["truncated"] == true {
            println!("Fark çıktısı sınır nedeniyle kısaltıldı.");
        }
        for issue in data["issues"].as_array().into_iter().flatten() {
            println!(
                "{}: {}",
                issue["path"].as_str().unwrap_or("-"),
                issue["error"].as_str().unwrap_or("?")
            );
        }
        if data["issue_count"].as_u64().unwrap_or(0)
            > data["issues"].as_array().map_or(0, |a| a.len()) as u64
        {
            println!("Bazı sorunlar çıktı sınırı nedeniyle listelenmedi.");
        }
    }
}

fn local_mirror_result(data: &Value) -> Result<()> {
    if data["issue_count"].as_u64().unwrap_or(0) > 0 || data["too_large"] == true {
        // Like other partial Radar reads: preserve the JSON/text evidence, but
        // do not let an automation mistake incomplete inspection for success.
        std::io::Write::flush(&mut std::io::stdout())?;
        return Err(ExitStatus(PARTIAL_EXIT_CODE).into());
    }
    Ok(())
}

fn print_json(val: &Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(val)?);
    Ok(())
}

fn input_text(
    cwd: &std::path::Path,
    value: Option<String>,
    file: Option<PathBuf>,
) -> Result<Option<String>> {
    match (value, file) {
        (Some(_), Some(_)) => anyhow::bail!("Metin ve dosya birlikte kullanılamaz"),
        (value, None) => Ok(value),
        (None, Some(file)) => {
            let path = cwd.join(file);
            Ok(Some(std::fs::read_to_string(&path).with_context(|| {
                format!("Dosya okunamadı: {}", path.display())
            })?))
        }
    }
}

fn print_correlation_summary(title: &str, report: &Value, keys: &[(&str, &str)]) {
    println!("=== {title} ===");
    for (label, key) in keys {
        let entry = &report[*key];
        let status = entry["status"].as_str().unwrap_or("unknown");
        let detail = match status {
            "ok" => summarize_section(key, &entry["data"]),
            "error" => entry["error"]
                .as_str()
                .unwrap_or("bilinmeyen hata")
                .to_string(),
            "not_configured" | "skipped" => entry["message"].as_str().unwrap_or("-").to_string(),
            _ => String::from("-"),
        };
        println!("{label:<12} | {status:<14} | {detail}");
    }
}

fn summarize_section(key: &str, data: &Value) -> String {
    match key {
        "jira" => format!(
            "[{}] {}",
            data["fields"]["status"]["name"].as_str().unwrap_or("-"),
            data["fields"]["summary"].as_str().unwrap_or("-")
        ),
        "confluence" => {
            let count = data["results"].as_array().map(|a| a.len()).unwrap_or(0);
            format!("{count} ilgili sayfa bulundu")
        }
        "bitbucket" => {
            let prs = data["matching_prs"]
                .as_array()
                .map(|a| a.len())
                .unwrap_or(0);
            let commit = data["latest_commit"].as_str().unwrap_or("-");
            format!("{prs} eşleşen PR (son commit: {commit})")
        }
        "graylog" => {
            let count = data["messages"].as_array().map(|a| a.len()).unwrap_or(0);
            format!("{count} log kaydı bulundu")
        }
        "sonarqube" => format!(
            "Quality Gate: {}",
            data["quality_gate"]["status"].as_str().unwrap_or("-")
        ),
        "openshift" => {
            let count = data["pods"].as_array().map(|a| a.len()).unwrap_or(0);
            let ns = data["namespace"].as_str().unwrap_or("-");
            format!("namespace={ns}, {count} pod")
        }
        "fortify" => {
            let count = data["data"].as_array().map(|a| a.len()).unwrap_or(0);
            format!("{count} güvenlik bulgusu")
        }
        _ => String::from("ok"),
    }
}

/// The command dispatcher is one large future; Windows gives the main thread only
/// 1 MiB of stack (debug builds overflow it), so run it on a thread with a larger stack.
fn main() -> Result<std::process::ExitCode> {
    errlog::install_panic_hook();
    std::thread::Builder::new()
        .name("radar-main".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(run())
        })?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// A caller that acts on the error envelope sets this to a fresh random value and accepts only an
/// envelope that repeats it. Neither upstream text nor a radar without this protocol knows it.
pub(crate) const ERROR_NONCE_ENV: &str = "RADAR_ERROR_NONCE";

/// The machine-readable form of an error under `--json`. The status comes from the transport's
/// own error type, never from text, so a quoted response body cannot pose as one.
fn error_envelope(error: &anyhow::Error, nonce: Option<&str>) -> Value {
    let http_status = error
        .chain()
        .find_map(|cause| cause.downcast_ref::<client::HttpStatusError>())
        .map(|http| http.status);
    let mut envelope = serde_json::json!({
        "radar_error": { "message": format!("{error:#}"), "http_status": http_status }
    });
    if let Some(nonce) = nonce {
        envelope["radar_error"]["nonce"] = nonce.into();
    }
    envelope
}

/// Prints a failed command's error, the same way with and without the daemon. Under `--json`
/// the envelope follows as the last line of stderr; TED reads it (`RadarError::exit` in
/// ted/src/radar_bridge.rs).
fn report_error(error: &anyhow::Error, json: bool, nonce: Option<&str>) {
    let _ = output::stderr(format_args!("Error: {error:?}\n"));
    if json {
        let _ = output::stderr(format_args!("{}\n", error_envelope(error, nonce)));
    }
}

async fn run() -> Result<std::process::ExitCode> {
    let raw_args = std::env::args_os().skip(1).collect::<Vec<_>>();
    let cli =
        Cli::parse_from(std::iter::once(std::ffi::OsString::from("radar")).chain(raw_args.clone()));
    let json = cli.json;
    Ok(run_command(cli, raw_args).await.unwrap_or_else(|error| {
        errlog::record_error(&error.chain().map(|e| e.to_string()).collect::<Vec<_>>());
        report_error(&error, json, std::env::var(ERROR_NONCE_ENV).ok().as_deref());
        std::process::ExitCode::FAILURE
    }))
}

async fn run_command(
    cli: Cli,
    raw_args: Vec<std::ffi::OsString>,
) -> Result<std::process::ExitCode> {
    if let Commands::Mcp {
        cwd,
        allow_local_mirror,
        allow_mirror_remote_preview,
    } = &cli.command
    {
        if let Some(dir) = cwd {
            if !dir.is_absolute() || !dir.is_dir() {
                anyhow::bail!("MCP çalışma dizini mevcut mutlak bir dizin olmalıdır");
            }
            // This is the dedicated stdio process, before any tool runs. Preserve
            // normal local settings.json scope even when a client changes cwd.
            std::env::set_current_dir(dir).context("MCP çalışma dizini seçilemedi")?;
        }
        mcp::run_mcp_server(
            cli.profile.clone(),
            cli.graylog_environment.clone(),
            cli.cluster.clone(),
            cli.fresh,
            allow_local_mirror.as_deref(),
            allow_mirror_remote_preview.as_deref(),
        )
        .await?;
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if let Commands::Daemon { action, internal } = cli.command {
        execute_daemon_command(cli.json, action, internal).await?;
        return Ok(std::process::ExitCode::SUCCESS);
    }
    if let Commands::Update {
        check,
        force,
        repo,
        base,
        proxy,
    } = cli.command
    {
        let json = cli.json;
        return tokio::task::spawn_blocking(move || {
            run_update(json, check, force, repo, base, proxy)
        })
        .await
        .context("Güncelleme görevi çöktü")?;
    }
    if !cli.no_daemon && should_forward_to_daemon(&cli) {
        if let Some(args) = raw_args
            .iter()
            .map(|arg| arg.to_str())
            .collect::<Option<Vec<_>>>()
        {
            let args = args.into_iter().map(str::to_owned).collect();
            if let Some(exit_code) = ipc::execute(args).await? {
                return Ok(std::process::ExitCode::from(exit_code as u8));
            }
        }
    }

    match execute_cli(
        cli,
        std::env::current_dir().context("Current working directory bulunamadı")?,
        None,
        HashMap::new(),
    )
    .await
    {
        Ok(()) => Ok(std::process::ExitCode::SUCCESS),
        Err(error) => match error.downcast_ref::<ExitStatus>() {
            Some(status) => Ok(std::process::ExitCode::from(status.0)),
            None => Err(error),
        },
    }
}

/// `radar update`: en son yayını bulur, gerekirse indirip çalışan dosyanın yerine koyar.
fn run_update(
    json: bool,
    check_only: bool,
    force: bool,
    repo: Option<String>,
    base: Option<String>,
    proxy: Option<String>,
) -> Result<std::process::ExitCode> {
    let source = selfupdate::Source::resolve(repo.as_deref(), base.as_deref(), proxy.as_deref())
        .map_err(anyhow::Error::msg)?;
    let exe = std::env::current_exe().context("Çalışan dosyanın yolu bulunamadı")?;
    selfupdate::cleanup(&exe);
    let (current, latest) = match selfupdate::check(&source).map_err(anyhow::Error::msg)? {
        selfupdate::Status::UpToDate(tag) => (Some(tag.clone()), tag),
        selfupdate::Status::Available { current, latest } => (current, latest),
    };
    let up_to_date = current.as_deref() == Some(latest.as_str());
    let local_build = current.is_none();
    let should_install = !check_only && !up_to_date && (!local_build || force);
    let installed = if should_install {
        selfupdate::install(&source, "radar", &latest, &exe).map_err(anyhow::Error::msg)?
            == selfupdate::Outcome::Installed
    } else {
        false
    };
    if installed {
        // Arka plandaki daemon eski sürümle çalışıyor; bir sonraki komut yenisini başlatır.
        let _ = selfupdate::hidden(std::process::Command::new(&exe))
            .args(["daemon", "stop"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    if json {
        print_json(&serde_json::json!({
            "current": current,
            "latest": latest,
            "repo": source.repo,
            "update_available": !up_to_date,
            "updated": installed,
        }))?;
    } else if up_to_date {
        println!("radar güncel ({latest}).");
    } else if installed {
        println!(
            "radar {latest} sürümüne güncellendi ({}). Yeni sürüm bir sonraki çalıştırmada açılır.",
            exe.display()
        );
    } else if local_build && !check_only {
        println!(
            "Bu yerel bir derleme (sürüm etiketi yok); en son yayın {latest}. Yine de kurmak için: radar update --force"
        );
    } else {
        println!(
            "Yeni sürüm var: {} -> {latest}. Kurmak için: radar update",
            current.as_deref().unwrap_or("yerel derleme")
        );
    }
    Ok(std::process::ExitCode::SUCCESS)
}

fn should_forward_to_daemon(cli: &Cli) -> bool {
    !matches!(
        &cli.command,
        Commands::Daemon { .. }
            | Commands::Update { .. }
            | Commands::Mcp { .. }
            | Commands::Manual { .. }
            | Commands::Init { .. }
            | Commands::Setup { .. }
            | Commands::Doctor
            | Commands::Capabilities
            | Commands::Live { .. }
            | Commands::Cache { .. }
            | Commands::Payload { .. }
    ) && !matches!(
        &cli.command,
        Commands::Jira {
            action: JiraAction::WorklogProof { .. }
        } | Commands::Tempo {
            action: TempoAction::WorklogProof { .. }
        } | Commands::Bb {
            action: BitbucketAction::CreatePr { .. }
        } | Commands::Jenkins {
            action: JenkinsAction::Endpoint
        } | Commands::Graylog {
            action: GraylogAction::SourceId
                | GraylogAction::Search {
                    provenance: true,
                    ..
                }
        } | Commands::Confluence {
            action: ConfluenceAction::Pull { .. }
                | ConfluenceAction::Sync { .. }
                | ConfluenceAction::Status { .. }
                | ConfluenceAction::Find { .. }
                | ConfluenceAction::Show { .. }
                | ConfluenceAction::LocalSearch { .. }
                | ConfluenceAction::LocalPage { .. }
                | ConfluenceAction::LocalBundleReadiness { .. }
                | ConfluenceAction::SyncPreview { .. }
                | ConfluenceAction::LocalContext { .. }
                | ConfluenceAction::LocalGraphNeighbors { .. }
                | ConfluenceAction::LocalWikiProvenance { .. }
                | ConfluenceAction::Diff { .. }
                | ConfluenceAction::Push { .. }
                | ConfluenceAction::Migrate { .. }
                | ConfluenceAction::Graph { .. }
                | ConfluenceAction::Wiki { .. }
        }
    )
}

fn resolve_reviewer_defaults(
    configured: &[String],
    environment: Option<&str>,
) -> Result<Vec<String>> {
    if !configured.is_empty() {
        return tools::bitbucket::parse_reviewer_list(&configured.join(","));
    }
    environment
        .map(tools::bitbucket::parse_reviewer_list)
        .transpose()
        .map(Option::unwrap_or_default)
}

/// Keep attempted comment, attributes and identity off the command line and
/// reject oversized/malformed stdin before using the configured service.
fn read_worklog_proof_input() -> Result<String> {
    use std::io::Read;
    anyhow::ensure!(
        !std::io::stdin().is_terminal(),
        "Worklog proof needs piped payload JSON"
    );
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(32 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| anyhow::anyhow!("Worklog proof input unavailable"))?;
    anyhow::ensure!(
        !bytes.is_empty() && bytes.len() <= 32 * 1024,
        "Invalid worklog proof input length"
    );
    String::from_utf8(bytes).map_err(|_| anyhow::anyhow!("Invalid worklog proof input encoding"))
}

fn prompt_for_reviewers() -> Result<Vec<String>> {
    if !std::io::stdin().is_terminal() {
        anyhow::bail!(
            "PR reviewer listesi yapılandırılmamış. settings.json'a profiles.<profile>.bitbucket_default_reviewers ekleyin veya --reviewers kullanın."
        );
    }
    eprint!("PR reviewer kullanıcı adları (virgülle ayırın): ");
    std::io::Write::flush(&mut std::io::stderr())?;
    let mut input = String::new();
    std::io::stdin().lock().read_line(&mut input)?;
    let reviewers = tools::bitbucket::parse_reviewer_list(&input)?;
    if reviewers.is_empty() {
        anyhow::bail!("En az bir PR reviewer kullanıcı adı girilmelidir");
    }
    Ok(reviewers)
}

async fn execute_daemon_command(
    json: bool,
    action: Option<DaemonAction>,
    internal: bool,
) -> Result<()> {
    if internal {
        if action.is_some() {
            anyhow::bail!("Dahili daemon modu alt komut kabul etmez");
        }
        return ipc::run_daemon_entry().await;
    }
    match action {
        Some(DaemonAction::Start) => {
            let status = ipc::start().await?;
            if json {
                print_json(&serde_json::json!({
                    "status": "running",
                    "pid": status.process_id,
                    "memory_bytes": status.memory_bytes,
                    "binary_sha256": status.binary_sha256,
                }))?;
            } else {
                println!("Radar daemon çalışıyor (PID {}).", status.process_id);
            }
        }
        Some(DaemonAction::Status) => match ipc::status().await? {
            Some(status) => {
                if json {
                    print_json(&serde_json::json!({
                        "status": "running",
                        "pid": status.process_id,
                        "uptime_seconds": status.uptime_seconds,
                        "idle_timeout_seconds": status.idle_timeout_seconds,
                        "active_connections": status.active_connections,
                        "memory_bytes": status.memory_bytes,
                        "binary_sha256": status.binary_sha256,
                    }))?;
                } else {
                    println!(
                        "Radar daemon çalışıyor: PID {}, uptime {} sn, aktif HTTP bağlantısı {}, bellek {}.",
                        status.process_id,
                        status.uptime_seconds,
                        status.active_connections,
                        status.memory_bytes
                            .map(|bytes| format!("{bytes} B"))
                            .unwrap_or_else(|| String::from("bilinmiyor"))
                    );
                }
            }
            None if json => print_json(&serde_json::json!({ "status": "stopped" }))?,
            None => println!("Radar daemon çalışmıyor."),
        },
        Some(DaemonAction::Stop) => {
            let stopped = ipc::stop().await?;
            if json {
                print_json(&serde_json::json!({
                    "status": if stopped { "stopping" } else { "stopped" }
                }))?;
            } else if stopped {
                println!("Radar daemon durduruluyor.");
            } else {
                println!("Radar daemon zaten çalışmıyor.");
            }
        }
        None => anyhow::bail!(
            "Daemon komutu için start, status veya stop alt komutlarından birini seçin"
        ),
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
pub(crate) async fn execute_request(
    args: Vec<String>,
    cwd: PathBuf,
    settings_path: PathBuf,
    env_overrides: HashMap<String, Zeroizing<String>>,
) -> i32 {
    let cli = match Cli::try_parse_from(std::iter::once(String::from("radar")).chain(args)) {
        Ok(cli) => cli,
        Err(error) => {
            let exit_code = error.exit_code();
            let _ = output::stderr(format_args!("{error}"));
            return exit_code;
        }
    };
    let json = cli.json;
    let nonce = env_overrides.get(ERROR_NONCE_ENV).cloned();
    match execute_cli(cli, cwd, Some(settings_path), env_overrides).await {
        Ok(()) => 0,
        Err(error) => match error.downcast_ref::<ExitStatus>() {
            Some(status) => i32::from(status.0),
            None => {
                report_error(&error, json, nonce.as_ref().map(|n| n.as_str()));
                1
            }
        },
    }
}

async fn execute_cli(
    cli: Cli,
    cwd: PathBuf,
    settings_path: Option<PathBuf>,
    env_overrides: HashMap<String, Zeroizing<String>>,
) -> Result<()> {
    let proof_only = matches!(
        &cli.command,
        Commands::Jira {
            action: JiraAction::WorklogProof { .. }
        } | Commands::Tempo {
            action: TempoAction::WorklogProof { .. }
        }
    );
    if settings_path.is_some() && proof_only {
        anyhow::bail!("Worklog proof requires a direct CLI process with stdin");
    }
    let graylog_proof_only = matches!(
        &cli.command,
        Commands::Graylog {
            action: GraylogAction::SourceId
                | GraylogAction::Search {
                    provenance: true,
                    ..
                }
        }
    );
    if graylog_proof_only && settings_path.is_some() {
        anyhow::bail!("Graylog provenance requires a direct CLI process");
    }
    match cli.command {
        Commands::Manual { topic } => {
            let text = manual::render(topic);
            if cli.json {
                print_json(&serde_json::json!({ "manual": text }))?;
            } else {
                print!("{}", text);
            }
            return Ok(());
        }
        Commands::Mcp { .. } => anyhow::bail!("MCP server komutu doğrudan çalıştırılmalıdır"),
        Commands::Init { global, force } => {
            let target = setup::default_init_path(global)?;
            let created = setup::init_settings_at(&target, force)?;
            if cli.json {
                print_json(&serde_json::json!({
                    "status": "created",
                    "path": created
                }))?;
            } else {
                println!("Yapılandırma oluşturuldu: {}", created.display());
            }
            return Ok(());
        }
        Commands::Setup { global, force } => {
            if cli.json {
                anyhow::bail!("Kurulum sihirbazı etkileşimlidir; --json kullanılamaz");
            }
            let target = setup::default_init_path(global)?;
            let created = setup::run_setup_wizard_at(&target, force)?;
            println!("Yapılandırma oluşturuldu: {}", created.display());
            println!("Bağlantı ve token durumlarını `radar doctor` ile kontrol edin.");
            return Ok(());
        }
        Commands::Live { action } => {
            let path = live::path()?;
            let report = match action.unwrap_or(LiveAction::List) {
                LiveAction::List => live::list_at(&path)?,
                LiveAction::Set { service, reference } => {
                    live::set_at(&path, &service, &reference)?
                }
                LiveAction::Unset { service } => live::unset_at(&path, &service)?,
                LiveAction::Path => {
                    if cli.json {
                        print_json(&serde_json::json!({ "path": path }))?;
                    } else {
                        println!("{}", path.display());
                    }
                    return Ok(());
                }
            };
            if cli.json {
                print_json(&report)?;
            } else {
                print!("{}", live::render_text(&report));
            }
            return Ok(());
        }
        Commands::Payload { action } => {
            payload_cmd::run_payload(action, cli.json, cli.graylog_environment.as_deref())?;
            return Ok(());
        }
        Commands::Capabilities => {
            print_json(&capabilities::document())?;
            return Ok(());
        }
        Commands::Db {
            action: DbAction::List,
            ..
        } => {
            let settings = match settings_path.as_deref() {
                Some(path) => Settings::load_path(path)?,
                None => Settings::load_from(&cwd)?,
            };
            let profile = settings.profile(cli.profile.as_deref())?;
            print_json(&tools::database::DatabaseClient::list(profile))?;
            return Ok(());
        }
        Commands::Graylog {
            action: GraylogAction::SourceId,
        } => {
            let environment = cli
                .graylog_environment
                .as_deref()
                .filter(|e| !e.is_empty())
                .context("Explicit Graylog environment required")?;
            let settings = Settings::load_from(&cwd)
                .map_err(|_| anyhow::anyhow!("Graylog provenance settings unavailable"))?;
            let name = cli.profile.as_deref().unwrap_or(&settings.active_profile);
            let profile = settings
                .profile(Some(name))
                .map_err(|_| anyhow::anyhow!("Graylog provenance profile unavailable"))?;
            let ep = profile
                .graylog_endpoint(Some(environment))
                .map_err(|_| anyhow::anyhow!("Graylog provenance source unavailable"))?
                .context("Graylog source not configured")?;
            let source =
                tools::graylog::provenance_source_id(ep, name, environment, &settings.network)?;
            print_json(&serde_json::json!({"version":2,"source_id":source}))?;
            return Ok(());
        }
        Commands::Jenkins {
            action: JenkinsAction::Endpoint,
        } => {
            let settings = match settings_path.as_deref() {
                Some(path) => Settings::load_path(path)?,
                None => Settings::load_from(&cwd)?,
            };
            let profile = settings.profile(cli.profile.as_deref())?;
            let ep = profile.jenkins.as_ref().context("Jenkins ayarı yok")?;
            let base = ep.base_url("jenkins")?;
            let url = reqwest::Url::parse(&base).context("Jenkins adresi geçersiz")?;
            if !matches!(url.scheme(), "https" | "http")
                || url.host_str().is_none()
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                anyhow::bail!("Jenkins ana adresi geçersiz");
            }
            print_json(&serde_json::json!({"url":base}))?;
            return Ok(());
        }
        Commands::Doctor => {
            let report = setup::run_doctor(cli.profile.as_deref())?;
            if cli.json {
                print_json(&report)?;
            } else {
                print_doctor_report(&report);
            }
            return Ok(());
        }
        Commands::Cache { action } => {
            let cache_config = Settings::load_optional()?
                .map(|settings| settings.cache)
                .unwrap_or_else(CacheConfig::default);
            let cache = cache::CacheStore::open_default(cache_config.encrypt_at_rest)?;
            match action {
                CacheAction::Status => {
                    let stats = cache.stats()?;
                    let status = serde_json::json!({
                        "path": cache.path(),
                        "entries": stats.entries,
                        "live_bytes": stats.live_bytes,
                        "database_bytes": stats.database_bytes,
                        "enabled": cache_config.enabled
                    });
                    if cli.json {
                        print_json(&status)?;
                    } else {
                        println!(
                            "Cache: {} kayıt, {} B veri / {} B dosya ({})",
                            stats.entries,
                            stats.live_bytes,
                            stats.database_bytes,
                            cache.path().display()
                        );
                    }
                }
                CacheAction::Clear => {
                    cache.clear()?;
                    if cli.json {
                        print_json(&serde_json::json!({ "status": "cleared" }))?;
                    } else {
                        println!("Yerel cache temizlendi.");
                    }
                }
            }
            return Ok(());
        }
        Commands::Confluence {
            action:
                ConfluenceAction::LocalSearch {
                    term,
                    limit,
                    confirm_root,
                },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Ayna ajan okuması doğrudan CLI süreci gerektirir");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let scope = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let data = scope.search(&term, limit)?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::LocalPage {
                    page_id,
                    start_line,
                    line_count,
                    confirm_root,
                },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Ayna ajan okuması doğrudan CLI süreci gerektirir");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let scope = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let data = scope.page(&page_id, start_line, line_count)?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::LocalBundleReadiness {
                    page_id,
                    confirm_root,
                    expected_revision,
                },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Bundle readiness requires direct CLI");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let scope = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let data = scope.bundle_readiness(&page_id, expected_revision.as_deref())?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::SyncPreview {
                    page_id,
                    confirm_root,
                    confirm_endpoint,
                },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Mirror preview requires direct CLI");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let local = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let remote = mirror_sync_preview::RemoteScope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_endpoint,
            )?;
            let evidence = remote.preview(&local, &page_id).await?;
            print_json(&evidence)?;
            return local_mirror_result(&evidence);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::LocalContext {
                    section,
                    confirm_root,
                },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Ayna ajan okuması doğrudan CLI süreci gerektirir");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let scope = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let data = scope.context(&section)?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::LocalGraphNeighbors {
                    page_id,
                    depth,
                    limit,
                    confirm_root,
                },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Ayna ajan okuması doğrudan CLI süreci gerektirir");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let scope = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let data = scope.graph_neighbors(&page_id, depth, limit)?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action: ConfluenceAction::LocalWikiProvenance { confirm_root },
        } => {
            if settings_path.is_some() {
                anyhow::bail!("Ayna ajan okuması doğrudan CLI süreci gerektirir");
            }
            let settings = mirror_agent::load_settings(Some(&cwd))?;
            let scope = mirror_agent::Scope::from_settings(
                &settings,
                cli.profile.as_deref(),
                &confirm_root,
            )?;
            let data = scope.wiki_provenance()?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action: ConfluenceAction::Show { target, mirror },
        } => {
            let dir = mirror::resolve_dir(&cwd, mirror)?;
            let data = mirror::show(&dir, &cwd, &target)?;
            print_json(&data)?;
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action: ConfluenceAction::Diff { target, mirror },
        } => {
            let dir = mirror::resolve_dir(&cwd, mirror)?;
            let data = mirror::diff(&dir, &cwd, &target)?;
            if cli.json {
                print_json(&data)?;
            } else {
                for l in data["lines"].as_array().into_iter().flatten() {
                    let op = l["op"].as_str().unwrap_or("=");
                    println!(
                        "{} {}",
                        if op == "=" { " " } else { op },
                        l["text"].as_str().unwrap_or("")
                    );
                }
                println!("+{} -{}", data["added"], data["removed"]);
                print_local_mirror_partial(&data);
            }
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::Find {
                    term,
                    mirror,
                    limit,
                },
        } => {
            let dir = mirror::resolve_dir(&cwd, mirror)?;
            let data = mirror::find(&dir, &term, limit)?;
            if cli.json {
                print_json(&data)?;
            } else {
                for hit in data["hits"].as_array().into_iter().flatten() {
                    println!(
                        "{}:{}: {}",
                        hit["file"].as_str().unwrap_or("-"),
                        hit["line"],
                        hit["text"].as_str().unwrap_or("")
                    );
                    if hit["text_truncated"] == true {
                        println!("  [Satır kısaltıldı]");
                    }
                }
                println!("{} eşleşme", data["count"]);
                print_local_mirror_partial(&data);
            }
            return local_mirror_result(&data);
        }
        Commands::Confluence {
            action:
                ConfluenceAction::Status {
                    mirror,
                    remote: false,
                },
        } => {
            let dir = mirror::resolve_dir(&cwd, mirror)?;
            let data = mirror::status(None, &dir).await?;
            print_mirror_status(&data, cli.json)?;
            return local_mirror_result(&data);
        }
        Commands::Daemon { .. } => anyhow::bail!("Daemon yönetimi doğrudan çalıştırılmalıdır"),
        Commands::Update { .. } => anyhow::bail!("Güncelleme doğrudan çalıştırılmalıdır"),
        _ => {}
    }

    let allow_process_environment = settings_path.is_none();
    let loaded = match settings_path {
        Some(path) => Settings::load_path(&path),
        None => Settings::load_from(&cwd),
    };
    let mut settings = if graylog_proof_only {
        loaded.map_err(|_| anyhow::anyhow!("Graylog provenance settings unavailable"))?
    } else {
        loaded?
    };
    // Neither proof initializes persistent cache storage.
    if proof_only || graylog_proof_only {
        settings.cache.enabled = false;
    }
    let profile_name = cli
        .profile
        .clone()
        .unwrap_or_else(|| settings.active_profile.clone());
    settings.resolve_profile_secrets(&profile_name, &env_overrides, allow_process_environment)?;
    let profile = settings.profile(Some(&profile_name))?;
    let http = client::build_http_client_with_shared_pool(
        &settings.network,
        &profile_name,
        &settings.cache,
        cli.fresh,
        output::http_diagnostics(),
    )?;

    match cli.command {
        Commands::Jira { action } => {
            let cfg = profile
                .jira
                .as_ref()
                .context("settings.json içinde jira ayarı yok")?;
            let jira = JiraClient::new(&http, cfg)?;
            match action {
                JiraAction::Search {
                    jql,
                    limit,
                    start,
                    all,
                    fields,
                } => {
                    let data = jira
                        .search_paged(&jql, fields.as_deref(), start, limit, all)
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(issues) = data["issues"].as_array() {
                        for issue in issues {
                            println!(
                                "{:<12} | {:<15} | {}",
                                issue["key"].as_str().unwrap_or("-"),
                                issue["fields"]["status"]["name"].as_str().unwrap_or("-"),
                                issue["fields"]["summary"].as_str().unwrap_or("-")
                            );
                        }
                    }
                    if let Some(note) = search_note(&data) {
                        eprintln!("{note}");
                    }
                    if data["error"].is_string() {
                        return Err(ExitStatus(PARTIAL_EXIT_CODE).into());
                    }
                }
                JiraAction::View { key, extra_fields } => {
                    let data = jira
                        .view_issue_with_extra_fields(&key, extra_fields.as_deref())
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        let f = &data["fields"];
                        println!(
                            "[{}] {} (Status: {}, Priority: {})",
                            data["key"].as_str().unwrap_or(&key),
                            f["summary"].as_str().unwrap_or("-"),
                            f["status"]["name"].as_str().unwrap_or("-"),
                            f["priority"]["name"].as_str().unwrap_or("-")
                        );
                        if let Some(desc) = f["description"].as_str() {
                            println!("\n{desc}");
                        }
                        if let Some(comments) = f["comment"]["comments"].as_array() {
                            if !comments.is_empty() {
                                println!("\n--- Son Yorumlar ({}) ---", comments.len());
                                for c in comments.iter().rev().take(5).rev() {
                                    let author =
                                        c["author"]["displayName"].as_str().unwrap_or("unknown");
                                    let body = c["body"].as_str().unwrap_or("");
                                    println!("[{author}]: {body}");
                                }
                            }
                        }
                    }
                }
                JiraAction::Comment { key, text } => {
                    let data = jira.add_comment(&key, &text).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        println!(
                            "Yorum eklendi: {key} (comment id: {})",
                            data["id"].as_str().unwrap_or("-")
                        );
                    }
                }
                JiraAction::Transition {
                    key,
                    to,
                    transition_id,
                    fields,
                    update,
                } => {
                    let fields: Option<Value> = fields
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()
                        .context("Geçersiz --fields JSON")?;
                    let update: Option<Value> = update
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()
                        .context("Geçersiz --update JSON")?;
                    let data = if let (Some(to), None, None, None) =
                        (&to, &transition_id, &fields, &update)
                    {
                        jira.transition_issue(&key, to).await?
                    } else {
                        jira.transition_issue_with_options(
                            &key,
                            to.as_deref(),
                            transition_id.as_deref(),
                            fields.as_ref(),
                            update.as_ref(),
                        )
                        .await?
                    };
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        println!(
                            "{key} -> {} ({})",
                            data["to_status"]
                                .as_str()
                                .or(to.as_deref())
                                .or(transition_id.as_deref())
                                .unwrap_or("-"),
                            data["transition_name"].as_str().unwrap_or("-")
                        );
                    }
                }
                JiraAction::Create {
                    project,
                    summary,
                    description,
                    description_file,
                    issue_type,
                    priority,
                    labels,
                    parent,
                    assignee,
                    fields,
                    fields_file,
                    dry_run,
                } => {
                    let description =
                        input_text(&cwd, description, description_file)?.unwrap_or_default();
                    let extra = input_text(&cwd, fields, fields_file)?
                        .map(|text| tools::jira::parse_fields_object(&text))
                        .transpose()?;
                    let data = jira
                        .create_issue(&tools::jira::CreateIssueRequest {
                            project: &project,
                            summary: &summary,
                            description: &description,
                            issue_type: &issue_type,
                            priority: priority.as_deref(),
                            labels: &labels,
                            parent: parent.as_deref(),
                            assignee: assignee.as_deref(),
                            extra_fields: extra.as_ref(),
                            dry_run,
                        })
                        .await?;
                    print_json(&data)?;
                }
                JiraAction::Update {
                    key,
                    summary,
                    description,
                    description_file,
                    priority,
                    labels,
                    assignee,
                    fields: extra_text,
                    fields_file,
                    dry_run,
                } => {
                    let description = input_text(&cwd, description, description_file)?;
                    let extra = input_text(&cwd, extra_text, fields_file)?
                        .map(|text| tools::jira::parse_fields_object(&text))
                        .transpose()?;
                    let mut fields = serde_json::json!({});
                    if let Some(summary) = summary {
                        fields["summary"] = serde_json::json!(summary);
                    }
                    if let Some(description) = description {
                        fields["description"] = serde_json::json!(description);
                    }
                    if let Some(priority) = priority {
                        fields["priority"] = serde_json::json!({ "name": priority });
                    }
                    if let Some(labels) = labels {
                        fields["labels"] = serde_json::json!(labels);
                    }
                    if let Some(assignee) = assignee {
                        fields["assignee"] = serde_json::json!({ "name": assignee });
                    }
                    tools::jira::merge_extra_fields(&mut fields, extra.as_ref())?;
                    let data = jira.update_issue_with(&key, fields, dry_run).await?;
                    print_json(&data)?;
                }
                JiraAction::Assign { key, username } => {
                    let data = jira.assign_issue(&key, &username).await?;
                    print_json(&data)?;
                }
                JiraAction::Subtasks { key } => {
                    let data = jira.subtasks(&key).await?;
                    print_json(&data)?;
                }
                JiraAction::StatusHistory { key } => {
                    let data = jira.status_history(&key).await?;
                    print_json(&data)?;
                }
                JiraAction::Transitions { key } => {
                    let data = jira.transitions(&key).await?;
                    print_json(&data)?;
                }
                JiraAction::Editmeta { key, search } => {
                    let data = if let Some(search) = search {
                        jira.edit_metadata_filtered(&key, &search).await?
                    } else {
                        jira.edit_metadata(&key).await?
                    };
                    print_json(&data)?;
                }
                JiraAction::Priorities => {
                    let data = jira.priorities().await?;
                    print_json(&data)?;
                }
                JiraAction::User { username } => {
                    let data = jira.user(&username).await?;
                    print_json(&data)?;
                }
                JiraAction::Prs { key } => {
                    let data = jira.issue_prs(&key).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        for pr in data["pull_requests"].as_array().into_iter().flatten() {
                            println!(
                                "{:<9} | {:<8} | #{:<6} | {} -> {} | {}",
                                pr["status"].as_str().unwrap_or("-"),
                                pr["repo"].as_str().unwrap_or("-"),
                                pr["id"],
                                pr["from"].as_str().unwrap_or("-"),
                                pr["to"].as_str().unwrap_or("-"),
                                pr["title"].as_str().unwrap_or("")
                            );
                        }
                    }
                }
                JiraAction::Commits { key, from, to } => {
                    let data = jira
                        .issue_commits(&key, from.as_deref(), to.as_deref())
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        for commit in data["commits"].as_array().into_iter().flatten() {
                            println!(
                                "{:<16} | {:<11} | {:<20} | {}",
                                commit["timestamp"]
                                    .as_str()
                                    .and_then(|s| s.get(0..16))
                                    .unwrap_or("-"),
                                commit["display_id"].as_str().unwrap_or("-"),
                                commit["author"].as_str().unwrap_or("-"),
                                commit["message"]
                                    .as_str()
                                    .unwrap_or("")
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                            );
                        }
                    }
                }
                JiraAction::Worklogs { key, from, to } => {
                    let data = jira.worklogs(&key, from.as_deref(), to.as_deref()).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        for log in data["worklogs"].as_array().into_iter().flatten() {
                            println!(
                                "{:<10} | {:<16} | {:>8} | {}",
                                log["id"].as_str().unwrap_or("-"),
                                log["started"]
                                    .as_str()
                                    .and_then(|s| s.get(0..16))
                                    .unwrap_or("-"),
                                format_seconds(log["timeSpentSeconds"].as_u64().unwrap_or(0)),
                                log["comment"]
                                    .as_str()
                                    .unwrap_or("")
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                            );
                        }
                        println!(
                            "Toplam: {} ({} kayıt)",
                            format_seconds(data["total_seconds"].as_u64().unwrap_or(0)),
                            data["count"]
                        );
                    }
                }
                JiraAction::WorklogContext => {
                    print_json(&serde_json::to_value(jira.worklog_context().await?)?)?;
                }
                JiraAction::WorklogProof { token, id } => {
                    let payload = read_worklog_proof_input()?;
                    print_json(
                        &tools::worklog_contract::recover_positive(
                            &http,
                            cfg,
                            "jira",
                            &payload,
                            &token,
                            Some(&id),
                        )
                        .await?,
                    )?;
                }
                JiraAction::WorklogUpdate {
                    key,
                    id,
                    date,
                    start,
                    utc_offset,
                    time,
                    comment,
                    dry_run,
                } => {
                    let started = date
                        .as_deref()
                        .map(|d| jira_started(d, &start, &utc_offset))
                        .transpose()?;
                    let seconds = time.as_deref().map(parse_duration_seconds).transpose()?;
                    let data = jira
                        .update_worklog(&tools::jira::UpdateWorklogRequest {
                            key: &key,
                            id: &id,
                            started: started.as_deref(),
                            time_spent_seconds: seconds,
                            comment: comment.as_deref(),
                            dry_run,
                        })
                        .await?;
                    if cli.json || dry_run {
                        print_json(&data)?;
                    } else {
                        println!("Worklog güncellendi: {key} (worklog id: {id})");
                    }
                }
                JiraAction::WorklogDelete { key, id, dry_run } => {
                    let data = jira.delete_worklog(&key, &id, dry_run).await?;
                    if cli.json || dry_run {
                        print_json(&data)?;
                    } else {
                        println!("Worklog silindi: {key} (worklog id: {id})");
                    }
                }
                JiraAction::WorklogAdd {
                    key,
                    date,
                    start,
                    utc_offset,
                    time,
                    comment,
                    dry_run,
                    exact_context,
                    exact_token,
                } => {
                    let started = jira_started(&date, &start, &utc_offset)?;
                    let seconds = parse_duration_seconds(&time)?;
                    let request = tools::jira::AddWorklogRequest {
                        key: &key,
                        started: &started,
                        time_spent_seconds: seconds,
                        comment: comment.as_deref(),
                        dry_run,
                    };
                    let binding = tools::worklog_contract::Binding::parse(
                        exact_context.as_deref(),
                        exact_token.as_deref(),
                    )?;
                    let data = if let Some(binding) = binding.as_ref() {
                        jira.exact_add_worklog(&request, binding).await?
                    } else {
                        jira.add_worklog(&request).await?
                    };
                    if cli.json || dry_run {
                        print_json(&data)?;
                    } else {
                        println!(
                            "Worklog eklendi: {key} {} (worklog id: {})",
                            format_seconds(seconds),
                            data["id"].as_str().unwrap_or("-")
                        );
                    }
                }
            }
        }
        Commands::Confluence {
            action: ConfluenceAction::Migrate { mirror, apply },
        } => {
            let dir = mirror::resolve_dir(&cwd, mirror)?;
            print_json(&mirror::migrate(&dir, apply)?)?;
        }
        Commands::Confluence {
            action: ConfluenceAction::Graph { action },
        } => {
            let data = match action {
                GraphAction::Build {
                    mirror,
                    jira_projects,
                } => mirror_graph::build(&mirror::resolve_dir(&cwd, mirror)?, &jira_projects)?,
                GraphAction::Neighbors { id, depth, mirror } => {
                    mirror_graph::neighbors(&mirror::resolve_dir(&cwd, mirror)?, &id, depth)?
                }
                GraphAction::Path { from, to, mirror } => {
                    mirror_graph::path(&mirror::resolve_dir(&cwd, mirror)?, &from, &to)?
                }
                GraphAction::Orphans { mirror } => {
                    mirror_graph::orphans(&mirror::resolve_dir(&cwd, mirror)?)?
                }
                GraphAction::BrokenLinks { mirror } => {
                    mirror_graph::broken_links(&mirror::resolve_dir(&cwd, mirror)?)?
                }
            };
            print_json(&data)?;
        }
        Commands::Confluence {
            action: ConfluenceAction::Wiki { action },
        } => {
            let (data, strict) = match action {
                WikiAction::Init { mirror } => (
                    mirror_wiki::init(&mirror::resolve_dir(&cwd, mirror)?)?,
                    false,
                ),
                WikiAction::Lint { mirror } => (
                    mirror_wiki::lint(&mirror::resolve_dir(&cwd, mirror)?)?,
                    true,
                ),
                WikiAction::Stale { mirror } => (
                    mirror_wiki::stale(&mirror::resolve_dir(&cwd, mirror)?)?,
                    false,
                ),
            };
            print_json(&data)?;
            if strict && data["errors"].as_u64().unwrap_or(0) > 0 {
                std::io::Write::flush(&mut std::io::stdout())?;
                return Err(ExitStatus(1).into());
            }
        }
        Commands::Confluence { action } => {
            let cfg = profile
                .confluence
                .as_ref()
                .context("settings.json içinde confluence ayarı yok")?;
            let fresh_http = http.fresh_copy();
            let confluence = ConfluenceClient::new(&fresh_http, cfg)?;
            match action {
                ConfluenceAction::Find { .. }
                | ConfluenceAction::Show { .. }
                | ConfluenceAction::LocalSearch { .. }
                | ConfluenceAction::LocalPage { .. }
                | ConfluenceAction::LocalBundleReadiness { .. }
                | ConfluenceAction::SyncPreview { .. }
                | ConfluenceAction::LocalContext { .. }
                | ConfluenceAction::LocalGraphNeighbors { .. }
                | ConfluenceAction::LocalWikiProvenance { .. }
                | ConfluenceAction::Diff { .. }
                | ConfluenceAction::Migrate { .. }
                | ConfluenceAction::Graph { .. }
                | ConfluenceAction::Wiki { .. } => unreachable!("Yerel komut önce işlenir"),
                ConfluenceAction::Pull {
                    page_id,
                    mirror,
                    no_children,
                    depth,
                    overwrite_dirty,
                } => {
                    let dir = mirror::resolve_dir(&cwd, mirror)?;
                    let data = mirror::pull(
                        &confluence,
                        &dir,
                        &page_id,
                        &mirror::PullOptions {
                            children: !no_children,
                            depth,
                            overwrite_dirty,
                        },
                    )
                    .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        print_pull_report(&data);
                        println!("Ayna: {}", dir.display());
                    }
                }
                ConfluenceAction::Sync {
                    mirror,
                    depth,
                    overwrite_dirty,
                } => {
                    let dir = mirror::resolve_dir(&cwd, mirror)?;
                    let data = mirror::sync(
                        &confluence,
                        &dir,
                        &mirror::SyncOptions {
                            depth,
                            overwrite_dirty,
                        },
                    )
                    .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        for source in data["sources"].as_array().into_iter().flatten() {
                            println!(
                                "{} ({})",
                                source["title"].as_str().unwrap_or("-"),
                                source["root_page_id"].as_str().unwrap_or("-")
                            );
                            if source["ok"] == true {
                                print_pull_report(&source["report"]);
                            } else {
                                println!("  hata: {}", source["error"].as_str().unwrap_or(""));
                            }
                        }
                        println!("Ayna: {}", dir.display());
                    }
                    // Rapor stdout'ta; bir kaynak çekilemediyse release-check gibi 2 ile çık.
                    if data["source_errors"].as_u64().unwrap_or(0) > 0 {
                        return Err(ExitStatus(release_check::NO_GO_EXIT_CODE).into());
                    }
                }
                ConfluenceAction::Status { mirror, remote } => {
                    let dir = mirror::resolve_dir(&cwd, mirror)?;
                    let data = mirror::status(remote.then_some(&confluence), &dir).await?;
                    print_mirror_status(&data, cli.json)?;
                }
                ConfluenceAction::Push {
                    target,
                    mirror,
                    dry_run,
                    force,
                    allow_removals,
                    outfile,
                    expected_preview_sha256,
                } => {
                    let dir = mirror::resolve_dir(&cwd, mirror)?;
                    let data = mirror::push(
                        &confluence,
                        &dir,
                        &cwd,
                        &target,
                        &mirror::PushOptions {
                            dry_run,
                            force,
                            allow_removals,
                            outfile,
                            expected_preview_sha256,
                        },
                    )
                    .await?;
                    print_json(&data)?;
                }
                ConfluenceAction::Search { cql, limit } => {
                    let data = confluence.search_cql(&cql, limit).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(results) = data["results"].as_array() {
                        for item in results {
                            println!(
                                "{:<10} | {:<10} | {}",
                                item["id"].as_str().unwrap_or("-"),
                                item["space"]["key"].as_str().unwrap_or("-"),
                                item["title"].as_str().unwrap_or("-")
                            );
                        }
                    }
                }
                ConfluenceAction::Read { page_id, storage } => {
                    let data = confluence
                        .read_page_with_storage(&page_id, storage || cli.json)
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        println!(
                            "# {} (ID: {})\n",
                            data["title"].as_str().unwrap_or("-"),
                            data["id"].as_str().unwrap_or(&page_id)
                        );
                        println!(
                            "{}",
                            data["body_markdown"].as_str().unwrap_or("(İçerik boş)")
                        );
                    }
                }
                ConfluenceAction::Spaces { limit } => {
                    let data = confluence.list_spaces(limit).await?;
                    print_json(&data)?;
                }
                ConfluenceAction::Space { key } => {
                    let data = confluence.get_space(&key).await?;
                    print_json(&data)?;
                }
                ConfluenceAction::CreatePage {
                    space,
                    title,
                    content,
                    content_file,
                    parent_id,
                } => {
                    let content = input_text(&cwd, content, content_file)?
                        .context("Sayfa içeriği gerekli")?;
                    let data = confluence
                        .create_page(&space, &title, &content, parent_id.as_deref())
                        .await?;
                    print_json(&data)?;
                }
                ConfluenceAction::UpdatePage {
                    page_id,
                    content,
                    content_file,
                    title,
                } => {
                    let content = input_text(&cwd, content, content_file)?
                        .context("Sayfa içeriği gerekli")?;
                    let data = confluence
                        .update_page(&page_id, title.as_deref(), &content)
                        .await?;
                    print_json(&data)?;
                }
            }
        }
        Commands::Bb { action } => {
            let cfg = profile
                .bitbucket
                .as_ref()
                .context("settings.json içinde bitbucket ayarı yok")?;
            let bb = BitbucketClient::new(&http, cfg)?;
            match action {
                BitbucketAction::Commits {
                    project,
                    repo,
                    reference,
                    start,
                    limit,
                } => {
                    print_json(
                        &bb.list_repository_items(
                            &project,
                            &repo,
                            "commits",
                            reference.as_deref(),
                            start,
                            limit,
                        )
                        .await?,
                    )?;
                }
                BitbucketAction::Browse {
                    project,
                    repo,
                    path,
                    reference,
                    start,
                    limit,
                } => {
                    let data = bb
                        .browse(&project, &repo, &path, reference.as_deref(), start, limit)
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(children) = data["children"]["values"].as_array() {
                        for child in children {
                            let name = child["path"]["name"].as_str().unwrap_or("-");
                            let kind = child["type"].as_str().unwrap_or("");
                            println!("{}{name}", if kind == "DIRECTORY" { "d " } else { "  " });
                        }
                    } else if let Some(lines) = data["lines"].as_array() {
                        for line in lines {
                            println!("{}", line["text"].as_str().unwrap_or(""));
                        }
                    } else {
                        print_json(&data)?;
                    }
                }
                BitbucketAction::Raw {
                    project,
                    repo,
                    path,
                    reference,
                } => {
                    let text = bb.raw(&project, &repo, &path, reference.as_deref()).await?;
                    if cli.json {
                        print_json(&serde_json::json!({ "path": path, "content": text }))?;
                    } else {
                        print!("{text}");
                    }
                }
                BitbucketAction::Search {
                    query,
                    project,
                    repo,
                    limit,
                } => {
                    let data = bb
                        .search_code(&query, project.as_deref(), repo.as_deref(), limit)
                        .await?;
                    print_json(&data)?;
                }
                BitbucketAction::Branches {
                    project,
                    repo,
                    filter,
                    order_by,
                    start,
                    limit,
                    exact,
                } => {
                    let data = if let Some(name) = exact {
                        bb.exact_branch(&project, &repo, &name).await?
                    } else {
                        bb.list_repository_items_ordered(
                            &project,
                            &repo,
                            "branches",
                            filter.as_deref(),
                            order_by.as_deref(),
                            start,
                            limit,
                        )
                        .await?
                    };
                    print_json(&data)?;
                }
                BitbucketAction::DashboardPrs { role, state, limit } => {
                    let data = bb.dashboard_prs(role.as_deref(), &state, limit).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(prs) = data["values"].as_array() {
                        for pr in prs {
                            println!(
                                "{}/{} #{:<5} | {:<20} | {}",
                                pr["toRef"]["repository"]["project"]["key"]
                                    .as_str()
                                    .unwrap_or("-"),
                                pr["toRef"]["repository"]["slug"].as_str().unwrap_or("-"),
                                pr["id"].as_u64().unwrap_or(0),
                                pr["author"]["user"]["displayName"].as_str().unwrap_or("-"),
                                pr["title"].as_str().unwrap_or("-")
                            );
                        }
                    }
                }
                BitbucketAction::Prs {
                    project,
                    repo,
                    state,
                    limit,
                } => {
                    let data = bb.list_prs(&project, &repo, &state, limit).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(prs) = data["values"].as_array() {
                        for pr in prs {
                            println!(
                                "#{:<5} | {:<8} | {:<20} | {}",
                                pr["id"].as_u64().unwrap_or(0),
                                pr["state"].as_str().unwrap_or("-"),
                                pr["author"]["user"]["displayName"].as_str().unwrap_or("-"),
                                pr["title"].as_str().unwrap_or("-")
                            );
                        }
                    }
                }
                BitbucketAction::Diff {
                    project,
                    repo,
                    pr,
                    path,
                    context_lines,
                    whitespace,
                    format,
                } => {
                    let data = if path.is_none() && context_lines == 10 && whitespace.is_none() {
                        bb.pr_diff(&project, &repo, pr).await?
                    } else {
                        bb.pr_diff_with_options(
                            &project,
                            &repo,
                            pr,
                            path.as_deref(),
                            context_lines,
                            whitespace.as_deref(),
                        )
                        .await?
                    };
                    match format.as_str() {
                        "json" => print_json(&data)?,
                        "text" if !cli.json => print!("{}", format_diff_text(&data)),
                        "text" => print_json(&data)?,
                        "compact" => print_json(&format_diff_compact(&data))?,
                        _ => anyhow::bail!("Diff format 'text', 'compact' veya 'json' olmalı"),
                    }
                }
                BitbucketAction::Builds { commit, all } => {
                    let data = if all {
                        bb.build_status_all(&commit).await?
                    } else {
                        bb.build_status(&commit).await?
                    };
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(values) = data["values"].as_array() {
                        for b in values {
                            println!(
                                "{:<12} | {:<30} | {}",
                                b["state"].as_str().unwrap_or("-"),
                                b["name"].as_str().unwrap_or("-"),
                                b["url"].as_str().unwrap_or("-")
                            );
                        }
                    }
                }
                BitbucketAction::ViewPr { project, repo, pr } => {
                    let data = bb.view_pr(&project, &repo, pr).await?;
                    print_json(&data)?;
                }
                BitbucketAction::MergeStatus { project, repo, pr } => {
                    let data = bb.merge_status(&project, &repo, pr).await?;
                    print_json(&data)?;
                }
                BitbucketAction::PrComments {
                    project,
                    repo,
                    pr,
                    complete,
                } => {
                    let data = if complete {
                        bb.complete_pr_comments(&project, &repo, pr).await?
                    } else {
                        bb.pr_comments(&project, &repo, pr).await?
                    };
                    print_json(&data)?;
                }
                BitbucketAction::CreatePr {
                    project,
                    repo,
                    from_ref,
                    to_ref,
                    title,
                    description,
                    mut reviewers,
                    draft,
                    dry_run,
                } => {
                    if reviewers.is_empty() {
                        let configured = env_overrides
                            .get("BITBUCKET_DEFAULT_REVIEWERS")
                            .map(|value| value.to_string())
                            .or_else(|| {
                                allow_process_environment
                                    .then(|| std::env::var("BITBUCKET_DEFAULT_REVIEWERS").ok())
                                    .flatten()
                            });
                        reviewers = resolve_reviewer_defaults(
                            &profile.bitbucket_default_reviewers,
                            configured.as_deref(),
                        )?;
                        if reviewers.is_empty() {
                            reviewers = prompt_for_reviewers()?;
                        }
                    }
                    let data = bb
                        .create_pr(&tools::bitbucket::CreatePullRequest {
                            project: &project,
                            repo: &repo,
                            from_ref: &from_ref,
                            to_ref: &to_ref,
                            title: &title,
                            description: &description,
                            reviewers: &reviewers,
                            draft,
                            dry_run,
                        })
                        .await?;
                    print_json(&data)?;
                }
                BitbucketAction::CommentPr {
                    project,
                    repo,
                    pr,
                    text,
                    text_file,
                    path,
                    line,
                    line_type,
                    file_type,
                    diff_type,
                    from_hash,
                    to_hash,
                    source_path,
                    severity,
                    parent_id,
                    dry_run,
                } => {
                    let text = input_text(&cwd, text, text_file)?.context("Yorum metni gerekli")?;
                    let comment = tools::bitbucket::PullRequestComment {
                        project: &project,
                        repo: &repo,
                        pr_id: pr,
                        text: &text,
                        path: path.as_deref(),
                        line,
                        line_type: line_type.as_deref(),
                        file_type: file_type.as_deref(),
                        diff_type: diff_type.as_deref(),
                        source_path: source_path.as_deref(),
                        severity: severity.as_deref(),
                        parent_id,
                        from_hash: from_hash.as_deref(),
                        to_hash: to_hash.as_deref(),
                        dry_run,
                    };
                    let data = bb.add_pr_comment(&comment).await?;
                    print_json(&data)?;
                }
                BitbucketAction::DeletePrComment {
                    project,
                    repo,
                    pr,
                    comment_id,
                    version,
                    dry_run,
                } => {
                    let data = bb
                        .delete_pr_comment(&project, &repo, pr, comment_id, version, dry_run)
                        .await?;
                    print_json(&data)?;
                }
                BitbucketAction::ReviewStatus {
                    project,
                    repo,
                    pr,
                    user_slug,
                    status,
                    dry_run,
                } => {
                    let data = bb
                        .set_pr_status(&project, &repo, pr, &user_slug, &status, dry_run)
                        .await?;
                    print_json(&data)?;
                }
                BitbucketAction::Approve {
                    project,
                    repo,
                    pr,
                    user_slug,
                    force,
                    dry_run,
                    exact_mode,
                    expected_source,
                    expected_target,
                    expected_from,
                    expected_to,
                } => {
                    let data = bb
                        .approve_pr(&tools::bitbucket::ApprovePullRequest {
                            project: &project,
                            repo: &repo,
                            pr_id: pr,
                            user_slug: user_slug.as_deref(),
                            force,
                            dry_run,
                            exact: exact_mode.as_deref().map(|mode| {
                                tools::bitbucket::ExactApproval {
                                    source: expected_source.as_deref().unwrap_or_default(),
                                    target: expected_target.as_deref().unwrap_or_default(),
                                    from: expected_from.as_deref().unwrap_or_default(),
                                    to: expected_to.as_deref().unwrap_or_default(),
                                    manual: mode == "manual",
                                }
                            }),
                        })
                        .await?;
                    print_json(&data)?;
                    if data["approved"] != true && data["dry_run"] != true {
                        return Err(ExitStatus(release_check::NO_GO_EXIT_CODE).into());
                    }
                }
                BitbucketAction::Decline {
                    project,
                    repo,
                    pr,
                    comment,
                    version,
                    dry_run,
                } => {
                    let data = bb
                        .decline_pr(&tools::bitbucket::DeclinePullRequest {
                            project: &project,
                            repo: &repo,
                            pr_id: pr,
                            version,
                            comment: comment.as_deref(),
                            dry_run,
                        })
                        .await?;
                    print_json(&data)?;
                }
            }
        }
        Commands::Oc { action } => {
            let cfg = profile
                .openshift_endpoint(cli.cluster.as_deref())?
                .context("settings.json içinde openshift ayarı yok")?;
            let oc = OpenShiftClient::new(&http, cfg)?;
            match action {
                OpenShiftAction::Pods { namespace } => {
                    let data = oc.list_pods(namespace.as_deref()).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(items) = data["items"].as_array() {
                        for pod in items {
                            let restarts: u64 = pod["status"]["containerStatuses"]
                                .as_array()
                                .map(|cs| {
                                    cs.iter().filter_map(|c| c["restartCount"].as_u64()).sum()
                                })
                                .unwrap_or(0);
                            println!(
                                "{:<45} | {:<12} | restarts: {}",
                                pod["metadata"]["name"].as_str().unwrap_or("-"),
                                pod["status"]["phase"].as_str().unwrap_or("-"),
                                restarts
                            );
                        }
                    }
                }
                OpenShiftAction::Logs {
                    pod,
                    namespace,
                    tail,
                    container,
                } => {
                    let logs = oc
                        .pod_logs(&pod, namespace.as_deref(), tail, container.as_deref())
                        .await?;
                    if cli.json {
                        print_json(&serde_json::json!({
                            "pod": pod,
                            "namespace": oc.resolve_namespace(namespace.as_deref()),
                            "tail": tail,
                            "logs": logs
                        }))?;
                    } else {
                        print!("{logs}");
                    }
                }
                OpenShiftAction::Exceptions {
                    services,
                    namespace,
                    tail,
                    grep,
                    top,
                } => {
                    let (summary, grouper) = trace::pod_exceptions(
                        &http,
                        cfg,
                        namespace.as_deref(),
                        &services,
                        tail,
                        grep.as_deref(),
                    )
                    .await?;
                    if cli.json {
                        let mut v = grouper.to_json(top);
                        v.as_object_mut()
                            .unwrap()
                            .extend(summary.as_object().unwrap().clone());
                        print_json(&v)?;
                    } else {
                        println!(
                            "{} pod tarandı",
                            summary["pods_scanned"].as_u64().unwrap_or(0)
                        );
                        if summary["complete"] == false {
                            println!("Kısmi kanıt: {}", summary["partial_reasons"]);
                            for failure in summary["failed_pods"].as_array().into_iter().flatten() {
                                eprintln!(
                                    "{}: {}",
                                    failure["pod"].as_str().unwrap_or("-"),
                                    failure["error"].as_str().unwrap_or("-")
                                );
                            }
                        }
                        grouper.print_text(top);
                        if summary["complete"] == false && grouper.total() == 0 {
                            println!("Tam kaynak kanıtı yok; exception olmadığı doğrulanamadı.");
                        }
                    }
                }
                OpenShiftAction::RolloutRestart {
                    deployment,
                    namespace,
                } => {
                    let data = oc
                        .rollout_restart(&deployment, namespace.as_deref())
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        println!(
                            "Rollout restart tetiklendi: {deployment} (namespace: {})",
                            oc.resolve_namespace(namespace.as_deref())
                        );
                    }
                }
            }
        }
        Commands::Graylog { action } => {
            let cfg = profile
                .graylog_endpoint(cli.graylog_environment.as_deref())?
                .context("settings.json içinde graylog ayarı yok")?;
            // Provenanced searches have a separate strict bounded transport;
            // ordinary Graylog behavior remains unchanged.
            let exact_http = if matches!(
                &action,
                GraylogAction::Search {
                    provenance: true,
                    ..
                }
            ) {
                let api = client::normalize_api_base(&cfg.base_url("Graylog")?, "/api");
                Some(http.exact_graylog_provenance_copy(&api)?)
            } else {
                None
            };
            let graylog = GraylogClient::new(exact_http.as_ref().unwrap_or(&http), cfg)?;
            match action {
                GraylogAction::SourceId => unreachable!("Handled as local metadata"),
                GraylogAction::Search {
                    query,
                    range,
                    limit,
                    from,
                    to,
                    fields,
                    stream_id,
                    provenance,
                } => {
                    let marker = if provenance {
                        let (Some(environment), Some(from), Some(to), Some(stream)) = (
                            cli.graylog_environment.as_deref(),
                            from.as_deref(),
                            to.as_deref(),
                            stream_id.as_deref(),
                        ) else {
                            anyhow::bail!("Graylog provenance requires explicit environment, absolute interval and stream");
                        };
                        anyhow::ensure!(
                            cli.json
                                && !stream.is_empty()
                                && fields.is_none()
                                && (1..=300).contains(&limit),
                            "Graylog provenance requires JSON and exact unprojected stream"
                        );
                        let source_id = tools::graylog::provenance_source_id(
                            cfg,
                            &profile_name,
                            environment,
                            &settings.network,
                        )?;
                        let window_id =
                            tools::graylog::provenance_window_id(&query, from, to, limit, stream)?;
                        Some(
                            serde_json::json!({"version":2,"source_id":source_id,"window_id":window_id}),
                        )
                    } else {
                        None
                    };
                    if from.is_some() != to.is_some() {
                        anyhow::bail!(
                            "Mutlak Graylog aramasında --from ve --to birlikte verilmelidir"
                        );
                    }
                    let mut data = if provenance {
                        graylog
                            .search_absolute_provenance(
                                &query,
                                from.as_deref().context("Missing Graylog interval")?,
                                to.as_deref().context("Missing Graylog interval")?,
                                limit,
                                stream_id.as_deref().context("Missing Graylog stream")?,
                            )
                            .await?
                    } else if let (Some(from), Some(to)) = (from, to) {
                        graylog
                            .search_absolute(
                                &query,
                                &from,
                                &to,
                                limit,
                                fields.as_deref(),
                                stream_id.as_deref(),
                            )
                            .await?
                    } else {
                        graylog
                            .search_relative_fields(
                                &query,
                                range,
                                limit,
                                fields.as_deref(),
                                stream_id.as_deref(),
                            )
                            .await?
                    };
                    if let Some(marker) = marker {
                        anyhow::ensure!(
                            data.get("_radar_cache").is_none()
                                && data.get("_error").is_none()
                                && data["messages"].as_array().is_some_and(|rows| {
                                    rows.len() <= limit as usize
                                        && rows.iter().all(|row| {
                                            row.is_object() && row["message"].is_object()
                                        })
                                }),
                            "Graylog provenance response invalid or stale"
                        );
                        // Never trust a similarly named field supplied by the upstream.
                        data.as_object_mut()
                            .context("Graylog provenance response invalid")?
                            .insert("_radar_provenance".into(), marker);
                    }
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(messages) = data["messages"].as_array() {
                        for entry in messages {
                            let msg = &entry["message"];
                            println!(
                                "{} | {} | {}",
                                msg["timestamp"].as_str().unwrap_or("-"),
                                msg["source"].as_str().unwrap_or("-"),
                                msg["message"].as_str().unwrap_or("-")
                            );
                        }
                    }
                }
                GraylogAction::Streams { limit } => {
                    let data = graylog.list_streams(limit).await?;
                    print_json(&data)?;
                }
                GraylogAction::Exceptions {
                    query,
                    min_level,
                    level_field,
                    since,
                    grep,
                    top,
                    limit,
                    source_field,
                    stream_id,
                } => {
                    let level = exceptions::parse_min_level(&min_level)
                        .context("--min-level geçersiz (error, warn veya 0-7)")?;
                    let range = exceptions::parse_since(&since)
                        .context("--since geçersiz (örn. 15m, 2h, 1d)")?;
                    let level_q = format!("{level_field}:<={level}");
                    let q = match query.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(q) => format!("({q}) AND {level_q}"),
                        None => level_q,
                    };
                    let data = graylog
                        .search_relative_fields(&q, range, limit, None, stream_id.as_deref())
                        .await?;
                    let mut grouper = exceptions::Grouper::new(grep.as_deref());
                    for entry in data["messages"].as_array().into_iter().flatten() {
                        let msg = &entry["message"];
                        let source = msg[source_field.as_str()]
                            .as_str()
                            .or_else(|| msg["source"].as_str())
                            .unwrap_or("-");
                        grouper.add(
                            source,
                            msg["timestamp"].as_str(),
                            msg["message"].as_str().unwrap_or(""),
                            true,
                        );
                    }
                    if cli.json {
                        print_json(&grouper.to_json(top))?;
                    } else {
                        grouper.print_text(top);
                    }
                }
            }
        }
        Commands::Sonar { action } => {
            let cfg = profile
                .sonarqube
                .as_ref()
                .context("settings.json içinde sonarqube ayarı yok")?;
            let sonar = SonarQubeClient::new(&http, cfg)?;
            match action {
                SonarAction::Status { project, branch } => {
                    let data = sonar.project_status(&project, branch.as_deref()).await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        println!(
                            "Project: {} | Quality Gate: {}",
                            project,
                            data["quality_gate"]["status"].as_str().unwrap_or("-")
                        );
                        if let Some(measures) = data["measures"].as_array() {
                            for m in measures {
                                println!(
                                    "  {:<28}: {}",
                                    m["metric"].as_str().unwrap_or("-"),
                                    m["value"].as_str().unwrap_or("-")
                                );
                            }
                        }
                    }
                }
            }
        }
        Commands::Db { db, action } => {
            let client = tools::database::DatabaseClient::new(&http, profile);
            match action {
                DbAction::List => unreachable!("Handled before resolving credentials"),
                DbAction::Query { sql, limit } => {
                    print_json(&client.query(db.as_deref(), &sql, limit).await?)?
                }
                DbAction::Exec { sql, limit } => {
                    print_json(&client.execute(db.as_deref(), &sql, limit).await?)?
                }
            }
        }
        Commands::Tempo { action } => {
            let cfg = profile.jira.as_ref().context(
                "settings.json içinde jira ayarı yok (Tempo, Jira bağlantısını kullanır)",
            )?;
            let tempo = TempoClient::new(&http, cfg)?;
            match action {
                TempoAction::Worklogs {
                    from,
                    to,
                    worker,
                    issue,
                    project,
                } => {
                    let to = to.unwrap_or_else(|| from.clone());
                    let data = tempo
                        .search(&WorklogSearch {
                            from: &from,
                            to: &to,
                            workers: worker,
                            issues: issue,
                            projects: project,
                        })
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        for log in data["worklogs"].as_array().into_iter().flatten() {
                            let id = log["tempoWorklogId"]
                                .as_u64()
                                .map(|id| id.to_string())
                                .unwrap_or_else(|| "-".to_string());
                            println!(
                                "{:<10} | {:<10} | {:<14} | {:>8} | {}",
                                id,
                                log["started"]
                                    .as_str()
                                    .and_then(|s| s.get(0..10))
                                    .unwrap_or("-"),
                                log["issue"]["key"].as_str().unwrap_or("-"),
                                format_seconds(log["timeSpentSeconds"].as_u64().unwrap_or(0)),
                                log["comment"]
                                    .as_str()
                                    .unwrap_or("")
                                    .lines()
                                    .next()
                                    .unwrap_or("")
                            );
                        }
                        println!(
                            "Toplam: {} ({} kayıt)",
                            format_seconds(data["total_seconds"].as_u64().unwrap_or(0)),
                            data["count"]
                        );
                    }
                }
                TempoAction::WorklogProof { token } => {
                    let payload = read_worklog_proof_input()?;
                    print_json(
                        &tools::worklog_contract::recover_positive(
                            &http, cfg, "tempo", &payload, &token, None,
                        )
                        .await?,
                    )?;
                }
                TempoAction::WorklogUpdate {
                    id,
                    date,
                    start,
                    time,
                    comment,
                    attributes,
                    dry_run,
                } => {
                    let seconds = time.as_deref().map(parse_duration_seconds).transpose()?;
                    let data = tempo
                        .update_worklog(&tools::tempo::UpdateTempoWorklog {
                            id: &id,
                            date: date.as_deref(),
                            start: &start,
                            time_spent_seconds: seconds,
                            comment: comment.as_deref(),
                            attributes: parse_attribute_pairs(&attributes)?,
                            dry_run,
                        })
                        .await?;
                    if cli.json || dry_run {
                        print_json(&data)?;
                    } else {
                        println!("Tempo worklog güncellendi: {id}");
                    }
                }
                TempoAction::WorklogDelete { id, dry_run } => {
                    let data = tempo.delete_worklog(&id, dry_run).await?;
                    if cli.json || dry_run {
                        print_json(&data)?;
                    } else {
                        println!("Tempo worklog silindi: {id}");
                    }
                }
                TempoAction::WorklogAdd {
                    issue,
                    date,
                    start,
                    time,
                    comment,
                    attributes,
                    worker,
                    idempotency_key,
                    dry_run,
                    exact_context,
                    exact_token,
                    exact_observe_only,
                } => {
                    let seconds = parse_duration_seconds(&time)?;
                    if exact_context.is_some() || exact_token.is_some() {
                        let raw: Vec<(String, String)> = attributes
                            .iter()
                            .map(|v| {
                                v.split_once('=')
                                    .map(|(k, v)| (k.to_owned(), v.to_owned()))
                                    .context("Invalid exact Tempo attribute")
                            })
                            .collect::<Result<_>>()?;
                        tools::worklog_contract::canonical_attributes(&raw)?;
                    }
                    let request = AddTempoWorklog {
                        issue: &issue,
                        date: &date,
                        start: &start,
                        time_spent_seconds: seconds,
                        comment: comment.as_deref(),
                        attributes: parse_attribute_pairs(&attributes)?,
                        worker: worker.as_deref(),
                        idempotency_key: idempotency_key.as_deref(),
                        dry_run,
                    };
                    let binding = tools::worklog_contract::Binding::parse(
                        exact_context.as_deref(),
                        exact_token.as_deref(),
                    )?;
                    let data = if let Some(binding) = binding.as_ref() {
                        tempo
                            .exact_add_worklog(&request, binding, exact_observe_only)
                            .await?
                    } else {
                        tempo.add_worklog(&request).await?
                    };
                    if cli.json || dry_run {
                        print_json(&data)?;
                    } else if data["skipped"] == true {
                        println!(
                            "Atlandı: {issue} {date} için aynı işaretli kayıt zaten var ({})",
                            data["idempotency_key"].as_str().unwrap_or("-")
                        );
                    } else {
                        println!(
                            "Tempo worklog yazıldı: {issue} {date} {}",
                            format_seconds(seconds)
                        );
                    }
                }
                TempoAction::Attributes => {
                    let data = tempo.attributes().await?;
                    if cli.json {
                        print_json(&data)?;
                    } else {
                        for attr in data.as_array().into_iter().flatten() {
                            println!(
                                "{:<28} | {:<24} | {:<14} | {}",
                                attr["key"].as_str().unwrap_or("-"),
                                attr["name"].as_str().unwrap_or("-"),
                                attr["type"]["value"]
                                    .as_str()
                                    .or_else(|| attr["type"].as_str())
                                    .unwrap_or("-"),
                                if attr["required"] == true {
                                    "zorunlu"
                                } else {
                                    ""
                                }
                            );
                        }
                    }
                }
            }
        }
        Commands::Fortify { action } => {
            let cfg = profile
                .fortify
                .as_ref()
                .context("settings.json içinde fortify ayarı yok")?;
            let fortify = FortifyClient::new(&http, cfg)?;
            match action {
                FortifyAction::Issues {
                    project,
                    severity,
                    limit,
                } => {
                    let data = fortify
                        .list_issues(&project, Some(&severity), limit)
                        .await?;
                    if cli.json {
                        print_json(&data)?;
                    } else if let Some(issues) = data["data"].as_array() {
                        for issue in issues {
                            println!(
                                "{:<10} | {:<30} | {}:{}",
                                issue["friority"].as_str().unwrap_or("-"),
                                issue["issueName"].as_str().unwrap_or("-"),
                                issue["fullFileName"].as_str().unwrap_or("-"),
                                issue["lineNumber"].as_u64().unwrap_or(0)
                            );
                        }
                    }
                }
            }
        }
        Commands::Jenkins { action } => {
            let cfg = profile
                .jenkins
                .as_ref()
                .context("settings.json içinde jenkins ayarı yok")?;
            let jenkins = JenkinsClient::new(&http, cfg)?;
            match action {
                JenkinsAction::Endpoint => unreachable!("Handled before resolving credentials"),
                JenkinsAction::Job { job } => print_json(&jenkins.job(job.as_deref()).await?)?,
                JenkinsAction::Build {
                    job,
                    build,
                    summary,
                } => {
                    let result = if summary {
                        jenkins.build_summary(&job, &build).await?
                    } else {
                        jenkins.build(&job, &build).await?
                    };
                    print_json(&result)?
                }
                JenkinsAction::Log { job, build, lines } => {
                    let log = jenkins.log(&job, &build, lines).await?;
                    if cli.json {
                        print_json(&serde_json::json!({ "job": job, "build": build, "log": log }))?;
                    } else {
                        println!("{log}");
                    }
                }
            }
        }
        Commands::Diagnose {
            issue_key,
            project,
            repo,
            sonar_project,
            namespace,
            graylog_query,
            range,
        } => {
            let opts = DiagnoseOptions {
                issue_key: issue_key.clone(),
                project,
                repo,
                sonar_project,
                namespace,
                graylog_query,
                graylog_environment: cli.graylog_environment,
                cluster: cli.cluster,
                range_seconds: range,
            };
            let report = diagnose_issue(&http, profile, &opts).await;
            if cli.json {
                print_json(&report)?;
            } else {
                print_correlation_summary(
                    &format!("Diagnose: {issue_key}"),
                    &report,
                    &[
                        ("Jira", "jira"),
                        ("Confluence", "confluence"),
                        ("Bitbucket", "bitbucket"),
                        ("Graylog", "graylog"),
                        ("SonarQube", "sonarqube"),
                        ("OpenShift", "openshift"),
                    ],
                );
            }
        }
        Commands::Trace {
            id,
            namespace,
            pod_filter,
            range,
            limit,
            tail,
            skip_pods,
        } => {
            let opts = trace::TraceOptions {
                id,
                namespace,
                pod_filter,
                range_seconds: range,
                limit,
                tail,
                skip_pods,
                graylog_environment: cli.graylog_environment,
                cluster: cli.cluster,
            };
            let report = trace::trace(&http, profile, &opts).await?;
            if cli.json {
                print_json(&report)?;
            } else {
                print_trace_report(&report);
            }
        }
        Commands::ServiceHealth {
            service_name,
            namespace,
            sonar_project,
            fortify_version,
            range,
        } => {
            let opts = ServiceHealthOptions {
                service_name: service_name.clone(),
                namespace,
                sonar_project,
                fortify_version,
                graylog_environment: cli.graylog_environment,
                cluster: cli.cluster,
                range_seconds: range,
            };
            let report = service_health(&http, profile, &opts).await;
            if cli.json {
                print_json(&report)?;
            } else {
                print_correlation_summary(
                    &format!("Service Health: {service_name}"),
                    &report,
                    &[
                        ("OpenShift", "openshift"),
                        ("Graylog", "graylog"),
                        ("SonarQube", "sonarqube"),
                        ("Fortify", "fortify"),
                    ],
                );
            }
        }
        Commands::ReleaseCheck {
            project,
            repo,
            pr,
            issue,
            sonar_project,
            fortify_version,
            min_approvals,
            jira_status,
            max_fortify_critical,
            max_fortify_high,
            strict,
        } => {
            let opts = ReleaseCheckOptions {
                project,
                repo,
                pr_id: pr,
                issue_key: issue,
                sonar_project,
                fortify_version,
                min_approvals,
                jira_statuses: jira_status,
                max_fortify_critical,
                max_fortify_high,
                strict,
            };
            // Kapı kararı her zaman canlı veriyle verilir; cache okunmaz.
            let report = release_check(&http.fresh_copy(), profile, &opts).await;
            if cli.json {
                print_json(&report)?;
            } else {
                print!("{}", release_check::render_text(&report));
            }
            if !release_check::is_go(&report) {
                std::io::Write::flush(&mut std::io::stdout())?;
                return Err(ExitStatus(release_check::NO_GO_EXIT_CODE).into());
            }
        }
        Commands::Mcp { .. }
        | Commands::Manual { .. }
        | Commands::Init { .. }
        | Commands::Setup { .. }
        | Commands::Doctor
        | Commands::Capabilities
        | Commands::Live { .. }
        | Commands::Cache { .. }
        | Commands::Payload { .. }
        | Commands::Update { .. }
        | Commands::Daemon { .. } => {
            unreachable!("Handled before loading settings")
        }
    }

    std::io::Write::flush(&mut std::io::stdout())?;
    http.wait_for_cache_refreshes().await?;
    Ok(())
}

fn print_trace_report(report: &Value) {
    let describe = |source: &Value| match source["status"].as_str() {
        Some("ok") => format!("{} eşleşme", source["matches"].as_u64().unwrap_or(0)),
        Some("error") => format!("HATA: {}", source["error"].as_str().unwrap_or("-")),
        Some("not_configured") => "yapılandırılmamış".to_string(),
        Some("skipped") => "atlandı".to_string(),
        _ => "-".to_string(),
    };
    println!("Trace: {}", report["id"].as_str().unwrap_or("-"));
    println!("  Graylog  : {}", describe(&report["graylog"]));
    let oc = &report["openshift"];
    let mut pods = describe(oc);
    let oc_partial = oc["status"] == "ok" && oc["complete"] == false;
    if oc["status"] == "ok" {
        pods.push_str(&format!(
            " ({} pod tarandı, namespace {})",
            oc["pods_scanned"].as_u64().unwrap_or(0),
            oc["namespace"].as_str().unwrap_or("-")
        ));
        if oc["truncated"] == true {
            pods.push_str(&format!(
                "; {} çalışan pod'dan yalnız ilkleri, --pod-filter ile daraltın",
                oc["pods_running"].as_u64().unwrap_or(0)
            ));
        }
        let failed = oc["failed_pods"].as_array().map_or(0, Vec::len);
        if failed > 0 {
            pods.push_str(&format!("; {failed} pod okunamadı"));
        }
        if oc_partial {
            let reasons: Vec<&str> = oc["partial_reasons"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            pods.push_str(&format!("; kısmi kanıt ({})", reasons.join(", ")));
        }
    }
    println!("  OpenShift: {pods}");
    let timeline = report["timeline"].as_array().cloned().unwrap_or_default();
    if timeline.is_empty() {
        if oc_partial || oc["status"] == "error" || report["graylog"]["status"] == "error" {
            println!("Tam kaynak kanıtı yok; eşleşme olmadığı doğrulanamadı.");
        } else {
            println!("Eşleşen kayıt yok.");
        }
        return;
    }
    println!();
    for event in timeline {
        let ts = event["timestamp"].as_str().unwrap_or("");
        let time = ts.get(11..23).unwrap_or(ts);
        let repeat = event["repeat"]
            .as_u64()
            .map(|n| format!("[x{n}] "))
            .unwrap_or_default();
        println!(
            "{:<12} {:<28} {}{}",
            time,
            event["source"].as_str().unwrap_or("-"),
            repeat,
            event["message"]
                .as_str()
                .unwrap_or("")
                .lines()
                .next()
                .unwrap_or("")
        );
    }
}

fn print_doctor_report(report: &Value) {
    if report["status"] == "missing_config" {
        println!(
            "{}",
            report["message"].as_str().unwrap_or("settings.json eksik")
        );
        return;
    }

    println!(
        "=== Radar Doctor (Profil: {}) ===",
        report["active_profile"].as_str().unwrap_or("default")
    );
    if let Some(services) = report["services"].as_array() {
        for svc in services {
            let service = svc["service"].as_str().unwrap_or("-");
            let name = match svc["instance"].as_str() {
                Some(instance) => format!("{service}/{instance}"),
                None => service.to_string(),
            };
            let status = svc["status"].as_str().unwrap_or("-");
            let detail = svc["url"]
                .as_str()
                .map(|u| format!("{u} ({})", svc["token_source"].as_str().unwrap_or("-")))
                .or_else(|| svc["error"].as_str().map(str::to_string))
                .unwrap_or_else(|| String::from("-"));
            println!("{name:<12} | {status:<14} | {detail}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_gap_options_and_file_inputs_are_validated() {
        assert!(Cli::try_parse_from([
            "radar",
            "jira",
            "transition",
            "PROJ-1",
            "--transition-id",
            "21",
            "--fields",
            r#"{"resolution":{"name":"Done"}}"#
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "radar",
            "jira",
            "transition",
            "PROJ-1",
            "--transition-id",
            "21",
            "--to",
            "Done"
        ])
        .is_err());
        assert!(Cli::try_parse_from([
            "radar",
            "bb",
            "comment-pr",
            "-p",
            "P",
            "-r",
            "R",
            "--pr",
            "1",
            "--text-file",
            "comment.txt",
            "--file-type",
            "FROM",
            "--diff-type",
            "RANGE"
        ])
        .is_ok());
        assert!(Cli::try_parse_from([
            "radar",
            "confluence",
            "update-page",
            "1",
            "--storage-file",
            "page.xml"
        ])
        .is_ok());
        let cwd = std::env::temp_dir();
        let name = format!("radar-gap-input-{}.txt", std::process::id());
        let path = cwd.join(&name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, b"multi\nline").unwrap();
        drop(file);
        assert_eq!(
            input_text(&cwd, None, Some(name.into()))
                .unwrap()
                .as_deref(),
            Some("multi\nline")
        );
        assert!(input_text(&cwd, None, Some("nonexistent-radar-gap-file".into())).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reviewer_defaults_prioritize_settings_then_environment() {
        assert_eq!(
            resolve_reviewer_defaults(&["configured".into()], Some("legacy,environment")).unwrap(),
            ["configured"]
        );
        assert_eq!(
            resolve_reviewer_defaults(&[], Some("legacy,environment")).unwrap(),
            ["legacy", "environment"]
        );
        assert!(resolve_reviewer_defaults(&[], Some("invalid user")).is_err());
        assert!(resolve_reviewer_defaults(&[], None).unwrap().is_empty());
    }

    #[test]
    fn create_pr_does_not_run_on_background_daemon_prompt() {
        let cli = Cli::try_parse_from([
            "radar",
            "bb",
            "create-pr",
            "-p",
            "CORE",
            "-r",
            "pay",
            "--from-ref",
            "feature",
            "--to-ref",
            "main",
            "--title",
            "Change",
        ])
        .unwrap();
        assert!(!should_forward_to_daemon(&cli));
    }

    #[test]
    fn create_pr_accepts_draft_flag() {
        let cli = Cli::try_parse_from([
            "radar",
            "bb",
            "create-pr",
            "-p",
            "CORE",
            "-r",
            "pay",
            "--from-ref",
            "feature",
            "--to-ref",
            "main",
            "--title",
            "Change",
            "--draft",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Bb {
                action: BitbucketAction::CreatePr { draft: true, .. }
            }
        ));
    }

    #[test]
    fn instance_selectors_are_global() {
        let cli = Cli::try_parse_from(["radar", "oc", "pods", "--cluster", "test"]).unwrap();
        assert_eq!(cli.cluster.as_deref(), Some("test"));
        let cli = Cli::try_parse_from([
            "radar",
            "service-health",
            "payment",
            "--graylog-environment",
            "test",
            "--cluster",
            "prod",
        ])
        .unwrap();
        assert_eq!(cli.graylog_environment.as_deref(), Some("test"));
        assert_eq!(cli.cluster.as_deref(), Some("prod"));
    }

    #[test]
    fn fresh_option_is_global() {
        let cli = Cli::try_parse_from(["radar", "--fresh", "jira", "view", "CORE-1"]).unwrap();
        assert!(cli.fresh);

        let cli = Cli::try_parse_from(["radar", "cache", "status", "--fresh"]).unwrap();
        assert!(cli.fresh);
    }

    #[test]
    fn no_daemon_flag_is_global() {
        let cli = Cli::try_parse_from(["radar", "jira", "view", "CORE-1", "--no-daemon"]).unwrap();
        assert!(cli.no_daemon);
    }

    #[test]
    fn new_service_commands_parse_expected_options() {
        let cli =
            Cli::try_parse_from(["radar", "jira", "search", "--fields", "key,summary"]).unwrap();
        let Commands::Jira {
            action: JiraAction::Search { fields, .. },
        } = cli.command
        else {
            panic!("Jira search should parse");
        };
        assert_eq!(fields.as_deref(), Some("key,summary"));

        let cli = Cli::try_parse_from([
            "radar",
            "bb",
            "diff",
            "--project",
            "CORE",
            "--repo",
            "pay",
            "--pr",
            "7",
            "--path",
            "src/main.rs",
            "--context-lines",
            "15",
            "--format",
            "compact",
        ])
        .unwrap();
        let Commands::Bb {
            action:
                BitbucketAction::Diff {
                    path,
                    context_lines,
                    format,
                    ..
                },
        } = cli.command
        else {
            panic!("Bitbucket diff should parse");
        };
        assert_eq!(path.as_deref(), Some("src/main.rs"));
        assert_eq!(context_lines, 15);
        assert_eq!(format, "compact");
    }
}
