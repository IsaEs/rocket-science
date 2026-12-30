//! Salt okunur varsayılanlı veritabanı sorguları: Postgres (doğrudan bağlantı)
//! ve Couchbase (Query servisi, HTTP üzerinden; ek istemci kütüphanesi yok).
//!
//! Güvence iki katmanlıdır: radar sorguyu salt okunur modda çalıştırır, asıl
//! garanti ise veritabanında yalnızca okuma yetkisi olan kullanıcıdır.
//! Yazma yalnızca bağlantıda `allow_write: true` ise ve `db exec` /
//! `db_execute` ile açıkça istenirse çalışır.

use crate::client::RadarHttp;
use crate::config::{DatabaseConfig, DatabaseKind, ProfileConfig};
use crate::tools::{opt_str, opt_u32, req_str, McpToolSpec, ServiceTool};
use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio_postgres::{config::SslMode, SimpleQueryMessage};

pub struct DatabaseClient<'a> {
    http: &'a RadarHttp,
    profile: &'a ProfileConfig,
}

impl<'a> DatabaseClient<'a> {
    pub fn new(http: &'a RadarHttp, profile: &'a ProfileConfig) -> Self {
        Self { http, profile }
    }

    /// Yapılandırılmış bağlantılar; ağ yok, parola çözümleme yok.
    pub fn list(profile: &ProfileConfig) -> Value {
        let mut names: Vec<_> = profile.databases.keys().collect();
        names.sort();
        let items: Vec<Value> = names
            .into_iter()
            .map(|name| {
                let db = &profile.databases[name];
                json!({
                    "name": name,
                    "kind": match db.kind { DatabaseKind::Postgres => "postgres", DatabaseKind::Couchbase => "couchbase" },
                    "target": target(db),
                    "read_only": !db.allow_write,
                    "default": profile.default_database.as_deref() == Some(name.as_str()),
                    "max_rows": db.max_rows(),
                    "timeout_seconds": db.timeout_seconds(),
                })
            })
            .collect();
        json!({ "databases": items })
    }

    /// Salt okunur sorgu. `limit` yapılandırılmış `max_rows` değerini aşamaz.
    pub async fn query(
        &self,
        name: Option<&str>,
        sql: &str,
        limit: Option<usize>,
    ) -> Result<Value> {
        self.run(name, sql, limit, false).await
    }

    /// Yazabilen çalıştırma; bağlantıda `allow_write` açık değilse reddedilir.
    pub async fn execute(
        &self,
        name: Option<&str>,
        sql: &str,
        limit: Option<usize>,
    ) -> Result<Value> {
        self.run(name, sql, limit, true).await
    }

    async fn run(
        &self,
        name: Option<&str>,
        sql: &str,
        limit: Option<usize>,
        write: bool,
    ) -> Result<Value> {
        let (name, db) = self.profile.database(name)?;
        if write && !db.allow_write {
            bail!(
                "'{name}' bağlantısı salt okunur. Yazmak için settings.json içinde \
                 databases.{name}.allow_write = true yapın (veritabanı kullanıcısının da yetkisi olmalı)"
            );
        }
        let max_rows = limit.map_or(db.max_rows(), |l| l.clamp(1, db.max_rows()));
        let mut out = match db.kind {
            DatabaseKind::Postgres => {
                postgres_run(
                    db,
                    self.http.network_config().accept_invalid_certs,
                    sql,
                    max_rows,
                    write,
                )
                .await?
            }
            DatabaseKind::Couchbase => couchbase_run(self.http, db, sql, max_rows, write).await?,
        };
        out["db"] = json!(name);
        out["read_only"] = json!(!write);
        Ok(out)
    }
}

fn target(db: &DatabaseConfig) -> String {
    match db.kind {
        DatabaseKind::Postgres => format!(
            "{}:{}/{}",
            db.host.as_deref().unwrap_or("?"),
            db.port.unwrap_or(5432),
            db.database.as_deref().unwrap_or("?")
        ),
        DatabaseKind::Couchbase => db.url.clone().unwrap_or_default(),
    }
}

// ---------------------------------------------------------------- Postgres

