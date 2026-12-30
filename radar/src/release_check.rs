//! `radar release-check`: bir Bitbucket PR'ının canlıya çıkışa hazır olup
//! olmadığını Jira, Bitbucket, SonarQube ve Fortify kurallarıyla denetleyen kapı.
//!
//! Kapı "fail closed" çalışır: bir kontrol başarısız olursa veya servis hata
//! dönerse sonuç `NO-GO` olur. Yapılandırılmamış ya da parametresi verilmemiş
//! kontroller `skipped` olarak raporlanır ve yalnızca `strict` modda kapıyı kapatır.

use crate::client::RadarHttp;
use crate::config::{ProfileConfig, ReleaseGateConfig};
use crate::tools::bitbucket::{jira_keys, BitbucketClient};
use crate::tools::fortify::FortifyClient;
use crate::tools::jira::JiraClient;
use crate::tools::sonarqube::SonarQubeClient;
use crate::tools::{opt_str, opt_string_array, req_str, McpToolSpec};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};

/// `NO-GO` sonucunda CLI'nin döndüğü çıkış kodu.
pub const NO_GO_EXIT_CODE: u8 = 2;

/// Hata mesajı basmadan belirli bir çıkış koduyla sonlanmak için kullanılır.
#[derive(Debug)]
pub struct ExitStatus(pub u8);

impl std::fmt::Display for ExitStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "exit status {}", self.0)
    }
}

impl std::error::Error for ExitStatus {}

#[derive(Debug, Clone, Default)]
pub struct ReleaseCheckOptions {
    pub project: String,
    pub repo: String,
    pub pr_id: u64,
    pub issue_key: Option<String>,
    pub sonar_project: Option<String>,
    pub fortify_version: Option<String>,
    pub min_approvals: Option<u32>,
    pub jira_statuses: Option<Vec<String>>,
    pub max_fortify_critical: Option<u64>,
    pub max_fortify_high: Option<u64>,
    pub strict: bool,
}

impl ReleaseCheckOptions {
    pub fn from_mcp_args(args: &Value) -> Result<Self> {
        let pr_id = args
            .get("pr")
            .and_then(Value::as_u64)
            .ok_or_else(|| anyhow!("Eksik veya geçersiz parametre: 'pr' (integer bekleniyor)"))?;
        let opt_u64 = |key: &str| -> Result<Option<u64>> {
            match args.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_u64()
                    .map(Some)
                    .ok_or_else(|| anyhow!("Parametre '{key}' pozitif tam sayı olmalı")),
            }
        };
        let min_approvals = opt_u64("min_approvals")?
            .map(u32::try_from)
            .transpose()
            .map_err(|_| anyhow!("Parametre 'min_approvals' çok büyük"))?;
        let jira_statuses = opt_string_array(args, "jira_statuses")?;
        Ok(Self {
            project: req_str(args, "project")?.to_string(),
            repo: req_str(args, "repo")?.to_string(),
            pr_id,
            issue_key: opt_str(args, "issue_key").map(str::to_string),
            sonar_project: opt_str(args, "sonar_project").map(str::to_string),
            fortify_version: opt_str(args, "fortify_version").map(str::to_string),
            min_approvals,
            jira_statuses: (!jira_statuses.is_empty()).then_some(jira_statuses),
            max_fortify_critical: opt_u64("max_fortify_critical")?,
            max_fortify_high: opt_u64("max_fortify_high")?,
            strict: args.get("strict").and_then(Value::as_bool).unwrap_or(false),
        })
    }

    fn rules(&self, base: &ReleaseGateConfig) -> ReleaseGateConfig {
        ReleaseGateConfig {
            min_pr_approvals: self.min_approvals.unwrap_or(base.min_pr_approvals),
            jira_statuses: self
                .jira_statuses
                .clone()
                .unwrap_or_else(|| base.jira_statuses.clone()),
            require_sonar_pass: base.require_sonar_pass,
            max_fortify_critical: self
                .max_fortify_critical
                .unwrap_or(base.max_fortify_critical),
            max_fortify_high: self.max_fortify_high.or(base.max_fortify_high),
        }
    }
}

