//! Açık pencereye yerelden komut: `pist start/stop/status` ve `pist mcp` servisleri
//! pencerenin çalıştırdığı süreçlerde başlatır ve durdurur.
//!
//! Pencere açılınca 127.0.0.1 üzerinde rastgele bir portu dinler ve portu, rastgele bir
//! anahtarla `~/.pist/control.json` dosyasına yazar. İstek ve cevap tek satır JSON'dur.

use crate::config::{self, err, Config, Source, State};
use crate::runner::Runner;
use serde_json::{json, Value};
use std::collections::hash_map::RandomState;
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_REQUEST: u64 = 64 * 1024;

/// Bu sürecin dinlediği port (0: hiç dinlemedi, dosyaya dokunulmaz).
static PORT: AtomicU16 = AtomicU16::new(0);
static STOPPING: AtomicBool = AtomicBool::new(false);
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

struct Flight;
impl Flight {
    fn enter() -> Flight {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        Flight
    }
}
impl Drop for Flight {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

fn file() -> io::Result<std::path::PathBuf> {
    Ok(config::home()?.join("control.json"))
}

/// Yerel kullanım için yeterli rastgelelikte anahtar (işletim sistemi tohumlu SipHash).
fn token() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (0..4)
        .map(|i| {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u128(nanos ^ i);
            hasher.write_u32(std::process::id());
            format!("{:016x}", hasher.finish())
        })
        .collect()
}

/// Pencere açıkken arka planda dinler.
pub fn serve(runner: Arc<Runner>) -> io::Result<()> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let port = listener.local_addr()?.port();
    let key = token();
    let info = json!({ "port": port, "token": key, "pid": std::process::id() });
    config::write_atomic(&file()?, info.to_string().as_bytes())?;
    STOPPING.store(false, Ordering::SeqCst);
    PORT.store(port, Ordering::SeqCst);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // Önce sayaç, sonra bayrak: `forget` bayrağı koyup sayacı okur; ikisinden biri bu isteği görür.
            let flight = Flight::enter();
            if STOPPING.load(Ordering::SeqCst) {
                break;
            }
            let runner = runner.clone();
            let key = key.clone();
            thread::spawn(move || {
                let _flight = flight;
                let _ = answer(&runner, &key, stream);
            });
        }
    });
    Ok(())
}

/// Pencere kapanırken: eski dosya başka bir sürece yönlendirmesin.
///
/// Önce yeni bağlantı almayı bırakır ve süren istekleri (en çok 3 sn) bekler; sonra yalnız kendi
/// yazdığı uç noktayı siler. Hiç dinlemediyse (ör. `serve` başarısız oldu) başka bir örneğin
/// dosyasına dokunmaz.
pub fn forget() {
    let port = PORT.swap(0, Ordering::SeqCst);
    if port == 0 {
        return;
    }
    STOPPING.store(true, Ordering::SeqCst);
    // accept döngüsünü uyandır.
    let _ = TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
        Duration::from_millis(500),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while IN_FLIGHT.load(Ordering::SeqCst) > 0 && std::time::Instant::now() < deadline {
        thread::sleep(Duration::from_millis(20));
    }
    if let Ok(path) = file() {
        let mine = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .is_some_and(|v| {
                v["pid"].as_u64() == Some(u64::from(std::process::id()))
                    && v["port"].as_u64() == Some(u64::from(port))
            });
        if mine {
            let _ = fs::remove_file(path);
        }
    }
}

fn answer(runner: &Arc<Runner>, key: &str, stream: TcpStream) -> io::Result<()> {
    // Okuma süresi, kapanışta beklenen süre (`forget`, 3 sn) içinde kalmalı.
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_REQUEST)).read_line(&mut line)?;
    let reply = match serde_json::from_str::<Value>(&line) {
        Ok(_) if STOPPING.load(Ordering::SeqCst) => {
            json!({ "pist": true, "error": "pist kapanıyor" })
        }
        Ok(request) if request["token"].as_str() == Some(key) => match apply(runner, &request) {
            Ok(result) => json!({ "pist": true, "result": result }),
            Err(e) => json!({ "pist": true, "error": e.to_string() }),
        },
        _ => json!({ "pist": true, "error": "geçersiz istek" }),
    };
    let mut stream = stream;
    writeln!(stream, "{reply}")
}