/// Tek bir SQL ifadesi olduğunu doğrular ve sondaki `;` işaretlerini atar.
/// Tırnak, yorum ve dollar-quote içindeki `;` sayılmaz. Birden çok ifade,
/// salt okunur işlemden `COMMIT; BEGIN READ WRITE` ile çıkmayı önlemek için reddedilir.
pub(crate) fn single_statement(sql: &str) -> Result<String> {
    let b = sql.as_bytes();
    let mut i = 0;
    let mut end = 0; // son anlamlı karakterin sonu
    let mut meaningful = false;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' => {
                let q = b[i];
                i += 1;
                loop {
                    match b.get(i) {
                        None => bail!("SQL içinde kapanmamış tırnak"),
                        Some(&c) if c == q => {
                            if b.get(i + 1) == Some(&q) {
                                i += 2;
                            } else {
                                i += 1;
                                break;
                            }
                        }
                        _ => i += 1,
                    }
                }
                meaningful = true;
                end = i;
            }
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let mut depth = 1;
                i += 2;
                while depth > 0 {
                    match (b.get(i), b.get(i + 1)) {
                        (None, _) => bail!("SQL içinde kapanmamış yorum"),
                        (Some(b'/'), Some(b'*')) => {
                            depth += 1;
                            i += 2;
                        }
                        (Some(b'*'), Some(b'/')) => {
                            depth -= 1;
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
            }
            b'$' if i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_') => {
                // $tag$ ... $tag$
                let mut j = i + 1;
                while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                    j += 1;
                }
                if b.get(j) == Some(&b'$') && !b[i + 1..j].first().is_some_and(u8::is_ascii_digit) {
                    let tag = &b[i..=j];
                    let rest = &b[j + 1..];
                    let close = rest
                        .windows(tag.len())
                        .position(|w| w == tag)
                        .ok_or_else(|| anyhow!("SQL içinde kapanmamış dollar-quote"))?;
                    i = j + 1 + close + tag.len();
                } else {
                    i += 1;
                }
                meaningful = true;
                end = i;
            }
            b';' => {
                // Sonrasında yalnızca boşluk/yorum/; olabilir.
                let rest = strip_noise(&sql[i + 1..]);
                if !rest.is_empty() {
                    bail!("Tek bir SQL ifadesi gönderin (birden çok ifade reddedildi)");
                }
                break;
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                i += 1;
                meaningful = true;
                end = i;
            }
        }
    }
    if !meaningful {
        bail!("SQL boş");
    }
    Ok(sql[..end].trim().to_string())
}

/// Boşluk, `;` ve yorumlar atıldıktan sonra kalan metin.
fn strip_noise(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            match s[i + 2..].find("*/") {
                Some(p) => i += p + 4,
                None => return "?".into(),
            }
        } else if b[i].is_ascii_whitespace() || b[i] == b';' {
            i += 1;
        } else {
            out.push('?');
            i += 1;
        }
    }
    out
}