pub fn release_check_tool_spec() -> McpToolSpec {
    McpToolSpec {
        effect: crate::tools::McpEffect::RemoteRead,
        name: "radar_release_check",
        description: "Bir Bitbucket PR'ının canlıya çıkışa hazır olup olmadığını denetler: Jira statüsü, reviewer onayları, merge conflict, SonarQube Quality Gate ve Fortify Critical/High sayıları. Sonuç `verdict` alanında GO veya NO-GO olarak döner.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "project": { "type": "string", "description": "Bitbucket proje anahtarı" },
                "repo": { "type": "string", "description": "Bitbucket repository slug" },
                "pr": { "type": "integer", "description": "Pull Request ID" },
                "issue_key": { "type": "string", "description": "Jira issue anahtarı (varsayılan: PR başlığı veya branch adından çıkarılır)" },
                "sonar_project": { "type": "string", "description": "SonarQube proje anahtarı (verilmezse kontrol atlanır)" },
                "fortify_version": { "type": "string", "description": "Fortify Application Version ID (verilmezse kontrol atlanır)" },
                "min_approvals": { "type": "integer", "description": "Gereken en az reviewer onayı (varsayılan: release_gate.min_pr_approvals veya 2)" },
                "jira_statuses": { "type": "array", "items": { "type": "string" }, "description": "Kabul edilen Jira statüleri (varsayılan: Approved, Ready for Release)" },
                "max_fortify_critical": { "type": "integer", "description": "İzin verilen en fazla Critical bulgu (varsayılan: 0)" },
                "max_fortify_high": { "type": "integer", "description": "İzin verilen en fazla High bulgu (varsayılan: kontrol edilmez)" },
                "strict": { "type": "boolean", "description": "Atlanan kontroller de NO-GO sayılır", "default": false }
            },
            "required": ["project", "repo", "pr"]
        }),
    }
}

fn pass(summary: impl Into<String>, data: Value) -> Value {
    json!({ "status": "pass", "summary": summary.into(), "reasons": [], "data": data })
}

fn fail(summary: impl Into<String>, reasons: Vec<String>, data: Value) -> Value {
    json!({ "status": "fail", "summary": summary.into(), "reasons": reasons, "data": data })
}

fn skipped(summary: impl Into<String>) -> Value {
    json!({ "status": "skipped", "summary": summary.into(), "reasons": [] })
}

fn error(err: &anyhow::Error) -> Value {
    json!({ "status": "error", "summary": err.to_string(), "reasons": [] })
}

/// PR ve merge ön kontrol yanıtlarını kurallara göre değerlendirir.
pub fn evaluate_pull_request(pr: &Value, merge: &Value, min_approvals: u32) -> Value {
    let reviewers = pr["reviewers"].as_array().cloned().unwrap_or_default();
    let approved: Vec<&str> = reviewers
        .iter()
        .filter(|r| r["status"] == "APPROVED" || r["approved"] == true)
        .filter_map(|r| r["user"]["name"].as_str())
        .collect();
    let needs_work: Vec<&str> = reviewers
        .iter()
        .filter(|r| r["status"] == "NEEDS_WORK")
        .filter_map(|r| r["user"]["name"].as_str())
        .collect();
    let state = pr["state"].as_str().unwrap_or("UNKNOWN");
    let conflicted = merge["conflicted"].as_bool().unwrap_or(false);

    let mut reasons = Vec::new();
    if state != "OPEN" {
        reasons.push(format!("PR durumu OPEN değil: {state}"));
    }
    if pr["draft"].as_bool() == Some(true) {
        reasons.push("PR taslak (draft) durumunda".to_string());
    }
    if (approved.len() as u64) < u64::from(min_approvals) {
        reasons.push(format!("Yetersiz onay: {}/{min_approvals}", approved.len()));
    }
    if !needs_work.is_empty() {
        reasons.push(format!(
            "NEEDS_WORK veren reviewer: {}",
            needs_work.join(", ")
        ));
    }
    if conflicted {
        reasons.push("Hedef branch ile merge conflict var".to_string());
    }

    let vetoes: Vec<Value> = merge["vetoes"]
        .as_array()
        .map(|v| {
            v.iter()
                .map(|veto| veto["summaryMessage"].clone())
                .collect()
        })
        .unwrap_or_default();
    let data = json!({
        "title": pr["title"],
        "state": state,
        "from": pr["fromRef"]["displayId"],
        "to": pr["toRef"]["displayId"],
        "approvals": approved.len(),
        "required_approvals": min_approvals,
        "approved_by": approved,
        "needs_work_by": needs_work,
        "conflicted": conflicted,
        "can_merge": merge["canMerge"],
        "vetoes": vetoes,
    });
    let summary = format!(
        "{} -> {} | onay {}/{min_approvals} | {}",
        pr["fromRef"]["displayId"].as_str().unwrap_or("-"),
        pr["toRef"]["displayId"].as_str().unwrap_or("-"),
        approved.len(),
        if conflicted {
            "conflict var"
        } else {
            "conflict yok"
        }
    );
    if reasons.is_empty() {
        pass(summary, data)
    } else {
        fail(summary, reasons, data)
    }
}

