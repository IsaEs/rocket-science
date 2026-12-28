//! Jira-centered analysis and development preparation. TED stores structured local
//! drafts and explicit approvals; it does not call a model or transition Jira.
use crate::{
    work::{AgentSession, Store, Work, next_id, now},
    workspace::CliProvider,
};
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

/// Preparing a development instruction is not a process launch or handoff.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DevelopmentMode {
    SameSession,
    NewSession,
}

/// Same-session approval binds the unchanged analysis record. The evidence is
/// local metadata, not proof of a live CLI, saved transcript or exclusive owner.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SameSessionBinding {
    pub record_id: String,
    pub provider: CliProvider,
    pub external_id: String,
    pub cwd: PathBuf,
    canonical_cwd: PathBuf,
    repo: String,
    branch: String,
}

impl SameSessionBinding {
    fn capture(w: &Work, source: &AgentSession, provider: CliProvider) -> Result<Self> {
        if source.agent != provider.name()
            || !crate::workspace::valid_claude_id(&source.external_id)
            || source.handoff.is_some()
            || source.run_id.is_some()
            || source.cli_prepared.is_some()
            || source
                .analysis_session
                .as_ref()
                .is_none_or(|m| m.stage != AnalysisStage::Analysis || m.source_record_id.is_some())
            || w.sessions.iter().filter(|s| s.id == source.id).count() != 1
            || w.sessions
                .iter()
                .filter(|s| s.external_id.eq_ignore_ascii_case(&source.external_id))
                .count()
                != 1
            || w.sessions
                .iter()
                .filter(|s| {
                    s.analysis_session
                        .as_ref()
                        .is_some_and(|m| m.stage == AnalysisStage::Analysis)
                })
                .count()
                != 1
        {
            bail!(
                "Analiz oturumunun özgün sağlayıcı/UUID kaydı tekil ve doğrulanabilir değil; aynı oturum kullanılamaz"
            );
        }
        let cwd = source
            .cwd
            .clone()
            .context("Analiz oturumunun özgün dizini kayıtlı değil")?;
        exact_dir(&cwd)?;
        let canonical_cwd = cwd.canonicalize().context("Analiz dizini doğrulanamadı")?;
        Ok(Self {
            record_id: source.id.clone(),
            provider,
            external_id: source.external_id.clone(),
            cwd,
            canonical_cwd,
            repo: source.repo.clone(),
            branch: source.branch.clone(),
        })
    }

