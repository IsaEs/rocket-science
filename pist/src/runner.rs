//! Servisleri build eder, başlatır, durdurur ve çıktılarını toplar.

use crate::config::{self, err, Config, Service, Source, State};
use crate::git;
use crate::logs;
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const BUFFER_LINES: usize = 20_000;
const STOP_WAIT: Duration = Duration::from_secs(10);

/// Panikleyen bir iş parçacığı tüm uygulamayı kilitlemesin.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// ~/.pist/logs/<profil>/<servis>/<başlangıç>.log
pub fn create_log(profile: &str, service: &str) -> io::Result<File> {
    let dir = config::home()?.join("logs").join(profile).join(service);
    fs::create_dir_all(&dir)?;
    let started = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_millis();
    File::options()
        .create(true)
        .append(true)
        .open(dir.join(format!("{started}.log")))
}

#[derive(Clone, Serialize)]
pub struct Line {
    pub seq: u64,
    pub service: String,
    pub level: String,
    pub text: String,
}

#[derive(Default)]
pub struct Buffer {
    next: u64,
    lines: VecDeque<Line>,
}

/// Bir servisin çıktısının gittiği yer: log dosyası ve arayüz tamponu.
pub struct Sink {
    pub file: File,
    service: String,
    level: String,
    buffer: Arc<Mutex<Buffer>>,
    echo: bool,
    failed: bool,
}

impl Sink {
    pub fn new(file: File, service: &str, buffer: Arc<Mutex<Buffer>>, echo: bool) -> Sink {
        Sink {
            file,
            service: service.to_string(),
            level: String::new(),
            buffer,
            echo,
            failed: false,
        }
    }

    fn write(&mut self, raw: &[u8]) {
        if let Err(e) = self.file.write_all(raw) {
            if !self.failed {
                eprintln!("pist: log yazılamıyor: {e}");
                self.failed = true;
            }
        }
        if self.echo {
            let _ = io::stdout().write_all(raw);
            return; // CLI modunda arayüz tamponuna gerek yok.
        }
        let text = String::from_utf8_lossy(raw);
        self.push(text.trim_end_matches(['\r', '\n']));
    }

    fn push(&mut self, text: &str) {
        // Zaman damgasız satır (stack trace) önceki satırın seviyesini alır.
        if let Some(event) = logs::parse([text.to_string()]).first() {
            if !event.level.is_empty() {
                self.level = event.level.clone();
            }
        }
        let mut buffer = lock(&self.buffer);
        buffer.next += 1;
        let line = Line {
            seq: buffer.next,
            service: self.service.clone(),
            level: self.level.clone(),
            text: text.to_string(),
        };
        buffer.lines.push_back(line);
        if buffer.lines.len() > BUFFER_LINES {
            buffer.lines.pop_front();
        }
    }

    /// pist'in kendi mesajı; `pist errors` görsün diye log satırı biçiminde yazılır.
    fn note(&mut self, level: &str, message: &str) {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.write(format!("{} {level} --- [pist] : {message}\n", utc(seconds)).as_bytes());
    }
}

/// Unix saniyesinden "2026-12-13T10:00:00Z" (Howard Hinnant, civil_from_days).
fn utc(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

pub fn pump(source: impl Read + Send + 'static, sink: Arc<Mutex<Sink>>) -> JoinHandle<()> {
    thread::spawn(move || {
        let mut reader = BufReader::new(source);
        let mut line = Vec::new();
        while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            lock(&sink).write(&line);
            line.clear();
        }
    })
}

/// Arayüzden başlatılan süreçler için ayrı konsol penceresi açılmasın.
pub fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(not(windows))]
    let _ = command;
}

fn shell(script: &str) -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut command = Command::new("cmd");
        command.raw_arg("/S /C").raw_arg(format!("\"{script}\""));
        command
    }
    #[cfg(not(windows))]
    {
        let mut command = Command::new("sh");
        command.args(["-c", script]);
        command
    }
}

/// Süreci alt süreçleriyle birlikte kapatır.
fn kill_tree(pid: u32, force: bool) {
    #[cfg(windows)]
    let mut command = {
        // Windows'ta nazik kapatma yok; her zaman zorla.
        let _ = force;
        let mut command = Command::new("taskkill");
        command.args(["/T", "/F", "/PID", &pid.to_string()]);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("kill");
        let signal = if force { "-KILL" } else { "-TERM" };
        command.args([signal, "--", &format!("-{pid}")]);
        command
    };
    hide_window(&mut command);
    let _ = command.stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// `ports` içinden yerelde bağlantı kabul edenler. Windows'ta kapalı bir porta bağlanmak 200 ms'lik
/// zaman aşımına kadar sürer (IPv4 ve IPv6 için ikişer kez); bu yüzden dinleyen portlar sistem
/// tablosundan tek seferde okunur. Tablo okunamazsa eski yoklamaya dönülür; sonuç aynıdır.
pub(crate) fn open_ports(ports: &[u16]) -> std::collections::BTreeSet<u16> {
    #[cfg(windows)]
    if let Some(listening) = listening::ports() {
        return ports
            .iter()
            .copied()
            .filter(|p| listening.contains(p))
            .collect();
    }
    ports.iter().copied().filter(|p| port_open(*p)).collect()
}

/// `GetExtendedTcpTable` çıktısının ayrıştırılması ve (Windows'ta) okunması.
#[cfg_attr(not(windows), allow(dead_code))] // Ayrıştırıcılar Linux'ta yalnız testlerde kullanılır.
mod listening {
    use std::collections::BTreeSet;

    const ROW_V4: usize = 24;
    const ROW_V6: usize = 56;

    fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_ne_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    }

    fn port_at(bytes: &[u8], at: usize) -> Option<u16> {
        // Ağ sırasındaki port, DWORD'un düşük 16 biti.
        Some(u16::from_be(u32_at(bytes, at)? as u16))
    }

    /// MIB_TCPTABLE_OWNER_PID: yalnız 0.0.0.0 ve 127.0.0.1 dinleyicileri yerel bağlantı kabul eder.
    pub(super) fn parse_v4(bytes: &[u8], out: &mut BTreeSet<u16>) -> Option<()> {
        let count = u32_at(bytes, 0)? as usize;
        for i in 0..count {
            let row = 4 + i * ROW_V4;
            let addr = bytes.get(row + 4..row + 8)?;
            if addr == [0, 0, 0, 0] || addr == [127, 0, 0, 1] {
                out.insert(port_at(bytes, row + 8)?);
            }
        }
        Some(())
    }

    /// MIB_TCP6TABLE_OWNER_PID: yalnız `::` ve `::1` dinleyicileri yerel bağlantı kabul eder.
    pub(super) fn parse_v6(bytes: &[u8], out: &mut BTreeSet<u16>) -> Option<()> {
        let count = u32_at(bytes, 0)? as usize;
        for i in 0..count {
            let row = 4 + i * ROW_V6;
            let addr = bytes.get(row..row + 16)?;
            let any = addr.iter().all(|b| *b == 0);
            let loopback = addr[..15].iter().all(|b| *b == 0) && addr[15] == 1;
            if any || loopback {
                out.insert(port_at(bytes, row + 20)?);
            }
        }
        Some(())
    }

    #[cfg(windows)]
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(
            table: *mut u8,
            size: *mut u32,
            order: i32,
            family: u32,
            class: u32,
            reserved: u32,
        ) -> u32;
    }

    #[cfg(windows)]
    fn table(family: u32) -> Option<Vec<u8>> {
        const TCP_TABLE_OWNER_PID_LISTENER: u32 = 3;
        let mut size = 0u32;
        let mut buffer = Vec::new();
        for _ in 0..6 {
            // SAFETY: arabellek `size` bayt uzunluğunda; çağrı yalnız ona yazar.
            let code = unsafe {
                GetExtendedTcpTable(
                    if buffer.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        buffer.as_mut_ptr()
                    },
                    &mut size,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            match code {
                0 => {
                    buffer.truncate(size as usize);
                    return Some(buffer);
                }
                122 => buffer = vec![0u8; size as usize + 4096],
                _ => return None,
            }
        }
        None
    }

    /// Dinleyen yerel portlar; tablo okunamazsa `None` (çağıran eski yoklamaya döner).
    #[cfg(windows)]
    pub(super) fn ports() -> Option<BTreeSet<u16>> {
        let mut out = BTreeSet::new();
        // Her iki tablo da okunamazsa `None`: çağıran eski yoklamaya döner (IPv6 dinleyicisini
        // sessizce "kapalı" saymak yanlış sonuç verirdi).
        parse_v4(&table(2)?, &mut out)?;
        parse_v6(&table(23)?, &mut out)?;
        Some(out)
    }
}