fn first_keyword(sql: &str) -> String {
    let mut s = sql;
    loop {
        s = s.trim_start().trim_start_matches('(').trim_start();
        if s.starts_with("--") {
            s = s.split_once('\n').map_or("", |(_, rest)| rest);
        } else if s.starts_with("/*") {
            s = s.split_once("*/").map_or("", |(_, rest)| rest);
        } else {
            break;
        }
    }
    s.split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

#[derive(Debug, PartialEq, Eq)]
enum ReadKind {
    /// DECLARE CURSOR ile satır sınırlı okunur.
    Cursor,
    /// Küçük çıktılı yardımcı ifadeler (EXPLAIN, SHOW).
    Direct,
}

fn classify_read(sql: &str) -> Result<ReadKind> {
    match first_keyword(sql).as_str() {
        "select" | "with" | "values" | "table" => Ok(ReadKind::Cursor),
        "explain" | "show" => Ok(ReadKind::Direct),
        other => bail!(
            "Salt okunur modda yalnızca SELECT/WITH/VALUES/TABLE/EXPLAIN/SHOW çalışır ('{other}'). \
             Yazma için `radar db exec` ve bağlantıda allow_write gerekir"
        ),
    }
}

fn pg_err(e: tokio_postgres::Error) -> anyhow::Error {
    match e.as_db_error() {
        Some(db) => anyhow!("{}: {}", db.code().code(), db.message()),
        None => anyhow!(
            "{e}: {}",
            std::error::Error::source(&e).map_or(String::new(), |s| s.to_string())
        ),
    }
}

fn rows_json(
    msgs: Vec<SimpleQueryMessage>,
    max_rows: usize,
) -> (Vec<String>, Vec<Value>, bool, u64) {
    let mut columns: Vec<String> = Vec::new();
    let mut rows: Vec<Value> = Vec::new();
    let mut truncated = false;
    let mut affected = 0;
    for msg in msgs {
        match msg {
            SimpleQueryMessage::Row(row) => {
                if columns.is_empty() {
                    columns = row.columns().iter().map(|c| c.name().to_string()).collect();
                }
                if rows.len() >= max_rows {
                    truncated = true;
                    continue;
                }
                rows.push(Value::Array(
                    (0..row.len())
                        .map(|i| row.get(i).map_or(Value::Null, |v| json!(v)))
                        .collect(),
                ));
            }
            SimpleQueryMessage::CommandComplete(n) => affected = n,
            _ => {}
        }
    }
    (columns, rows, truncated, affected)
}

async fn postgres_run(
    db: &DatabaseConfig,
    accept_invalid_certs: bool,
    sql: &str,
    max_rows: usize,
    write: bool,
) -> Result<Value> {
    let sql = single_statement(sql)?;
    let kind = if write {
        None
    } else {
        Some(classify_read(&sql)?)
    };
    let timeout = Duration::from_secs(db.timeout_seconds());

    let mut cfg = tokio_postgres::Config::new();
    cfg.host(
        db.host
            .as_deref()
            .context("Postgres için 'host' tanımlı değil")?,
    )
    .port(db.port.unwrap_or(5432))
    .user(
        db.username
            .as_deref()
            .context("Postgres için 'username' tanımlı değil")?,
    )
    .dbname(
        db.database
            .as_deref()
            .context("Postgres için 'database' tanımlı değil")?,
    )
    .application_name("radar")
    .connect_timeout(timeout);
    let password = db.resolved_password()?;
    if !password.is_empty() {
        cfg.password(password.as_bytes());
    }
    cfg.ssl_mode(match db.tls.as_deref().unwrap_or("prefer") {
        "disable" => SslMode::Disable,
        "prefer" => SslMode::Prefer,
        "require" => SslMode::Require,
        other => bail!("Geçersiz tls değeri: '{other}' (disable, prefer veya require)"),
    });

    let tls = tls_connector(accept_invalid_certs)?;
    let work = async {
        let (client, connection) = cfg
            .connect(tls)
            .await
            .map_err(|e| anyhow!("Postgres bağlantısı kurulamadı: {}", pg_err(e)))?;
        let driver = tokio::spawn(async move {
            let _ = connection.await;
        });
        let result = postgres_session(&client, &sql, kind, max_rows, timeout).await;
        drop(client);
        driver.abort();
        result
    };
    let (columns, rows, truncated, affected) =
        tokio::time::timeout(timeout + Duration::from_secs(5), work)
            .await
            .map_err(|_| anyhow!("Postgres sorgusu {} sn içinde bitmedi", timeout.as_secs()))??;
    let mut out = json!({
        "kind": "postgres",
        "columns": columns,
        "rows": rows,
        "row_count": rows.len(),
        "truncated": truncated,
        "note": "Değerler Postgres metin biçiminde string döner (NULL = null).",
    });
    if write {
        out["affected"] = json!(affected);
    }
    Ok(out)
}

async fn postgres_session(
    client: &tokio_postgres::Client,
    sql: &str,
    read: Option<ReadKind>,
    max_rows: usize,
    timeout: Duration,
) -> Result<(Vec<String>, Vec<Value>, bool, u64)> {
    let ms = timeout.as_millis();
    let begin = if read.is_some() {
        "BEGIN READ ONLY"
    } else {
        "BEGIN"
    };
    client
        .simple_query(&format!("{begin}; SET LOCAL statement_timeout = {ms}"))
        .await
        .context("Postgres işlemi başlatılamadı")?;
    let outcome: Result<Vec<SimpleQueryMessage>> = async {
        Ok(match read {
            Some(ReadKind::Cursor) => {
                client
                    .simple_query(&format!("DECLARE radar_cur NO SCROLL CURSOR FOR {sql}"))
                    .await
                    .map_err(pg_err)?;
                client
                    .simple_query(&format!("FETCH FORWARD {} FROM radar_cur", max_rows + 1))
                    .await
                    .map_err(pg_err)?
            }
            _ => client.simple_query(sql).await.map_err(pg_err)?,
        })
    }
    .await;
    match outcome {
        Ok(msgs) => {
            let finish = if read.is_some() { "ROLLBACK" } else { "COMMIT" };
            client
                .simple_query(finish)
                .await
                .context("Postgres işlemi bitirilemedi")?;
            Ok(rows_json(msgs, max_rows))
        }
        Err(e) => {
            let _ = client.simple_query("ROLLBACK").await;
            Err(anyhow!("Postgres sorgusu başarısız: {e}"))
        }
    }
}

#[derive(Debug)]
struct NoVerify(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[allow(deprecated)] // ring provider, same as reqwest; no PQ needed for DB links
fn tls_connector(accept_invalid_certs: bool) -> Result<tokio_postgres_rustls::MakeRustlsConnect> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .context("TLS yapılandırılamadı")?;
    let config = if accept_invalid_certs {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(NoVerify(provider)))
            .with_no_client_auth()
    } else {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        builder.with_root_certificates(roots).with_no_client_auth()
    };
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(config))
}