    fn verify<'a>(&self, w: &'a Work) -> Result<&'a AgentSession> {
        let source = session_for(w, AnalysisStage::Analysis).context("Özgün analiz kaydı yok")?;
        let current = Self::capture(w, source, self.provider)?;
        if &current != self || session_for(w, AnalysisStage::Development).is_some() {
            bail!("Onaylı aynı oturum kimliği/dizini artık eşleşmiyor; kaydı doğrulayın");
        }
        Ok(source)
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct AnalysisApproval {
    pub revision: u64,
    pub reviewed_at: String,
    /// Exact approved version, retained when a subsequent draft is edited.
    pub draft: AnalysisDraft,
    pub accepted_questions: bool,
    pub question_reason: String,
    /// Missing on historical approvals: those use their separate development record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_session: Option<SameSessionBinding>,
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

/// Development instructions are only available for the current approved draft
/// and, for same-session mode, the exact bound original record.
pub(crate) fn development_status(w: &Work) -> (bool, Option<String>) {
    let Some(state) = &w.analysis else {
        return (false, None);
    };
    if !state.ready() {
        return (false, None);
    }
    if let Some(binding) = state
        .approval
        .as_ref()
        .and_then(|a| a.same_session.as_ref())
        && let Err(err) = binding.verify(w)
    {
        return (false, Some(err.to_string()));
    }
    (true, None)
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
const DEVELOPMENT_RULES: &str = "Development başlangıç kuralları (sırayla uygula):\n\
1. Etkilenen microservisleri analizden/Jira bağlamından çıkar ve listeyi bana göster; emin değilsen sor.\n\
2. Her microservis için ayrı development alt görevi olmalı; mevcut görevi yalnız kesin servis ve Content Type kanıtı varsa yeniden kullan. Etkilenen servis anahtarları ile hedef ortamı bana göster; sonra `ted work development-preflight <KEY> --environment <ortam> --service <servis>` (her etkilenen servis için --service), veya `ted_workspace_development_preflight` ile salt okunur planı al. Planı, tam canlı SHA, Deployment epic hedefi, gerekli Jira alanları ve mevcut/eksik görevleri bana göster. Bu planı TED masaüstündeki Development görevleri panelinde benim inceleyip tek servisi yerel onay penceresinde onaylamam gerekiyor; CLI/MCP confirmed bayrağı onay değildir ve görev açmaz. Aynı ortamı ve önizlemede seçilen tüm servisleri koru. Sonraki servis için yeniden önizleme/onay al. Content Type, servis eşleşmesi veya exact kaydı belirsizse dur ve bana sor; eski toplu sub-task oluşturma yoluyla aşma. Bilinmeyen dispatch girişimi varsa yeniden oluşturma.\n\
3. Her servisin ve hedef ortamın canlı sürüm kaydını yukarıdaki salt okunur MCP ile veya izinli `radar live list` ile oku (ortak LIVE_VERSIONS_FILE, varsayılan ~/.live-versions.toml). Kesin kayıt anahtarı eksik/belirsizse bana sor; varsayılan branch'e düşme.\n\
4. Her alt görev kendi worktree'sinde çalışır. Önce mevcut branch/worktree durumunu kontrol et. Bu alt göreve ait mevcut çalışma varsa repo, branch ve dizini doğrula; mevcut HEAD ve yerel değişiklikleri koruyarak devam et, yeniden oluşturma veya canlı SHA’ya eşitleme. Eşleşme belirsizse bana sor. Gerçekten yeni çalışma için servisin doğru klonunda izinli `git fetch` başarılı olduktan sonra seçilen tam ref’i tekil commit SHA’sına çöz ve bildir. Beklenen origin kimliğini ayar ve preflight repo kanıtından doğrula; yerel klondan okunan doğrulanmamış ipucu tek başına yetmez, belirsizse bana sor. Worktree’yi yalnız bu sabit SHA’dan, katı modla aç: `pist worktree <ALT-GÖREV-KEY> <servis> --from <tam-commit-SHA> --origin-url <aşağıdaki listedeki servisin beklenen origin URL’si>` (URL birebir eşleşmeli; fallback yok, fetch/ref hatasında hata verir; kendin `git branch` veya `git worktree` ile açma, başka yerde açılmış klasörü kabul etme). Dönen repo, dizin, branch ve yeni worktree HEAD’ini doğrula; yeni HEAD bildirilen SHA ile aynı değilse dur ve bana sor, otomatik reset/rebase yapma. Başka alt görevin worktree'sine dokunma, bir servisin değişikliğini diğerinin worktree'sinde yapma.\n\
5. Her alt görevde yalnızca o servisin kapsamını geliştir, test et ve sonucu `ted work package set` ile yerel pakete not düş. PR/merge, deploy ve Jira geçişini ayrıca istemedikçe yapma.\n\
Bu komutlar (radar, ted, pist) çalışmıyorsa veya yetkin yoksa bunu aşmaya çalışma; hangi adımın yapılamadığını söyle.\n";

fn development_prompt(key: &str, approval: &AnalysisApproval, origins: &str) -> String {
    let mut prompt = format!(
        "Jira işi {key} için TED'de onayladığım analiz r{} sürümüne göre development'a geç. Aynı yerel çalışma dizinindeyiz. Bu TED iş klasörü ise önce ilgili kod deposunu iş bağlamından/config’ten doğrula; belirsizse sor, yanlış depoda işlem yapma. Önce mevcut Git durumunu doğrula. {baseline} TED MCP varsa ted_workspace_analysis_get ile güncel onaylı sürümü kontrol et. Revizyon onayı geçersizleştiyse dur ve bana sor. Aşağıdaki kapsam/kriterleri baz al, varsayımları ve açık soruların kabul gerekçesini göz önünde tut. Kapsam dışı değişiklik, PR/merge, deploy veya Jira geçişini ayrıca açıkça istemedikçe yapma. Test ve ilerleme sonuçlarını rapor et.\n\n{DEVELOPMENT_RULES}\nOnaylanan analiz (r{}):\n",
        approval.revision,
        approval.revision,
        baseline = crate::workspace::LIVE_BASELINE_RULE
    );
    if let Some(binding) = &approval.same_session {
        prompt.push_str(&format!("Devam hedefi: mevcut {} analiz oturumu {} (UUID {}). Başka oturuma aktarma veya yeni terminal başlatma; bu yönergeyi yalnız özgün oturumda kullanıcı gönderir.\n\n",
            binding.provider.name(), binding.record_id, binding.external_id));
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

enum Proof<'a> {
    Given(Option<&'a str>),
    #[cfg(test)]
    AutoMint,
}

/// Everything the person approves, recomputed from stored state on both sides:
/// exact draft, revision, who may continue (provider, mode, original session
/// UUID/cwd/repo/branch, any existing development record) and the accepted
/// open-question reason.
/// Longest session target the native dialog must show in full.
const MAX_TARGET_CHARS: usize = 1200;

/// Short digest of the canonical draft; the TED screen shows the same value.
pub fn draft_digest(state: &AnalysisState) -> String {
    let json = serde_json::to_string(&state.draft).unwrap_or_default();
    use sha2::{Digest, Sha256};
    Sha256::digest(json.as_bytes())
        .iter()
        .take(6)
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn approval_binding(
    key: &str,
    state: &AnalysisState,
    provider: CliProvider,
    mode: DevelopmentMode,
    source: &AgentSession,
    development: Option<&AgentSession>,
    accept_questions: bool,
    reason: &str,
) -> [u8; 32] {
    let draft = serde_json::to_string(&state.draft).unwrap_or_default();
    let mut parts = vec![
        key.to_string(),
        state.revision.to_string(),
        draft,
        format!("{provider:?}"),
        format!("{mode:?}"),
        accept_questions.to_string(),
        reason.trim().to_string(),
    ];
    // Typed, separate fields (each is length-prefixed by `binding`); cwd is the
    // canonical path when it resolves, the stored one otherwise.
    for s in std::iter::once(source).chain(development) {
        let cwd = s.cwd.as_deref().map(|p| p.to_string_lossy().into_owned());
        let canonical = s
            .cwd
            .as_deref()
            .and_then(|p| p.canonicalize().ok())
            .map(|p| p.to_string_lossy().into_owned());
        parts.extend([
            s.id.clone(),
            s.agent.clone(),
            s.external_id.clone(),
            cwd.unwrap_or_default(),
            canonical.unwrap_or_default(),
            s.repo.clone(),
            s.branch.clone(),
        ]);
    }
    parts.push(development.is_some().to_string());
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    crate::approval_proof::binding("analysis.approve", &refs)
}

impl Store {
    /// Local read-only; no Jira request, provider transcript or model call.
    pub fn analysis_get(&self, key: &str) -> Result<Value> {
        let w = self.load(key)?;
        let state = w.analysis.clone().unwrap_or_default();
        let (ready, development_error) = development_status(&w);
        let binding = state
            .approval
            .as_ref()
            .and_then(|a| a.same_session.as_ref());
        let development = match binding {
            Some(_) if ready => session_for(&w, AnalysisStage::Analysis),
            Some(_) => None,
            None => session_for(&w, AnalysisStage::Development),
        };
        Ok(json!({
            "analysis": state,
            "draft_digest": draft_digest(&state),
            "ready": ready,
            "development_error": development_error,
            "analysis_session":session_for(&w,AnalysisStage::Analysis),
            "development_session":development,
            "development_mode":if binding.is_some() { Some(DevelopmentMode::SameSession) } else if development.is_some() { Some(DevelopmentMode::NewSession) } else { None },
            "analysis_prompt":analysis_prompt(key,state.revision),
            "development_prompt":state.approval.as_ref().filter(|_|ready).map(|a|development_prompt(key,a,&self.origin_hints)),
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

    /// Review the exact revision and prepare development instructions for the
    /// original analysis session or a distinct linked session. Never launch
    /// processes or change Jira.
    #[cfg(test)]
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
    #[cfg(test)]
    pub fn analysis_approve_provider(
        &self,
        key: &str,
        expected_revision: u64,
        confirmed: bool,
        accept_questions: bool,
        reason: &str,
        provider: Option<crate::workspace::CliProvider>,
    ) -> Result<(Work, String)> {
        self.analysis_approve_mode_auto(
            key,
            expected_revision,
            confirmed,
            accept_questions,
            reason,
            provider,
            None,
        )
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn analysis_approve_mode_auto(
        &self,
        key: &str,
        expected_revision: u64,
        confirmed: bool,
        accept_questions: bool,
        reason: &str,
        provider: Option<CliProvider>,
        mode: Option<DevelopmentMode>,
    ) -> Result<(Work, String)> {
        self.approve_with(
            key,
            expected_revision,
            confirmed,
            accept_questions,
            reason,
            provider,
            mode,
            Proof::AutoMint,
        )
    }

    /// `proof` must be the one-time proof minted by the desktop window for this
    /// exact approval (see `approval_proof`); without it nothing is written.
    #[allow(clippy::too_many_arguments)]
    pub fn analysis_approve_mode(
        &self,
        key: &str,
        expected_revision: u64,
        confirmed: bool,
        accept_questions: bool,
        reason: &str,
        provider: Option<CliProvider>,
        mode: Option<DevelopmentMode>,
        proof: Option<&str>,
    ) -> Result<(Work, String)> {
        self.approve_with(
            key,
            expected_revision,
            confirmed,
            accept_questions,
            reason,
            provider,
            mode,
            Proof::Given(proof),
        )
    }

    /// Binding the desktop window mints a proof for; same digest `approve_with` redeems.
    pub fn analysis_approval_binding(
        &self,
        key: &str,
        expected_revision: u64,
        provider: CliProvider,
        mode: DevelopmentMode,
        accept_questions: bool,
        reason: &str,
    ) -> Result<[u8; 32]> {
        Ok(self
            .analysis_approval_prepare(
                key,
                expected_revision,
                provider,
                mode,
                accept_questions,
                reason,
                None,
            )?
            .0)
    }

    /// Binding and dialog text from ONE read of the stored state, so the dialog
    /// can never describe a different state than the proof is bound to.
    /// `expected_digest`: the digest of the draft the person reviewed on screen.
    #[allow(clippy::too_many_arguments)]
    pub fn analysis_approval_prepare(
        &self,
        key: &str,
        expected_revision: u64,
        provider: CliProvider,
        mode: DevelopmentMode,
        accept_questions: bool,
        reason: &str,
        expected_digest: Option<&str>,
    ) -> Result<([u8; 32], String)> {
        let w = self.load(key)?;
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
        let source =
            session_for(&w, AnalysisStage::Analysis).context("Önce analiz oturumunu hazırlayın")?;
        if expected_digest.is_some_and(|d| d != draft_digest(state)) {
            bail!("Taslak, incelediğiniz taslaktan farklı; yeniden inceleyin");
        }
        if reason.len() > 4000 || !safe_text(reason) {
            bail!("Açık soru gerekçesi en fazla 4000 bayt normal metin olmalı");
        }
        for s in std::iter::once(source).chain(session_for(&w, AnalysisStage::Development)) {
            let ok = s.cwd.as_deref().is_some_and(|p| p.canonicalize().is_ok())
                && [&s.id, &s.agent, &s.external_id, &s.repo, &s.branch]
                    .iter()
                    .all(|t| !t.chars().any(char::is_control));
            if !ok {
                bail!(
                    "Oturum hedefi güvenle gösterilemiyor (dizin çözümlenemiyor veya denetim karakteri var)"
                );
            }
        }
        let binding = approval_binding(
            key,
            state,
            provider,
            mode,
            source,
            session_for(&w, AnalysisStage::Development),
            accept_questions,
            reason,
        );
        let d = &state.draft;
        let target = |s: &AgentSession| {
            format!(
                "{} · {} · UUID {} · dizin {} (gerçek yol {}) · repo {} · dal {}",
                s.id,
                s.agent,
                s.external_id,
                s.cwd
                    .as_deref()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                s.cwd
                    .as_deref()
                    .and_then(|p| p.canonicalize().ok())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                s.repo,
                s.branch
            )
        };
        // The person reads the full draft on TED's screen; the dialog identifies it:
        // revision + digest (shown on the screen too), the full target, and each
        // field in full when short, else clearly marked as shortened with its length.
        let field = |name: &str, t: &str| {
            let t = t.trim();
            let len = t.chars().count();
            if len <= 600 {
                format!("{name}:\n{t}")
            } else {
                format!(
                    "{name} [KISALTILDI: ilk 400 / toplam {len} karakter]:\n{}…",
                    t.chars().take(400).collect::<String>()
                )
            }
        };
        let preview = format!(
            "Revizyon r{} · taslak özeti {}\nAnaliz oturumu: {}\nMevcut development kaydı: {}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}\n\n{}",
            state.revision,
            draft_digest(state),
            target(source),
            session_for(&w, AnalysisStage::Development)
                .map(target)
                .unwrap_or_else(|| "yok".into()),
            field("Sorun", &d.problem),
            field("Gereksinimler", &d.requirements),
            field("Varsayımlar", &d.assumptions),
            field("Kabul kriterleri", &d.acceptance_criteria),
            field("Açık sorular", &d.open_questions),
            field("Kararlar / riskler", &d.decisions_risks)
        );
        // Refuse only when the target itself cannot be shown in full.
        if target(source).chars().count() > MAX_TARGET_CHARS
            || session_for(&w, AnalysisStage::Development)
                .is_some_and(|s| target(s).chars().count() > MAX_TARGET_CHARS)
        {
            bail!("Onay penceresinde hedef (UUID/dizin/repo/dal) tamamı gösterilemiyor");
        }
        Ok((binding, preview))
    }

    #[allow(clippy::too_many_arguments)]
    fn approve_with(
        &self,
        key: &str,
        expected_revision: u64,
        confirmed: bool,
        accept_questions: bool,
        reason: &str,
        provider: Option<CliProvider>,
        mode: Option<DevelopmentMode>,
        proof: Proof<'_>,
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
        let existing_same = state
            .approval
            .as_ref()
            .and_then(|a| a.same_session.as_ref());
        let existing_new = session_for(&w, AnalysisStage::Development);
        if existing_same.is_some() && existing_new.is_some() {
            bail!("Çelişkili development kayıtları; işlem yapılmadı");
        }
        let selected_mode = if let Some(binding) = existing_same {
            if mode.is_some_and(|m| m != DevelopmentMode::SameSession)
                || provider.is_some_and(|p| p != binding.provider)
            {
                bail!(
                    "Mevcut aynı oturum seçimi/sağlayıcısı değiştirilemez; özgün kayıt korunuyor"
                );
            }
            binding.verify(&w)?;
            DevelopmentMode::SameSession
        } else if let Some(existing) = existing_new {
            if mode.is_some_and(|m| m != DevelopmentMode::NewSession)
                || provider.is_some_and(|p| CliProvider::for_session(existing) != Some(p))
            {
                bail!(
                    "Mevcut ayrı development oturumu/sağlayıcısı değiştirilemez; eski kayıt korunuyor"
                );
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
            DevelopmentMode::NewSession
        } else {
            mode.unwrap_or(if provider.unwrap_or(source_provider) == source_provider {
                DevelopmentMode::SameSession
            } else {
                DevelopmentMode::NewSession
            })
        };

        let binding = match selected_mode {
            DevelopmentMode::SameSession => {
                if provider.unwrap_or(source_provider) != source_provider {
                    bail!("Farklı sağlayıcı için yeni development oturumu gerekli");
                }
                Some(match existing_same {
                    Some(binding) => binding.clone(),
                    None => SameSessionBinding::capture(&w, source, source_provider)?,
                })
            }
            DevelopmentMode::NewSession => None,
        };
        if state.ready() && (existing_new.is_some() || existing_same.is_some()) {
            if has_questions
                && state
                    .approval
                    .as_ref()
                    .is_some_and(|a| a.question_reason != reason.trim())
            {
                bail!("Bu revizyon zaten onaylandı; yeni gerekçe için analizi güncelleyin");
            }
            let id = binding
                .as_ref()
                .map(|b| b.record_id.clone())
                .or_else(|| existing_new.map(|s| s.id.clone()))
                .context("Development kaydı yok")?;
            return Ok((w, id));
        }
        let effective_provider = binding
            .as_ref()
            .map(|b| b.provider)
            .unwrap_or_else(|| provider.unwrap_or(source_provider));
        let digest = approval_binding(
            key,
            state,
            effective_provider,
            selected_mode,
            source,
            existing_new,
            accept_questions,
            reason,
        );
        match proof {
            Proof::Given(p) => crate::approval_proof::redeem(p, digest)?,
            #[cfg(test)]
            Proof::AutoMint => {
                let p = crate::approval_proof::mint(digest)?;
                crate::approval_proof::redeem(Some(&p), digest)?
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
            same_session: binding,
        };
        let revision = approval.revision;
        let id = if let Some(binding) = &approval.same_session {
            binding.record_id.clone()
        } else if let Some(existing) = existing_new {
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
        let mode_label = if selected_mode == DevelopmentMode::SameSession {
            "aynı analiz oturumu"
        } else {
            "ayrı development oturumu"
        };
        self.log(key,"analysis",&format!("Analiz r{revision} kullanıcı tarafından onaylandı; {mode_label} {id} için development yönergesi hazır{}",if has_questions{" (açık sorular gerekçeli kabul edildi)"}else{""}));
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
    fn approval_dialog_text_shows_everything_or_fails_closed() {
        let t = tempfile::tempdir().unwrap();
        let key = "DEMO-53";
        let store = Store::new(t.path());
        store
            .analysis_start_provider(key, None, Some(CliProvider::Claude))
            .unwrap();
        store.analysis_save(key, 0, draft()).unwrap();
        let same = DevelopmentMode::SameSession;
        let (_, preview) = store
            .analysis_approval_prepare(key, 1, CliProvider::Claude, same, false, "", None)
            .unwrap();
        assert!(preview.contains(draft().requirements.trim()) && preview.contains("UUID"));
        assert!(
            store
                .analysis_approval_prepare(
                    key,
                    1,
                    CliProvider::Claude,
                    same,
                    false,
                    "",
                    Some("000000000000")
                )
                .is_err(),
            "digest of a different draft"
        );
        let digest = store.analysis_get(key).unwrap()["draft_digest"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            store
                .analysis_approval_prepare(
                    key,
                    1,
                    CliProvider::Claude,
                    same,
                    false,
                    "",
                    Some(&digest)
                )
                .is_ok()
        );
        assert!(
            store
                .analysis_approval_prepare(
                    key,
                    1,
                    CliProvider::Claude,
                    same,
                    true,
                    "bad\u{7}reason",
                    None
                )
                .is_err()
        );
        // A realistic long draft is still approvable: shortened fields are marked.
        store
            .analysis_save(
                key,
                1,
                AnalysisDraft {
                    requirements: "kural ".repeat(2000),
                    ..draft()
                },
            )
            .unwrap();
        let (_, long) = store
            .analysis_approval_prepare(key, 2, CliProvider::Claude, same, false, "", None)
            .unwrap();
        assert!(
            long.contains("KISALTILDI") && long.contains("toplam 11999") && long.contains("UUID")
        );
        assert!(long.chars().count() < 4500);
        let info = store.analysis_get(key).unwrap();
        assert!(long.contains(info["draft_digest"].as_str().unwrap()));
    }

    #[test]
    fn approval_needs_a_matching_one_time_proof_and_writes_nothing_otherwise() {
        use crate::approval_proof::mint;
        let t = tempfile::tempdir().unwrap();
        let key = "DEMO-52";
        let store = Store::new(t.path());
        store
            .analysis_start_provider(key, None, Some(CliProvider::Claude))
            .unwrap();
        store.analysis_save(key, 0, draft()).unwrap();
        let same = DevelopmentMode::SameSession;
        let approve = |proof: Option<&str>, provider, mode| {
            store.analysis_approve_mode(key, 1, true, true, "r", Some(provider), Some(mode), proof)
        };
        let bind = |rev, provider, mode| {
            store
                .analysis_approval_binding(key, rev, provider, mode, true, "r")
                .unwrap()
        };
        // No proof, forged proof.
        assert!(approve(None, CliProvider::Claude, same).is_err());
        assert!(
            approve(
                Some("00000000000000000000000000000000"),
                CliProvider::Claude,
                same
            )
            .is_err()
        );
        // Proof for another provider / mode / revision.
        let p = mint(bind(1, CliProvider::Copilot, same)).unwrap();
        assert!(approve(Some(&p), CliProvider::Claude, same).is_err());
        let p = mint(bind(1, CliProvider::Claude, DevelopmentMode::NewSession)).unwrap();
        assert!(approve(Some(&p), CliProvider::Claude, same).is_err());
        // Proof minted for one accepted-question reason does not cover another, or none.
        let p = mint(bind(1, CliProvider::Claude, same)).unwrap();
        assert!(
            store
                .analysis_approve_mode(
                    key,
                    1,
                    true,
                    true,
                    "other reason",
                    Some(CliProvider::Claude),
                    Some(same),
                    Some(&p)
                )
                .is_err()
        );
        assert!(
            store
                .analysis_approve_mode(
                    key,
                    1,
                    true,
                    false,
                    "",
                    Some(CliProvider::Claude),
                    Some(same),
                    Some(&mint(bind(1, CliProvider::Claude, same)).unwrap())
                )
                .is_err()
        );
        let p = mint(bind(1, CliProvider::Claude, same)).unwrap();
        // The draft changes after the person approved: revision and hash differ.
        store
            .analysis_save(
                key,
                1,
                AnalysisDraft {
                    requirements: "changed".into(),
                    ..draft()
                },
            )
            .unwrap();
        assert!(approve(Some(&p), CliProvider::Claude, same).is_err());
        // Exact proof works once; the approval it made is then immutable and a replay fails.
        let p = mint(bind(2, CliProvider::Claude, same)).unwrap();
        let ok = store.analysis_approve_mode(
            key,
            2,
            true,
            true,
            "r",
            Some(CliProvider::Claude),
            Some(same),
            Some(&p),
        );
        assert!(ok.is_ok());
        store
            .analysis_save(
                key,
                2,
                AnalysisDraft {
                    requirements: "again".into(),
                    ..draft()
                },
            )
            .unwrap();
        assert!(
            store
                .analysis_approve_mode(
                    key,
                    3,
                    true,
                    true,
                    "r",
                    Some(CliProvider::Claude),
                    Some(same),
                    Some(&p)
                )
                .is_err()
        );
        assert!(
            store
                .load(key)
                .unwrap()
                .analysis
                .unwrap()
                .approval
                .is_some_and(|a| a.revision == 2)
        );
    }

    #[test]
    fn same_provider_default_reuses_exact_analysis_record_and_stale_draft_only_blocks_development()
    {
        for provider in [CliProvider::Claude, CliProvider::Copilot] {
            let t = tempfile::tempdir().unwrap();
            let key = "DEMO-51";
            let store = Store::new(t.path());
            let (w, id) = store
                .analysis_start_provider(key, None, Some(provider))
                .unwrap();
            let uuid = w.sessions[0].external_id.clone();
            let original = w.sessions[0].clone();
            store.analysis_save(key, 0, draft()).unwrap();
            // Explicit cross-provider same mode and stale approval are denied before writes.
            let other = if provider == CliProvider::Claude {
                CliProvider::Copilot
            } else {
                CliProvider::Claude
            };
            let before = store.load(key).unwrap();
            assert!(
                store
                    .analysis_approve_mode_auto(
                        key,
                        1,
                        true,
                        true,
                        "reviewed",
                        Some(other),
                        Some(DevelopmentMode::SameSession)
                    )
                    .is_err()
            );
            assert!(
                store
                    .analysis_approve_mode_auto(
                        key,
                        0,
                        true,
                        true,
                        "reviewed",
                        Some(provider),
                        None
                    )
                    .is_err()
            );
            assert!(
                store
                    .analysis_approve_mode_auto(
                        key,
                        1,
                        false,
                        true,
                        "reviewed",
                        Some(provider),
                        None
                    )
                    .is_err()
            );
            assert_eq!(store.load(key).unwrap().sessions, before.sessions);
            let (approved, target) = store
                .analysis_approve_provider(key, 1, true, true, "reviewed", Some(provider))
                .unwrap();
            assert_eq!(target, id);
            assert_eq!(approved.sessions, vec![original]);
            let info = store.analysis_get(key).unwrap();
            assert_eq!(info["development_mode"], "same_session");
            assert_eq!(info["development_session"]["external_id"], uuid);
            assert_eq!(info["ready"], true);
            assert!(info["development_prompt"].as_str().unwrap().contains(&uuid));
            assert!(store.context(key).unwrap()["development_ready"] == true);
            // Approval never launches or changes the ordinary analysis launch spec.
            assert_eq!(
                resume_spec(t.path(), key, &id).unwrap().args,
                vec!["--session-id", &uuid]
            );
            assert!(
                resume_spec(t.path(), key, &id)
                    .unwrap()
                    .initial_prompt
                    .unwrap()
                    .contains("Analiz aşamasında kod değişikliği")
            );
            mark_handoff_launched(t.path(), key, &id, &uuid).unwrap();
            let spec = resume_spec(t.path(), key, &id).unwrap();
            assert!(!spec.new_session);
            assert!(spec.initial_prompt.is_none());
            let old = store
                .analysis_approve(key, 1, true, true, "reviewed")
                .unwrap();
            assert_eq!(old.1, id);
            assert_eq!(old.0.sessions.len(), 1);
            assert!(
                store
                    .analysis_approve_mode_auto(
                        key,
                        1,
                        true,
                        true,
                        "reviewed",
                        Some(provider),
                        Some(DevelopmentMode::NewSession)
                    )
                    .is_err()
            );
            let mut revised = draft();
            revised.requirements.push_str("; changed");
            store.analysis_save(key, 1, revised).unwrap();
            let info = store.analysis_get(key).unwrap();
            assert_eq!(info["ready"], false);
            assert_eq!(info["development_prompt"], Value::Null);
            assert_eq!(info["development_session"], Value::Null);
            assert_eq!(info["analysis_session"]["external_id"], uuid);
            assert!(
                resume_spec(t.path(), key, &id).is_ok(),
                "analysis remains available with stale dev approval"
            );
            let (again, target) = store
                .analysis_approve(key, 2, true, true, "new reason")
                .unwrap();
            assert_eq!(target, id);
            assert_eq!(again.sessions.len(), 1);
            assert_eq!(store.analysis_get(key).unwrap()["ready"], true);
            // Stale local metadata must not produce an actionable development prompt.
            let mut tampered = store.load(key).unwrap();
            tampered.sessions[0].external_id = crate::agent_run::new_uuid();
            store.save(&tampered).unwrap();
            let info = store.analysis_get(key).unwrap();
            assert_eq!(info["ready"], false);
            assert!(info["development_error"].is_string());
            assert_eq!(info["development_prompt"], Value::Null);
            assert!(
                store
                    .analysis_approve(key, 2, true, true, "new reason")
                    .is_err()
            );
            assert_eq!(store.load(key).unwrap().sessions.len(), 1);
        }
    }

    #[test]
    fn same_session_rejects_duplicate_or_invalid_native_identity() {
        let t = tempfile::tempdir().unwrap();
        let store = Store::new(t.path());
        let key = "DEMO-52";
        store.analysis_start_resolved(key, None).unwrap();
        store.analysis_save(key, 0, draft()).unwrap();
        let mut w = store.load(key).unwrap();
        let original = w.sessions[0].clone();
        let mut duplicate = original.clone();
        duplicate.id = "s2".into();
        duplicate.analysis_session = None;
        w.sessions.push(duplicate);
        store.save(&w).unwrap();
        assert!(
            store
                .analysis_approve(key, 1, true, true, "reviewed")
                .is_err()
        );
        w.sessions.pop();
        w.sessions[0].external_id = "opaque".into();
        store.save(&w).unwrap();
        assert!(
            store
                .analysis_approve(key, 1, true, true, "reviewed")
                .is_err()
        );
        assert!(
            store
                .load(key)
                .unwrap()
                .analysis
                .unwrap()
                .approval
                .is_none()
        );
        w.sessions[0] = original;
        store.save(&w).unwrap();
        let (_, id) = store
            .analysis_approve(key, 1, true, true, "reviewed")
            .unwrap();
        let mut w = store.load(key).unwrap();
        let redirected = t.path().join("different-root");
        std::fs::create_dir(&redirected).unwrap();
        w.sessions[0].cwd = Some(redirected);
        store.save(&w).unwrap();
        assert_eq!(
            store.analysis_get(key).unwrap()["development_prompt"],
            Value::Null
        );
        assert!(
            store
                .analysis_approve(key, 1, true, true, "reviewed")
                .is_err()
        );
        assert!(
            resume_spec(t.path(), key, &id).is_ok(),
            "read/analysis route remains intact"
        );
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
        store.add_package(key, "Existing work", "repo", "").unwrap();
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
            .analysis_approve_mode_auto(
                key,
                1,
                true,
                true,
                "Proceed with agreed default threshold",
                None,
                Some(DevelopmentMode::NewSession),
            )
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
        assert!(development.contains(
            "pist worktree <ALT-GÖREV-KEY> <servis> --from <tam-commit-SHA> --origin-url"
        ));
        assert!(!development.contains("git branch feature/<ALT-GÖREV-KEY> <canlı-ref>"));
        assert!(development.contains("mevcut HEAD ve yerel değişiklikleri koruyarak"));
        assert!(development.contains("yeni HEAD bildirilen SHA ile aynı değilse"));
        assert!(development.contains("ted work development-preflight"));
        assert!(development.contains("Content Type"));
        assert!(development.contains("yeniden önizleme/onay al"));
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