pub(crate) fn port_open(port: u16) -> bool {
    ["127.0.0.1", "::1"].iter().any(|host| {
        host.parse().is_ok_and(|ip| {
            TcpStream::connect_timeout(&SocketAddr::new(ip, port), Duration::from_millis(200))
                .is_ok()
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Preparing,
    Starting,
    Running,
    Stopped,
    Failed,
}

/// Launch-time Git evidence, deliberately not a statement about production or
/// artifact provenance. Unknown never inherits the current profile's selection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceIdentity {
    pub kind: &'static str,
    pub reference: Option<String>,
    pub branch: Option<String>,
    pub commit: Option<String>,
    pub dirty: Option<bool>,
    pub observed_unix_ms: Option<u64>,
    pub checkout_path_sha256: Option<String>,
    pub git_common_path_sha256: Option<String>,
}

impl SourceIdentity {
    pub fn unknown(reference: Option<String>) -> Self {
        Self {
            kind: "unknown",
            reference,
            branch: None,
            commit: None,
            dirty: None,
            observed_unix_ms: None,
            checkout_path_sha256: None,
            git_common_path_sha256: None,
        }
    }

    fn observed_time() -> Option<u64> {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_millis()
            .try_into()
            .ok()
    }

    fn checkout(
        source: Source,
        reference: Option<&str>,
        expected: Option<&str>,
        dir: &Path,
    ) -> Self {
        let unknown = || Self::unknown(reference.map(str::to_string));
        let Some(observed) = git::observe_checkout(dir) else {
            return unknown();
        };
        let kind = match source {
            Source::Feature if observed.branch.is_some() => "feature",
            Source::Live if reference.is_none() => "local",
            Source::Live if expected == Some(observed.commit.as_str()) && !observed.dirty => {
                "selected"
            }
            _ => return unknown(),
        };
        Self {
            kind,
            reference: reference.map(str::to_string),
            branch: observed.branch,
            commit: Some(observed.commit),
            dirty: Some(observed.dirty),
            observed_unix_ms: Self::observed_time(),
            checkout_path_sha256: path_sha256(dir, b"pist.checkout.path.v1\0"),
            git_common_path_sha256: path_sha256(&observed.common, b"pist.checkout.common.v1\0"),
        }
    }

    fn same_checkout(&self, other: &Self) -> bool {
        self.kind != "unknown"
            && self.kind == other.kind
            && self.reference == other.reference
            && self.branch == other.branch
            && self.commit == other.commit
            && self.dirty == other.dirty
            && self.checkout_path_sha256.is_some()
            && self.checkout_path_sha256 == other.checkout_path_sha256
            && self.git_common_path_sha256.is_some()
            && self.git_common_path_sha256 == other.git_common_path_sha256
    }

    /// Ref resolution for a selected release preview; it does not attest the
    /// cache, checkout or future process. Dirty is deliberately unknown.
    fn selected_preview(reference: &str, commit: String) -> Self {
        if !git::valid_commit_id(&commit) {
            return Self::unknown(Some(reference.to_string()));
        }
        Self {
            kind: "selected",
            reference: Some(reference.to_string()),
            branch: None,
            commit: Some(commit),
            dirty: None,
            observed_unix_ms: Self::observed_time(),
            checkout_path_sha256: None,
            git_common_path_sha256: None,
        }
    }
}

fn path_sha256(dir: &Path, domain: &[u8]) -> Option<String> {
    use sha2::{Digest, Sha256};
    let canonical = dir.canonicalize().ok()?;
    let mut hash = Sha256::new();
    hash.update(domain);
    hash.update(canonical.to_str()?.as_bytes());
    Some(format!("{:x}", hash.finalize()))
}

/// Observe the configured selection without creating or changing a checkout.
/// UI requests this explicitly, outside its frequent process-status polling.
pub fn preview_source_identity(
    config: &Config,
    state: &State,
    profile: &str,
    service: &str,
) -> SourceIdentity {
    git::local_observation(|| preview_source_identity_inner(config, state, profile, service))
}

fn preview_source_identity_inner(
    config: &Config,
    state: &State,
    profile: &str,
    service: &str,
) -> SourceIdentity {
    if config::name(profile).is_err() || config.service(service).is_err() {
        return SourceIdentity::unknown(None);
    }
    let members = state.members(config, profile);
    let source = members
        .get(service)
        .copied()
        .or_else(|| (profile == config::LIVE_PROFILE).then_some(Source::Live));
    match source {
        Some(Source::Feature) => feature_source(config, profile, service, None)
            .ok()
            .map(|dir| SourceIdentity::checkout(Source::Feature, None, None, &dir))
            .unwrap_or_else(|| SourceIdentity::unknown(None)),
        Some(Source::Live) => match state.live.get(service) {
            Some(reference) => git::preview_commit(&config.repo(service), reference)
                .map(|sha| SourceIdentity::selected_preview(reference, sha))
                .unwrap_or_else(|| SourceIdentity::unknown(Some(reference.clone()))),
            None => SourceIdentity::checkout(Source::Live, None, None, &config.repo(service)),
        },
        _ => SourceIdentity::unknown(None),
    }
}

#[derive(Clone, Serialize)]
pub struct Status {
    /// Başlatma anındaki profil: çalışan sürecin kaynağıdır, değiştirilemez.
    pub profile: String,
    /// Logların yönlendirildiği test bağlamı; çalışan kaynakla aynı olmak zorunda değil.
    pub log_profile: String,
    pub source: Source,
    pub version: Option<String>,
    pub port: u16,
    /// Feature'da çalışan worktree'nin branch'i.
    pub branch: Option<String>,
    pub identity: SourceIdentity,
    pub state: Phase,
    pub detail: String,
    /// Port doluysa onu tutan süreçler; arayüz "boşalt ve başlat" önerir.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<crate::ports::Owner>,
}

struct Slot {
    /// Her başlatma/durdurmada artar; eski işçi kendini iptal edilmiş sayar.
    generation: u64,
    pid: Option<u32>,
    port: u16,
    status: Status,
    sink: Option<Arc<Mutex<Sink>>>,
}

#[derive(Default)]
pub struct Runner {
    slots: Mutex<BTreeMap<String, Slot>>,
    buffer: Arc<Mutex<Buffer>>,
    /// Feature build'leri sırayla: paralel `mvn install` aynı target/ klasörünü ezer.
    // shortcut: kütüphane her servis için yeniden build edilir.
    building: Mutex<()>,
    /// `close` ile kurulur; sonrasında hiçbir servis başlatılmaz. Kilit (`slots`) altında okunur/yazılır.
    closed: std::sync::atomic::AtomicBool,
}

/// İşçinin bir başlatma boyunca taşıdığı bilgiler.
struct Job {
    config: Config,
    profile: String,
    service: String,
    source: Source,
    version: Option<String>,
    resolved_commit: Option<String>,
    generation: u64,
    /// Çağıranın (örn. TED paketinin) beklediği branch; verilirse zorunlu doğrulanır.
    expect: Option<String>,
}

/// Read-only source selection, used both before replacing an active process
/// and again in the worker. Git can be changed outside Pist; preflight is
/// not a reservation of a worktree across the entire build.
fn feature_source(
    config: &Config,
    profile: &str,
    service: &str,
    expect: Option<&str>,
) -> io::Result<PathBuf> {
    git::feature_dir_expect(config, profile, service, &config.repo(service), expect)?.ok_or_else(
        || {
            err(format!(
                "worktree yok: {}",
                config.worktree(profile, service).display()
            ))
        },
    )
}

fn revalidate_feature_dir(job: &Job, dir: &Path) -> io::Result<()> {
    if job.source == Source::Feature
        && feature_source(
            &job.config,
            &job.profile,
            &job.service,
            job.expect.as_deref(),
        )? != dir
    {
        return Err(err(
            "feature worktree yolu build sırasında değişti; kullanılmadı",
        ));
    }
    Ok(())
}

struct StartSelection {
    source: Source,
    version: Option<String>,
    resolved_commit: Option<String>,
    port: u16,
}

fn start_selection(
    config: &Config,
    state: &State,
    profile: &str,
    service: &str,
    expect: Option<&str>,
) -> io::Result<StartSelection> {
    config::name(profile).map_err(err)?;
    let configured = config.service(service)?;
    let port = configured.port;
    let source = match state.members(config, profile).get(service) {
        Some(Source::Feature) => Source::Feature,
        Some(Source::Off) => {
            return Err(err(format!(
                "{profile}/{service}: servis bu profilde kapalı; başlatılmadı"
            )))
        }
        Some(Source::Live) => Source::Live,
        None if profile == config::LIVE_PROFILE => Source::Live,
        None => {
            return Err(err(format!(
                "{profile}/{service}: profil için kaynak seçilmemiş; canlıya otomatik düşülmedi"
            )))
        }
    };
    if expect.is_some() && source != Source::Feature {
        return Err(err(format!("{service}: beklenen branch verildi ama servis '{profile}' profilinde feature kaynağı değil")));
    }
    let version = (source == Source::Live)
        .then(|| state.live.get(service).cloned())
        .flatten();
    let mut resolved_commit = None;
    match source {
        Source::Feature => {
            feature_source(config, profile, service, expect)?;
            // The JVM feature build resolves configured library worktrees
            // before starting Maven. Do that read-only check now as well.
            // A custom run command never builds those libraries.
            if configured.run.is_none() {
                for id in config.libs.keys() {
                    git::feature_dir(config, profile, id, &config.repo(id))?;
                }
            }
        }
        Source::Live => {
            let repo = config.repo(service);
            if let Some(version) = version.as_deref() {
                let sha = git::commit(&repo, version)?;
                if !git::valid_commit_id(&sha) {
                    return Err(err("sürüm commit kimliği geçersiz"));
                }
                resolved_commit = Some(sha);
            } else if !repo.is_dir() {
                return Err(err(format!("repo yok: {}", repo.display())));
            }
        }
        Source::Off => unreachable!("Off was rejected above"),
    }
    Ok(StartSelection {
        source,
        version,
        resolved_commit,
        port,
    })
}

impl Runner {
    /// Read-only preflight for callers that may otherwise stop existing
    /// processes (batch start or explicit port release).
    pub fn preflight_start(
        config: &Config,
        state: &State,
        profile: &str,
        service: &str,
        expect: Option<&str>,
    ) -> io::Result<()> {
        start_selection(config, state, profile, service, expect).map(drop)
    }

    pub fn lines_after(&self, seq: u64) -> Vec<Line> {
        let buffer = lock(&self.buffer);
        let mut lines: Vec<Line> = buffer
            .lines
            .iter()
            .rev()
            .take_while(|l| l.seq > seq)
            .take(3000)
            .cloned()
            .collect();
        lines.reverse();
        lines
    }

    #[cfg(test)]
    pub(crate) fn process_identity(&self, service: &str) -> Option<(u64, u32)> {
        let slots = lock(&self.slots);
        let slot = slots.get(service)?;
        Some((slot.generation, slot.pid?))
    }

    pub fn statuses(&self) -> BTreeMap<String, Status> {
        // Port yoklaması kilit dışında yapılır.
        let starting: Vec<(String, u16, u64)> = lock(&self.slots)
            .iter()
            .filter(|(_, s)| s.status.state == Phase::Starting)
            .map(|(id, s)| (id.clone(), s.port, s.generation))
            .collect();
        let ports: Vec<u16> = starting.iter().map(|(_, port, _)| *port).collect();
        let open = open_ports(&ports);
        for (id, port, generation) in starting {
            if open.contains(&port) {
                if let Some(slot) = lock(&self.slots).get_mut(&id) {
                    if slot.generation == generation && slot.status.state == Phase::Starting {
                        slot.status.state = Phase::Running;
                    }
                }
            }
        }
        lock(&self.slots)
            .iter()
            .map(|(id, s)| (id.clone(), s.status.clone()))
            .collect()
    }

    /// Aktif profil değişince çalışan servislerin logları da o profile yazılır;
    /// böylece `pist errors <profil>` test sırasındaki tüm servisleri görür.
    fn activate(&self, profile: &str) -> io::Result<()> {
        self.activate_with(profile, create_log)
    }

    fn activate_with(
        &self,
        profile: &str,
        mut open_log: impl FnMut(&str, &str) -> io::Result<File>,
    ) -> io::Result<()> {
        for (id, slot) in lock(&self.slots).iter_mut() {
            if slot.pid.is_none() || slot.status.log_profile == profile {
                continue;
            }
            if let Some(sink) = &slot.sink {
                lock(sink).file = open_log(profile, id)?;
                // Log bağlamı değişse de başlatılan feature/canlı kaynak değişmez.
                slot.status.log_profile = profile.to_string();
            }
        }
        Ok(())
    }

    /// Çalışıyorsa önce durdurur. Build ve indirme arka planda yapılır.
    pub fn start(
        self: &Arc<Self>,
        config: Config,
        state: &State,
        profile: &str,
        service: &str,
    ) -> io::Result<()> {
        self.start_expect(config, state, profile, service, None)
    }

    /// `expect`: feature kaynağında zorunlu tutulan branch (kayıt eksik/farklıysa çalışmaz).
    pub fn start_expect(
        self: &Arc<Self>,
        config: Config,
        state: &State,
        profile: &str,
        service: &str,
        expect: Option<String>,
    ) -> io::Result<()> {
        if self.is_closed() {
            return Err(err("pist kapanıyor; servis başlatılmadı"));
        }
        let StartSelection {
            source,
            version,
            resolved_commit,
            port,
        } = start_selection(&config, state, profile, service, expect.as_deref())?;
        self.activate(profile)?;
        let generation = {
            let mut slots = lock(&self.slots);
            if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(err("pist kapanıyor; servis başlatılmadı"));
            }
            let status = Status {
                profile: profile.to_string(),
                log_profile: profile.to_string(),
                source,
                version: version.clone(),
                port,
                branch: None,
                identity: SourceIdentity::unknown(version.clone()),
                state: Phase::Preparing,
                detail: String::new(),
                blocked_by: Vec::new(),
            };
            let slot = slots.entry(service.to_string()).or_insert(Slot {
                generation: 0,
                pid: None,
                port,
                status: status.clone(),
                sink: None,
            });
            slot.generation += 1;
            slot.port = port;
            slot.status = status;
            // Eski süreç kendi Arc<Sink>'ini tutuyor. Yeni generation'a ait olmayan
            // bir log sink'i başka profil başlarken yanlışlıkla yönlendirilmesin.
            slot.sink = None;
            if let Some(pid) = slot.pid {
                kill_tree(pid, false);
            }
            slot.generation
        };
        let job = Job {
            config,
            profile: profile.to_string(),
            service: service.to_string(),
            source,
            version,
            resolved_commit,
            generation,
            expect,
        };
        let runner = self.clone();
        thread::spawn(move || runner.work(job));
        Ok(())
    }

    pub fn stop(self: &Arc<Self>, service: &str) {
        let pid = {
            let mut slots = lock(&self.slots);
            let Some(slot) = slots.get_mut(service) else {
                return;
            };
            slot.generation += 1;
            slot.status.state = Phase::Stopped;
            slot.status.detail.clear();
            slot.status.blocked_by.clear();
            slot.pid
        };
        if let Some(pid) = pid {
            kill_tree(pid, false);
            let runner = self.clone();
            let service = service.to_string();
            thread::spawn(move || runner.wait_exit(&service, pid));
        }
    }

    /// Süreç süresinde kapanmazsa zorla kapatır.
    fn wait_exit(&self, service: &str, pid: u32) {
        let deadline = Instant::now() + STOP_WAIT;
        while lock(&self.slots).get(service).and_then(|s| s.pid) == Some(pid) {
            if Instant::now() > deadline {
                kill_tree(pid, true);
                return;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn is_closed(&self) -> bool {
        let _slots = lock(&self.slots);
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Uygulama çıkarken: yeni başlatmaları kapatır (kilit altında), sonra `shutdown`. Kabul edilmiş ama
    /// henüz süreç başlatmamış bir başlatma da süreç kurmadan iptal olur.
    pub fn close(self: &Arc<Self>) {
        {
            let _slots = lock(&self.slots);
            self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.shutdown();
    }

    /// Uygulama kapanırken: hiçbir süreç arkada kalmasın.
    pub fn shutdown(self: &Arc<Self>) {
        let running: Vec<(String, u32)> = {
            let mut slots = lock(&self.slots);
            slots
                .iter_mut()
                .filter_map(|(id, s)| {
                    s.generation += 1;
                    s.pid.map(|pid| (id.clone(), pid))
                })
                .collect()
        };
        for (_, pid) in &running {
            kill_tree(*pid, false);
        }
        for (service, pid) in running {
            self.wait_exit(&service, pid);
        }
    }

    fn current(&self, job: &Job) -> bool {
        lock(&self.slots)
            .get(&job.service)
            .is_some_and(|s| s.generation == job.generation)
    }

    fn set(&self, job: &Job, state: Phase, detail: &str) {
        if let Some(slot) = lock(&self.slots).get_mut(&job.service) {
            if slot.generation == job.generation {
                slot.status.state = state;
                slot.status.detail = detail.to_string();
            }
        }
    }

    fn work(&self, job: Job) {
        // Aynı servisin önceki süreci portu bırakana kadar bekle.
        let previous = lock(&self.slots).get(&job.service).and_then(|s| s.pid);
        if let Some(pid) = previous {
            self.wait_exit(&job.service, pid);
            while lock(&self.slots).get(&job.service).and_then(|s| s.pid) == Some(pid) {
                thread::sleep(Duration::from_millis(100));
            }
        }
        if !self.current(&job) {
            return;
        }
        let sink = match create_log(&job.profile, &job.service) {
            Ok(file) => Arc::new(Mutex::new(Sink::new(
                file,
                &job.service,
                self.buffer.clone(),
                false,
            ))),
            Err(e) => return self.set(&job, Phase::Failed, &e.to_string()),
        };
        {
            let mut slots = lock(&self.slots);
            let Some(slot) = slots
                .get_mut(&job.service)
                .filter(|s| s.generation == job.generation)
            else {
                return;
            };
            slot.sink = Some(sink.clone());
        }
        match self.launch(&job, &sink) {
            Ok(status) => {
                let detail = format!("süreç kapandı ({status})");
                if self.current(&job) {
                    lock(&sink).note("ERROR", &detail);
                    if let Some(file) = &job.config.ted.url_file {
                        crate::ted_link::notify_crash(file, &job.profile, &job.service, &detail);
                    }
                }
                self.set(&job, Phase::Failed, &detail);
            }
            Err(e) => {
                if self.current(&job) {
                    lock(&sink).note("ERROR", &e.to_string());
                }
                self.set(&job, Phase::Failed, &e.to_string());
            }
        }
    }

    /// Süreci başlatır, çıktısını toplar ve kapanmasını bekler.
    fn supervise(
        &self,
        job: &Job,
        sink: &Arc<Mutex<Sink>>,
        mut command: Command,
        phase: Phase,
    ) -> io::Result<ExitStatus> {
        hide_window(&mut command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let (mut child, pid) = {
            // Kilit altında başlat: araya giren "durdur" süreci kaçırmasın.
            let mut slots = lock(&self.slots);
            if self.closed.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(err("iptal edildi (pist kapanıyor)"));
            }
            let slot = slots
                .get_mut(&job.service)
                .filter(|s| s.generation == job.generation)
                .ok_or_else(|| err("iptal edildi"))?;
            let child = command.spawn().map_err(|e| {
                err(format!(
                    "'{}' başlatılamadı: {e}",
                    command.get_program().to_string_lossy()
                ))
            })?;
            let pid = child.id();
            slot.pid = Some(pid);
            slot.status.state = phase;
            (child, pid)
        };
        let mut pumps = Vec::new();
        if let Some(out) = child.stdout.take() {
            pumps.push(pump(out, sink.clone()));
        }
        if let Some(out) = child.stderr.take() {
            pumps.push(pump(out, sink.clone()));
        }
        let status = child.wait();
        // Arkada daemon bırakan build'ler boruyu açık tutabilir; sonsuza dek bekleme.
        let deadline = Instant::now() + Duration::from_secs(1);
        while pumps.iter().any(|p| !p.is_finished()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(20));
        }
        if let Some(slot) = lock(&self.slots).get_mut(&job.service) {
            if slot.pid == Some(pid) {
                slot.pid = None;
            }
        }
        status
    }

    fn step(
        &self,
        job: &Job,
        sink: &Arc<Mutex<Sink>>,
        script: &str,
        dir: &Path,
        env: &BTreeMap<String, String>,
    ) -> io::Result<()> {
        lock(sink).note("INFO", &format!("{} > {script}", dir.display()));
        let mut command = shell(script);
        command.current_dir(dir).envs(env);
        let status = self.supervise(job, sink, command, Phase::Preparing)?;
        if status.success() {
            Ok(())
        } else {
            Err(err(format!("komut başarısız ({status}): {script}")))
        }
    }

    fn observe_job(&self, job: &Job, dir: &Path) -> SourceIdentity {
        SourceIdentity::checkout(
            job.source,
            job.version.as_deref(),
            job.resolved_commit.as_deref(),
            dir,
        )
    }

    fn launch_identity(&self, job: &Job, dir: &Path, before: SourceIdentity) -> SourceIdentity {
        let after = self.observe_job(job, dir);
        if before.same_checkout(&after) {
            after
        } else {
            SourceIdentity::unknown(job.version.clone())
        }
    }

    fn record_launch_identity(&self, job: &Job, identity: SourceIdentity) {
        if let Some(slot) = lock(&self.slots).get_mut(&job.service) {
            if slot.generation == job.generation {
                slot.status.identity = identity;
            }
        }
    }

    fn launch(&self, job: &Job, sink: &Arc<Mutex<Sink>>) -> io::Result<ExitStatus> {
        let service = job.config.service(&job.service)?;
        let port = service.port.to_string();
        let env: BTreeMap<String, String> = service
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.replace("{port}", &port)))
            .collect();
        let (command, identity) = match &service.run {
            Some(run) => {
                let dir = self.source_dir(job, sink)?;
                let before = self.observe_job(job, &dir);
                // shortcut: yalnız node_modules yoksa kurulum yapılır; bağımlılık
                // değiştiyse elle kurmak gerekir.
                if let Some(build) = &service.build {
                    if !dir.join("node_modules").is_dir() {
                        self.step(job, sink, build, &dir, &env)?;
                    }
                }
                revalidate_feature_dir(job, &dir)?;
                let mut command = shell(&run.replace("{port}", &port));
                let identity = self.launch_identity(job, &dir, before);
                command.current_dir(dir);
                (command, identity)
            }
            None => {
                let (jar, identity) = match job.source {
                    Source::Live => self.live_jar(job, sink, service, &env)?,
                    Source::Off => return Err(err("kapalı servis başlatılamaz")),
                    Source::Feature => {
                        let dir = self.source_dir(job, sink)?;
                        let before = self.observe_job(job, &dir);
                        let jar = self.build(job, sink, service, &dir, &env)?;
                        revalidate_feature_dir(job, &dir)?;
                        (jar, self.launch_identity(job, &dir, before))
                    }
                };
                (self.java(job, service, &jar)?, identity)
            }
        };
        let mut command = command;
        command.envs(&env);
        if port_open(service.port) {
            let owners = crate::ports::owners(service.port);
            let who: Vec<String> = owners
                .iter()
                .map(|o| format!("{} ({})", o.name, o.pid))
                .collect();
            if let Some(slot) = lock(&self.slots).get_mut(&job.service) {
                if slot.generation == job.generation {
                    slot.status.blocked_by = owners;
                }
            }
            return Err(err(format!("{port} portu dolu: {}", who.join(", "))));
        }
        self.record_launch_identity(job, identity);
        self.supervise(job, sink, command, Phase::Starting)
    }

    /// Build edilecek veya çalıştırılacak kaynak: feature'da worktree, canlıda
    /// seçilen sürümün ayrı klonu.
    fn source_dir(&self, job: &Job, sink: &Arc<Mutex<Sink>>) -> io::Result<PathBuf> {
        let repo = job.config.repo(&job.service);
        match job.source {
            Source::Feature => {
                let dir = feature_source(
                    &job.config,
                    &job.profile,
                    &job.service,
                    job.expect.as_deref(),
                )?;
                if job.config.legacy_tree(&job.profile, &job.service).is_some() {
                    lock(sink).note("INFO", "Açık legacy worktree tanımı doğrulandı");
                }
                // Arayüz hangi branch'in çalıştığını göstersin.
                let branch = git::current_branch(&dir);
                if let Some(slot) = lock(&self.slots).get_mut(&job.service) {
                    if slot.generation == job.generation {
                        slot.status.branch = branch;
                    }
                }
                Ok(dir)
            }
            Source::Off => Err(err("kapalı servis başlatılamaz")),
            Source::Live => {
                // Sürüm seçilmemişse repo diskte nasılsa öyle çalışır.
                let Some(version) = job.version.as_deref() else {
                    if !repo.is_dir() {
                        return Err(err(format!("repo yok: {}", repo.display())));
                    }
                    lock(sink).note("INFO", "sürüm seçilmemiş: repodaki açık hali çalışıyor");
                    return Ok(repo);
                };
                // Klasör commit'e göre: branch ilerlerse yeni kopya açılır.
                let commit = job
                    .resolved_commit
                    .as_deref()
                    .ok_or_else(|| err("sürüm commit kimliği bilinmiyor"))?;
                let dir = config::home()?
                    .join("tags")
                    .join(&job.service)
                    // Kısa ad: Windows'un 260 karakterlik yol sınırı.
                    .join(&commit[..12]);
                if !dir.is_dir() {
                    lock(sink).note("INFO", &format!("kaynak hazırlanıyor: {version}"));
                    if let Some(parent) = dir.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    git::clone_at(&repo, &dir, commit)?;
                }
                Ok(dir)
            }
        }
    }

    /// Canlı jar commit başına bir kez build edilir, sonra hazır kullanılır.
    fn live_jar(
        &self,
        job: &Job,
        sink: &Arc<Mutex<Sink>>,
        service: &Service,
        env: &BTreeMap<String, String>,
    ) -> io::Result<(PathBuf, SourceIdentity)> {
        // Repodaki hal commit'lenmemiş değişiklik içerebilir: her seferinde build edilir.
        let Some(version) = job.version.as_deref() else {
            let dir = self.source_dir(job, sink)?;
            let before = self.observe_job(job, &dir);
            let jar = self.build(job, sink, service, &dir, env)?;
            return Ok((jar, self.launch_identity(job, &dir, before)));
        };
        let commit = job
            .resolved_commit
            .as_deref()
            .ok_or_else(|| err("sürüm commit kimliği bilinmiyor"))?;
        let folder = config::home()?.join("jars").join(&job.service);
        let cached = folder.join(format!("{commit}.jar"));
        if cached.is_file() {
            lock(sink).note("INFO", &format!("canlı sürüm {version}: hazır jar"));
            // Existing cache filename names a commit but proves no artifact provenance.
            return Ok((cached, SourceIdentity::unknown(job.version.clone())));
        }
        let dir = self.source_dir(job, sink)?;
        let before = self.observe_job(job, &dir);
        let built = self.build(job, sink, service, &dir, env)?;
        let identity = self.launch_identity(job, &dir, before);
        fs::create_dir_all(&folder)?;
        // Yarım kopya hazır sayılmasın.
        let part = folder.join(format!("{commit}.part"));
        fs::copy(built, &part)?;
        fs::rename(part, &cached)?;
        Ok((cached, identity))
    }

    fn build(
        &self,
        job: &Job,
        sink: &Arc<Mutex<Sink>>,
        service: &Service,
        dir: &Path,
        env: &BTreeMap<String, String>,
    ) -> io::Result<PathBuf> {
        let _turn = lock(&self.building);
        // Waiting for the build queue may take time. Revalidate after acquiring
        // it, not just when start was requested.
        revalidate_feature_dir(job, dir)?;
        // Servisin kendi JDK'sı varsa Maven da onunla çalışsın.
        let mut env = env.clone();
        let java = service.java.as_deref().or(job.config.java.as_deref());
        if let Some(home) = java.and_then(|j| Path::new(j).parent()?.parent()) {
            if !home.as_os_str().is_empty() {
                env.entry("JAVA_HOME".to_string())
                    .or_insert_with(|| home.display().to_string());
            }
        }
        // Kütüphane worktree'leri yalnız feature build'inde kullanılır.
        let mut libs = Vec::new();
        if job.source == Source::Feature {
            for (id, lib) in &job.config.libs {
                let repo = job.config.repo(id);
                if let Some(dir) = git::feature_dir(&job.config, &job.profile, id, &repo)? {
                    libs.push((id, dir, lib));
                }
            }
        }
        // Kütüphane değiştiyse profile özel Maven deposu: ortak ~/.m2 ezilmez,
        // yalnız okunur (Maven 3.9+).
        let flags = if libs.is_empty() {
            String::new()
        } else {
            format!(
                " \"-Dmaven.repo.local={}\" \"-Dmaven.repo.local.tail={}\"",
                config::home()?.join("m2").join(&job.profile).display(),
                job.config.maven_repo()?.display()
            )
        };
        let maven = |script: &str| {
            let is_maven = script
                .split_whitespace()
                .next()
                .is_some_and(|w| w.contains("mvn"));
            if is_maven {
                format!("{script}{flags}")
            } else {
                script.to_string()
            }
        };
        for (id, lib_dir, lib) in libs {
            if git::feature_dir(&job.config, &job.profile, id, &job.config.repo(id))?.as_deref()
                != Some(lib_dir.as_path())
            {
                return Err(err(format!(
                    "{id}: kütüphane worktree yolu build sırasında değişti; kullanılmadı"
                )));
            }
            let script = lib.build.as_deref().unwrap_or("mvn -q -DskipTests install");
            self.step(job, sink, &maven(script), &lib_dir, &env)?;
        }
        revalidate_feature_dir(job, dir)?;
        let script = service
            .build
            .as_deref()
            .unwrap_or("mvn -q -DskipTests package");
        // Dosya saatleri kaba olabilir: küçük bir pay bırak.
        let started = SystemTime::now() - Duration::from_secs(2);
        self.step(job, sink, &maven(script), dir, &env)?;
        let jar_dir = dir.join(service.jar_dir.as_deref().unwrap_or(Path::new("target")));
        largest_jar(&jar_dir, started)
    }

    /// Jar kopyadan çalışır: Windows çalışan dosyayı kilitler, yeniden build patlar.
    fn java(&self, job: &Job, service: &Service, jar: &Path) -> io::Result<Command> {
        let run = config::home()?.join("run").join(&job.profile);
        fs::create_dir_all(&run)?;
        let copy = run.join(format!("{}.jar", job.service));
        fs::copy(jar, &copy)?;
        let options = match fs::read_to_string(job.config.vmoptions_path(&job.service)?) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound && service.vmoptions.is_none() => {
                String::new()
            }
            Err(e) => return Err(err(format!("vmoptions okunamadı: {e}"))),
        };
        let options: Vec<&str> = options
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let java = service.java.as_deref().or(job.config.java.as_deref());
        let mut command = Command::new(java.unwrap_or("java"));
        if !options.iter().any(|o| o.starts_with("-Xmx")) {
            command.arg("-Xmx512m");
        }
        command
            .args(["-Dstdout.encoding=UTF-8", "-Dstderr.encoding=UTF-8"])
            .args(options)
            .arg(format!("-Dserver.port={}", service.port))
            .arg("-jar")
            .arg(&copy)
            .current_dir(run);
        Ok(command)
    }
}

/// Çalıştırılabilir (fat) jar, klasördeki en büyük jar'dır.
/// Bu build'de yazılan jar'ların en büyüğü (yoksa hepsinin): `target` içinde kalan eski
/// sürümün jar'ı yanlışlıkla çalışmasın.
fn largest_jar(dir: &Path, since: SystemTime) -> io::Result<PathBuf> {
    let entries =
        fs::read_dir(dir).map_err(|e| err(format!("{} okunamadı: {e}", dir.display())))?;
    let mut jars = Vec::new();
    for entry in entries {
        let entry = entry?;
        let file = entry.file_name().to_string_lossy().into_owned();
        let extra = ["-sources.jar", "-javadoc.jar", "-tests.jar"];
        if file.ends_with(".jar") && !extra.iter().any(|s| file.ends_with(s)) {
            let meta = entry.metadata()?;
            jars.push((meta.modified()? >= since, meta.len(), entry.path()));
        }
    }
    jars.into_iter()
        .max()
        .map(|(_, _, path)| path)
        .ok_or_else(|| err(format!("{} içinde jar yok", dir.display())))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::time::{Duration, SystemTime};

    #[test]
    fn prefers_the_freshly_built_jar_over_a_bigger_stale_one() {
        let dir = std::env::temp_dir().join(format!("pist-jar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("new.jar"), [0; 10]).unwrap();
        std::fs::write(dir.join("old.jar"), [0; 20]).unwrap();
        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        let old = std::fs::File::options()
            .write(true)
            .open(dir.join("old.jar"));
        old.unwrap().set_modified(hour_ago).unwrap();
        let since = SystemTime::now() - Duration::from_secs(60);
        assert!(super::largest_jar(&dir, since)
            .unwrap()
            .ends_with("new.jar"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn parses_listening_tables_like_port_open() {
        use std::collections::BTreeSet;
        let port_dword = |p: u16| u32::from(p.to_be());
        // IPv4: 0.0.0.0:8080 ve 127.0.0.1:9090 dinler; 10.0.0.5:7070 yerelden kabul etmez.
        let mut v4 = 3u32.to_ne_bytes().to_vec();
        for (addr, port) in [
            ([0u8, 0, 0, 0], 8080u16),
            ([127, 0, 0, 1], 9090),
            ([10, 0, 0, 5], 7070),
        ] {
            v4.extend(2u32.to_ne_bytes()); // state
            v4.extend(addr);
            v4.extend(port_dword(port).to_ne_bytes());
            v4.extend([0u8; 8]); // remote addr, remote port
            v4.extend(1234u32.to_ne_bytes()); // pid
        }
        let mut found = BTreeSet::new();
        super::listening::parse_v4(&v4, &mut found).unwrap();
        assert_eq!(found, BTreeSet::from([8080, 9090]));
        // IPv6: :: ve ::1 dinler; fe80::1 kabul etmez.
        let mut v6 = 3u32.to_ne_bytes().to_vec();
        let any = [0u8; 16];
        let mut loopback = [0u8; 16];
        loopback[15] = 1;
        let mut link = [0u8; 16];
        link[0] = 0xfe;
        link[1] = 0x80;
        link[15] = 1;
        for (addr, port) in [(any, 5000u16), (loopback, 5001), (link, 5002)] {
            v6.extend(addr);
            v6.extend(0u32.to_ne_bytes()); // scope
            v6.extend(port_dword(port).to_ne_bytes());
            v6.extend([0u8; 16]);
            v6.extend([0u8; 8]); // remote scope, remote port
            v6.extend(2u32.to_ne_bytes()); // state
            v6.extend(1234u32.to_ne_bytes()); // pid
        }
        let mut found = BTreeSet::new();
        super::listening::parse_v6(&v6, &mut found).unwrap();
        assert_eq!(found, BTreeSet::from([5000, 5001]));
        // Kısa/bozuk tablo hata verir, çökmez.
        assert!(super::listening::parse_v4(&v4[..10], &mut found).is_none());
    }

    #[test]
    fn open_ports_matches_port_open() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let open = listener.local_addr().unwrap().port();
        let closed = {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        let got = super::open_ports(&[open, closed]);
        assert!(got.contains(&open));
        assert!(!got.contains(&closed));
        assert_eq!(got.contains(&open), super::port_open(open));
        assert_eq!(got.contains(&closed), super::port_open(closed));
    }

    /// Gerçek IPv6 dinleyiciler: `::1` ve `::` (Windows'ta varsayılan olarak yalnız IPv6). IPv6 yoksa atlanır.
    #[test]
    fn open_ports_sees_real_ipv6_listeners() {
        let Ok(loopback) = TcpListener::bind("[::1]:0") else {
            eprintln!("IPv6 loopback yok; test atlandı");
            return;
        };
        let any = TcpListener::bind("[::]:0").unwrap();
        let (a, b) = (
            loopback.local_addr().unwrap().port(),
            any.local_addr().unwrap().port(),
        );
        let closed = {
            let l = TcpListener::bind("[::1]:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let got = super::open_ports(&[a, b, closed]);
        assert!(got.contains(&a), "::1 dinleyicisi görülmedi");
        assert!(got.contains(&b), ":: dinleyicisi görülmedi");
        assert!(!got.contains(&closed));
        for port in [a, b, closed] {
            assert_eq!(got.contains(&port), super::port_open(port), "port {port}");
        }
    }

    /// Ölçüm (CI günlüğünde `--nocapture` ile okunur): "başlıyor" durumundaki N servis için `statuses()`.
    #[test]
    fn probe_timing_report() {
        use super::*;
        let ports: Vec<u16> = (0..20)
            .map(|_| {
                let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
                l.local_addr().unwrap().port()
            })
            .collect();
        let old = std::time::Instant::now();
        let before: std::collections::BTreeSet<u16> =
            ports.iter().copied().filter(|p| port_open(*p)).collect();
        let old = old.elapsed();
        let new = std::time::Instant::now();
        let after = open_ports(&ports);
        let new = new.elapsed();
        eprintln!(
            "probe_timing: {} servis, eski yoklama {:?}, tablo {:?}",
            ports.len(),
            old,
            new
        );
        assert_eq!(before, after);
    }

    #[test]
    fn closed_runner_starts_nothing() {
        use super::*;
        let runner = Arc::new(Runner::default());
        runner.close();
        let config =
            Config::parse("workspace = 'w'\n[services.app]\nport = 1\nbuild = 'b'\n").unwrap();
        let state = State::default();
        let e = runner
            .start(config, &state, crate::config::LIVE_PROFILE, "app")
            .unwrap_err();
        assert!(e.to_string().contains("kapanıyor"), "{e}");
        assert!(runner.statuses().is_empty());
    }

    #[test]
    fn source_identity_observes_local_tag_feature_and_refuses_changed_checkout() {
        use super::*;
        let root =
            std::env::temp_dir().join(format!("pist-source-identity-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let git_cmd = |args: &[&str]| {
            let output = Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git_cmd(&["init", "-b", "main"]);
        fs::write(root.join("tracked.txt"), "one").unwrap();
        git_cmd(&["add", "tracked.txt"]);
        git_cmd(&[
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "user.name=Test",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "fixture",
        ]);
        let sha = git_cmd(&["rev-parse", "HEAD"]);
        git_cmd(&["tag", "v1"]);
        let local = SourceIdentity::checkout(Source::Live, None, None, &root);
        assert_eq!(local.kind, "local");
        assert_eq!(local.commit.as_deref(), Some(sha.as_str()));
        assert_eq!(local.dirty, Some(false));
        assert!(local
            .checkout_path_sha256
            .as_ref()
            .is_some_and(|s| s.len() == 64));
        assert!(local
            .git_common_path_sha256
            .as_ref()
            .is_some_and(|s| s.len() == 64));
        fs::write(root.join("tracked.txt"), "changed").unwrap();
        let dirty = SourceIdentity::checkout(Source::Live, None, None, &root);
        assert_eq!(dirty.dirty, Some(true));
        assert!(!local.same_checkout(&dirty));
        git_cmd(&["checkout", "--", "tracked.txt"]);
        fs::write(root.join("untracked.txt"), "new").unwrap();
        assert_eq!(
            SourceIdentity::checkout(Source::Live, None, None, &root).dirty,
            Some(true)
        );
        fs::remove_file(root.join("untracked.txt")).unwrap();
        let cfg = Config::parse(&format!(
            "workspace = {:?}\n[services.app]\nrepo = {:?}\nport=1\nrun='echo test'\n",
            root.to_string_lossy(),
            root.to_string_lossy()
        ))
        .unwrap();
        let mut state = State::default();
        assert_eq!(
            preview_source_identity(&cfg, &state, config::LIVE_PROFILE, "app").kind,
            "local"
        );
        state.live.insert("app".into(), "v1".into());
        let preview = preview_source_identity(&cfg, &state, config::LIVE_PROFILE, "app");
        assert_eq!(preview.kind, "selected");
        assert_eq!(preview.commit.as_deref(), Some(sha.as_str()));
        assert_eq!(preview.dirty, None);
        assert_eq!(preview.checkout_path_sha256, None);
        git_cmd(&["checkout", "--detach", "v1"]);
        let tag = SourceIdentity::checkout(Source::Live, Some("v1"), Some(&sha), &root);
        assert_eq!(tag.kind, "selected");
        assert_eq!(tag.commit.as_deref(), Some(sha.as_str()));
        assert_eq!(
            SourceIdentity::checkout(Source::Feature, None, None, &root).kind,
            "unknown"
        );
        git_cmd(&["checkout", "-b", "feature/DEMO-1"]);
        let feature = SourceIdentity::checkout(Source::Feature, None, None, &root);
        assert_eq!(feature.kind, "feature");
        assert_eq!(feature.branch.as_deref(), Some("feature/DEMO-1"));
        assert_eq!(feature.commit.as_deref(), Some(sha.as_str()));
        assert_eq!(feature.git_common_path_sha256, local.git_common_path_sha256);
        fs::create_dir(root.join("nested")).unwrap();
        assert_eq!(
            SourceIdentity::checkout(Source::Live, None, None, &root.join("nested")).kind,
            "unknown"
        );
        state.live.insert("app".into(), "missing".into());
        assert_eq!(
            preview_source_identity(&cfg, &state, config::LIVE_PROFILE, "app").kind,
            "unknown"
        );
        assert_eq!(feature.branch.as_deref(), Some("feature/DEMO-1"));
        // A configured but unused filter is harmless; an applied executable
        // filter is not run by this read-only metadata observation.
        git_cmd(&["config", "--local", "filter.fixture.clean", "false"]);
        assert_eq!(
            SourceIdentity::checkout(Source::Live, None, None, &root).kind,
            "local"
        );
        fs::write(root.join(".gitattributes"), "tracked.txt filter=fixture\n").unwrap();
        assert_eq!(
            SourceIdentity::checkout(Source::Live, None, None, &root).kind,
            "unknown"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changing_log_context_does_not_relabel_running_feature_sources() {
        use super::*;
        let root = std::env::temp_dir().join(format!("pist-log-context-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let runner = Runner::default();
        // Two services from the Jira feature and shopping from live. Use only
        // dummy PIDs and isolated log files; no real processes are touched.
        for (id, launch, source, version, branch) in [
            (
                "order",
                "DEMO-29514",
                Source::Feature,
                None,
                Some("feature/DEMO-29514-order"),
            ),
            (
                "gateway",
                "DEMO-29514",
                Source::Feature,
                None,
                Some("feature/DEMO-29514-gateway"),
            ),
            ("shopping", "canli", Source::Live, Some("v1"), None),
        ] {
            let initial = File::create(root.join(format!("{id}-initial.log"))).unwrap();
            lock(&runner.slots).insert(
                id.into(),
                Slot {
                    generation: 1,
                    pid: Some(1),
                    port: 0,
                    status: Status {
                        profile: launch.into(),
                        log_profile: launch.into(),
                        source,
                        version: version.map(str::to_string),
                        port: 0,
                        branch: branch.map(str::to_string),
                        identity: SourceIdentity {
                            kind: if source == Source::Feature {
                                "feature"
                            } else {
                                "selected"
                            },
                            reference: version.map(str::to_string),
                            branch: branch.map(str::to_string),
                            commit: Some("a".repeat(40)),
                            dirty: Some(false),
                            observed_unix_ms: Some(10),
                            checkout_path_sha256: Some("b".repeat(64)),
                            git_common_path_sha256: Some("c".repeat(64)),
                        },
                        state: Phase::Running,
                        detail: String::new(),
                        blocked_by: vec![],
                    },
                    sink: Some(Arc::new(Mutex::new(Sink::new(
                        initial,
                        id,
                        runner.buffer.clone(),
                        false,
                    )))),
                },
            );
        }
        let mut rotations = 0;
        let mut open_log = |profile: &str, service: &str| {
            rotations += 1;
            File::create(root.join(format!("{profile}-{service}.log")))
        };
        // Starting shopping from Canlı moves the log context, not the other processes.
        runner.activate_with("canli", &mut open_log).unwrap();
        let status = runner.statuses();
        assert_eq!(status["order"].profile, "DEMO-29514");
        assert_eq!(status["gateway"].profile, "DEMO-29514");
        assert_eq!(status["order"].source, Source::Feature);
        assert_eq!(
            status["order"].branch.as_deref(),
            Some("feature/DEMO-29514-order")
        );
        assert_eq!(status["order"].log_profile, "canli");
        assert_eq!(status["order"].identity.kind, "feature");
        assert_eq!(
            status["order"].identity.commit.as_deref(),
            Some("a".repeat(40).as_str())
        );
        assert_eq!(status["order"].identity.observed_unix_ms, Some(10));
        assert_eq!(status["shopping"].profile, "canli");
        assert_eq!(status["shopping"].version.as_deref(), Some("v1"));
        lock(lock(&runner.slots)["order"].sink.as_ref().unwrap()).write(b"synthetic order log\n");
        assert_eq!(
            fs::read_to_string(root.join("canli-order.log")).unwrap(),
            "synthetic order log\n"
        );
        // Repeating a context is idempotent. Switching again keeps real sources.
        runner.activate_with("canli", &mut open_log).unwrap();
        runner.activate_with("DEMO-29514", &mut open_log).unwrap();
        assert_eq!(rotations, 5);
        let status = runner.statuses();
        assert_eq!(status["shopping"].profile, "canli");
        assert_eq!(status["shopping"].log_profile, "DEMO-29514");
        assert_eq!(status["order"].profile, "DEMO-29514");
        drop(runner); // release open files before Windows removes the fixture directory
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn formats_utc() {
        assert_eq!(super::utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::utc(951_827_696), "2000-02-29T12:34:56Z");
        assert_eq!(super::utc(1_797_156_000), "2026-12-13T10:00:00Z");
    }
}