/// PR başlığından, yoksa kaynak branch adından ilk Jira anahtarını çıkarır.
pub fn issue_key_from_pr(pr: &Value) -> Option<String> {
    let title = pr["title"].as_str().unwrap_or("");
    let branch = pr["fromRef"]["displayId"].as_str().unwrap_or("");
    jira_keys(title)
        .into_iter()
        .next()
        .or_else(|| jira_keys(branch).into_iter().next())
}

pub fn evaluate_jira(issue: &Value, allowed: &[String]) -> Value {
    let status = issue["fields"]["status"]["name"].as_str().unwrap_or("-");
    let key = issue["key"].as_str().unwrap_or("-");
    let ok = allowed.iter().any(|s| s.eq_ignore_ascii_case(status));
    let summary = format!("{key} statüsü \"{status}\"");
    let data = json!({
        "key": key,
        "status": status,
        "summary": issue["fields"]["summary"],
        "allowed_statuses": allowed,
    });
    if ok {
        pass(summary, data)
    } else {
        fail(
            summary,
            vec![format!(
                "Jira statüsü kabul edilenler arasında değil ({})",
                allowed.join(", ")
            )],
            data,
        )
    }
}

pub fn evaluate_sonar(status: &Value) -> Value {
    let gate = &status["quality_gate"];
    let gate_status = gate["status"].as_str().unwrap_or("NONE");
    let failed: Vec<String> = gate["conditions"]
        .as_array()
        .map(|conds| {
            conds
                .iter()
                .filter(|c| c["status"] == "ERROR")
                .map(|c| {
                    format!(
                        "{} = {} (eşik {})",
                        c["metricKey"].as_str().unwrap_or("-"),
                        c["actualValue"].as_str().unwrap_or("-"),
                        c["errorThreshold"].as_str().unwrap_or("-")
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    let summary = format!(
        "{} Quality Gate: {gate_status}",
        status["project"].as_str().unwrap_or("-")
    );
    let data = json!({ "project": status["project"], "quality_gate": gate_status, "failed_conditions": failed });
    if gate_status == "OK" {
        pass(summary, data)
    } else {
        let mut reasons = vec![format!("Quality Gate OK değil: {gate_status}")];
        reasons.extend(failed);
        fail(summary, reasons, data)
    }
}

fn fortify_count(response: &Value) -> Result<u64> {
    response["count"]
        .as_u64()
        .ok_or_else(|| anyhow!("Fortify yanıtında toplam bulgu sayısı (count) yok"))
}

pub fn evaluate_fortify(
    version: &str,
    critical: u64,
    high: Option<u64>,
    rules: &ReleaseGateConfig,
) -> Value {
    let mut reasons = Vec::new();
    if critical > rules.max_fortify_critical {
        reasons.push(format!(
            "Critical bulgu: {critical} (izin verilen {})",
            rules.max_fortify_critical
        ));
    }
    if let (Some(high), Some(max)) = (high, rules.max_fortify_high) {
        if high > max {
            reasons.push(format!("High bulgu: {high} (izin verilen {max})"));
        }
    }
    let summary = match high {
        Some(high) => format!("versiyon {version}: {critical} Critical, {high} High"),
        None => format!("versiyon {version}: {critical} Critical"),
    };
    let data = json!({
        "version": version,
        "critical": critical,
        "high": high,
        "max_critical": rules.max_fortify_critical,
        "max_high": rules.max_fortify_high,
    });
    if reasons.is_empty() {
        pass(summary, data)
    } else {
        fail(summary, reasons, data)
    }
}

pub async fn release_check(
    http: &RadarHttp,
    profile: &ProfileConfig,
    opts: &ReleaseCheckOptions,
) -> Value {
    let rules = opts.rules(&profile.release_gate);

    let bb_and_jira = async {
        let pr_result: Result<Value> = match profile.bitbucket.as_ref() {
            None => Err(anyhow!("settings.json içinde bitbucket tanımlı değil")),
            Some(cfg) => {
                async {
                    let client = BitbucketClient::new(http, cfg)?;
                    let (pr, merge) = tokio::try_join!(
                        client.pull_request(&opts.project, &opts.repo, opts.pr_id),
                        client.merge_status(&opts.project, &opts.repo, opts.pr_id)
                    )?;
                    Ok(json!({ "pr": pr, "merge": merge }))
                }
                .await
            }
        };
        let bitbucket = match &pr_result {
            Ok(v) => evaluate_pull_request(&v["pr"], &v["merge"], rules.min_pr_approvals),
            Err(err) => error(err),
        };

        let jira = match profile.jira.as_ref() {
            None => skipped("settings.json içinde jira tanımlı değil"),
            Some(cfg) => {
                let key = opts.issue_key.clone().or_else(|| {
                    pr_result
                        .as_ref()
                        .ok()
                        .and_then(|v| issue_key_from_pr(&v["pr"]))
                });
                match key {
                    None => json!({
                        "status": "fail",
                        "summary": "Jira anahtarı bulunamadı",
                        "reasons": ["PR başlığında veya branch adında Jira anahtarı yok; --issue ile verin"]
                    }),
                    Some(key) => {
                        match async { JiraClient::new(http, cfg)?.view_issue(&key).await }.await {
                            Ok(issue) => evaluate_jira(&issue, &rules.jira_statuses),
                            Err(err) => error(&err),
                        }
                    }
                }
            }
        };
        (bitbucket, jira)
    };

    let sonar = async {
        if !rules.require_sonar_pass {
            return skipped("release_gate.require_sonar_pass kapalı");
        }
        let Some(cfg) = profile.sonarqube.as_ref() else {
            return skipped("settings.json içinde sonarqube tanımlı değil");
        };
        let Some(project) = opts.sonar_project.as_deref() else {
            return skipped("--sonar-project verilmedi");
        };
        match async {
            SonarQubeClient::new(http, cfg)?
                .project_status(project, None)
                .await
        }
        .await
        {
            Ok(status) => evaluate_sonar(&status),
            Err(err) => error(&err),
        }
    };

    let fortify = async {
        let Some(cfg) = profile.fortify.as_ref() else {
            return skipped("settings.json içinde fortify tanımlı değil");
        };
        let Some(version) = opts.fortify_version.as_deref() else {
            return skipped("--fortify-version verilmedi");
        };
        let result = async {
            let client = FortifyClient::new(http, cfg)?;
            let critical = client.list_issues(version, Some("critical"), 1);
            let high = async {
                match rules.max_fortify_high {
                    Some(_) => client.list_issues(version, Some("high"), 1).await.map(Some),
                    None => Ok(None),
                }
            };
            let (critical, high) = tokio::try_join!(critical, high)?;
            let critical = fortify_count(&critical)?;
            let high = high.as_ref().map(fortify_count).transpose()?;
            Ok::<_, anyhow::Error>((critical, high))
        }
        .await;
        match result {
            Ok((critical, high)) => evaluate_fortify(version, critical, high, &rules),
            Err(err) => error(&err),
        }
    };

    let ((bitbucket, jira), sonarqube, fortify) = tokio::join!(bb_and_jira, sonar, fortify);
    let checks = json!({
        "jira": jira,
        "bitbucket": bitbucket,
        "sonarqube": sonarqube,
        "fortify": fortify,
    });
    let blocking: Vec<&str> = CHECK_ORDER
        .iter()
        .map(|(_, key)| *key)
        .filter(|key| match checks[*key]["status"].as_str() {
            Some("pass") => false,
            Some("skipped") => opts.strict,
            _ => true,
        })
        .collect();
    let skipped: Vec<&str> = CHECK_ORDER
        .iter()
        .map(|(_, key)| *key)
        .filter(|key| checks[*key]["status"] == "skipped")
        .collect();
    json!({
        "verdict": if blocking.is_empty() { "GO" } else { "NO-GO" },
        "project": opts.project,
        "repo": opts.repo,
        "pr": opts.pr_id,
        "strict": opts.strict,
        "rules": {
            "min_pr_approvals": rules.min_pr_approvals,
            "jira_statuses": rules.jira_statuses,
            "require_sonar_pass": rules.require_sonar_pass,
            "max_fortify_critical": rules.max_fortify_critical,
            "max_fortify_high": rules.max_fortify_high,
        },
        "blocking": blocking,
        "skipped": skipped,
        "checks": checks,
    })
}

const CHECK_ORDER: [(&str, &str); 4] = [
    ("JIRA", "jira"),
    ("BITBUCKET", "bitbucket"),
    ("SONARQUBE", "sonarqube"),
    ("FORTIFY", "fortify"),
];

pub fn is_go(report: &Value) -> bool {
    report["verdict"] == "GO"
}

pub fn render_text(report: &Value) -> String {
    let mut out = format!(
        "RELEASE CHECK: {}/{} PR #{}\n",
        report["project"].as_str().unwrap_or("-"),
        report["repo"].as_str().unwrap_or("-"),
        report["pr"]
    );
    for (label, key) in CHECK_ORDER {
        let check = &report["checks"][key];
        let status = match check["status"].as_str() {
            Some("pass") => "PASS",
            Some("fail") => "FAIL",
            Some("skipped") => "SKIP",
            _ => "ERROR",
        };
        out.push_str(&format!(
            "[{label:<9}] {status:<5} {}\n",
            check["summary"].as_str().unwrap_or("-")
        ));
        if let Some(reasons) = check["reasons"].as_array() {
            for reason in reasons.iter().filter_map(Value::as_str) {
                out.push_str(&format!("{:18}- {reason}\n", ""));
            }
        }
    }
    let verdict = report["verdict"].as_str().unwrap_or("NO-GO");
    out.push_str(&format!("VERDICT: {verdict}"));
    let skipped = report["skipped"].as_array().map(Vec::len).unwrap_or(0);
    if verdict == "GO" && skipped > 0 {
        out.push_str(&format!(
            " ({skipped} kontrol atlandı; --strict ile zorunlu kılın)"
        ));
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServiceEndpoint;
    use std::sync::Arc;

    fn endpoint() -> Option<ServiceEndpoint> {
        Some(ServiceEndpoint {
            url: Some("https://dc.company.local".to_string()),
            api_url: None,
            token: zeroize::Zeroizing::new("tok".to_string()),
            default_namespace: None,
            openshift_oauth: None,
            allow_process_environment: None,
            username: None,
        })
    }

    fn profile() -> ProfileConfig {
        ProfileConfig {
            jira: endpoint(),
            confluence: None,
            confluence_local: None,
            bitbucket: endpoint(),
            bitbucket_default_reviewers: Vec::new(),
            sonarqube: endpoint(),
            fortify: endpoint(),
            graylog: None,
            openshift: None,
            graylog_environments: Default::default(),
            graylog_default_environment: None,
            openshift_clusters: Default::default(),
            openshift_default_cluster: None,
            jenkins: None,
            release_gate: ReleaseGateConfig::default(),
            graylog_chunks: Default::default(),
            databases: Default::default(),
            default_database: None,
        }
    }

    struct World {
        reviewers: Value,
        conflicted: bool,
        jira_status: &'static str,
        gate: &'static str,
        critical: u64,
        high: u64,
    }

    fn healthy() -> World {
        World {
            reviewers: json!([
                { "user": { "name": "ada" }, "status": "APPROVED", "approved": true },
                { "user": { "name": "linus" }, "status": "APPROVED", "approved": true }
            ]),
            conflicted: false,
            jira_status: "Ready for Release",
            gate: "OK",
            critical: 0,
            high: 3,
        }
    }

    fn mock(world: World) -> (RadarHttp, Arc<std::sync::Mutex<Vec<String>>>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_bg = Arc::clone(&seen);
        let http = RadarHttp::with_mock(Arc::new(move |req| {
            let path = req.url().path().to_string();
            let query = req.url().query().unwrap_or("").to_string();
            seen_bg.lock().unwrap().push(format!("{path}?{query}"));
            let body = if path.ends_with("/pull-requests/7/merge") {
                json!({ "canMerge": !world.conflicted, "conflicted": world.conflicted, "vetoes": [] })
            } else if path.ends_with("/pull-requests/7") {
                json!({
                    "id": 7,
                    "title": "PROJ-123: retry payments",
                    "state": "OPEN",
                    "fromRef": { "displayId": "feature/PROJ-123" },
                    "toRef": { "displayId": "main" },
                    "reviewers": world.reviewers
                })
            } else if path.contains("/issue/") {
                let key = path.rsplit('/').next().unwrap();
                json!({ "key": key, "fields": { "status": { "name": world.jira_status }, "summary": "Retry" } })
            } else if path.contains("/qualitygates/project_status") {
                json!({ "projectStatus": { "status": world.gate, "conditions": [
                    { "status": if world.gate == "OK" { "OK" } else { "ERROR" }, "metricKey": "new_coverage", "actualValue": "61.0", "errorThreshold": "80" }
                ] } })
            } else if path.contains("/measures/component") {
                json!({ "component": { "measures": [] } })
            } else if path.contains("/issues") {
                let count = if query.contains("critical") {
                    world.critical
                } else {
                    world.high
                };
                json!({ "data": [], "count": count })
            } else {
                return (404, "{}".to_string());
            };
            (200, body.to_string())
        }));
        (http, seen)
    }

    fn opts() -> ReleaseCheckOptions {
        ReleaseCheckOptions {
            project: "CORE".into(),
            repo: "pay".into(),
            pr_id: 7,
            sonar_project: Some("payment-service".into()),
            fortify_version: Some("88".into()),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn all_checks_passing_gives_go() {
        let (http, seen) = mock(healthy());
        let report = release_check(&http, &profile(), &opts()).await;
        assert_eq!(report["verdict"], "GO", "{report:#}");
        assert_eq!(report["checks"]["jira"]["data"]["key"], "PROJ-123");
        assert_eq!(report["checks"]["bitbucket"]["data"]["approvals"], 2);
        assert!(report["blocking"].as_array().unwrap().is_empty());
        // High sayısı kural tanımlı değilse sorgulanmaz.
        let seen = seen.lock().unwrap();
        assert_eq!(seen.iter().filter(|p| p.contains("/issues")).count(), 1);
        let text = render_text(&report);
        assert!(text.contains("[JIRA     ] PASS"));
        assert!(text.ends_with("VERDICT: GO\n"), "{text}");
    }

    #[tokio::test]
    async fn every_failing_rule_is_reported() {
        let (http, _) = mock(World {
            reviewers: json!([
                { "user": { "name": "ada" }, "status": "APPROVED" },
                { "user": { "name": "linus" }, "status": "NEEDS_WORK" }
            ]),
            conflicted: true,
            jira_status: "In Progress",
            gate: "ERROR",
            critical: 1,
            high: 5,
        });
        let mut o = opts();
        o.max_fortify_high = Some(2);
        let report = release_check(&http, &profile(), &o).await;
        assert_eq!(report["verdict"], "NO-GO");
        assert_eq!(
            report["blocking"],
            json!(["jira", "bitbucket", "sonarqube", "fortify"])
        );
        let bb = report["checks"]["bitbucket"]["reasons"].to_string();
        assert!(bb.contains("1/2") && bb.contains("linus") && bb.contains("conflict"));
        assert!(report["checks"]["sonarqube"]["reasons"]
            .to_string()
            .contains("new_coverage"));
        assert_eq!(report["checks"]["fortify"]["data"]["high"], 5);
        let text = render_text(&report);
        assert!(text.contains("FAIL") && text.ends_with("VERDICT: NO-GO\n"));
    }

    #[tokio::test]
    async fn skipped_checks_only_block_in_strict_mode() {
        let (http, _) = mock(healthy());
        let mut o = opts();
        o.sonar_project = None;
        o.fortify_version = None;
        let report = release_check(&http, &profile(), &o).await;
        assert_eq!(report["verdict"], "GO");
        assert_eq!(report["skipped"], json!(["sonarqube", "fortify"]));
        assert!(render_text(&report).contains("2 kontrol atlandı"));

        o.strict = true;
        let report = release_check(&http, &profile(), &o).await;
        assert_eq!(report["verdict"], "NO-GO");
        assert_eq!(report["blocking"], json!(["sonarqube", "fortify"]));
    }

    #[tokio::test]
    async fn service_errors_fail_closed() {
        let http = RadarHttp::with_mock(Arc::new(|_| (503, "{}".to_string())));
        let report = release_check(&http, &profile(), &opts()).await;
        assert_eq!(report["verdict"], "NO-GO");
        assert_eq!(report["checks"]["bitbucket"]["status"], "error");
        assert_eq!(report["checks"]["sonarqube"]["status"], "error");
        // PR okunamadığı için Jira anahtarı da çıkarılamaz.
        assert_eq!(report["checks"]["jira"]["status"], "fail");
    }

    #[tokio::test]
    async fn options_and_profile_rules_are_merged() {
        let (http, seen) = mock(healthy());
        let mut p = profile();
        p.release_gate.min_pr_approvals = 3;
        p.release_gate.jira_statuses = vec!["Done".into()];
        let mut o = opts();
        o.issue_key = Some("OPS-9".into());
        let report = release_check(&http, &p, &o).await;
        assert_eq!(report["rules"]["min_pr_approvals"], 3);
        assert_eq!(report["checks"]["jira"]["data"]["key"], "OPS-9");
        assert_eq!(report["blocking"], json!(["jira", "bitbucket"]));
        assert!(seen
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.contains("/issue/OPS-9")));

        o.min_approvals = Some(1);
        o.jira_statuses = Some(vec!["ready for release".into()]);
        let report = release_check(&http, &p, &o).await;
        assert_eq!(report["verdict"], "GO", "{report:#}");
    }

    #[test]
    fn issue_key_falls_back_to_branch_name() {
        let pr = json!({ "title": "Retry payments", "fromRef": { "displayId": "feature/PAY-42-retry" } });
        assert_eq!(issue_key_from_pr(&pr).as_deref(), Some("PAY-42"));
        let pr = json!({ "title": "no key", "fromRef": { "displayId": "main" } });
        assert_eq!(issue_key_from_pr(&pr), None);
    }

    #[test]
    fn draft_and_merged_prs_fail() {
        let pr = json!({ "state": "MERGED", "draft": true, "reviewers": [] });
        let out = evaluate_pull_request(&pr, &json!({}), 0);
        assert_eq!(out["status"], "fail");
        assert_eq!(out["reasons"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn mcp_args_are_parsed_and_validated() {
        let o = ReleaseCheckOptions::from_mcp_args(&json!({
            "project": "CORE", "repo": "pay", "pr": 7,
            "min_approvals": 1, "jira_statuses": ["Done"], "max_fortify_high": 0, "strict": true
        }))
        .unwrap();
        assert_eq!(o.min_approvals, Some(1));
        assert_eq!(o.max_fortify_high, Some(0));
        assert!(o.strict);
        assert!(
            ReleaseCheckOptions::from_mcp_args(&json!({"project":"CORE","repo":"pay"})).is_err()
        );
        assert!(ReleaseCheckOptions::from_mcp_args(
            &json!({"project":"CORE","repo":"pay","pr":7,"max_fortify_critical":-1})
        )
        .is_err());
    }
}