// --------------------------------------------------------------- Couchbase

async fn couchbase_run(
    http: &RadarHttp,
    db: &DatabaseConfig,
    statement: &str,
    max_rows: usize,
    write: bool,
) -> Result<Value> {
    let statement = statement.trim();
    if statement.is_empty() {
        bail!("Sorgu boş");
    }
    let base = db
        .url
        .as_deref()
        .context("Couchbase için 'url' (sorgu servisi, örn. https://host:18093) tanımlı değil")?
        .trim_end_matches('/');
    let url = if base.ends_with("/query/service") {
        base.to_string()
    } else {
        format!("{base}/query/service")
    };
    let user = db
        .username
        .as_deref()
        .context("Couchbase için 'username' tanımlı değil")?;
    let password = db.resolved_password()?;
    let timeout = format!("{}s", db.timeout_seconds());
    // GET /query/service Couchbase tarafından salt okunur zorlanır; yazma POST ister.
    let request = if write {
        http.post(&url)
            .form(&[("statement", statement), ("timeout", timeout.as_str())])
    } else {
        http.get(&url)
            .query(&[("statement", statement), ("timeout", timeout.as_str())])
    }
    .basic_auth(user, Some(&*password));
    let response = http.send_json(request, "Couchbase").await?;
    if let Some(errors) = response.get("errors").filter(|e| !e.is_null()) {
        bail!("Couchbase sorgusu başarısız: {errors}");
    }
    let results = response
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let truncated = results.len() > max_rows;
    let rows: Vec<Value> = results.into_iter().take(max_rows).collect();
    Ok(json!({
        "kind": "couchbase",
        "rows": rows,
        "row_count": rows.len(),
        "truncated": truncated,
        "status": response.get("status").cloned().unwrap_or(Value::Null),
        "metrics": response.get("metrics").cloned().unwrap_or(Value::Null),
    }))
}

// --------------------------------------------------------------------- MCP

fn query_schema(extra: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "db": {"type": "string", "description": "Bağlantı adı (tek bağlantı veya default_database varsa gerekmez)"},
            "sql": {"type": "string", "description": format!("Postgres için tek bir SQL ifadesi, Couchbase için N1QL. {extra}")},
            "limit": {"type": "integer", "description": "En fazla satır (bağlantıdaki max_rows değerini aşamaz)"}
        },
        "required": ["sql"]
    })
}