/// Açık pencereye istek gönderir. Pencere yoksa `None`.
pub fn send(request: &Value) -> io::Result<Option<Value>> {
    let Ok(text) = fs::read_to_string(file()?) else {
        return Ok(None);
    };
    let Ok(info) = serde_json::from_str::<Value>(&text) else {
        return Ok(None);
    };
    let (Some(port), Some(key)) = (info["port"].as_u64(), info["token"].as_str()) else {
        return Ok(None);
    };
    let Ok(port) = u16::try_from(port) else {
        return Ok(None);
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    // Pencere zorla kapandıysa dosya kalır ama bağlantı kurulamaz.
    let Ok(mut stream) = TcpStream::connect_timeout(&address, Duration::from_millis(500)) else {
        return Ok(None);
    };
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    let mut request = request.clone();
    request["token"] = json!(key);
    writeln!(stream, "{request}")?;
    let mut line = String::new();
    BufReader::new(stream.take(MAX_REQUEST * 16)).read_line(&mut line)?;
    let reply: Value =
        serde_json::from_str(&line).map_err(|_| err("pencereden cevap okunamadı"))?;
    if reply["pist"] != json!(true) {
        return Ok(None);
    }
    match reply["error"].as_str() {
        Some(message) => Err(err(message)),
        None => Ok(Some(reply["result"].clone())),
    }
}

pub fn names(value: &Value) -> io::Result<Vec<String>> {
    match value {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => items
            .iter()
            .map(|v| {
                let name = v.as_str().ok_or_else(|| err("servis adı metin olmalı"))?;
                config::name(name).map_err(err)
            })
            .collect(),
        _ => Err(err("services bir liste olmalı")),
    }
}

/// `expect`: servis -> beklenen branch. Yazım hatası/null/başlatılmayan servis sessiz kalmaz.
fn expectations(
    value: Option<&Value>,
    services: &[String],
) -> io::Result<std::collections::BTreeMap<String, String>> {
    let mut out = std::collections::BTreeMap::new();
    match value {
        None => {}
        Some(Value::Object(map)) => {
            for (service, branch) in map {
                let service = config::name(service).map_err(err)?;
                if !services.contains(&service) {
                    return Err(err(format!(
                        "expect: '{service}' başlatılan servisler arasında yok"
                    )));
                }
                let branch = branch
                    .as_str()
                    .filter(|b| crate::git::is_ref(b))
                    .ok_or_else(|| {
                        err(format!(
                            "expect: '{service}' için geçerli bir branch adı verin"
                        ))
                    })?;
                out.insert(service, branch.to_string());
            }
        }
        _ => return Err(err("expect, servis -> branch nesnesi olmalı")),
    }
    Ok(out)
}

/// `start`, `stop`, `status` işlemleri; pencerede de `pist mcp`'nin kendi sürecinde de aynı.
pub fn apply(runner: &Arc<Runner>, request: &Value) -> io::Result<Value> {
    // Başlatma, yapılandırmayı ve durumu okur: sırada bekleyen kayıtlardan sonra çalışsın.
    if request["op"].as_str() == Some("start") {
        let ticket = crate::state_queue::ticket();
        return crate::state_queue::turn(ticket, || apply_now(runner, request));
    }
    apply_now(runner, request)
}

fn apply_now(runner: &Arc<Runner>, request: &Value) -> io::Result<Value> {
    match request["op"].as_str() {
        Some("status") => Ok(json!(runner.statuses())),
        Some("start") => {
            let profile = request["profile"]
                .as_str()
                .ok_or_else(|| err("profile gerekli"))?;
            let profile = config::name(profile).map_err(err)?;
            let config = Config::load()?;
            let state = State::load()?;
            let mut services = names(&request["services"])?;
            if services.is_empty() {
                // Profildeki servisler: işareti kaldırılanlar ve gizliler hariç.
                services = state
                    .members(&config, &profile)
                    .into_iter()
                    .filter(|(id, source)| {
                        *source != Source::Off
                            && !state.hidden.contains(id)
                            && config.services.contains_key(id)
                    })
                    .map(|(id, _)| id)
                    .collect();
            }
            if services.is_empty() {
                return Err(err(format!(
                    "'{profile}' profilinde servis yok; servis adlarını verin"
                )));
            }
            let mut unique = std::collections::BTreeSet::new();
            if services.iter().any(|id| !unique.insert(id)) {
                return Err(err("aynı servis birden fazla kez başlatılamaz"));
            }
            let expect = expectations(request.get("expect"), &services)?;
            // Validate the whole batch before replacing any existing service.
            // Individual starts still revalidate if state changed in between.
            if services.len() > 1 {
                for service in &services {
                    Runner::preflight_start(
                        &config,
                        &state,
                        &profile,
                        service,
                        expect.get(service).map(String::as_str),
                    )?;
                }
            }
            for service in &services {
                runner.start_expect(
                    config.clone(),
                    &state,
                    &profile,
                    service,
                    expect.get(service).cloned(),
                )?;
            }
            Ok(json!({ "started": services }))
        }
        Some("stop") => {
            let mut services = names(&request["services"])?;
            if services.is_empty() {
                services = runner.statuses().into_keys().collect();
            }
            for service in &services {
                runner.stop(service);
            }
            Ok(json!({ "stopped": services }))
        }
        _ => Err(err("bilinmeyen işlem")),
    }
}
