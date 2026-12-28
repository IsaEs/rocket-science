//! Jira-centered analysis and development preparation. TED stores structured local
//! drafts and explicit approvals; it does not call a model or transition Jira.
use crate::work::{AgentSession, Store, Work, next_id, now};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnalysisStage {
    Analysis,
    Development,
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct AnalysisSession {
    pub stage: AnalysisStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_record_id: Option<String>,
    /// Process launch accepted, not proof Claude has saved the conversation.
    #[serde(default)]
    pub launched: bool,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct AnalysisDraft {
    pub problem: String,
    pub requirements: String,
    pub assumptions: String,
    pub acceptance_criteria: String,
    pub open_questions: String,
    pub decisions_risks: String,
}

impl AnalysisDraft {
    fn fields(&self) -> [(&'static str, &str); 6] {
        [
            ("Amaç / problem", &self.problem),
            ("Gereksinimler / iş kuralları", &self.requirements),
            ("Varsayımlar", &self.assumptions),
            ("Kabul kriterleri", &self.acceptance_criteria),
            ("Açık sorular", &self.open_questions),
            ("Kararlar / riskler", &self.decisions_risks),
        ]
    }

    fn validate(&self) -> Result<()> {
        let mut total = 0;
        for (label, text) in self.fields() {
            if text.len() > 12_000 || !safe_text(text) {
                bail!("{label}: en fazla 12000 bayt ve yalnız normal metin");
            }
            total += text.len();
        }
        if total > 40_000 {
            bail!("Analiz toplamı en fazla 40000 bayt olabilir");
        }
        Ok(())
    }

    fn required_complete(&self) -> bool {
        [&self.problem, &self.requirements, &self.acceptance_criteria]
            .iter()
            .all(|s| !s.trim().is_empty())
    }
}

fn safe_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct AnalysisApproval {
    pub revision: u64,
    pub reviewed_at: String,
    /// Exact approved version, retained when a subsequent draft is edited.
    pub draft: AnalysisDraft,
    pub accepted_questions: bool,
    pub question_reason: String,
}

#[derive(Debug, Serialize, Deserialize, Clone, Default, PartialEq, Eq)]
pub struct AnalysisState {
    pub revision: u64,
    pub draft: AnalysisDraft,
    pub updated_at: Option<String>,
    pub approval: Option<AnalysisApproval>,
}

impl AnalysisState {
    /// Approval is valid only for the exact current draft, including its revision.
    pub fn ready(&self) -> bool {
        self.draft.required_complete()
            && self.approval.as_ref().is_some_and(|a| {
                a.revision == self.revision
                    && a.draft == self.draft
                    && (self.draft.open_questions.trim().is_empty()
                        || a.accepted_questions && !a.question_reason.trim().is_empty())
            })
    }
}

fn session_for(w: &Work, stage: AnalysisStage) -> Option<&AgentSession> {
    w.sessions.iter().find(|s| {
        s.analysis_session
            .as_ref()
            .is_some_and(|m| m.stage == stage)
    })
}

fn new_session(
    w: &mut Work,
    cwd: &Path,
    stage: AnalysisStage,
    source_record_id: Option<String>,
    provider: crate::workspace::CliProvider,
) -> String {
    let id = next_id("s", w.sessions.iter().map(|s| s.id.clone()));
    let external_id = loop {
        let uuid = crate::agent_run::new_uuid();
        if !w
            .sessions
            .iter()
            .any(|s| s.external_id.eq_ignore_ascii_case(&uuid))
        {
            break uuid;
        }
    };
    w.sessions.push(AgentSession {
        id: id.clone(),
        agent: provider.name().into(),
        external_id,
        url: String::new(),
        package: String::new(),
        started_at: now(),
        ended_at: None,
        note: String::new(),
        cwd: Some(cwd.to_path_buf()),
        repo: String::new(),
        branch: String::new(),
        checkpoint: String::new(),
        next_action: String::new(),
        last_seen_at: Some(now()),
        run_id: None,
        handoff: None,
        cli_prepared: None,
        analysis_session: Some(AnalysisSession {
            stage,
            source_record_id,
            launched: false,
        }),
    });
    id
}

fn exact_dir(cwd: &Path) -> Result<()> {
    if !cwd.is_absolute() || !cwd.is_dir() {
        bail!("Mevcut mutlak yerel çalışma dizini gerekli");
    }
    Ok(())
}

fn same_dir(original: &Path, candidate: &Path) -> bool {
    original == candidate
        || original
            .canonicalize()
            .ok()
            .zip(candidate.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

pub(crate) fn analysis_prompt(key: &str, revision: u64) -> String {
    format!(
        "Bu TED Jira işi {key} için interaktif analiz görüşmesini şimdi başlat. Türkçe, kısa ve somut ilerle: önce mevcut Jira/yerel bağlamı özetle, sonra bana en önemli eksik gereksinimi sor ve cevabımı bekle. Formu benim doldurmamı bekleme. Her cevabımdan sonra iş kuralları, amaç, varsayımlar, ölçülebilir kabul kriterleri, açık sorular ve karar/riskleri birlikte netleştir; varsayımları gerçeklerden ayır, uydurma. TED MCP mevcut ve izinliyse ted_workspace_work_get ile yerel plan/notları, gerekli olduğunda ted_workspace_work_context ile Jira bağlamını oku; ted_workspace_analysis_get ile güncel revizyonu al ve her anlamlı değişiklikte ted_workspace_analysis_save (expected_revision) ile tüm yapılandırılmış taslağı güncelle. Diğer alanları koru, revizyon çakışırsa tekrar oku ve çözmek için bana sor. Şu anki TED revizyonu {revision}; önce güncel revizyonu kontrol et. {baseline} MCP erişimi yoksa veya kurum politikası engelliyorsa bunu aşmaya çalışma; bana aynı altı alanın güncel metnini ver, TED formuna elle kaydedebilirim. Analiz aşamasında kod değişikliği, PR, deploy veya Jira geçişi yapma. Development'a ancak TED'de benim açık inceleme/onayımdan sonra geç.",
        baseline = crate::workspace::LIVE_BASELINE_RULE
    )
}

/// Fixed rules for starting development: one development sub-task, one worktree and one
/// branch per microservice, based on that service's live version. Generic on purpose:
/// service names, issue types and hosts come from the user's config and Jira.
const DEVELOPMENT_RULES_TEMPLATE: &str = "Development başlangıç kuralları (sırayla uygula):\n\
1. Etkilenen microservisleri analizden/Jira bağlamından çıkar ve listeyi bana göster; emin değilsen sor. TED paket listesindeki repo, Pist'teki tam servis/kütüphane adı olmalı; benzer isim veya depo slug'ından eşleme tahmin etme. Yalnız planlama kayıtları (repo, alt görev ve branch üçü de boş; planning_only_packages) development hedefi değildir; onlar için Jira alt görevi, worktree, branch, build veya oturum açma.\n\
2. Her development microservisi için ayrı ve benzersiz alt görev (sub-task) ve tam kayıtlı branch olmalı. Story altındaki mevcut alt görevleri `radar jira subtasks {KEY}` ile oku; hangi alt görevin hangi servise ait olduğu belirsizse bana sor. Var olan ama TED'de kayıtlı olmayan alt görevi yeniden oluşturma veya work.json düzenleme; güvenli eşleme yoksa dur. Eksik servis için yerel paket hazırlama ve `ted work subtasks {KEY} --package <paket-id>` önizlemesi mümkündür; alt görevi ben açıkça onaylamadan --approve ile OLUŞTURMA; onayım gelince aynı paketleri ve güncel Jira alt görevlerini tekrar doğrula. Değişiklik/çakışma varsa yeni önizleme göster ve tekrar onay al.\n\
3. Her servisin ve hedef ortamın canlı sürüm kaydını yukarıdaki salt okunur MCP ile veya izinli `radar live list` ile oku (ortak LIVE_VERSIONS_FILE, varsayılan ~/.live-versions.toml). Kesin kayıt anahtarı eksik/belirsizse bana sor; varsayılan branch'e düşme.\n\
4. Her worktree/çalıştırma/build öncesinde `ted_workspace_work_get` ve `ted_workspace_analysis_get` yeniden oku. MCP yoksa `ted work show {KEY}` ile paket/digest oku ve TED arayüzünde benim güncel development onayını doğrulamamı iste. Gördüğün package_binding_digest aşağıdaki onaylı digest ile birebir aynı, analysis_get ready=true (veya kullanıcı tarafından güncel TED onayı doğrulanmış) ve package_bindings_need_review=false olmalı. Güncel paketten benzersiz id, kayıtlı child, tam servis ve branch seç; aynı servis/alt görev için birden çok belirsiz paket, boş/yanlış alan, digest veya branch değişikliği varsa hiçbir Git/Pist eylemi yapma, bana sor ve yeni onaylı yönergeyi al. Branch değişecekse önce güncel digest, paket id, eski/yeni branch, child ve servisi bana göster. Yalnız açık onayımı aldıktan sonra ayrı işlem olarak `ted work package set {KEY} <paket-id> --branch <yeni-ad> --expected-binding <güncel-digest> --expected-subtask <kayıtlı-child> --expected-repo <tam-servis> --confirm-binding` (MCP package_set aynı alanlar, confirm_binding:true) kullan; child anahtarı branch'te tam token olmalı. Eski analiz onayı korunur, development bloke olur. Yeni digest ve tüm paket bağlarını bana tekrar göster; benim ayrı açık onayımı almadan `ted work package review {KEY} --expected-binding <yeni-digest> --confirm-binding` veya MCP package_review çağırma. Onayı kendin varsayma; onaylandıktan sonra analysis_get'teki yeni yönergeyi oku. Sadece bayrak kullanmak insan onayı kanıtı değildir.\n\
5. Her alt görev kendi worktree'sinde çalışır. Önce mevcut branch/worktree durumunu kontrol et. Bu alt göreve ait mevcut çalışma varsa repo, branch ve dizini doğrula; mevcut HEAD ve yerel değişiklikleri koruyarak devam et, yeniden oluşturma veya canlı SHA’ya eşitleme. Gerçekten yeni çalışma için servisin doğru klonunda izinli `git fetch` başarılı olduktan sonra seçilen tam ref’i tekil commit SHA’sına çöz ve bildir. Worktree’yi yalnız bu sabit SHA’dan, katı modla aç; Pist profili ÜST hikâyenin anahtarıdır, alt görevin branch’i açıkça verilir: `pist worktree {KEY} <servis> --from <tam-commit-SHA> --origin-url <aşağıdaki listedeki servisin beklenen origin URL’si> --branch <paketteki branch>` (URL birebir eşleşmeli; fallback yok, fetch/ref hatasında hata verir; kendin git branch veya git worktree ile açma). Geleneksel ebeveyn klasöründeki mevcut iş ancak doğru canlı SHA'dan türemiş, doğru repo ve tam branch doğrulanmışsa aynı katı komutla benim açık onayımdan sonra bağlanabilir; otomatik benimseme/adopt yok. Farklı yerdeki geçerli eski worktree için kullanıcıya tam path/branch ile [worktree.legacy.<profil>.<servis>] ayarını incelet; kendin ayarı değiştirme, legacy ile bağlı kayıt çelişiyorsa dur. Eski düzende alt görev anahtarıyla açılmış bir worktree (.worktrees/<ALT-GÖREV-KEY>/<servis>) varsa taşıma, silme, reset veya yeniden oluşturma yapma; durumu bildir, taşımayı yalnız ben kendim `pist worktree-move <ALT-GÖREV-KEY> {KEY} <servis> --branch <ad> --confirm-no-resumable-session` ile yaparım, sen çalıştırma (MCP’de bu araç yoktur). Bağlama/taşıma öncesinde work_get/oturum kayıtlarında saklanmış cwd (özgün ve kanonik) üzerinden eski klasörü kullanan devam ettirilebilir oturumları kontrol et; varsa veya belirsizse işlemi ertele, oturum kayıtlarını yeniden yazma. Yeni oluşturulan worktree için dönen repo, dizin ve branch ile HEAD'i doğrula; yeni HEAD bildirilen SHA ile aynı değilse dur ve bana sor, otomatik reset/rebase yapma. Mevcut işin ileri HEAD'ini geri alma.\n\
6. Pist ayarında gerçekten [services] altında kayıtlı çalıştırılabilir servisi seç; yalnız [libs] altında tanımlı kütüphanenin katı worktree hazırlığı mümkündür, ama kütüphane doğrudan start hedefi değildir. Seçtiğin tek development paketinin servisini Pist ile çalıştırırken/derlerken her defasında güncel tam branch'i açıkça beklenen olarak ver: `pist start {KEY} <servis> --expect <servis>=<paketteki branch>` veya Pist MCP start profile={KEY}, services=[tam-servis], expect={tam-servis:tam-branch}. Beklenen branch'in bağlı/legacy kayıtla uyuşması gerekir; kayıt eksik/okunamaz/farklıysa dur, fallback veya boş expect kullanma; birden fazla servisi otomatik başlatma. TED bu komutu çalıştırmaz, Pist yerel kayıtları denetler; GUI'deki yerel branch kaydı TED'in güncel paket onayının kanıtı değildir. Kapsamındaki servisi geliştir/test et ve sonucu branch'e dokunmadan `ted work package set` ile yerel not/durum olarak kaydet. PR/merge, deploy ve Jira geçişini ayrıca istemedikçe yapma.\n\
Bu komutlar (radar, ted, pist) veya MCP erişilemezse yetkiyi aşmaya çalışma; hangi adımın yapılamadığını söyle.\n";

fn valid_pist_service(service: &str) -> bool {
    !service.is_empty()
        && !service.starts_with(['.', '-'])
        && service
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// One line per package with its sub-task, service and task branch, plus explicit flags where a
/// choice would otherwise need a guess (no heuristic: the user decides).
fn package_lines(packages: &[crate::work::Package]) -> String {
    let mut out = String::from("Paket listesi (alt görev → servis → branch):\n");
    let mut per_service = std::collections::BTreeMap::<&str, usize>::new();
    for p in packages.iter().filter(|p| !p.repo.is_empty()) {
        *per_service.entry(p.repo.as_str()).or_default() += 1;
    }
    for p in packages {
        if p.is_planning_only() {
            out.push_str(&format!("- {} | yalnız planlama (çalıştırılmaz)\n", p.id));
            continue;
        }
        let task = if p.subtask.is_empty() {
            "alt görev yok"
        } else {
            p.subtask.as_str()
        };
        let repo = if p.repo.is_empty() {
            "servis belirsiz"
        } else if valid_pist_service(&p.repo) {
            p.repo.as_str()
        } else {
            "servis kimliği Pist biçiminde değil; kullanıcıya sor"
        };
        let branch = if p.branch.is_empty() {
            "branch bağlanmamış"
        } else {
            p.branch.as_str()
        };
        let flag = match per_service.get(p.repo.as_str()) {
            Some(n) if *n > 1 && !p.repo.is_empty() => {
                " — UYARI: aynı serviste birden fazla paket var; hangisi olduğunu seçme, bana sor"
            }
            _ => "",
        };
        out.push_str(&format!("- {} | {task} | {repo} | {branch}{flag}\n", p.id));
    }
    out.push('\n');
    out
}

/// Generated command *hints*, not an execution adapter or permission proof.
/// Only current ready work with complete unique locally recorded bindings
/// yields the explicit profile/service/branch pair. SHA and origin still need
/// independent read-only validation by the caller before any prepare.
fn managed_pist_hints(work: &Work) -> String {
    let mut out = String::new();
    if !work.development_ready() || !crate::radar_bridge::valid_issue_key(&work.key) {
        return out;
    }
    for package in &work.packages {
        if !work.package_target_ready(&package.id) {
            continue;
        }
        let service = &package.repo;
        // Same lexical constraints as Pist's name parser; a repo slug or URL
        // is never converted into an assumed local service name.
        if !valid_pist_service(service) {
            out.push_str(&format!(
                "{}: Pist servis adı doğrulanamıyor; bana sor, komut yok.\n",
                package.id
            ));
            continue;
        }
        let branch = &package.branch;
        out.push_str(&format!(
            "{} / {} için yalnız güncel onay tekrar doğrulanınca komut örneği (SHA/origin yer tutucu, otomatik çalışmaz):\n  pist worktree {} {} --from <tam-commit-SHA> --origin-url <onaylı-origin-URL> --branch {}\n  Yalnız ayarlı çalıştırılabilir [services] girdisi için start (library-only [libs] için doğrudan start yok):\n  pist start {} {} --expect {}={}\n",
            package.id, package.subtask, work.key, service, branch, work.key, service, service, branch
        ));
        let prepare = json!({"profile":work.key,"services":[service],"from":"<tam-commit-SHA>","origin_url":"<onaylı-origin-URL>","branch":branch});
        let start = json!({"profile":work.key,"services":[service],"expect":{(service):branch}});
        out.push_str(&format!("  Pist MCP worktree argümanları (yer tutucuları doğrula): {prepare}\n  Aşağıdaki MCP start da yalnız ayarlı [services] girdisi için; [libs] için çağırma.\n  Pist MCP start argümanları: {start}\n"));
    }
    out.push('\n');
    out
}

fn development_prompt(
    key: &str,
    approval: &AnalysisApproval,
    origins: &str,
    work: &Work,
) -> String {
    let rules = DEVELOPMENT_RULES_TEMPLATE.replace("{KEY}", key);
    let mut prompt = format!(
        "Jira işi {key} için TED'de onayladığım analiz r{} sürümüne göre development'a geç. Aynı yerel çalışma dizinindeyiz. Bu TED iş klasörü ise önce ilgili kod deposunu iş bağlamından/config’ten doğrula; belirsizse sor, yanlış depoda işlem yapma. Önce mevcut Git durumunu doğrula. {baseline} TED MCP varsa ted_workspace_analysis_get ile güncel onaylı sürümü kontrol et. Revizyon onayı geçersizleştiyse dur ve bana sor. Aşağıdaki kapsam/kriterleri baz al, varsayımları ve açık soruların kabul gerekçesini göz önünde tut. Kapsam dışı değişiklik, PR/merge, deploy veya Jira geçişini ayrıca açıkça istemedikçe yapma. Test ve ilerleme sonuçlarını rapor et.\n\n{rules}\nOnaylanan analiz (r{}):\n",
        approval.revision,
        approval.revision,
        baseline = crate::workspace::LIVE_BASELINE_RULE
    );
    prompt.push_str(&format!(
        "Onaylı paket bağ digest'i: {}\n\n",
        work.package_binding_digest()
    ));
    if !work.packages.is_empty() {
        prompt.push_str(&package_lines(&work.packages));
        prompt.push_str(&managed_pist_hints(work));
    }
    if origins.is_empty() {
        prompt.push_str("Beklenen origin URL’leri TED ayarında yok (agent.repos); `--origin-url` değerini bana sor, tahmin etme.\n\n");
    } else {
        prompt.push_str("`--origin-url` için TED’in bildirdiği beklenen origin URL’leri (kimlik bilgisi içermez; bu servis listede yoksa bana sor):\n");
        prompt.push_str(origins);
        prompt.push('\n');
    }
    for (label, text) in approval.draft.fields() {
        prompt.push_str(label);
        prompt.push_str(":\n");
        prompt.push_str(text);
        prompt.push_str("\n\n");
    }
    if approval.accepted_questions {
        prompt.push_str("Açık sorularla devam etme gerekçesi:\n");
        prompt.push_str(&approval.question_reason);
    }
    prompt
}

impl Store {
    /// Local read-only; no Jira request, provider transcript or model call.
    pub fn analysis_get(&self, key: &str) -> Result<Value> {
        let w = self.load(key)?;
        if w.key != key {
            bail!("İş kaydı beklenen hikâye anahtarıyla uyuşmuyor");
        }
        let state = w.analysis.clone().unwrap_or_default();
        Ok(json!({
            "analysis": state,
            "ready": w.development_ready(),
            "package_binding_digest":w.package_binding_digest(),
            "package_bindings_need_review":w.package_bindings_need_review(),
            "planning_only_packages":w.planning_only_package_ids(),
            "analysis_session":session_for(&w,AnalysisStage::Analysis),
            "development_session":session_for(&w,AnalysisStage::Development),
            "analysis_prompt":analysis_prompt(key,state.revision),
            "development_prompt":state.approval.as_ref().filter(|_|w.development_ready()).map(|a|development_prompt(key,a,&self.origin_hints,&w)),
        }))
    }

    /// Explicit directory, then configured project root, then unique prior work directory or request folder.
    pub(crate) fn resolve_session_cwd(
        &self,
        key: &str,
        w: &Work,
        requested: Option<&Path>,
    ) -> Result<PathBuf> {
        let cwd = if let Some(path) = requested {
            path.to_path_buf()
        } else if let Some(root) = &self.session_root {
            if !root.is_absolute() || root.parent().is_none() || !root.is_dir() {
                bail!(
                    "agent.session_root: mevcut, tam bir proje kökü dizini seçin; disk kökü kullanılamaz"
                );
            }
            root.clone()
        } else {
            let mut candidates: Vec<&Path> = Vec::new();
            for path in w.sessions.iter().filter_map(|s| s.cwd.as_deref()) {
                if path.is_absolute()
                    && path.is_dir()
                    && !candidates.iter().any(|p| same_dir(p, path))
                {
                    candidates.push(path);
                }
            }
            if candidates.len() == 1 {
                candidates[0].to_path_buf()
            } else {
                let directory = self.dir(key)?.join("request");
                std::fs::create_dir_all(&directory)?;
                directory
            }
        };
        exact_dir(&cwd)?;
        Ok(cwd)
    }

    /// Reserve one analysis UUID without launching a process. Repeated starts in
    /// the same original directory reuse it rather than create more sessions.
    pub fn analysis_start(&self, key: &str, cwd: &Path) -> Result<(Work, String)> {
        self.analysis_start_resolved(key, Some(cwd))
    }

    /// Existing analysis always retains its original cwd. For a new analysis,
    /// reuse a unique live session directory; otherwise use the same issue-scoped
    /// request directory as the standard work launcher, never guess a repository.
    pub fn analysis_start_resolved(
        &self,
        key: &str,
        requested: Option<&Path>,
    ) -> Result<(Work, String)> {
        self.analysis_start_provider(key, requested, None)
    }

    pub fn analysis_start_provider(
        &self,
        key: &str,
        requested: Option<&Path>,
        provider: Option<crate::workspace::CliProvider>,
    ) -> Result<(Work, String)> {
        if let Some(path) = requested {
            exact_dir(path)?;
        }
        let _lock = self.lock(key)?;
        let mut w = self.load(key)?;
        if let Some(old) = session_for(&w, AnalysisStage::Analysis) {
            let original = old
                .cwd
                .as_deref()
                .context("Analiz oturumunun dizini kayıtlı değil")?;
            exact_dir(original)?;
            if provider.is_some_and(|p| crate::workspace::CliProvider::for_session(old) != Some(p))
            {
                bail!("Mevcut analiz sağlayıcısı değiştirilemez; önceki kayıt korunuyor");
            }
            if requested.is_some_and(|path| !same_dir(original, path)) {
                bail!("Bu işin analiz oturumu başka bir özgün dizine bağlı");
            }
            return Ok((w.clone(), old.id.clone()));
        }
        let cwd = self.resolve_session_cwd(key, &w, requested)?;
        let id = new_session(
            &mut w,
            &cwd,
            AnalysisStage::Analysis,
            None,
            provider.unwrap_or_default(),
        );
        w.analysis.get_or_insert_with(AnalysisState::default);
        self.save(&w)?;
        self.log(
            key,
            "analysis",
            &format!("Analiz oturumu {id} hazırlandı; Jira değişmedi"),
        );
        Ok((w, id))
    }

    /// Optimistic draft write: an agent with a stale revision cannot overwrite
    /// the user's newer edits. Any material edit invalidates the current review.
    pub fn analysis_save(
        &self,
        key: &str,
        expected_revision: u64,
        draft: AnalysisDraft,
    ) -> Result<Work> {
        draft.validate()?;
        let _lock = self.lock(key)?;
        let mut w = self.load(key)?;
        let state = w.analysis.get_or_insert_with(AnalysisState::default);
        if state.revision != expected_revision {
            bail!(
                "Analiz revizyonu değişti; son r{} kaydını yeniden okuyun",
                state.revision
            );
        }
        if state.draft == draft {
            return Ok(w);
        }
        let previously_ready = state.ready();
        state.revision = state
            .revision
            .checked_add(1)
            .context("Revizyon sınırı aşıldı")?;
        state.draft = draft;
        state.updated_at = Some(now());
        let revision = state.revision;
        self.save(&w)?;
        self.log(
            key,
            "analysis",
            &format!(
                "Analiz r{revision} kaydedildi{}",
                if previously_ready {
                    "; development onayı yeniden gerekli"
                } else {
                    ""
                }
            ),
        );
        Ok(w)
    }

    /// Review the exact revision and prepare a linked development session in the
    /// original analysis working directory. Never launch processes or change Jira.
    pub fn analysis_approve(
        &self,
        key: &str,
        expected_revision: u64,
        confirmed: bool,
        accept_questions: bool,
        reason: &str,
    ) -> Result<(Work, String)> {
        self.analysis_approve_provider(
            key,
            expected_revision,
            confirmed,
            accept_questions,
            reason,
            None,
        )
    }
    pub fn analysis_approve_provider(
        &self,
        key: &str,
        expected_revision: u64,
        confirmed: bool,
        accept_questions: bool,
        reason: &str,
        provider: Option<crate::workspace::CliProvider>,
    ) -> Result<(Work, String)> {
        if !confirmed {
            bail!("Development'a geçmek için açık kullanıcı onayı gerekli");
        }
        if reason.len() > 4000 || !safe_text(reason) {
            bail!("Açık soru gerekçesi en fazla 4000 bayt normal metin olmalı");
        }
        let _lock = self.lock(key)?;
        let mut w = self.load(key)?;
        let state = w
            .analysis
            .as_ref()
            .context("Önce analiz taslağını hazırlayın")?;
        if state.revision != expected_revision {
            bail!(
                "Analiz revizyonu değişti; son r{} kaydını inceleyin",
                state.revision
            );
        }
        state.draft.validate()?;
        if !state.draft.required_complete() {
            bail!("Amaç, gereksinimler ve kabul kriterleri doldurulmalı");
        }
        let has_questions = !state.draft.open_questions.trim().is_empty();
        if has_questions && (!accept_questions || reason.trim().is_empty()) {
            bail!("Açık soruları çözün veya devam etme gerekçesiyle açıkça kabul edin");
        }
        let source =
            session_for(&w, AnalysisStage::Analysis).context("Önce analiz oturumunu hazırlayın")?;
        let cwd: PathBuf = source
            .cwd
            .clone()
            .context("Analiz oturumunun özgün dizini kayıtlı değil")?;
        exact_dir(&cwd)?;
        let source_id = source.id.clone();
        let source_provider = crate::workspace::CliProvider::for_session(source)
            .context("Analiz sağlayıcısı bilinmiyor")?;
        if let Some(existing) = session_for(&w, AnalysisStage::Development) {
            if provider
                .is_some_and(|p| crate::workspace::CliProvider::for_session(existing) != Some(p))
            {
                bail!("Mevcut development sağlayıcısı değiştirilemez; eski kayıt korunuyor");
            }
            if existing.cwd.as_deref() != Some(&cwd)
                || existing
                    .analysis_session
                    .as_ref()
                    .and_then(|m| m.source_record_id.as_ref())
                    != Some(&source_id)
            {
                bail!("Development kaydı özgün analiz diziniyle uyuşmuyor");
            }
            if state.ready() {
                if has_questions
                    && state
                        .approval
                        .as_ref()
                        .is_some_and(|a| a.question_reason != reason.trim())
                {
                    bail!("Bu revizyon zaten onaylandı; yeni gerekçe için analizi güncelleyin");
                }
                return Ok((w.clone(), existing.id.clone()));
            }
        }
        let approval = AnalysisApproval {
            revision: state.revision,
            reviewed_at: now(),
            draft: state.draft.clone(),
            accepted_questions: has_questions,
            question_reason: if has_questions {
                reason.trim().into()
            } else {
                String::new()
            },
        };
        let revision = approval.revision;
        let id = if let Some(existing) = session_for(&w, AnalysisStage::Development) {
            existing.id.clone()
        } else {
            new_session(
                &mut w,
                &cwd,
                AnalysisStage::Development,
                Some(source_id),
                provider.unwrap_or(source_provider),
            )
        };
        w.analysis.as_mut().unwrap().approval = Some(approval);
        self.save(&w)?;
        self.log(key,"analysis",&format!("Analiz r{revision} kullanıcı tarafından onaylandı; development oturumu {id} hazır{}",if has_questions{" (açık sorular gerekçeli kabul edildi)"}else{""}));
        Ok((w, id))
    }

    pub fn analysis_launch_state(
        &self,
        key: &str,
        id: &str,
        uuid: &str,
        launched: bool,
    ) -> Result<()> {
        let _lock = self.lock(key)?;
        let mut w = self.load(key)?;
        let s = w
            .sessions
            .iter_mut()
            .find(|s| {
                s.id == id
                    && s.external_id == uuid
                    && crate::workspace::CliProvider::for_session(s).is_some()
            })
            .context("Analiz/development kaydı bulunamadı")?;
        let metadata = s
            .analysis_session
            .as_mut()
            .context("Bu oturum analiz/development kaydı değil")?;
        if metadata.launched == launched {
            return Ok(());
        }
        metadata.launched = launched;
        s.last_seen_at = Some(now());
        self.save(&w)?;
        self.log(
            key,
            "session",
            &format!(
                "CLI {id} açılışı {}",
                if launched {
                    "başlatıldı"
                } else {
                    "tekrar hazırlanıyor"
                }
            ),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::{mark_handoff_launched, resume_spec};

    fn draft() -> AnalysisDraft {
        AnalysisDraft {
            problem: "Order status uncertainty".into(),
            requirements: "Verify before retry; do not duplicate events".into(),
            assumptions: "Lookup is read-only".into(),
            acceptance_criteria: "Timeout followed by confirmed success is not retried".into(),
            open_questions: "Timeout threshold?".into(),
            decisions_risks: "Unknown threshold risks slow reconciliation".into(),
        }
    }

    #[test]
    fn guided_copilot_analysis_and_claude_development_keep_separate_uuids() {
        use crate::workspace::CliProvider;
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path());
        let key = "DEMO-42";
        let (w, id) = store
            .analysis_start_provider(key, None, Some(CliProvider::Copilot))
            .unwrap();
        let uuid = w.sessions[0].external_id.clone();
        let spec = resume_spec(t.path(), key, &id).unwrap();
        assert_eq!(spec.program, "copilot");
        let args = spec.launch_args();
        assert_eq!(args[..3], ["--session-id", &uuid, "--interactive"]);
        assert!(args[3].contains("cevabımı bekle"));
        assert!(args[3].contains("ted_workspace_analysis_save"));
        assert!(args[3].contains("ted_workspace_live_versions"));
        assert!(
            store
                .analysis_start_provider(key, None, Some(CliProvider::Claude))
                .is_err()
        );
        mark_handoff_launched(t.path(), key, &id, &uuid).unwrap();
        let resumed = resume_spec(t.path(), key, &id).unwrap();
        assert_eq!(resumed.launch_args(), vec![format!("--resume={uuid}")]);
        assert!(resumed.initial_prompt.is_none());
        store.analysis_save(key, 0, draft()).unwrap();
        let (w, dev) = store
            .analysis_approve_provider(key, 1, true, true, "Reviewed", Some(CliProvider::Claude))
            .unwrap();
        let ds = w.sessions.iter().find(|r| r.id == dev).unwrap();
        assert_eq!(ds.agent, "Claude");
        assert_ne!(ds.external_id, uuid);
        assert_eq!(ds.cwd, w.sessions[0].cwd);
        assert!(
            resume_spec(t.path(), key, &dev)
                .unwrap()
                .initial_prompt
                .as_deref()
                .unwrap()
                .contains("Onaylı development yönergesini kullanıcı göndermeden")
        );
        assert!(
            store
                .analysis_approve_provider(
                    key,
                    1,
                    true,
                    true,
                    "Reviewed",
                    Some(CliProvider::Copilot)
                )
                .is_err()
        );
        let (_, again) = store
            .analysis_approve(key, 1, true, true, "Reviewed")
            .unwrap();
        assert_eq!(again, dev);
    }

    #[test]
    fn automatic_cwd_uses_standard_request_or_unique_session_and_preserves_analysis() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("configured state");
        let store = Store::new(&root);
        let key = "DEMO-10";
        let request = store.dir(key).unwrap().join("request");
        assert!(!request.exists());
        let (work, id) = store.analysis_start_resolved(key, None).unwrap();
        assert!(request.is_dir());
        assert_eq!(work.sessions[0].cwd.as_deref(), Some(request.as_path()));
        std::fs::write(request.join("TASK.md"), "existing work").unwrap();
        assert_eq!(store.analysis_start_resolved(key, None).unwrap().1, id);
        assert_eq!(
            std::fs::read_to_string(request.join("TASK.md")).unwrap(),
            "existing work"
        );
        assert!(store.analysis_start_resolved("../outside", None).is_err());

        let a = t.path().join("repo a");
        let b = t.path().join("repo b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        store
            .attach_copilot("DEMO-11", "copilot-11", &a, None)
            .unwrap();
        let (work, _) = store.analysis_start_resolved("DEMO-11", None).unwrap();
        assert_eq!(
            work.sessions.last().unwrap().cwd.as_deref(),
            Some(a.as_path())
        );
        assert!(store.analysis_start_resolved("DEMO-11", Some(&b)).is_err());
        store
            .attach_copilot("DEMO-12", "copilot-12a", &a, None)
            .unwrap();
        store
            .attach_copilot("DEMO-12", "copilot-12b", &b, None)
            .unwrap();
        let (work, _) = store.analysis_start_resolved("DEMO-12", None).unwrap();
        assert_eq!(
            work.sessions.last().unwrap().cwd,
            Some(store.dir("DEMO-12").unwrap().join("request"))
        );
        let (work, _) = store.analysis_start_resolved("DEMO-13", Some(&b)).unwrap();
        assert_eq!(
            work.sessions.last().unwrap().cwd.as_deref(),
            Some(b.as_path())
        );
    }

    #[test]
    fn configured_shared_root_applies_only_to_new_sessions() {
        use crate::workspace::CliProvider;
        let t = tempfile::tempdir().unwrap();
        let project = t.path().join("projects with spaces");
        let state = project.join(".ted");
        let tree = project.join(".worktrees").join("feature");
        std::fs::create_dir_all(&tree).unwrap();
        let legacy = Store::new(&state);
        let (old, old_id) = legacy.analysis_start_resolved("DEMO-20", None).unwrap();
        let old_cwd = old.sessions[0].cwd.clone();
        let old_uuid = old.sessions[0].external_id.clone();
        let shared = Store::new(&state).with_session_root(&project);
        let (old_again, id) = shared.analysis_start_resolved("DEMO-20", None).unwrap();
        assert_eq!(id, old_id);
        assert_eq!(old_again.sessions[0].cwd, old_cwd);
        assert_eq!(old_again.sessions[0].external_id, old_uuid);
        for (key, provider) in [
            ("DEMO-21", CliProvider::Claude),
            ("DEMO-22", CliProvider::Copilot),
        ] {
            let (work, _) = shared
                .analysis_start_provider(key, None, Some(provider))
                .unwrap();
            assert_eq!(work.sessions[0].cwd.as_deref(), Some(project.as_path()));
            assert!(!shared.dir(key).unwrap().join("request").exists());
        }
        let (work, _) = shared
            .prepare_cli("DEMO-23", CliProvider::Claude, None)
            .unwrap();
        assert_eq!(work.sessions[0].cwd.as_deref(), Some(project.as_path()));
        let (explicit, _) = shared
            .prepare_cli("DEMO-23", CliProvider::Copilot, Some(&tree))
            .unwrap();
        assert_eq!(
            explicit.sessions.last().unwrap().cwd.as_deref(),
            Some(tree.as_path())
        );
        let missing = Store::new(&state).with_session_root(&project.join("missing"));
        assert!(missing.analysis_start_resolved("DEMO-24", None).is_err());
        assert!(
            missing
                .prepare_cli("DEMO-24", CliProvider::Claude, None)
                .is_err()
        );
        assert!(!project.join("missing").exists());
        // A broken new default cannot break a previously reserved analysis.
        assert_eq!(
            missing.analysis_start_resolved("DEMO-20", None).unwrap().1,
            old_id
        );
    }

    #[test]
    fn package_lines_flag_missing_branches_and_ambiguous_services() {
        let pkg = |id: &str, subtask: &str, repo: &str, branch: &str| crate::work::Package {
            id: id.into(),
            title: id.into(),
            repo: repo.into(),
            branch: branch.into(),
            status: "todo".into(),
            pr_url: String::new(),
            note: String::new(),
            subtask: subtask.into(),
        };
        let text = package_lines(&[
            pkg("p1", "DEMO-11", "svc-a", "feature/DEMO-11"),
            pkg("p2", "DEMO-12", "svc-b", ""),
            pkg("p3", "DEMO-13", "svc-c", "feature/DEMO-13"),
            pkg("p4", "DEMO-14", "svc-c", "feature/DEMO-14"),
        ]);
        assert!(text.contains("- p1 | DEMO-11 | svc-a | feature/DEMO-11\n"));
        assert!(text.contains("- p2 | DEMO-12 | svc-b | branch bağlanmamış\n"));
        assert_eq!(
            text.matches("UYARI: aynı serviste birden fazla paket")
                .count(),
            2
        );
        assert!(
            !text
                .lines()
                .any(|l| l.contains("svc-a") && l.contains("UYARI"))
        );
    }

    #[test]
    fn managed_command_hints_require_exact_ready_package_and_current_digest() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::new(temp.path());
        let key = "DEMO-71";
        store.analysis_start(key, temp.path()).unwrap();
        store.analysis_save(key, 0, draft()).unwrap();
        store
            .add_package(key, "Concrete", "svc-a", "feature/DEMO-72")
            .unwrap();
        store.add_package(key, "Plan", "", "").unwrap();
        let mut work = store.load(key).unwrap();
        work.packages[0].subtask = "DEMO-72".into();
        store.save(&work).unwrap();
        store
            .analysis_approve(key, 1, true, true, "Reviewed")
            .unwrap();
        let info = store.analysis_get(key).unwrap();
        assert_eq!(info["ready"], true);
        let prompt = info["development_prompt"].as_str().unwrap();
        assert!(prompt.contains("pist worktree DEMO-71 svc-a --from <tam-commit-SHA> --origin-url <onaylı-origin-URL> --branch feature/DEMO-72"));
        assert!(prompt.contains("pist start DEMO-71 svc-a --expect svc-a=feature/DEMO-72"));
        assert!(prompt.contains("- p2 | yalnız planlama (çalıştırılmaz)"));
        assert_eq!(prompt.matches("pist start DEMO-71 svc-a").count(), 1);
        let mcp_start = prompt
            .lines()
            .find_map(|l| l.trim().strip_prefix("Pist MCP start argümanları: "))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(mcp_start).unwrap(),
            json!({"profile":"DEMO-71","services":["svc-a"],"expect":{"svc-a":"feature/DEMO-72"}})
        );
        let mcp_prepare = prompt
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("Pist MCP worktree argümanları (yer tutucuları doğrula): ")
            })
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(mcp_prepare).unwrap(),
            json!({"profile":"DEMO-71","services":["svc-a"],"from":"<tam-commit-SHA>","origin_url":"<onaylı-origin-URL>","branch":"feature/DEMO-72"})
        );
        let old = info["package_binding_digest"].as_str().unwrap();
        store
            .set_package_guarded(
                key,
                "p1",
                None,
                None,
                None,
                Some("feature/DEMO-72-new"),
                crate::work::BindingConsent {
                    expected_binding: Some(old),
                    expected_subtask: Some("DEMO-72"),
                    expected_repo: Some("svc-a"),
                    confirm_binding: true,
                },
            )
            .unwrap();
        let changed = store.analysis_get(key).unwrap();
        assert_ne!(changed["package_binding_digest"], old);
        assert_eq!(changed["ready"], false);
        assert!(changed["development_prompt"].is_null());
        assert!(store.review_package_bindings(key, old, true).is_err());
        store
            .review_package_bindings(
                key,
                changed["package_binding_digest"].as_str().unwrap(),
                true,
            )
            .unwrap();
        let new = store.analysis_get(key).unwrap();
        let p = new["development_prompt"].as_str().unwrap();
        assert!(p.contains("pist start DEMO-71 svc-a --expect svc-a=feature/DEMO-72-new"));
        assert!(!p.contains("svc-a=feature/DEMO-72\n"));
        store
            .add_package(key, "Duplicate", "svc-a", "feature/DEMO-73")
            .unwrap();
        let ambiguous = store.analysis_get(key).unwrap();
        assert_eq!(ambiguous["ready"], false);
        assert!(ambiguous["development_prompt"].is_null());
    }

    #[test]
    fn legacy_work_without_binding_fields_loads_and_waits_for_review() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path());
        let dir = store.dir("DEMO-1").unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("work.json"),
            r#"{"key":"DEMO-1","packages":[
              {"id":"p1","title":"plan only","repo":"","branch":"","status":"todo","pr_url":"","note":"","subtask":""},
              {"id":"p2","title":"old","repo":"svc","branch":"","status":"todo","pr_url":"","note":"","subtask":""}]}"#,
        )
        .unwrap();
        let w = store.load("DEMO-1").unwrap();
        assert_eq!(w.packages.len(), 2);
        assert_eq!(w.planning_only_package_ids(), vec!["p1"]);
        assert!(
            w.package_bindings_need_review(),
            "branchless service package needs review"
        );
        assert!(!w.development_ready());
        assert_eq!(store.analysis_get("DEMO-1").unwrap()["ready"], false);
    }

    #[test]
    fn staged_work_preserves_history_and_gates_exact_revision() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let key = "DEMO-1";
        let cwd = root.join("original directory");
        std::fs::create_dir(&cwd).unwrap();
        let store = Store::new(root);
        assert_eq!(store.analysis_get(key).unwrap()["ready"], false);
        assert!(
            !store.dir(key).unwrap().exists(),
            "read-only does not persist"
        );
        store.add_note(key, "old note").unwrap();
        store
            .add_package(key, "Existing work", "repo", "feature/DEMO-11")
            .unwrap();
        // Legacy complete binding fixture: the history/revision assertions below
        // still exercise the old approved workflow without an incomplete child.
        let mut seeded = store.load(key).unwrap();
        seeded.packages[0].subtask = "DEMO-11".into();
        store.save(&seeded).unwrap();
        let (_, copilot) = store
            .attach_copilot(key, "prior-copilot-id", &cwd, None)
            .unwrap();
        let before = store.load(key).unwrap();
        assert!(store.analysis_start(key, Path::new("relative")).is_err());
        let (work, analysis) = store.analysis_start(key, &cwd).unwrap();
        assert_eq!(work.sessions[0], before.sessions[0]);
        assert_eq!(work.packages, before.packages);
        assert_eq!(work.sessions[0].id, copilot);
        assert_eq!(work.analysis.as_ref().unwrap().revision, 0);
        let uuid = work.sessions[1].external_id.clone();
        assert!(crate::workspace::valid_claude_id(&uuid));
        assert_eq!(
            resume_spec(root, key, &analysis).unwrap().args,
            vec!["--session-id", &uuid]
        );
        let (_, again) = store.analysis_start(key, &cwd).unwrap();
        assert_eq!(again, analysis);
        assert!(store.analysis_start(key, root).is_err());
        assert!(mark_handoff_launched(root, key, &analysis, "not-exact").is_err());
        mark_handoff_launched(root, key, &analysis, &uuid).unwrap();
        assert_eq!(
            resume_spec(root, key, &analysis).unwrap().args,
            vec!["--resume", &uuid]
        );
        assert!(
            store
                .handoff_launch_state(key, &analysis, &uuid, false)
                .is_err()
        );
        assert!(store.analysis_approve(key, 0, true, false, "").is_err());
        assert!(
            store
                .analysis_save(
                    key,
                    0,
                    AnalysisDraft {
                        problem: "".into(),
                        ..draft()
                    }
                )
                .is_err()
        );
        let saved = store.analysis_save(key, 0, draft()).unwrap();
        assert_eq!(saved.analysis.unwrap().revision, 1);
        assert!(store.analysis_save(key, 0, draft()).is_err());
        assert!(
            store
                .analysis_approve(key, 0, true, true, "reviewed")
                .is_err()
        );
        assert!(
            store
                .analysis_approve(key, 1, false, true, "reviewed")
                .is_err()
        );
        assert!(
            store
                .analysis_approve(key, 1, true, false, "reason")
                .is_err()
        );
        assert!(store.analysis_approve(key, 1, true, true, " ").is_err());
        assert_eq!(store.load(key).unwrap().sessions.len(), 2);
        assert_eq!(
            store.analysis_get(key).unwrap()["development_prompt"],
            Value::Null
        );
        let (w, dev) = store
            .analysis_approve(key, 1, true, true, "Proceed with agreed default threshold")
            .unwrap();
        assert_eq!(w.sessions.len(), 3);
        assert_eq!(
            w.sessions[2]
                .analysis_session
                .as_ref()
                .unwrap()
                .source_record_id
                .as_deref(),
            Some(analysis.as_str())
        );
        let dev_uuid = w.sessions[2].external_id.clone();
        assert_ne!(dev_uuid, uuid);
        assert_eq!(w.sessions[2].cwd.as_deref(), Some(cwd.as_path()));
        let info = store.analysis_get(key).unwrap();
        assert_eq!(info["ready"], true);
        let development = info["development_prompt"].as_str().unwrap();
        assert!(development.contains("r1"));
        // Parent story key is the Pist profile; the child's task branch is named explicitly.
        assert!(development.contains(&format!(
            "pist worktree {key} <servis> --from <tam-commit-SHA> --origin-url"
        )));
        assert!(development.contains("--branch <paketteki branch>"));
        assert!(development.contains("pist worktree DEMO-1 repo --from <tam-commit-SHA> --origin-url <onaylı-origin-URL> --branch feature/DEMO-11"));
        assert!(development.contains("pist start DEMO-1 repo --expect repo=feature/DEMO-11"));
        assert!(development.contains(info["package_binding_digest"].as_str().unwrap()));
        assert!(development.contains("--expected-binding <güncel-digest>"));
        assert!(development.contains("--expected-subtask <kayıtlı-child>"));
        assert!(development.contains("--expected-repo <tam-servis>"));
        assert!(development.contains("benim ayrı açık onayımı almadan"));
        assert!(development.contains("planning_only_packages"));
        assert!(development.contains("boş expect kullanma"));
        assert!(development.contains("aynı servis/alt görev için birden çok belirsiz paket"));
        assert!(development.contains(
            "yalnız [libs] altında tanımlı kütüphanenin katı worktree hazırlığı mümkündür"
        ));
        assert!(development.contains("Yalnız ayarlı çalıştırılabilir [services] girdisi için start (library-only [libs] için doğrudan start yok)"));
        assert!(!development.contains("pist worktree <ALT-GÖREV-KEY>"));
        assert!(!development.contains("git branch feature/<ALT-GÖREV-KEY> <canlı-ref>"));
        assert!(development.contains("mevcut HEAD ve yerel değişiklikleri koruyarak"));
        assert!(development.contains("yeni HEAD bildirilen SHA ile aynı değilse"));
        assert!(
            development.contains("aynı paketleri ve güncel Jira alt görevlerini tekrar doğrula")
        );
        assert!(
            info["development_prompt"]
                .as_str()
                .unwrap()
                .contains("radar live list")
        );
        assert!(
            info["development_prompt"]
                .as_str()
                .unwrap()
                .contains("agreed default threshold")
        );
        assert_eq!(
            resume_spec(root, key, &dev).unwrap().args,
            vec!["--session-id", &dev_uuid]
        );
        mark_handoff_launched(root, key, &dev, &dev_uuid).unwrap();
        assert_eq!(
            resume_spec(root, key, &dev).unwrap().args,
            vec!["--resume", &dev_uuid]
        );
        let (_, again) = store
            .analysis_approve(key, 1, true, true, "Proceed with agreed default threshold")
            .unwrap();
        assert_eq!(again, dev);
        let mut updated = draft();
        updated.open_questions.clear();
        updated.requirements.push_str("; use agreed threshold");
        let w = store.analysis_save(key, 1, updated.clone()).unwrap();
        let state = w.analysis.unwrap();
        assert_eq!(state.revision, 2);
        assert!(!state.ready());
        assert_eq!(
            state.approval.unwrap().draft,
            draft(),
            "previous reviewed snapshot retained"
        );
        assert!(
            resume_spec(root, key, &dev).is_err(),
            "stale approval blocks development relaunch"
        );
        assert_eq!(
            store.analysis_get(key).unwrap()["development_prompt"],
            Value::Null
        );
        let (w, again) = store.analysis_approve(key, 2, true, false, "").unwrap();
        assert_eq!(again, dev);
        assert_eq!(w.sessions.len(), 3);
        assert!(w.analysis.unwrap().ready());
        assert_eq!(
            resume_spec(root, key, &dev).unwrap().args,
            vec!["--resume", &dev_uuid]
        );
        store
            .analysis_launch_state(key, &analysis, &uuid, false)
            .unwrap();
        assert_eq!(
            resume_spec(root, key, &analysis).unwrap().args,
            vec!["--session-id", &uuid]
        );
        let (w, id) = store
            .attach_claude(key, &uuid, &cwd, None, None, None)
            .unwrap();
        assert_eq!(id, analysis);
        assert!(w.sessions[1].analysis_session.as_ref().unwrap().launched);
        assert!(
            store
                .timeline(key)
                .unwrap()
                .iter()
                .any(|e| e.text == "old note")
        );
    }
}