#[async_trait]
impl ServiceTool for DatabaseClient<'_> {
    fn tool_specs() -> Vec<McpToolSpec> {
        vec![
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "db_list",
                description: "Yapılandırılmış veritabanı bağlantılarını (Postgres, Couchbase) listeler; ağ ve parola kullanmaz.",
                input_schema: json!({"type": "object", "properties": {}}),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::RemoteRead,
                name: "db_query",
                description: "Veritabanında salt okunur sorgu çalıştırır (Postgres: SELECT/WITH/VALUES/TABLE/EXPLAIN/SHOW; Couchbase: N1QL SELECT). Satır sayısı ve süre sınırlıdır; sonuç canlı veri içerebilir.",
                input_schema: query_schema("Yalnızca okuma."),
            },
            McpToolSpec {
                effect: crate::tools::McpEffect::ExternalWrite,
                name: "db_execute",
                description: "Veritabanında yazabilen komut çalıştırır. Yalnızca bağlantıda allow_write açıksa çalışır; aksi halde reddedilir.",
                input_schema: query_schema("Veriyi değiştirebilir."),
            },
        ]
    }

    async fn call_tool(&self, tool_name: &str, args: &Value) -> Result<Value> {
        let name = opt_str(args, "db");
        let limit = args
            .get("limit")
            .is_some()
            .then(|| opt_u32(args, "limit", 0) as usize)
            .filter(|l| *l > 0);
        match tool_name {
            "db_list" => Ok(Self::list(self.profile)),
            "db_query" => self.query(name, req_str(args, "sql")?, limit).await,
            "db_execute" => self.execute(name, req_str(args, "sql")?, limit).await,
            other => Err(anyhow!("Bilinmeyen araç: {other}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NetworkConfig;
    use std::sync::Mutex;

    #[test]
    fn single_statement_accepts_one_statement_and_trims_semicolons() {
        assert_eq!(single_statement("select 1;").unwrap(), "select 1");
        assert_eq!(
            single_statement("  select 1 ;; -- x\n").unwrap(),
            "select 1"
        );
        assert_eq!(
            single_statement("select ';', \"a;b\"").unwrap(),
            "select ';', \"a;b\""
        );
        assert_eq!(
            single_statement("select $$a;b$$").unwrap(),
            "select $$a;b$$"
        );
        assert_eq!(single_statement("select 1 /* ; */").unwrap(), "select 1");
    }

    #[test]
    fn single_statement_rejects_multiple_statements_and_empty() {
        assert!(single_statement("select 1; commit; begin read write").is_err());
        assert!(single_statement("select 1; select 2").is_err());
        assert!(single_statement(" ; ").is_err());
        assert!(single_statement("select 'x").is_err());
    }

    #[test]
    fn read_mode_only_allows_queries() {
        assert_eq!(classify_read("SELECT 1").unwrap(), ReadKind::Cursor);
        assert_eq!(
            classify_read("-- c\n/* d */ with a as (select 1) select * from a").unwrap(),
            ReadKind::Cursor
        );
        assert_eq!(
            classify_read("(select 1) union (select 2)").unwrap(),
            ReadKind::Cursor
        );
        assert_eq!(classify_read("explain select 1").unwrap(), ReadKind::Direct);
        for bad in [
            "delete from t",
            "UPDATE t set a=1",
            "drop table t",
            "call p()",
            "copy t to program 'x'",
        ] {
            assert!(classify_read(bad).is_err(), "{bad}");
        }
    }

    fn profile(allow_write: bool, kind: DatabaseKind) -> ProfileConfig {
        let json = format!(
            r#"{{"kind":"{}","host":"h","database":"d","url":"https://cb.example.test:18093","username":"u","token":"p","allow_write":{allow_write},"max_rows":2}}"#,
            if kind == DatabaseKind::Postgres {
                "postgres"
            } else {
                "couchbase"
            }
        );
        let db: DatabaseConfig = serde_json::from_str(&json).unwrap();
        let mut profile: ProfileConfig = serde_json::from_str("{}").unwrap();
        profile.databases.insert("main".into(), db);
        profile
    }

    #[tokio::test]
    async fn writes_are_refused_unless_allowed() {
        let http = RadarHttp::with_mock(Arc::new(|_| (500, String::new())));
        let p = profile(false, DatabaseKind::Postgres);
        let client = DatabaseClient::new(&http, &p);
        let err = client
            .execute(None, "delete from t", None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("salt okunur"), "{err}");
        let err = client.query(None, "delete from t", None).await.unwrap_err();
        assert!(err.to_string().contains("yalnızca SELECT"), "{err}");
    }

    #[tokio::test]
    async fn couchbase_reads_use_get_and_are_truncated() {
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let log = seen.clone();
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            log.lock()
                .unwrap()
                .push(format!("{} {}", req.method(), req.url()));
            (
                200,
                r#"{"results":[{"a":1},{"a":2},{"a":3}],"status":"success","metrics":{"resultCount":3}}"#.into(),
            )
        }));
        let p = profile(false, DatabaseKind::Couchbase);
        let out = DatabaseClient::new(&http, &p)
            .query(None, "SELECT a FROM b", None)
            .await
            .unwrap();
        assert_eq!(out["row_count"], 2);
        assert_eq!(out["truncated"], true);
        assert_eq!(out["read_only"], true);
        let seen = seen.lock().unwrap();
        assert!(
            seen[0].starts_with("GET https://cb.example.test:18093/query/service?statement="),
            "{}",
            seen[0]
        );
    }

    #[tokio::test]
    async fn couchbase_write_uses_post_when_allowed_and_errors_surface() {
        let http = RadarHttp::with_mock(Arc::new(|req| {
            assert_eq!(req.method().as_str(), "POST");
            (
                200,
                r#"{"errors":[{"code":5000,"msg":"nope"}],"status":"errors"}"#.into(),
            )
        }));
        let p = profile(true, DatabaseKind::Couchbase);
        let err = DatabaseClient::new(&http, &p)
            .execute(None, "DELETE FROM b", None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("nope"), "{err}");
    }

    #[test]
    fn list_never_exposes_secrets() {
        let p = profile(false, DatabaseKind::Postgres);
        let text = DatabaseClient::list(&p).to_string();
        assert!(text.contains("\"read_only\":true"));
        assert!(!text.contains("\"p\""));
        let _ = NetworkConfig {
            accept_invalid_certs: false,
            timeout_seconds: 1,
            bypass_proxy: true,
        };
    }
}
