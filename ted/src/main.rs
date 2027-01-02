mod analysis_cli;
mod desktop;
mod desktop_status;
mod desktop_terminal;
mod desktop_voice;
mod desktop_voice_ui;
mod manual;
mod project_cli;
mod workspace_cli;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use std::{fs, path::PathBuf};
use ted::{
    config::TedConfig,
    deployment::Comparison,
    git_diff, pr_gate,
    pr_policy::{PrPolicy, PrSnapshot},
    radar_bridge::{MockRadar, RadarBridge, ReadRequest, WriteRequest},
    release_inventory::Inventory,
    story::StoryChecks,
    workflow::Workflow,
    worklog,
};

#[derive(Parser)]
#[command(
    version = ted::selfupdate::version(),
    about = "TED: Jira iş akışı, PR, deploy, worklog ve yerel geliştirici paneli",
    after_long_help = "BAŞLANGIÇ:\n  ted manual                 çevrimdışı tam kılavuz\n  ted manual ayarlar         tüm config bölümleri ve örnek\n  ted config validate ted.toml\n  radar doctor               bağlantı ayarlarının yerel teşhisi\n  ted desktop --config ted.toml\n  ted daemon --config ted.toml (tarayıcı)\n\nKOMUT YARDIMI: ted deploy --help, ted deploy run --help\nYazma etkisi olan komutları çalıştırmadan önce kılavuzdaki güvenlik bölümünü okuyun."
)]
struct Cli {
    /// Without a command, TED opens its desktop window and tray.
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum SupportCommand {
    /// Write a zip with the last days of error logs (radar, ted, pist), tool versions and
    /// ted.toml with secrets masked. Nothing is uploaded.
    Bundle {
        /// Zip file or folder; default ~/.ted-tools/support/.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Days of logs to include.
        #[arg(long, default_value_t = ted::support::DEFAULT_DAYS)]
        days: i64,
        /// Defaults like `ted daemon`: ./ted.toml, then ted.toml next to the executable.
        #[arg(long)]
        config: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum ClaudeMcpCommand {
    /// Sadece üç sabit MCP kaydı için yerel yapılandırma önizlemesi; sunucuları başlatmaz.
    Preview,
    /// Önizlemeyi inceleyip açık onayla eksik kullanıcı MCP kayıtlarını ekler.
    Configure {
        #[arg(long)]
        preview_id: String,
        #[arg(long)]
        approve: bool,
    },
}

#[derive(Subcommand)]
enum TerminalHostAction {
    /// Run the host in this process (started by TED from its private copy).
    #[command(hide = true)]
    Run {
        #[arg(long)]
        state_dir: PathBuf,
        /// The host was started inside the caller's job (breakaway refused).
        #[arg(long)]
        in_caller_job: bool,
    },
    /// Print the terminal protocol number of this binary (used by update checks).
    #[command(hide = true)]
    Protocol,
    /// Print the host state and number of running terminals as JSON.
    Status {
        #[arg(long)]
        state_dir: PathBuf,
    },
    /// Stop the host. Refused while terminals run, unless --force (which ends them).
    Stop {
        #[arg(long)]
        state_dir: PathBuf,
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
enum ConfluenceLocalCommand {
    Status,
    Find {
        term: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    Show {
        id: String,
    },
    Diff {
        id: String,
    },
    LocalSearch {
        term: String,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    LocalPage {
        page_id: String,
        #[arg(long, default_value_t = 1)]
        start_line: u32,
        #[arg(long, default_value_t = 40)]
        line_count: u32,
    },
}
#[derive(Subcommand)]
enum Command {
    #[cfg(feature = "direct-radar-read")]
    #[command(hide = true)]
    DirectReadFixtureHost,
    /// Launch TED's desktop window and keep monitoring in the system tray.
    Desktop {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Start in the tray without opening a window.
        #[arg(long)]
        hidden: bool,
        /// Request that the running desktop exits, including its owned background server.
        #[arg(long, conflicts_with = "hidden")]
        quit: bool,
        #[arg(long, hide = true)]
        keep_session: bool,
    },
    /// Persistent terminal host: owns the terminal tabs' processes so they survive closing or updating TED.
    TerminalHost {
        #[command(subcommand)]
        action: TerminalHostAction,
    },
    /// Çevrimdışı kullanım kılavuzu; config, örnekler ve güvenlik.
    Manual {
        /// Bölüm seçin; boş bırakılırsa tüm kullanım kılavuzu.
        #[arg(value_enum)]
        topic: Option<manual::Topic>,
    },
    /// STDIO MCP server for TED Confluence and work cockpit (same config and operations as UI).
    Mcp {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Explicit launch confirmation: exact configured absolute local mirror.
        #[arg(long, value_name = "ABSOLUTE_ROOT")]
        allow_local_mirror: Option<PathBuf>,
    },
    /// Read configured local Confluence mirror, never remote or write.
    Confluence {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: ConfluenceLocalCommand,
    },
    /// Claude Code kullanıcı kapsamı MCP yapılandırması (TED/Radar/Pist, yalnız yerel).
    ClaudeMcp {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: ClaudeMcpCommand,
    },
    /// Validate a TED configuration file without starting a daemon.
    Config {
        #[command(subcommand)]
        command: ValidateCommand,
    },
    /// Validate a workflow without executing it.
    Workflow {
        #[command(subcommand)]
        command: WorkflowCommand,
    },
    /// Evaluate a local PR snapshot without taking any external action.
    #[command(
        after_long_help = "Yerel politika: ted pr evaluate --policy policy.toml --snapshot snapshot.json\nOtomatik onay önizleme: ted pr gate --config ted.toml --dry-run"
    )]
    Pr {
        #[command(subcommand)]
        command: PrCommand,
    },
    /// Read-only evidence before a live-based feature meets an epic branch: source
    /// push, fresh epic commit, optional PR lookup and a no-write conflict check.
    /// Prints JSON; a failed lookup is never a conflict; nothing is ever permitted.
    EpicIntegration {
        #[command(subcommand)]
        command: EpicIntegrationCommand,
    },
    /// Pods of the cluster namespace, read-only (through radar).
    Pods {
        #[command(subcommand)]
        command: PodsCommand,
    },
    /// Compare committed changes from a merge base, without modifying the repository.
    Diff {
        #[arg(long)]
        repo: PathBuf,
        /// Full object ID of the target/base commit.
        #[arg(long)]
        base: String,
        /// Full object ID of the source/head commit.
        #[arg(long)]
        head: String,
    },
    /// Inspect tracked worktree changes and list untracked files.
    WorktreeDiff {
        #[arg(long)]
        repo: PathBuf,
    },
    /// Inspect explicitly selected local release refs without modifying repositories.
    Release {
        #[command(subcommand)]
        command: ReleaseCommand,
    },
    /// Prepare a read-only Jira story field checklist.
    Story {
        #[command(subcommand)]
        command: StoryCommand,
    },
    /// Compare selected PR, Jira and build observations without taking action.
    Deployment {
        #[command(subcommand)]
        command: DeploymentCommand,
    },
    /// Fetch supported read-only data using radar.
    Radar {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: RadarCommand,
    },
    /// File-based tasks for an outside agent (TED never calls a model).
    Agent {
        #[command(subcommand)]
        command: AgentCommand,
    },
    /// Jira-linked verified Explorer worktrees, files, revisioned saves and live history (JSON).
    Project {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Exact selected Jira issue key.
        #[arg(long)]
        key: String,
        #[command(subcommand)]
        command: project_cli::ProjectCommand,
    },
    /// Typed workspace reads and local session preparation (no native launch).
    Workspace {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Reviewed UTF-8 JSON request (max 64 KiB), or '-' for stdin.
        #[arg(long)]
        request: PathBuf,
        /// Allow local session preparation; not a human approval.
        #[arg(long)]
        yes: bool,
    },
    /// Per-story plan, work packages and agent session log.
    Work {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: WorkCommand,
    },
    /// PR review drafts as a file-based task for an outside agent.
    Review {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: ReviewCommand,
    },
    /// Approval queue of outward actions prepared by workflows.
    Approvals {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: ApprovalsCommand,
    },
    /// Run the local UI and the daily worklog draft scheduler (loopback only).
    #[command(
        after_long_help = "Yerel panel: ted daemon --config ted.toml --cwd .\nİlk açılış varsayılan configi oluşturabilir. Otomatik yazma ayarlarını başlatmadan önce kontrol edin."
    )]
    Daemon {
        /// Defaults to ./ted.toml, then ted.toml next to the executable (created from the example if missing).
        #[arg(long)]
        config: Option<PathBuf>,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Do not open the UI in the browser.
        #[arg(long)]
        no_open: bool,
        /// Reuse the previous session token (used when restarting after an update).
        #[arg(long, hide = true)]
        keep_session: bool,
    },
    /// Read-only local installation diagnostics (no network probe or config creation).
    Doctor {
        #[arg(long)]
        config: Option<PathBuf>,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// Collect the shared error logs, versions and masked settings into one zip to share.
    Support {
        #[command(subcommand)]
        command: SupportCommand,
    },
    /// Update ted and the radar/pist next to it from the latest release.
    Update {
        /// Defaults like `ted daemon`: ./ted.toml, then ted.toml next to the executable.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Only report whether a new release exists.
        #[arg(long)]
        check: bool,
        /// Download/checksum only for the last checked release; terminals stay untouched.
        #[arg(long, conflicts_with_all = ["check", "status", "force"])]
        prepare: bool,
        /// Also replace a local (untagged) build.
        #[arg(long)]
        force: bool,
        /// Explicitly approve the target digest printed by an earlier check.
        #[arg(long, conflicts_with_all = ["check", "status"])]
        target_digest: Option<String>,
        /// Print the stored update status and terminal host state as JSON; no network.
        #[arg(long, conflicts_with_all = ["check", "force"])]
        status: bool,
        /// Internal: the in-app updater's hidden helper (runs from a temporary copy).
        #[arg(long, hide = true, requires_all = ["target_exe", "cwd", "apply_attempt"],
              conflicts_with_all = ["check", "prepare", "force", "status", "target_digest"])]
        apply_pending: bool,
        #[arg(long, hide = true, requires = "apply_pending")]
        apply_attempt: Option<String>,
        #[arg(long, hide = true)]
        target_exe: Option<PathBuf>,
        #[arg(long, hide = true)]
        cwd: Option<PathBuf>,
    },
    /// Prepare, review and send the day's worklog.
    #[command(
        after_long_help = "Akış: ted worklog --config ted.toml prepare, sonra show, yalnız kontrol ettikten sonra send.\nSend Jira/Tempo kaydı yazar. 429 durumunda bekleyin; gönderilen satırlar tekrar yazılmaz."
    )]
    Worklog {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: WorklogCommand,
    },
    /// List main Jira tasks (sub-tasks folded into their parent).
    Issues {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Select one enabled named Jira list filter (JSON).
        #[arg(long, conflicts_with = "list_filters")]
        filter: Option<String>,
        /// List enabled named views (JSON, no Jira request).
        #[arg(long)]
        list_filters: bool,
    },
    /// Deploy tasks: what is deployed, what waits, and start a deploy (see `[deploy]`).
    #[command(
        after_long_help = "Örnek: ted deploy --config ted.toml status --json\njenkins_tag modunda [deploy] build_url_field ve doğru ortam hedefi gerekir; Jenkins ana adresi Radar’dan otomatik alınır (jenkins_target veya name).\nAyrıntılar: ted manual ayarlar."
    )]
    Deploy {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: Option<DeployCommand>,
    },
    /// Watched Jenkins jobs, read-only (see `[jenkins]`).
    #[command(
        after_long_help = "Örnek: ted jenkins --config ted.toml status\nLog: ted jenkins --config ted.toml log team/app 42 --lines 100\nOtomatik sorgu varsayılan olarak kapalıdır; deploy doğrulaması bağımsızdır."
    )]
    Jenkins {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: Option<JenkinsCommand>,
    },
    /// Live versions (service -> tag/branch), shared with pist through radar.
    Live {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: Option<LiveCommand>,
    },
    /// Compare service config files between environments (see `[compare]`).
    Compare {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings (story check).
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: CompareCommand,
    },
    /// Search the logs of a transaction in Graylog and group them (see `[trace]`).
    Trace {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// A configured search field (e.g. correlationId); omit for a raw Graylog query.
        #[arg(long, default_value = "")]
        field: String,
        /// A configured environment name.
        #[arg(long, default_value = "")]
        env: String,
        /// Stream id to search; repeat for several. Omit for all streams.
        #[arg(long = "stream")]
        streams: Vec<String>,
        /// Relative range in seconds (default from config).
        #[arg(long)]
        range: Option<u32>,
        value: String,
    },
    /// Manual check: are the live versions still the newest release branches? (see `[releases]`)
    Releases {
        /// Defaults like `ted daemon`: ./ted.toml, then ted.toml next to the executable.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: Option<ReleasesCommand>,
    },
    /// Start-of-day brief: open stories, PRs to review, your PRs, broken Jenkins jobs.
    Morning {
        /// Defaults like `ted daemon`: ./ted.toml, then ted.toml next to the executable.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Print JSON instead of Markdown.
        #[arg(long)]
        json: bool,
    },
    /// Release notes as a file job for an outside agent (TED calls no model).
    ReleaseNotes {
        /// Defaults like `ted daemon`: ./ted.toml, then ted.toml next to the executable.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: ReleaseNotesCommand,
    },
    /// Jira list scoring as a file job for an outside agent; TED calls no model (see `[triage]`).
    Triage {
        /// Defaults like `ted daemon`: ./ted.toml, then ted.toml next to the executable.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: TriageCommand,
    },
    /// Explicitly opted-in Trace/Analyzer aggregate counts only (no raw logs or saved report edits).
    LogInspect {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[command(subcommand)]
        command: LogInspectCommand,
    },
    /// Scan Graylog over several days and group errors by exception (see `[analyzer]`); prints JSON.
    Analyze {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// A configured query id; omit to use the first one.
        #[arg(long, default_value = "")]
        query: String,
        /// A configured environment name.
        #[arg(long, default_value = "")]
        env: String,
        /// Stream id to scan; repeat for several. Omit for all streams.
        #[arg(long = "stream")]
        streams: Vec<String>,
        /// Span in days (default from config).
        #[arg(long)]
        days: Option<u32>,
        /// Keep only the N most frequent groups.
        #[arg(long)]
        top: Option<usize>,
        /// Write the JSON to this file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Return a local JSON fixture; does not launch radar.
    MockRadar {
        #[arg(long)]
        fixture: PathBuf,
        #[arg(required = true, last = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
enum LogInspectCommand {
    /// Opted-in environments and configured field names (no queries or endpoints).
    TraceConfig,
    /// Search one configured field and opted-in environment, aggregate counts only.
    TraceSearch {
        #[arg(long)]
        field: String,
        #[arg(long)]
        env: String,
        #[arg(long = "stream")]
        streams: Vec<String>,
        #[arg(long)]
        range: Option<u32>,
        value: String,
    },
    /// Query IDs and opted-in environments (no query text).
    AnalyzerConfig,
    /// Provenance-verified saved report counts (local metadata only).
    AnalyzerReportInventory {
        #[arg(long)]
        env: String,
    },
    /// One exact provenance-verified saved report summary (no raw content).
    AnalyzerReportSummary {
        #[arg(long)]
        env: String,
        #[arg(long)]
        id: String,
    },
    /// Count groups for an exact configured query in one opted-in environment.
    AnalyzerRun {
        #[arg(long)]
        query: String,
        #[arg(long)]
        env: String,
        #[arg(long = "stream")]
        streams: Vec<String>,
        #[arg(long, conflicts_with_all = ["from", "to"])]
        days: Option<u32>,
        #[arg(long, requires = "to")]
        from: Option<String>,
        #[arg(long, requires = "from")]
        to: Option<String>,
    },
}

#[derive(Subcommand)]
enum CompareCommand {
    /// Difference counts for every service and comparison.
    Overview,
    /// Key differences of one service in one comparison.
    Diff {
        #[arg(long)]
        service: String,
        /// Comparison id, e.g. `dev-prod` or `dev-prod-values`.
        #[arg(long)]
        comparison: String,
    },
    /// Copy keys to one side (backup + history). Keys missing in the source
    /// are deleted only with --allow-delete.
    Apply {
        #[arg(long)]
        service: String,
        #[arg(long)]
        comparison: String,
        /// `right` copies left -> right, `left` copies right -> left.
        #[arg(long)]
        to: String,
        /// Allow deleting target keys that the source does not have.
        #[arg(long)]
        allow_delete: bool,
        /// Show what would be written and deleted; change nothing.
        #[arg(long)]
        dry_run: bool,
        #[arg(required = true)]
        keys: Vec<String>,
    },
    /// Import exclusion rules from the old config-compare settings.json.
    ImportExclusions {
        /// Old settings file (with `exclusions` and `comparisons`) or a JSON array of rules.
        file: PathBuf,
        /// Report what would be imported; change nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Git state of one side's repository: branch, changes, stashes, conflicts.
    GitState {
        #[arg(long)]
        service: String,
        #[arg(long)]
        comparison: String,
        /// `left` or `right`.
        #[arg(long)]
        side: String,
    },
    /// Stash changes, apply/pop/drop a stash, list and resolve conflicts (no push, no pull).
    /// Write actions accept --dry-run; output is always JSON.
    Git {
        #[arg(long)]
        service: String,
        #[arg(long)]
        comparison: String,
        #[arg(long)]
        side: String,
        #[command(subcommand)]
        action: CompareGitCommand,
    },
    /// What a Jira story changed and whether its config keys exist in every environment.
    Story { key: String },
    /// Recent writes.
    History,
    /// Restore the file of a history entry from its backup.
    Undo { id: String },
}

#[derive(Subcommand)]
enum CompareGitCommand {
    /// Stash tracked and untracked changes (all, or only the given files).
    Stash {
        #[arg(long, default_value = "")]
        message: String,
        #[arg(long)]
        dry_run: bool,
        files: Vec<String>,
    },
    /// Apply stash@{INDEX}; with --pop it is dropped when it applied cleanly.
    StashApply {
        index: usize,
        #[arg(long)]
        pop: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete stash@{INDEX}.
    StashDrop {
        index: usize,
        #[arg(long)]
        dry_run: bool,
    },
    /// Conflicted files with their blocks (ours = current branch, theirs = incoming; secrets masked).
    Conflicts {
        /// Only this file; default: all conflicted files.
        file: Option<String>,
    },
    /// Resolve a conflicted file: --take ours|theirs for the whole file, or --choices with one of
    /// ours|theirs|both|bothreversed|neither per block (comma separated, in file order).
    Resolve {
        file: String,
        #[arg(long, conflicts_with = "choices")]
        take: Option<String>,
        #[arg(long, value_delimiter = ',')]
        choices: Vec<String>,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum ReleasesCommand {
    /// Check now (default) and keep the report for the UI.
    Check {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show the last report without asking Bitbucket.
    Last {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum ReleaseNotesCommand {
    /// Read commits PROJECT/REPO:FROM..TO and their Jira issues; write a run folder.
    Prepare {
        /// One or more `PROJECT/REPO:FROM..TO` (refs are branches or tags).
        #[arg(required = true)]
        ranges: Vec<String>,
    },
    /// Validate result.json, save release-notes.md and mark the run done.
    Submit {
        #[arg(default_value = "latest")]
        run: String,
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// State of a run (JSON).
    Status {
        #[arg(default_value = "latest")]
        run: String,
    },
}

#[derive(Subcommand)]
enum TriageCommand {
    /// Read the Jira list and write a run folder (input.json, TASK.md) for an agent.
    Prepare,
    /// Validate the agent's result.json and mark the run done.
    Submit {
        /// Run id, or `latest`.
        #[arg(default_value = "latest")]
        run: String,
        /// Result file; default `<run folder>/result.json`.
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Runs and their states (JSON), or one run.
    Status { run: Option<String> },
    /// The scores of a finished run.
    Show {
        #[arg(default_value = "latest")]
        run: String,
    },
}

#[derive(Subcommand)]
enum LiveCommand {
    /// Show the list (default).
    List,
    /// Set the live tag/branch of a service.
    Set { service: String, reference: String },
    /// Remove a service from the list.
    Unset { service: String },
}

#[derive(Subcommand)]
enum JenkinsCommand {
    /// Read the watched jobs and list their last builds (default).
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Masked console tail of a numbered build from a watched job.
    Log {
        job: String,
        build: u64,
        #[arg(long, default_value_t = ted::jenkins::DEFAULT_CONSOLE_LINES, value_parser = clap::value_parser!(u32).range(1..=2000))]
        lines: u32,
        /// Return the same JSON result as MCP and HTTP.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum DeployCommand {
    /// Check Jira and Bitbucket and list deploy tasks (default; changes nothing).
    Status {
        /// Print JSON.
        #[arg(long)]
        json: bool,
    },
    /// Check just one configured deployment task; never sends a Jira transition.
    Check {
        /// Environment name from `[[deploy.environments]]`.
        env: String,
        /// Exact Jira deployment-task key.
        key: String,
        #[arg(long)]
        json: bool,
    },
    /// Read only the local recorded post-deploy evidence; no live/test/health claim.
    EvidenceSummary {
        env: String,
        key: String,
        service: String,
        expected_sha: String,
        #[arg(long,default_value_t=ted::deploy::summary::DEFAULT_MAX_AGE_SECONDS)]
        max_age_seconds: u32,
    },
    /// Close a deploy whose result ted could not find out, after you checked it in Jira.
    Resolve {
        /// Environment name from `[[deploy.environments]]`.
        env: String,
        key: String,
        /// Required: the task can be deployed again afterwards.
        #[arg(long)]
        yes: bool,
    },
    /// Start a deploy of a task now through the configured Jira transitions.
    Run {
        /// Environment name from `[[deploy.environments]]`.
        env: String,
        key: String,
        /// Required: this changes Jira and starts a deploy.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum WorklogCommand {
    /// Build a draft from commits, Jira and existing Tempo entries.
    Prepare {
        /// Day (YYYY-MM-DD); defaults to today.
        #[arg(long)]
        date: Option<String>,
        /// Replace an existing unsent draft.
        #[arg(long)]
        force: bool,
    },
    /// Print the saved draft.
    Show {
        #[arg(long)]
        date: Option<String>,
    },
    /// Read local receipt metadata only; no remote calls, approval, or writes.
    Inventory {
        #[arg(long)]
        date: Option<String>,
    },
    /// Inspect fresh existing positive worklog evidence; never applies or retries.
    ReconcilePreview {
        #[arg(long)]
        date: String,
        #[arg(long)]
        issue: String,
        #[arg(long)]
        revision: String,
        #[arg(long)]
        jira_id: Option<String>,
    },
    /// Preview the exact worklog payload; no writes.
    Preview {
        #[arg(long)]
        date: Option<String>,
    },
    /// Send only an explicitly confirmed exact preview.
    Send {
        #[arg(long)]
        date: Option<String>,
        #[arg(long)]
        expected: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum ValidateCommand {
    Validate { path: PathBuf },
}

#[derive(Subcommand)]
enum WorkflowCommand {
    Validate {
        path: PathBuf,
    },
    /// List manual triggers from the configured workflow directory (JSON).
    Triggers {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// List stored workflow runs (JSON).
    List {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// Read one exact stored workflow run (JSON).
    Status {
        run: String,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// Start exactly one configured manual workflow; may prepare agent/approval tasks.
    Start {
        #[arg(long)]
        workflow: String,
        #[arg(long)]
        trigger: String,
        #[arg(long)]
        inputs: PathBuf,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// Abandon a stale pre-action run after stopping/reconciling its agent; preserve files.
    Abandon {
        run: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// Continue the exact configured stored run once its agent has written result.json.
    Resume {
        run: String,
        /// Legacy path is accepted only if it identifies the exact configured workflow.
        path: Option<PathBuf>,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// Run supported read-only steps in dependency order.
    Run {
        path: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        inputs: PathBuf,
        #[arg(long)]
        trigger: String,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
}

#[derive(Subcommand)]
enum EpicIntegrationCommand {
    Check {
        /// Git top-level of the checkout.
        #[arg(long)]
        repo: PathBuf,
        /// Non-production environment of the epic (needs an [[epic_integration.allow]] entry).
        #[arg(long)]
        environment: String,
        #[arg(long)]
        project: String,
        #[arg(long)]
        repo_slug: String,
        #[arg(long)]
        pr: u64,
        #[arg(long)]
        feature_ref: String,
        #[arg(long)]
        feature_sha: String,
        #[arg(long)]
        epic_ref: String,
        #[arg(long)]
        expected_epic_sha: Option<String>,
        /// Development sub-task key the PR belongs to (without it the task link is unknown).
        #[arg(long)]
        jira_subtask: Option<String>,
        /// Story the sub-task must belong to.
        #[arg(long)]
        jira_story: Option<String>,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
}

#[derive(Subcommand)]
enum PrCommand {
    Evaluate {
        #[arg(long)]
        policy: PathBuf,
        #[arg(long)]
        snapshot: PathBuf,
    },
    /// Approve PRs waiting for your review that match an auto_approve rule in
    /// `[[pr_gate.rules]]` (one pass; the daemon repeats it on a timer).
    Gate {
        #[arg(long)]
        config: PathBuf,
        /// Directory from which radar resolves its settings.
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        /// Only show what would be approved.
        #[arg(long)]
        dry_run: bool,
    },
    /// Read-only PR technical advisory for an allow-listed epic branch.
    /// Deployment mapping is unknown; prints JSON and exits 2 (not authorized).
    EpicCheck {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long)]
        environment: String,
        #[arg(long)]
        project: String,
        #[arg(long)]
        repo: String,
        #[arg(long)]
        deployment_key: String,
        #[arg(long)]
        epic_ref: String,
        #[arg(long)]
        pr: u64,
    },
    /// PRs you review, own or take part in, with approval/check state (JSON).
    List {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
    /// One PR: head, description, comments, builds (JSON).
    Show {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        project: String,
        repo: String,
        pr: u64,
    },
    /// Changed files and hunks of one PR (JSON).
    Diff {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        project: String,
        repo: String,
        pr: u64,
    },
    /// Stored review comment drafts of one PR (JSON); local files only.
    Drafts {
        #[arg(long)]
        config: PathBuf,
        project: String,
        repo: String,
        pr: u64,
    },
    /// Preview exact selected PR comment bodies/anchors, revisions and token; no post.
    PublishPreview {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        project: String,
        repo: String,
        pr: u64,
        #[arg(long, required = true, value_delimiter = ',')]
        indexes: Vec<usize>,
    },
    /// Post exact previewed comments. Requires --expected and explicit --yes.
    Publish {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        project: String,
        repo: String,
        pr: u64,
        /// Draft numbers from `ted pr drafts` (0-based).
        #[arg(long, required = true, value_delimiter = ',')]
        indexes: Vec<usize>,
        /// Exact token returned by pr publish-preview for these comments.
        #[arg(long)]
        expected: String,
        /// Confirm that you reviewed these exact comments.
        #[arg(long)]
        yes: bool,
    },
    /// Read-only exact actor/source/target approval preview.
    ApprovePreview {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        project: String,
        repo: String,
        pr: u64,
    },
    /// Approve the exact preview as the authenticated configured user; never merges.
    Approve {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        project: String,
        repo: String,
        pr: u64,
        #[arg(long)]
        expected: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Subcommand)]
enum PodsCommand {
    /// Pods with phase and restart counts.
    List {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long, default_value = "")]
        namespace: String,
    },
    /// Last lines of one pod's log.
    Logs {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long, default_value = "")]
        namespace: String,
        #[arg(long, default_value_t = 300)]
        tail: u32,
        /// Container name for a multi-container pod (empty: cluster default).
        #[arg(long, default_value = "")]
        container: String,
        pod: String,
    },
    /// Exception groups of pods whose names start with the given services.
    Exceptions {
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
        #[arg(long, default_value = "")]
        namespace: String,
        #[arg(long, default_value_t = 300)]
        tail: u32,
        #[arg(required = true)]
        services: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ReleaseCommand {
    Inventory {
        #[arg(long)]
        input: PathBuf,
    },
}

#[derive(Subcommand)]
enum StoryCommand {
    Prepare {
        issue: String,
        #[arg(long)]
        checks: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
}

#[derive(Subcommand)]
enum DeploymentCommand {
    Compare {
        #[arg(long)]
        input: PathBuf,
        #[arg(long)]
        config: PathBuf,
        #[arg(long, default_value = ".")]
        cwd: PathBuf,
    },
}

#[derive(Subcommand)]
enum RadarCommand {
    JiraIssue {
        key: String,
        /// Experimental one-shot direct read; requires no_daemon and exact pin.
        #[cfg(feature = "direct-radar-read")]
        #[arg(long, requires_all = ["direct_settings", "direct_profile", "direct_input_bytes"])]
        direct: bool,
        #[cfg(feature = "direct-radar-read")]
        #[arg(long, requires = "direct", value_name = "ABSOLUTE_PATH")]
        direct_settings: Option<PathBuf>,
        #[cfg(feature = "direct-radar-read")]
        #[arg(long, requires = "direct")]
        direct_profile: Option<String>,
        #[cfg(feature = "direct-radar-read")]
        #[arg(long, requires = "direct")]
        direct_input_bytes: Option<usize>,
    },
    ConfluencePage {
        id: String,
    },
    BbDiff {
        project: String,
        repo: String,
        pr: u64,
    },
    BbPr {
        project: String,
        repo: String,
        pr: u64,
    },
    BbActivities {
        project: String,
        repo: String,
        pr: u64,
    },
}

#[derive(Subcommand)]
enum AgentCommand {
    /// Read bounded, provider-neutral recorded agent/session inventory (JSON; no launch).
    Inventory {
        #[arg(long)]
        config: PathBuf,
        /// Exact Jira issue filter (only records storing this issue).
        #[arg(long)]
        issue: Option<String>,
        #[arg(long, value_enum)]
        kind: Option<ted::agent_inventory::RecordKind>,
        /// Keep rows with this verified live state (live, recorded, unknown).
        #[arg(long, value_enum)]
        state: Option<ted::agent_live::LiveState>,
        #[arg(long, default_value_t = ted::agent_inventory::DEFAULT_LIMIT)]
        limit: usize,
    },
    /// List the tasks that wait for an agent, with the folder and submit command of each.
    Tasks {
        #[arg(long)]
        config: PathBuf,
    },
    /// Run the `[agent] command` from ted.toml in a task folder (one with a TASK.md).
    /// Streams the output, saves it as agent-<run>.log in the folder and records the run.
    Run {
        #[arg(long)]
        config: PathBuf,
        /// Task folder, e.g. the one `ted review prepare` printed.
        dir: PathBuf,
        /// Open a visible terminal window instead of streaming (for interactive agents).
        #[arg(long)]
        terminal: bool,
        /// Model of `[[agent.ai.models]]` for this run (default: `[agent.ai] model`).
        #[arg(long)]
        model: Option<String>,
    },
    /// Models of the OpenAI-compatible gateway and whether their token variables are set.
    Models {
        #[arg(long)]
        config: PathBuf,
        /// Also send a one-token request to each listed model (or `--model`) to test the gateway.
        #[arg(long)]
        ping: bool,
        /// With --ping: only this model.
        #[arg(long)]
        model: Option<String>,
    },
    /// Send one explicitly reviewed UTF-8 text prompt (stdin only, max 64 KiB).
    /// The configured gateway receives the text; nothing is sent to an agent or terminal.
    Chat {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        model: Option<String>,
        /// Explicitly consent to transmitting the stdin text to the configured model.
        #[arg(long)]
        send: bool,
    },
    /// Preview or compare a text-only prompt rewrite; no terminal or agent dispatch.
    Prompt {
        #[command(subcommand)]
        action: PromptAction,
    },
    /// Validate manually supplied UI presentation JSON; preview only, no execution.
    UiPlan {
        #[command(subcommand)]
        action: UiPlanAction,
    },
    /// Agent runs, newest first (JSON).
    Runs {
        #[arg(long)]
        config: PathBuf,
    },
    /// Output of a run.
    Log {
        #[arg(long)]
        config: PathBuf,
        run: String,
    },
    /// Stop a running background agent run.
    Stop {
        #[arg(long)]
        config: PathBuf,
        run: String,
    },
}

#[derive(Subcommand)]
enum UiPlanAction {
    /// Strict raw JSON stdin, bounded 4096 bytes; no execution.
    Preview,
}

#[derive(Subcommand)]
enum PromptAction {
    /// Strict JSON stdin: {"original":"...","protected":["exact service"]}; shows exact outbound preview.
    Prepare,
    /// Strict JSON stdin: draft + expected_revision + proposal; local comparison only.
    Compare,
    /// Show exact configured model, canonical HTTPS target and fingerprint for draft JSON stdin (local only).
    Target {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        model: Option<String>,
    },
    /// REVIEW ONLY. Strict JSON stdin: draft + expected_revision + expected_outbound_sha256 + expected_target_sha256.
    /// Explicit --send transmits the reviewed preview to the configured HTTPS gateway.
    Improve {
        #[arg(long)]
        config: PathBuf,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        send: bool,
    },
}

#[derive(Subcommand)]
enum WorkCommand {
    /// Structured local analysis (approval only in the desktop).
    Analysis {
        #[command(subcommand)]
        command: analysis_cli::AnalysisCommand,
    },
    /// Stories that have work records.
    List,
    /// Plan, packages and agent sessions of one story (JSON).
    Show { key: String },
    /// Canonical bounded local story/package facts; no remote, Git or process query.
    ReadModel { key: String },
    /// Historical local metadata for one exact session; issue event context remains unbound.
    AgentAuditTimeline {
        key: String,
        session: String,
        #[arg(long, default_value_t = ted::agent_audit_timeline::DEFAULT_LIMIT)]
        limit: usize,
    },
    /// Advisory top-five local Today queue, explicit story keys only.
    TodayQueue {
        #[arg(required=true,num_args=1..)]
        keys: Vec<String>,
    },
    /// Compare two exact recorded sessions: staged names and worktree/branch evidence only.
    Overlap {
        left_key: String,
        left_session: String,
        right_key: String,
        right_session: String,
    },
    /// Bounded, redacted local project-memory evidence for exactly one Jira issue (JSON).
    Memory {
        key: String,
        #[arg(long, default_value_t = ted::project_memory::DEFAULT_LIMIT)]
        limit: usize,
    },
    /// Write the story and TASK.md for an agent to plan it; prints the folder.
    Prepare {
        key: String,
        /// Also start the `[agent] command` in the folder.
        #[arg(long)]
        run: bool,
        /// With --run: open a visible terminal window.
        #[arg(long)]
        terminal: bool,
        /// Cut every text of the story (analysis, comments) to this many characters; 0 = no cut.
        #[arg(long, default_value_t = 4000)]
        max_chars: usize,
    },
    /// Read-only exact Development Task plan; never creates, binds or launches.
    DevelopmentPreflight {
        key: String,
        #[arg(long = "service", required = true)]
        services: Vec<String>,
        /// Require all recorded concrete service packages, no unresolved planning-only row.
        #[arg(long)]
        require_complete_scope: bool,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        expected_draft_digest: String,
        #[arg(long)]
        expected_binding: String,
    },
    /// Jira sub-tasks for the plan's packages. Without --approve only shows what would be created.
    Subtasks {
        key: String,
        /// Only these package ids (default: every package without a sub-task).
        #[arg(long = "package")]
        packages: Vec<String>,
        /// Jira issue type of the sub-tasks.
        #[arg(long, default_value = "Sub-task")]
        issue_type: String,
        /// Create them in Jira (your approval).
        #[arg(long)]
        approve: bool,
    },
    /// Validate request/result.json; stores the plan and adds new packages.
    Submit { key: String },
    /// Add a note to the story's timeline.
    Note { key: String, text: String },
    /// The story's timeline (notes, plan, package and session changes), oldest first.
    Timeline { key: String },
    /// Work packages.
    Package {
        #[command(subcommand)]
        command: PackageCommand,
    },
    /// Agent sessions that worked on the story.
    Session {
        #[command(subcommand)]
        command: SessionCommand,
    },
}

#[derive(Subcommand)]
enum PackageCommand {
    Add {
        key: String,
        title: String,
        #[arg(long, default_value = "")]
        repo: String,
        #[arg(long, default_value = "")]
        branch: String,
    },
    Set {
        key: String,
        id: String,
        /// todo, doing, done or blocked.
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        pr_url: Option<String>,
        #[arg(long)]
        note: Option<String>,
        /// Exact task branch for this existing package (used by strict `pist worktree --branch`).
        #[arg(long)]
        branch: Option<String>,
        /// Exact package_binding_digest from ted work show.
        #[arg(long)]
        expected_binding: Option<String>,
        #[arg(long)]
        expected_subtask: Option<String>,
        #[arg(long)]
        expected_repo: Option<String>,
        #[arg(long)]
        confirm_binding: bool,
    },
    /// Re-review exact package bindings after a branch change; does not alter analysis approval.
    Review {
        key: String,
        #[arg(long)]
        expected_binding: String,
        #[arg(long)]
        confirm_binding: bool,
    },
}

#[derive(Subcommand)]
enum SessionCommand {
    /// Record that an agent session started on the story; prints the session id.
    Start {
        key: String,
        #[arg(long)]
        agent: String,
        /// The agent's own session id or name.
        #[arg(long, default_value = "")]
        external_id: String,
        /// Link to the session.
        #[arg(long, default_value = "")]
        url: String,
        /// Package id (p1, p2, ...) the session works on.
        #[arg(long, default_value = "")]
        package: String,
        #[arg(long, default_value = "")]
        note: String,
    },
    End {
        key: String,
        id: String,
        #[arg(long)]
        note: Option<String>,
    },
}

#[derive(Subcommand)]
enum ApprovalsCommand {
    /// Queued approvals, newest first (JSON).
    List,
    /// One approval with its drafts (JSON).
    Show { id: String },
    /// Edit local approval content, using the exact expected token from show. No remote writes.
    Edit {
        id: String,
        #[arg(long)]
        expected: String,
        /// JSON file with text (Jira) or drafts (PR index/text/delete), never an expected token.
        #[arg(long)]
        patch_file: PathBuf,
    },
    /// Send the reviewed preview (visible to others). Requires its exact expected token and --yes.
    Approve {
        id: String,
        #[arg(long)]
        expected: String,
        #[arg(long)]
        yes: bool,
    },
    /// Drop the approval; nothing is sent.
    Reject { id: String },
}

#[derive(Subcommand)]
enum ReviewCommand {
    /// Write input.json and TASK.md for a PR; prints the run folder.
    Prepare {
        project: String,
        repo: String,
        pr: u64,
        /// Also start the `[agent] command` in the folder.
        #[arg(long)]
        run: bool,
        /// With --run: open a visible terminal window.
        #[arg(long)]
        terminal: bool,
    },
    /// Validate the run's result.json and store the drafts for the PR screen.
    Submit {
        /// Run id, or `latest`.
        run: String,
    },
    /// Show runs (one run with an id, or `latest`).
    Status { run: Option<String> },
}

/// The Clap tree and async dispatcher are large in debug builds. Keep BOTH
/// off the default 1 MiB Windows main thread stack. Only the native shell
/// itself needs to execute on the initial thread (Tauri/Wry requirement).
fn large_stack<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    std::thread::Builder::new()
        .name("ted-cli".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(work)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

struct DesktopInvocation {
    config: Option<PathBuf>,
    cwd: PathBuf,
    hidden: bool,
    quit: bool,
    keep_session: bool,
}

fn main() -> Result<()> {
    let first = std::env::args_os().nth(1);
    let fixture_host = cfg!(feature = "direct-radar-read")
        && first
            .as_ref()
            .is_some_and(|arg| arg == "direct-read-fixture-host");
    if first.as_ref().is_none_or(|arg| arg == "desktop") {
        // Detach before loading configuration or starting the daemon. The
        // CLI remains a console executable; a double-click may show a brief
        // OS-created window before Rust reaches this point.
        desktop::detach_own_console();
    }
    // The synthetic host never reads or writes the user's error log.
    if !fixture_host {
        ted::errlog::install_panic_hook();
    }
    let result = match first {
        // Double-click: do not even build the full Clap command tree.
        None => desktop::run(None, PathBuf::from("."), false, false, false),
        Some(first) if first == "desktop" => {
            // Parse explicit desktop flags on the large stack, then hand only
            // compact configuration back to the actual main thread.
            large_stack(|| match Cli::parse().command {
                Some(Command::Desktop {
                    config,
                    cwd,
                    hidden,
                    quit,
                    keep_session,
                }) => Ok(DesktopInvocation {
                    config,
                    cwd,
                    hidden,
                    quit,
                    keep_session,
                }),
                _ => bail!("Expected desktop command"),
            })
            .and_then(|options| {
                desktop::run(
                    options.config,
                    options.cwd,
                    options.hidden,
                    options.quit,
                    options.keep_session,
                )
            })
        }
        // All the historical CLI paths, including --help/--version, still
        // parse and dispatch entirely on a larger worker stack.
        Some(_) => large_stack(|| {
            let command = Cli::parse().command.context("Missing CLI command")?;
            // The one-shot direct read owns its worker and joins on this
            // ordinary CLI thread, outside Tokio and Tauri.
            #[cfg(feature = "direct-radar-read")]
            if let Command::Radar {
                config,
                cwd,
                command:
                    RadarCommand::JiraIssue {
                        key,
                        direct: true,
                        direct_settings: Some(settings_path),
                        direct_profile: Some(profile),
                        direct_input_bytes: Some(input_bytes),
                    },
            } = &command
            {
                let settings = TedConfig::parse(&read(config)?)?;
                settings.validate()?;
                let result = RadarBridge::new(&settings.radar, cwd).read_direct_cli_issue(
                    key,
                    settings_path,
                    profile,
                    *input_bytes,
                )?;
                return emit(&result);
            }
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(run(command))
        }),
    };
    if let Err(error) = &result
        && !fixture_host
    {
        ted::errlog::record_error(&error.chain().map(|e| e.to_string()).collect::<Vec<_>>());
    }
    result
}

async fn run(command: Command) -> Result<()> {
    match command {
        #[cfg(feature = "direct-radar-read")]
        Command::DirectReadFixtureHost => ted::persistent_read_fixture::run_host().await?,
        Command::Desktop { .. } => bail!("Desktop must run on the main thread"),
        Command::Manual { topic } => print!("{}", manual::render(topic)),
        Command::TerminalHost { action } => match action {
            TerminalHostAction::Protocol => println!("{}", ted::terminal_host::PROTOCOL),
            TerminalHostAction::Run {
                state_dir,
                in_caller_job,
            } => ted::terminal_host::run_process(&state_dir, in_caller_job)?,
            TerminalHostAction::Status { state_dir } => emit(&serde_json::to_value(
                ted::terminal_host::status(&state_dir),
            )?)?,
            TerminalHostAction::Stop { state_dir, force } => {
                match ted::terminal_host::Client::connect(&state_dir) {
                    Ok(client) => client.shutdown(force).map_err(|e| anyhow::anyhow!(e))?,
                    Err(e) => bail!("{e}"),
                }
            }
        },
        Command::Project {
            config,
            cwd,
            key,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let cache = ted::read_cache::ReadCache::new(std::time::Duration::from_secs(
                settings.daemon.cache_seconds,
            ));
            let request = ted::project_workspace::Request {
                key,
                action: command.into_action()?,
            };
            let result = ted::project_workspace::execute_request(
                &settings,
                &RadarBridge::new(&settings.radar, &cwd),
                &cache,
                &state_dir,
                request,
                None,
            )
            .await?;
            emit(&result)?;
        }
        Command::Mcp {
            config,
            cwd,
            allow_local_mirror,
        } => {
            let path = match config {
                Some(p) => p,
                None => default_config_path()?,
            };
            let (settings, state_dir) = load_config(&path)?;
            ted::mcp::run(
                &settings,
                &path,
                &cwd,
                &state_dir,
                allow_local_mirror.as_deref(),
            )
            .await?;
        }
        Command::Confluence {
            config,
            cwd,
            command,
        } => {
            use ted::confluence::ConfluenceRequest as R;
            let (settings, state_dir) = load_config(&config)?;
            let request = match command {
                ConfluenceLocalCommand::Status => R::Status { remote: false },
                ConfluenceLocalCommand::Find { term, limit } => R::Find { term, limit },
                ConfluenceLocalCommand::Show { id } => R::Show { id },
                ConfluenceLocalCommand::Diff { id } => R::Diff { id },
                ConfluenceLocalCommand::LocalSearch { term, limit } => {
                    R::LocalSearch { term, limit }
                }
                ConfluenceLocalCommand::LocalPage {
                    page_id,
                    start_line,
                    line_count,
                } => R::LocalPage {
                    page_id,
                    start_line,
                    line_count,
                },
            };
            let result = ted::confluence::read_local(&request, &settings, &cwd, &state_dir).await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            if result["issue_count"].as_u64().unwrap_or(0) > 0 || result["too_large"] == true {
                bail!("Yerel ayna kısmi/belirsiz; JSON kanıtını inceleyin");
            }
        }
        Command::ClaudeMcp {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            match command {
                ClaudeMcpCommand::Preview => println!(
                    "{}",
                    serde_json::to_string_pretty(&ted::claude_mcp_setup::preview(
                        &settings, &config, &cwd
                    )?)?
                ),
                ClaudeMcpCommand::Configure {
                    preview_id,
                    approve,
                } => {
                    let result = ted::claude_mcp_setup::apply(
                        &settings,
                        &config,
                        &cwd,
                        &state_dir,
                        ted::claude_mcp_setup::ApplyRequest {
                            preview_id,
                            confirmed: approve,
                        },
                    )
                    .await?;
                    println!("{}", serde_json::to_string_pretty(&result)?);
                    if !result.issues.is_empty() {
                        bail!("Bazı MCP kayıtları eklenemedi; önizleme sonucunu inceleyin");
                    }
                }
            }
        }
        Command::Doctor { config, cwd } => {
            // Unlike default_config_path(), diagnostics must not create a file.
            let path = config.unwrap_or_else(|| {
                let local = PathBuf::from("ted.toml");
                if local.exists() {
                    return local;
                }
                std::env::current_exe()
                    .ok()
                    .and_then(|exe| exe.parent().map(|dir| dir.join("ted.toml")))
                    .filter(|beside| beside.exists())
                    .unwrap_or(local)
            });
            emit(&serde_json::to_value(
                ted::doctor::summary_from_file(&path, &cwd).await,
            )?)?;
        }
        Command::Support {
            command: SupportCommand::Bundle { out, days, config },
        } => {
            let path = config
                .or_else(|| {
                    let local = PathBuf::from("ted.toml");
                    local.is_file().then_some(local)
                })
                .or_else(|| {
                    let exe = std::env::current_exe().ok()?;
                    let beside = exe.parent()?.join("ted.toml");
                    beside.is_file().then_some(beside)
                });
            let parsed = path
                .as_ref()
                .and_then(|p| fs::read_to_string(p).ok())
                .and_then(|text| TedConfig::parse(&text).ok());
            let bundle =
                ted::support::bundle(out.as_deref(), days, path.as_deref(), parsed.as_ref())?;
            println!("{}", bundle.display());
        }
        Command::Config {
            command: ValidateCommand::Validate { path },
        } => {
            let config = TedConfig::parse(&read(&path)?)?;
            config.validate()?;
            println!("Configuration valid: {}", path.display());
        }
        Command::Workflow {
            command: WorkflowCommand::Validate { path },
        } => {
            let workflow = Workflow::parse(&read(&path)?)?;
            workflow.validate()?;
            println!("Workflow valid: {}", workflow.id);
        }
        Command::Workflow {
            command:
                WorkflowCommand::Run {
                    path,
                    config,
                    inputs,
                    trigger,
                    cwd,
                },
        } => {
            let workflow = Workflow::parse(&read(&path)?)?;
            let (config, state_dir) = load_config(&config)?;
            let inputs =
                serde_json::from_str(&read(&inputs)?).context("Invalid workflow inputs JSON")?;
            let store = ted::review_task::Store::new(&state_dir);
            let review = ted::workflow::ReviewContext {
                store: &store,
                config: &config.prs,
                gate: Some(&config.pr_gate),
            };
            workflow.validate()?;
            if !workflow.triggers.iter().any(
                |t| matches!(t, ted::workflow::Trigger::Cli { command } if command == &trigger),
            ) || workflow.needs_run_store()
            {
                bail!(
                    "Standalone workflow run supports only a CLI trigger without agent/approval steps; configure a manual trigger and use workflow start"
                );
            }
            let result = workflow
                .run_with(
                    &trigger,
                    &inputs,
                    &RadarBridge::new(&config.radar, &cwd),
                    Some(&review),
                )
                .await?;
            emit(&serde_json::to_value(result)?)?;
        }
        Command::Workflow {
            command: WorkflowCommand::Triggers { config, cwd },
        } => {
            let (config, state) = load_config(&config)?;
            emit(&configured_workflow_runner(&config, &state, &cwd).manual_triggers())?;
        }
        Command::Workflow {
            command: WorkflowCommand::List { config, cwd },
        } => {
            let (config, state) = load_config(&config)?;
            emit(
                &serde_json::json!({"runs": configured_workflow_runner(&config, &state,&cwd).runs()?}),
            )?;
        }
        Command::Workflow {
            command: WorkflowCommand::Status { run, config, cwd },
        } => {
            let (config, state) = load_config(&config)?;
            emit(&serde_json::to_value(
                configured_workflow_runner(&config, &state, &cwd).status(&run)?,
            )?)?;
        }
        Command::Workflow {
            command:
                WorkflowCommand::Start {
                    workflow,
                    trigger,
                    inputs,
                    yes,
                    config,
                    cwd,
                },
        } => {
            if !yes {
                bail!("Explicit workflow start approval required (--yes)");
            }
            let (config, state) = load_config(&config)?;
            let inputs =
                serde_json::from_str(&read(&inputs)?).context("Invalid workflow inputs JSON")?;
            let runs = configured_workflow_runner(&config, &state, &cwd)
                .fire(&trigger, &inputs, Some(&workflow))
                .await?;
            if runs.is_empty() {
                bail!("No workflow listens to that trigger");
            }
            emit(&serde_json::json!({"runs":runs}))?;
        }
        Command::Workflow {
            command:
                WorkflowCommand::Abandon {
                    run,
                    yes,
                    config,
                    cwd,
                },
        } => {
            if !yes {
                bail!(
                    "Explicit pre-action abandon approval required (--yes); stop/reconcile the agent first"
                );
            }
            let (config, state) = load_config(&config)?;
            emit(&serde_json::to_value(
                configured_workflow_runner(&config, &state, &cwd).abandon(&run)?,
            )?)?;
        }
        Command::Workflow {
            command:
                WorkflowCommand::Resume {
                    run,
                    path,
                    yes,
                    config,
                    cwd,
                },
        } => {
            if !yes {
                bail!("Explicit workflow resume approval required (--yes)");
            }
            let (config, state) = load_config(&config)?;
            emit(
                &configured_workflow_runner(&config, &state, &cwd)
                    .resume(&run, path.as_deref())
                    .await?,
            )?;
        }
        Command::EpicIntegration {
            command:
                EpicIntegrationCommand::Check {
                    repo,
                    environment,
                    project,
                    repo_slug,
                    pr,
                    feature_ref,
                    feature_sha,
                    epic_ref,
                    expected_epic_sha,
                    jira_subtask,
                    jira_story,
                    config,
                    cwd,
                },
        } => {
            let (settings, _) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let report = ted::epic_integration::check_value(
                &bridge,
                &settings.epic_integration,
                serde_json::json!({"repo":repo,"environment":environment,"project":project,
                    "repo_slug":repo_slug,"pr":pr,"feature_ref":feature_ref,
                    "feature_sha":feature_sha,"epic_ref":epic_ref,
                    "expected_epic_sha":expected_epic_sha,
                    "jira_subtask":jira_subtask,"jira_story":jira_story}),
            )
            .await?;
            emit(&report)?;
        }
        Command::Pr {
            command: PrCommand::Evaluate { policy, snapshot },
        } => {
            let policy = PrPolicy::parse(&read(&policy)?)?;
            let snapshot: PrSnapshot =
                serde_json::from_str(&read(&snapshot)?).context("Invalid PR snapshot")?;
            println!(
                "{}",
                serde_json::to_string_pretty(&policy.evaluate(&snapshot)?)?
            );
        }
        Command::Pr {
            command:
                PrCommand::EpicCheck {
                    config,
                    cwd,
                    environment,
                    project,
                    repo,
                    deployment_key,
                    epic_ref,
                    pr,
                },
        } => {
            let (settings, _) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let verdict = ted::epic_pr::check_value(
                &bridge,
                &settings.epic_pr,
                serde_json::json!({"environment":environment,"project":project,"repo":repo,
                    "deployment_key":deployment_key,"epic_ref":epic_ref,"pr":pr}),
            )
            .await?;
            emit(&verdict)?;
            if verdict["allowed"] != true {
                std::process::exit(2);
            }
        }
        Command::Pr {
            command: PrCommand::List { config, cwd },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(&ted::pr_ops::list(&bridge, &settings, &state_dir).await?)?;
        }
        Command::Pr {
            command:
                PrCommand::Show {
                    config,
                    cwd,
                    project,
                    repo,
                    pr,
                },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(&ted::pr_ops::detail(&bridge, &settings, &state_dir, &project, &repo, pr).await?)?;
        }
        Command::Pr {
            command:
                PrCommand::Diff {
                    config,
                    cwd,
                    project,
                    repo,
                    pr,
                },
        } => {
            let (settings, _) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(&serde_json::to_value(
                ted::prs::diff(&bridge, &project, &repo, pr).await?,
            )?)?;
        }
        Command::Pr {
            command:
                PrCommand::Drafts {
                    config,
                    project,
                    repo,
                    pr,
                },
        } => {
            let (_, state_dir) = load_config(&config)?;
            emit(&serde_json::to_value(
                ted::prs::DraftStore::new(&state_dir).load(&project, &repo, pr)?,
            )?)?;
        }
        Command::Pr {
            command:
                PrCommand::PublishPreview {
                    config,
                    cwd,
                    project,
                    repo,
                    pr,
                    indexes,
                },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(&serde_json::to_value(
                ted::pr_ops::preview_publication(
                    &bridge, &state_dir, &project, &repo, pr, &indexes,
                )
                .await?,
            )?)?;
        }
        Command::Pr {
            command:
                PrCommand::Publish {
                    config,
                    cwd,
                    project,
                    repo,
                    pr,
                    indexes,
                    expected,
                    yes,
                },
        } => {
            if !yes {
                bail!("Yorumlar PR'da herkese görünür olur; onaylamak için --yes ekleyin");
            }
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(
                &ted::pr_ops::publish_drafts(
                    &bridge,
                    &state_dir,
                    &project,
                    &repo,
                    pr,
                    &ted::pr_ops::PublishRequest {
                        indexes,
                        expected,
                        confirmed: yes,
                    },
                )
                .await?,
            )?;
        }
        Command::Pr {
            command:
                PrCommand::ApprovePreview {
                    config,
                    cwd,
                    project,
                    repo,
                    pr,
                },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(&serde_json::to_value(
                ted::pr_approval::manual_preview(
                    &bridge,
                    &state_dir,
                    &project,
                    &repo,
                    pr,
                    &settings.prs.user_slug,
                )
                .await?,
            )?)?;
        }
        Command::Pr {
            command:
                PrCommand::Approve {
                    config,
                    cwd,
                    project,
                    repo,
                    pr,
                    expected,
                    yes,
                },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            emit(
                &ted::pr_ops::approve_pr(
                    &bridge,
                    &settings,
                    &state_dir,
                    &project,
                    &repo,
                    pr,
                    &ted::pr_approval::ApproveRequest {
                        expected,
                        confirmed: yes,
                    },
                )
                .await?,
            )?;
        }
        Command::Pods { command } => {
            let (config, cwd) = match &command {
                PodsCommand::List { config, cwd, .. }
                | PodsCommand::Logs { config, cwd, .. }
                | PodsCommand::Exceptions { config, cwd, .. } => (config.clone(), cwd.clone()),
            };
            let (settings, _) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let out = match command {
                PodsCommand::List { namespace, .. } => ted::pods::list(&bridge, &namespace).await?,
                PodsCommand::Logs {
                    namespace,
                    tail,
                    pod,
                    container,
                    ..
                } => ted::pods::logs(&bridge, &pod, &namespace, tail, &container).await?,
                PodsCommand::Exceptions {
                    namespace,
                    tail,
                    services,
                    ..
                } => ted::pods::exceptions(&bridge, &services, &namespace, tail).await?,
            };
            emit(&out)?;
        }
        Command::Pr {
            command:
                PrCommand::Gate {
                    config,
                    cwd,
                    dry_run,
                },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            if !settings.pr_gate.has_auto_rules() {
                bail!("No auto_approve rule in [[pr_gate.rules]]");
            }
            let (state, outcome) = pr_gate::run(
                &RadarBridge::new(&settings.radar, &cwd),
                &settings.pr_gate,
                &settings.prs.user_slug,
                &pr_gate::Store::new(&state_dir),
                dry_run,
                || false,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&state.items)?);
            eprintln!(
                "{} PR approved{}",
                outcome.approved.len(),
                if dry_run {
                    " (dry run: nothing sent)"
                } else {
                    ""
                }
            );
        }
        Command::Diff { repo, base, head } => {
            let result = git_diff::committed_diff(&repo, &base, &head).await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::WorktreeDiff { repo } => {
            let result = git_diff::worktree_diff(&repo).await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::Release {
            command: ReleaseCommand::Inventory { input },
        } => {
            let inventory = Inventory::parse(&read(&input)?)?;
            let dir = input
                .parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or_else(|| std::path::Path::new("."));
            let report = inventory.inspect(dir).await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if !report.complete() {
                bail!("Release inventory contains missing or failed Git checks");
            }
        }
        Command::Story {
            command:
                StoryCommand::Prepare {
                    issue,
                    checks,
                    config,
                    cwd,
                },
        } => {
            let checks = StoryChecks::parse(&read(&checks)?)?;
            let config = TedConfig::parse(&read(&config)?)?;
            config.validate()?;
            let fields = checks.fields();
            let issue = RadarBridge::new(&config.radar, &cwd)
                .read(ReadRequest::JiraIssueFields {
                    key: &issue,
                    extra_fields: &fields,
                })
                .await?;
            println!(
                "{}",
                serde_json::to_string_pretty(&checks.evaluate(&issue)?)?
            );
        }
        Command::Deployment {
            command: DeploymentCommand::Compare { input, config, cwd },
        } => {
            let input = Comparison::parse(&read(&input)?)?;
            let config = TedConfig::parse(&read(&config)?)?;
            config.validate()?;
            let report = input
                .inspect(&RadarBridge::new(&config.radar, &cwd))
                .await?;
            println!("{}", serde_json::to_string_pretty(&report)?);
            if !report.complete() {
                bail!("Deployment comparison contains incomplete evidence");
            }
        }
        Command::Daemon {
            config,
            cwd,
            no_open,
            keep_session,
        } => {
            let config = match config {
                Some(path) => path,
                None => default_config_path()?,
            };
            let (settings, state_dir) = load_config(&config)?;
            let exit = ted::daemon::run(ted::daemon::Options {
                config: settings,
                config_path: config.clone(),
                radar_cwd: cwd.clone(),
                state_dir,
                open_browser: !no_open,
                keep_session,
            })
            .await?;
            if exit == ted::daemon::Exit::Restart {
                restart_daemon(&config, &cwd)?;
            }
        }
        Command::Update {
            config,
            check,
            prepare,
            force,
            status,
            target_digest,
            apply_pending,
            apply_attempt,
            target_exe,
            cwd,
        } => {
            let config = match config {
                Some(path) => path,
                None => default_config_path()?,
            };
            let (settings, state_dir) = load_config(&config)?;
            if apply_pending {
                let (target, cwd) = (
                    target_exe.expect("clap requires target_exe"),
                    cwd.expect("clap requires cwd"),
                );
                // Proves this helper is alive to anything that finds its request.
                let _owner = ted::file_lock::FileLock::try_acquire_update_helper(&state_dir)?
                    .ok_or_else(|| anyhow::anyhow!("Başka bir güncelleme yardımcısı çalışıyor"))?;
                let attempt = apply_attempt.expect("clap requires apply_attempt");
                ted::update_apply::mark_helper_started_for(&state_dir, &attempt)?;
                ted::update::set_ted_target(target.clone());
                let (s, d) = (settings, state_dir.clone());
                let outcome = tokio::task::spawn_blocking(move || {
                    ted::update_apply::run_pending_for(
                        &s,
                        &d,
                        std::time::Duration::from_secs(120),
                        &attempt,
                    )
                })
                .await?;
                let (config_abs, cwd_abs) = (
                    std::path::absolute(&config).unwrap_or(config.clone()),
                    std::path::absolute(&cwd).unwrap_or(cwd.clone()),
                );
                // A finished install is reopened and watched: a build that does
                // not stay up is replaced by the saved previous files (once).
                // Anything else just reopens the unchanged or rolled-back build.
                let status = match outcome {
                    Ok(done) if done.state == "done" => {
                        let (d, t, c, w) = (state_dir.clone(), target.clone(), config_abs, cwd_abs);
                        tokio::task::spawn_blocking(move || {
                            ted::update_apply::reopen_verified(
                                &d,
                                &t,
                                &c,
                                &w,
                                &done,
                                ted::update_apply::Timing {
                                    settle: std::time::Duration::from_secs(8),
                                    give_up: std::time::Duration::from_secs(120),
                                    grace: std::time::Duration::from_secs(5),
                                },
                            )
                        })
                        .await?
                    }
                    // Unresolved bundle recovery or unproven disk state: nothing is
                    // reopened and the request, backup and recovery record stay.
                    Ok(unproven) if matches!(unproven.state.as_str(), "partial" | "unverified") => {
                        unproven
                    }
                    other => {
                        ted::update_apply::reopen(&target, &config_abs, &cwd_abs, None)?;
                        other?
                    }
                };
                if status.state != "done" {
                    anyhow::bail!(status.detail.unwrap_or_default());
                }
                return Ok(());
            }
            if status {
                emit(&serde_json::to_value(ted::update::status(&state_dir))?)?;
                return Ok(());
            }
            if prepare {
                let expected = ted::update::status(&state_dir)
                    .expected_release()
                    .ok_or_else(|| {
                        anyhow::anyhow!("Önce ted update --check ile paketi denetleyin")
                    })?;
                if target_digest
                    .as_deref()
                    .is_some_and(|d| d != expected.target_digest)
                {
                    anyhow::bail!("Onaylanan hedef özeti son denetimle eşleşmiyor");
                }
                let report = tokio::task::spawn_blocking(move || {
                    ted::update::prepare(&settings, &state_dir, &expected)
                })
                .await??;
                emit(&serde_json::to_value(report)?)?;
                eprintln!(
                    "Paket yalnız indirildi ve özeti denetlendi; kurulum veya yeniden başlatma yapılmadı."
                );
                return Ok(());
            }
            let report = tokio::task::spawn_blocking(move || {
                ted::update::run_with_target_digest(
                    &settings,
                    &state_dir,
                    check,
                    force,
                    target_digest.as_deref(),
                )
            })
            .await??;
            println!(
                "Latest release: {} (this ted: {})",
                report.latest,
                report.current.as_deref().unwrap_or("local build")
            );
            if let Some(digest) = &report.target_digest {
                println!("Checked target digest: {digest}");
            } else {
                println!("Target identity unavailable; recheck before installing.");
            }
            for tool in &report.tools {
                println!(
                    "  {:<6} {:<10} {}",
                    tool.tool,
                    tool.result,
                    tool.path.display()
                );
            }
            if report.current.is_none() && !force && !check {
                println!(
                    "Local build: nothing installed. Use `ted update --force` to install the release."
                );
            }
            if report.tools.iter().any(|t| t.result.starts_with("failed")) {
                anyhow::bail!("Some updates failed");
            }
        }
        Command::Issues {
            config,
            cwd,
            filter,
            list_filters,
        } => {
            let (settings, _) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            if list_filters || filter.is_some() {
                let value = if let Some(id) = filter {
                    serde_json::to_value(
                        ted::issues::list_filtered(&bridge, &settings.jira, &id).await?,
                    )?
                } else {
                    ted::issues::filters(&settings.jira)
                };
                println!("{}", serde_json::to_string_pretty(&value)?);
                return Ok(());
            }
            for task in ted::issues::list(&bridge, &settings.jira).await? {
                println!("{:<12} {:<18} {}", task.key, task.status, task.summary);
                for child in task.children {
                    println!("  {:<10} {:<18} {}", child.key, child.status, child.summary);
                }
            }
        }
        Command::Deploy {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            if let Some(DeployCommand::EvidenceSummary {
                env,
                key,
                service,
                expected_sha,
                max_age_seconds,
            }) = command
            {
                emit(&serde_json::to_value(ted::deploy::summary::read(
                    &settings,
                    &state_dir,
                    ted::deploy::summary::Request {
                        env,
                        key,
                        service,
                        expected_sha,
                        max_age_seconds,
                    },
                )?)?)?;
                return Ok(());
            }
            let cfg = &settings.deploy;
            if !cfg.enabled {
                bail!(
                    "Deploy tracking is off: set [deploy] enabled = true in {}",
                    config.display()
                );
            }
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let store = ted::deploy::Store::new(&state_dir);
            match command.unwrap_or(DeployCommand::Status { json: false }) {
                DeployCommand::Status { json } => {
                    let state = ted::deploy::read_status(&bridge, cfg, &store.load()?).await?;
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&ted::deploy::status_projection(
                                &settings,
                                &state,
                                ted::deploy::now()
                            ))?
                        );
                    } else {
                        for e in &state.errors {
                            eprintln!("{e}");
                        }
                        for i in &state.items {
                            let short = |c: &Option<String>| {
                                c.as_deref()
                                    .map_or("-".to_string(), |c| c.chars().take(10).collect())
                            };
                            println!(
                                "{:<6} {:<12} {:<28} {:<10} {} -> {} {}{}",
                                i.env,
                                i.key,
                                i.service,
                                format!("{:?}", i.phase).to_lowercase(),
                                short(&i.deployed),
                                short(&i.head),
                                if i.pending_count > 0 {
                                    format!("{} commit bekliyor", i.pending_count)
                                } else {
                                    String::new()
                                },
                                i.error
                                    .as_deref()
                                    .map(|e| format!(" ({e})"))
                                    .unwrap_or_default()
                            );
                        }
                    }
                }
                DeployCommand::Check { env, key, json } => {
                    let state = ted::deploy::read_task_status(
                        &bridge,
                        cfg,
                        &store.load()?,
                        &env,
                        &key,
                        ted::deploy::now(),
                    )
                    .await?;
                    if json {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&ted::deploy::status_projection(
                                &settings,
                                &state,
                                ted::deploy::now()
                            ))?
                        );
                    } else {
                        for error in &state.errors {
                            eprintln!("{error}");
                        }
                        for item in &state.items {
                            println!(
                                "{} {} {} {:?}: {} -> {}",
                                item.env,
                                item.key,
                                item.service,
                                item.phase,
                                item.deployed.as_deref().unwrap_or("-"),
                                item.head.as_deref().unwrap_or("-")
                            );
                            for error in [&item.error, &item.verification_error]
                                .into_iter()
                                .flatten()
                            {
                                eprintln!("{error}");
                            }
                        }
                    }
                }
                DeployCommand::EvidenceSummary { .. } => {
                    unreachable!("local read handled before remote adapter")
                }
                DeployCommand::Resolve { env, key, yes } => {
                    if !yes {
                        bail!("Check in Jira that the deploy is over, then repeat with --yes");
                    }
                    let claim = store.claim().await?;
                    let mut state = claim.load()?;
                    ted::deploy::resolve(&mut state, &env, &key, ted::deploy::now())?;
                    claim.save(&state)?;
                    println!("{env} {key}: deploy kapatıldı");
                }
                DeployCommand::Run { env, key, yes } => {
                    if !yes {
                        bail!("Starting a deploy changes Jira; repeat with --yes");
                    }
                    let claim = store.claim().await?;
                    let previous = claim.load()?;
                    let (mut state, events) =
                        ted::deploy::refresh(&bridge, cfg, &previous, ted::deploy::now()).await;
                    for event in events {
                        if let ted::deploy::Event::NeedsReview {
                            env, key, message, ..
                        } = event
                        {
                            eprintln!("{env} {key}: {message}");
                        }
                    }
                    let index = state
                        .items
                        .iter()
                        .position(|i| i.env == env && i.key == key)
                        .with_context(|| format!("{key} is not a deploy task of {env}"))?;
                    let message = ted::deploy::trigger(
                        &bridge,
                        cfg,
                        &claim,
                        &mut state,
                        index,
                        false,
                        ted::deploy::now(),
                    )
                    .await?;
                    println!("{message}");
                }
            }
        }
        Command::Jenkins {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let cfg = &settings.jenkins;
            if !cfg.enabled {
                bail!(
                    "Jenkins watching is off: set [jenkins] enabled = true in {}",
                    config.display()
                );
            }
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            match command.unwrap_or(JenkinsCommand::Status { json: false }) {
                JenkinsCommand::Status { json } => {
                    let store = ted::jenkins::Store::new(&state_dir);
                    let previous = store.load();
                    let state = ted::jenkins::read_status(&bridge, cfg, &previous).await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&state)?);
                    } else {
                        for e in &state.errors {
                            eprintln!("{e}");
                        }
                        for job in &state.jobs {
                            let last = job.builds.first();
                            println!(
                                "{:<40} {:<10} {}{}",
                                job.name,
                                last.map_or("-".to_string(), |b| format!("#{}", b.number)),
                                last.map_or("-".to_string(), |b| format!("{:?}", b.outcome)
                                    .to_lowercase()),
                                job.error
                                    .as_deref()
                                    .map_or(String::new(), |e| format!("  ({e})")),
                            );
                        }
                    }
                }
                JenkinsCommand::Log {
                    job,
                    build,
                    lines,
                    json,
                } => {
                    let log = ted::jenkins::console_tail(&bridge, cfg, &job, build, lines).await?;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&log)?);
                    } else {
                        if log.truncated {
                            eprintln!("TED: console tail additionally truncated");
                        }
                        println!("{}", log.log);
                    }
                }
            }
        }
        Command::Live {
            config,
            cwd,
            command,
        } => {
            let (settings, _) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let write = |service, reference| WriteRequest::LiveSet { service, reference };
            match command.unwrap_or(LiveCommand::List) {
                LiveCommand::List => {}
                LiveCommand::Set { service, reference } => {
                    bridge.write(write(&service, &reference)).await?;
                }
                LiveCommand::Unset { service } => {
                    bridge.write(write(&service, "")).await?;
                }
            }
            let live = bridge.read(ReadRequest::LiveVersions).await?;
            if let Some(services) = live["services"].as_object() {
                for (service, reference) in services {
                    println!("{service:<32} {}", reference.as_str().unwrap_or("-"));
                }
            }
        }
        Command::Releases {
            config,
            cwd,
            command,
        } => {
            let path = config.map_or_else(default_config_path, Ok)?;
            let (settings, state_dir) = load_config(&path)?;
            let store = ted::releases::Store::new(&state_dir);
            let (report, json) = match command.unwrap_or(ReleasesCommand::Check { json: false }) {
                ReleasesCommand::Check { json } => {
                    let bridge = RadarBridge::new(&settings.radar, &cwd);
                    let live = bridge.read(ReadRequest::LiveVersions).await?;
                    let report = ted::releases::check(&bridge, &settings.releases, &live).await?;
                    store.save(&report)?;
                    (report, json)
                }
                ReleasesCommand::Last { json } => (
                    store
                        .load()?
                        .context("No release check yet; run `ted releases check`")?,
                    json,
                ),
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                print_release_report(&report);
            }
        }
        Command::Morning { config, cwd, json } => {
            let path = config.map_or_else(default_config_path, Ok)?;
            let (settings, state_dir) = load_config(&path)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let (brief, md) = ted::morning::run(&bridge, &settings, &state_dir).await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&brief)?);
            } else {
                print!("{md}");
            }
        }
        Command::ReleaseNotes {
            config,
            cwd,
            command,
        } => {
            let path = config.map_or_else(default_config_path, Ok)?;
            let (settings, state_dir) = load_config(&path)?;
            let store = ted::release_notes::Store::new(&state_dir);
            match command {
                ReleaseNotesCommand::Prepare { ranges } => {
                    let specs = ranges
                        .iter()
                        .map(|r| ted::release_notes::parse_spec(r))
                        .collect::<Result<Vec<_>>>()?;
                    let bridge = RadarBridge::new(&settings.radar, &cwd);
                    let run = ted::release_notes::prepare(
                        &bridge,
                        &settings.release_notes,
                        &specs,
                        &store,
                    )
                    .await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "run": run.id,
                            "issues": run.issues,
                            "commits": run.commits,
                            "task": run.dir.join("TASK.md"),
                            "draft": run.dir.join("notes-draft.md"),
                            "result": run.dir.join("result.json"),
                            "submit": format!("ted release-notes submit {}", run.id),
                        }))?
                    );
                }
                ReleaseNotesCommand::Submit { run, file } => {
                    let state = store.submit(&run, file.as_deref())?;
                    println!(
                        "Run {} done: {}",
                        state.id,
                        state.dir.join("release-notes.md").display()
                    );
                }
                ReleaseNotesCommand::Status { run } => {
                    println!("{}", serde_json::to_string_pretty(&store.load(&run)?)?);
                }
            }
        }
        Command::Triage {
            config,
            cwd,
            command,
        } => {
            let path = config.map_or_else(default_config_path, Ok)?;
            let (settings, state_dir) = load_config(&path)?;
            let store = ted::triage::Store::new(&state_dir);
            let cfg = &settings.triage;
            match command {
                TriageCommand::Prepare => {
                    let rubric = if cfg.rubric.as_os_str().is_empty() {
                        None
                    } else {
                        let file = path
                            .parent()
                            .unwrap_or_else(|| std::path::Path::new("."))
                            .join(&cfg.rubric);
                        Some(read(&file)?)
                    };
                    let bridge = RadarBridge::new(&settings.radar, &cwd);
                    let run = ted::triage::prepare(
                        &bridge,
                        cfg,
                        &settings.jira.jql,
                        &store,
                        rubric.as_deref(),
                    )
                    .await?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "run": run.id,
                            "status": run.status,
                            "issues": run.issues,
                            "task": run.dir.join("TASK.md"),
                            "input": run.dir.join("input.json"),
                            "result": run.dir.join("result.json"),
                            "submit": format!("ted triage submit {}", run.id),
                        }))?
                    );
                }
                TriageCommand::Submit { run, file } => {
                    let state = store.submit(cfg, &run, file.as_deref())?;
                    println!("Run {} done: {} issues scored.", state.id, state.issues);
                }
                TriageCommand::Status { run } => {
                    let value = match run {
                        Some(id) => serde_json::to_value(store.load(&id)?)?,
                        None => serde_json::to_value(store.list()?)?,
                    };
                    println!("{}", serde_json::to_string_pretty(&value)?);
                }
                TriageCommand::Show { run } => {
                    let state = store.load(&run)?;
                    let result = store.result(&state)?;
                    for item in &result.items {
                        println!(
                            "{:<14} {:>3}  {:<12} {}",
                            item.key, item.score, item.readiness, item.note
                        );
                        for m in &item.missing {
                            println!("                    - {m}");
                        }
                    }
                }
            }
        }
        Command::Worklog {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let bridge = RadarBridge::new(&settings.radar, &cwd);
            let store = worklog::Store::new(&state_dir);
            match command {
                WorklogCommand::Prepare { date, force } => {
                    let date = date.unwrap_or_else(worklog::today);
                    let claim = store.claim(&date)?;
                    if let Some(existing) = store.load_claimed(&date, &claim)? {
                        if existing.has_sent_entries() {
                            bail!(
                                "Draft for {date} contains previous send attempts; cannot rebuild"
                            );
                        }
                        if !force {
                            bail!("A draft for {date} already exists; use --force to replace it");
                        }
                    }
                    let draft =
                        worklog::prepare(&bridge, &settings.worklog, &store.commit_cache(), &date)
                            .await?;
                    store.save_claimed(&draft, &claim)?;
                    print_draft(&draft);
                }
                WorklogCommand::Show { date } => {
                    let date = date.unwrap_or_else(worklog::today);
                    let draft = store
                        .load(&date)?
                        .with_context(|| format!("No draft for {date}"))?;
                    print_draft(&draft);
                }
                WorklogCommand::Inventory { date } => {
                    let date = date.unwrap_or_else(worklog::today);
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&worklog::inventory(&store, &date)?)?
                    );
                }
                WorklogCommand::ReconcilePreview {
                    date,
                    issue,
                    revision,
                    jira_id,
                } => {
                    let request = worklog::RecoveryRequest {
                        date,
                        issue,
                        revision,
                        jira_id,
                    };
                    println!(
                        "{}",
                        serde_json::to_string_pretty(
                            &worklog::recovery_preview(&bridge, &store, &request).await?
                        )?
                    );
                }
                WorklogCommand::Preview { date } => {
                    let date = date.unwrap_or_else(worklog::today);
                    let claim = store.claim(&date)?;
                    let draft = store
                        .load_claimed(&date, &claim)?
                        .context("No worklog draft")?;
                    let preview = worklog::preview(&bridge, &settings.worklog, &draft).await?;
                    println!("{}", serde_json::to_string_pretty(&preview)?);
                }
                WorklogCommand::Send {
                    date,
                    expected,
                    yes,
                } => {
                    if !yes {
                        bail!("Explicit --yes and exact --expected preview token required");
                    }

                    let date = date.unwrap_or_else(worklog::today);
                    let claim = store.claim(&date)?;
                    let mut draft = store
                        .load_claimed(&date, &claim)?
                        .with_context(|| format!("No draft for {date}"))?;
                    worklog::send(
                        &bridge,
                        &settings.worklog,
                        &store,
                        &mut draft,
                        &expected,
                        &claim,
                    )
                    .await?;
                    print_draft(&draft);
                    if draft.entries.iter().any(|e| {
                        matches!(
                            e.status,
                            worklog::EntryStatus::Failed
                                | worklog::EntryStatus::Blocked
                                | worklog::EntryStatus::Uncertain
                        )
                    }) {
                        bail!(
                            "Some worklog entries were not confirmed; inspect saved receipts before retrying"
                        );
                    }
                }
            }
        }
        Command::Radar {
            config,
            cwd,
            command,
        } => {
            let settings = TedConfig::parse(&read(&config)?)?;
            settings.validate()?;
            let request = match &command {
                RadarCommand::JiraIssue { key, .. } => {
                    #[cfg(feature = "direct-radar-read")]
                    if matches!(&command, RadarCommand::JiraIssue { direct: true, .. }) {
                        bail!("Direct Jira issue read requires the dedicated CLI owner");
                    }
                    ReadRequest::JiraIssue { key }
                }
                RadarCommand::ConfluencePage { id } => ReadRequest::ConfluencePage { id },
                RadarCommand::BbDiff { project, repo, pr } => ReadRequest::BitbucketDiff {
                    project,
                    repo,
                    pr: *pr,
                },
                RadarCommand::BbPr { project, repo, pr } => ReadRequest::BitbucketPr {
                    project,
                    repo,
                    pr: *pr,
                },
                RadarCommand::BbActivities { project, repo, pr } => {
                    ReadRequest::BitbucketActivities {
                        project,
                        repo,
                        pr: *pr,
                    }
                }
            };
            let result = RadarBridge::new(&settings.radar, &cwd)
                .read(request)
                .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::Agent {
            command:
                AgentCommand::Inventory {
                    config,
                    issue,
                    kind,
                    state,
                    limit,
                },
        } => {
            let (_, state_dir) = load_config(&config)?;
            let request = ted::agent_inventory::Request {
                issue,
                kind,
                state,
                limit,
            };
            println!(
                "{}",
                serde_json::to_string_pretty(&ted::agent_inventory::inventory(
                    &state_dir, &request
                )?)?
            );
        }
        Command::Agent {
            command: AgentCommand::Tasks { config },
        } => {
            let (_, state_dir) = load_config(&config)?;
            let store = ted::review_task::Store::new(&state_dir);
            let waiting: Vec<_> = store
                .list()?
                .into_iter()
                .filter(|r| r.status == ted::review_task::RunStatus::Waiting)
                .map(|r| {
                    serde_json::json!({
                        "kind": "review",
                        "run": r.id,
                        "pr": format!("{}/{}#{}", r.project, r.repo, r.pr),
                        "dir": r.dir,
                        "task": r.dir.join("TASK.md"),
                        "submit": format!("ted review submit {}", r.id),
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&waiting)?);
        }
        Command::Agent {
            command:
                AgentCommand::Run {
                    config,
                    dir,
                    terminal,
                    model,
                },
        } => {
            let (settings, state_dir) = load_config(&config)?;
            run_agent(
                &settings.agent,
                &state_dir,
                &dir,
                terminal,
                model.as_deref(),
            )
            .await?;
        }
        Command::Agent {
            command:
                AgentCommand::Models {
                    config,
                    ping,
                    model,
                },
        } => {
            let (settings, _) = load_config(&config)?;
            let ai = &settings.agent.ai;
            if !ai.enabled() {
                println!("[agent.ai] base_url is not set.");
            }
            for (name, var, set) in ai.describe() {
                let mark = if name == ai.model { " (default)" } else { "" };
                println!(
                    "{name}{mark}  token {var}: {}",
                    if set { "set" } else { "MISSING" }
                );
                if ping && set && model.as_deref().is_none_or(|m| m == name) {
                    match ai.ping(&name).await {
                        Ok(r) => println!("  ping: {r}"),
                        Err(e) => println!("  ping failed: {e:#}"),
                    }
                }
            }
        }
        Command::Agent {
            command:
                AgentCommand::Chat {
                    config,
                    model,
                    send,
                },
        } => {
            if !send {
                bail!("Text chat requires explicit --send; review the text before transmitting it");
            }
            let (settings, _) = load_config(&config)
                .map_err(|_| anyhow::anyhow!("Text chat configuration could not be loaded"))?;
            if !settings.agent.ai.text_chat_enabled {
                bail!("Text chat is disabled; enable [agent.ai] text_chat_enabled explicitly");
            }
            // Stdin avoids prompt disclosure in process argv/history. Read a
            // bounded explicit input; no editor/clipboard/config/session scan.
            use std::io::Read;
            let mut bytes = Vec::new();
            std::io::stdin()
                .take((ted::internal_ai::MAX_PROMPT_BYTES + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|_| anyhow::anyhow!("Text chat input could not be read"))?;
            let prompt = String::from_utf8(bytes)
                .map_err(|_| anyhow::anyhow!("Text chat input must be UTF-8"))?;
            let reply = tokio::select! {
                biased;
                _ = tokio::signal::ctrl_c() => bail!("Text chat cancelled; request not retried"),
                result = ted::internal_ai::chat(&settings.agent.ai, model.as_deref(), &prompt) => result?,
            };
            // JSON keeps terminal control characters escaped. No automatic
            // agent dispatch, tool execution or application-state mutation.
            println!("{}", serde_json::to_string(&reply)?);
        }
        Command::Agent {
            command: AgentCommand::Prompt { action },
        } => {
            use ted::prompt_improvement as prompt;
            match action {
                PromptAction::Prepare => {
                    let draft: prompt::DraftInput = prompt::read_input(std::io::stdin().lock())?;
                    let result = prompt::prepare(&draft)?;
                    println!("{}", serde_json::to_string(&result)?);
                }
                PromptAction::Compare => {
                    let input: prompt::CompareInput = prompt::read_input(std::io::stdin().lock())?;
                    let result = prompt::compare(input)?;
                    println!("{}", serde_json::to_string(&result)?);
                }
                PromptAction::Target { config, model } => {
                    let loaded = prompt::load_target(&config)?;
                    let draft: prompt::DraftInput = prompt::read_input(std::io::stdin().lock())?;
                    let target = prompt::target_preview(&loaded, model.as_deref(), &draft)?;
                    println!("{}", serde_json::to_string(&target)?);
                }
                PromptAction::Improve {
                    config,
                    model,
                    send,
                } => {
                    if !send {
                        bail!(
                            "Prompt improvement requires explicit --send; review the outbound preview first"
                        );
                    }
                    let input: prompt::ImproveInput = prompt::read_input(std::io::stdin().lock())?;
                    let loaded = prompt::load_target(&config)?;
                    let result = tokio::select! {
                        biased;
                        _ = tokio::signal::ctrl_c() => bail!("Prompt improvement cancelled; request not retried"),
                        result = prompt::improve(&loaded, model.as_deref(), input, send) => result?,
                    };
                    println!("{}", serde_json::to_string(&result)?);
                }
            }
        }
        Command::Agent {
            command:
                AgentCommand::UiPlan {
                    action: UiPlanAction::Preview,
                },
        } => {
            let result = ted::ui_action_plan::read_preview(std::io::stdin().lock())?;
            println!("{}", serde_json::to_string(&result)?);
        }
        Command::Agent {
            command: AgentCommand::Stop { config, run },
        } => {
            let (_, state_dir) = load_config(&config)?;
            ted::agent_run::Launcher::new(&state_dir).stop(&run)?;
            println!("Run {run} stopped.");
        }
        Command::Agent {
            command: AgentCommand::Runs { config },
        } => {
            let (_, state_dir) = load_config(&config)?;
            let runs = ted::agent_run::Launcher::new(&state_dir).list()?;
            println!("{}", serde_json::to_string_pretty(&runs)?);
        }
        Command::Agent {
            command: AgentCommand::Log { config, run },
        } => {
            let (_, state_dir) = load_config(&config)?;
            let launcher = ted::agent_run::Launcher::new(&state_dir);
            let record = launcher.get(&run)?;
            if record.log.as_os_str().is_empty() {
                println!("This run used a terminal window; its output is not saved.");
            } else {
                print!("{}", launcher.read_log(&run, 0)?.0);
            }
        }
        Command::Workspace {
            config,
            cwd,
            request,
            yes,
        } => {
            let req = workspace_cli::request(&request, yes)?;
            let (settings, state_dir) = load_config(&config)?;
            emit(&ted::workspace::execute(req, &settings, &cwd, &state_dir).await?)?;
        }
        Command::Work {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let store = ted::work::Store::new(&state_dir);
            let print = |work: &ted::work::Work| -> Result<()> {
                println!("{}", serde_json::to_string_pretty(work)?);
                Ok(())
            };
            match command {
                WorkCommand::Analysis { command } => emit(
                    &ted::workspace::execute(command.into_request()?, &settings, &cwd, &state_dir)
                        .await?,
                )?,
                WorkCommand::List => println!("{}", serde_json::to_string_pretty(&store.keys()?)?),
                WorkCommand::Show { key } => {
                    let work = store.load(&key)?;
                    let mut value = serde_json::to_value(&work)?;
                    value["draft_digest"] = serde_json::to_value(
                        work.analysis.as_ref().map(ted::analysis_work::draft_digest),
                    )?;
                    value["package_binding_digest"] = work.package_binding_digest().into();
                    value["package_bindings_need_review"] =
                        work.package_bindings_need_review().into();
                    value["planning_only_packages"] =
                        serde_json::json!(work.planning_only_package_ids());
                    value["plan_file"] = store
                        .dir(&key)?
                        .join("plan.md")
                        .display()
                        .to_string()
                        .into();
                    println!("{}", serde_json::to_string_pretty(&value)?);
                }
                WorkCommand::ReadModel { key } => emit(
                    &ted::workspace::execute(
                        ted::workspace::Request::ReadModel { key },
                        &settings,
                        &cwd,
                        &state_dir,
                    )
                    .await?,
                )?,
                WorkCommand::AgentAuditTimeline {
                    key,
                    session,
                    limit,
                } => emit(
                    &ted::workspace::execute(
                        ted::workspace::Request::AgentAuditTimeline {
                            key,
                            session,
                            limit,
                        },
                        &settings,
                        &cwd,
                        &state_dir,
                    )
                    .await?,
                )?,
                WorkCommand::TodayQueue { keys } => emit(
                    &ted::workspace::execute(
                        ted::workspace::Request::TodayQueue { keys },
                        &settings,
                        &cwd,
                        &state_dir,
                    )
                    .await?,
                )?,
                WorkCommand::Overlap {
                    left_key,
                    left_session,
                    right_key,
                    right_session,
                } => emit(
                    &ted::workspace::execute(
                        ted::workspace::Request::AgentOverlap {
                            left: ted::agent_overlap::Selection {
                                key: left_key,
                                session: left_session,
                            },
                            right: ted::agent_overlap::Selection {
                                key: right_key,
                                session: right_session,
                            },
                        },
                        &settings,
                        &cwd,
                        &state_dir,
                    )
                    .await?,
                )?,
                WorkCommand::Memory { key, limit } => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&ted::project_memory::snapshot(
                            &state_dir, &key, limit
                        )?)?
                    );
                }
                WorkCommand::Note { key, text } => store.add_note(&key, &text)?,
                WorkCommand::Timeline { key } => {
                    for e in store.timeline(&key)? {
                        println!(
                            "{}  {:<8} {}",
                            e.at.chars().take(16).collect::<String>().replace('T', " "),
                            e.kind,
                            e.text
                        );
                    }
                }
                WorkCommand::DevelopmentPreflight {
                    key,
                    services,
                    require_complete_scope,
                    expected_revision,
                    expected_draft_digest,
                    expected_binding,
                } => emit(
                    &ted::workspace::execute(
                        ted::workspace::Request::DevelopmentPreflight {
                            key,
                            services,
                            require_complete_scope,
                            expected_revision,
                            expected_draft_digest,
                            expected_binding,
                        },
                        &settings,
                        &cwd,
                        &state_dir,
                    )
                    .await?,
                )?,
                WorkCommand::Subtasks {
                    key,
                    packages,
                    issue_type,
                    approve,
                } => {
                    if approve {
                        settings
                            .jira
                            .development
                            .guard_legacy_create(&key, &issue_type)?;
                    }
                    let proposal = store.subtask_proposal(&key, &packages)?;
                    if proposal.is_empty() {
                        println!("No package waits for a sub-task.");
                    } else if !approve {
                        println!("Would create under {key} (add --approve to create):");
                        for p in &proposal {
                            println!("  {}  {}", p.id, p.title);
                        }
                    } else {
                        let bridge = RadarBridge::new(&settings.radar, &cwd);
                        for (id, sub) in store
                            .create_subtasks(&bridge, &key, &issue_type, &proposal)
                            .await?
                        {
                            println!("{id} -> {sub}");
                        }
                    }
                }
                WorkCommand::Prepare {
                    key,
                    run,
                    terminal,
                    max_chars,
                } => {
                    let dir = store
                        .prepare(&RadarBridge::new(&settings.radar, &cwd), &key, max_chars)
                        .await?;
                    println!("Folder: {}", dir.display());
                    println!("Task:   {}", dir.join("TASK.md").display());
                    if run {
                        run_agent(&settings.agent, &state_dir, &dir, terminal, None).await?;
                    }
                }
                WorkCommand::Submit { key } => {
                    let work = store.submit(&key)?;
                    println!("Plan stored; {} package(s).", work.packages.len());
                }
                WorkCommand::Package {
                    command:
                        PackageCommand::Add {
                            key,
                            title,
                            repo,
                            branch,
                        },
                } => print(&store.add_package(&key, &title, &repo, &branch)?)?,
                WorkCommand::Package {
                    command:
                        PackageCommand::Set {
                            key,
                            id,
                            status,
                            pr_url,
                            note,
                            branch,
                            expected_binding,
                            expected_subtask,
                            expected_repo,
                            confirm_binding,
                        },
                } => print(&store.set_package_guarded(
                    &key,
                    &id,
                    status.as_deref(),
                    pr_url.as_deref(),
                    note.as_deref(),
                    branch.as_deref(),
                    ted::work::BindingConsent {
                        expected_binding: expected_binding.as_deref(),
                        expected_subtask: expected_subtask.as_deref(),
                        expected_repo: expected_repo.as_deref(),
                        confirm_binding,
                    },
                )?)?,
                WorkCommand::Package {
                    command:
                        PackageCommand::Review {
                            key,
                            expected_binding,
                            confirm_binding,
                        },
                } => print(&store.review_package_bindings(
                    &key,
                    &expected_binding,
                    confirm_binding,
                )?)?,
                WorkCommand::Session {
                    command:
                        SessionCommand::Start {
                            key,
                            agent,
                            external_id,
                            url,
                            package,
                            note,
                        },
                } => {
                    let (_, id) =
                        store.start_session(&key, &agent, &external_id, &url, &package, &note)?;
                    println!("{id}");
                }
                WorkCommand::Session {
                    command: SessionCommand::End { key, id, note },
                } => print(&store.end_session(&key, &id, note.as_deref())?)?,
            }
        }
        Command::Approvals {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let store = ted::approvals::Store::new(&state_dir);
            match command {
                ApprovalsCommand::List => emit(&store.summary()?)?,
                ApprovalsCommand::Show { id } => emit(&serde_json::to_value(store.show(&id)?)?)?,
                ApprovalsCommand::Edit {
                    id,
                    expected,
                    patch_file,
                } => {
                    #[derive(serde::Deserialize)]
                    #[serde(deny_unknown_fields)]
                    struct Patch {
                        #[serde(default)]
                        text: Option<String>,
                        #[serde(default)]
                        drafts: Vec<ted::approvals::DraftEdit>,
                    }
                    let patch: Patch =
                        serde_json::from_str(&std::fs::read_to_string(&patch_file)?)?;
                    let edit = ted::approvals::Edit {
                        expected,
                        text: patch.text,
                        drafts: patch.drafts,
                    };
                    emit(&serde_json::to_value(store.edit(&id, &edit)?)?)?;
                }
                ApprovalsCommand::Approve { id, expected, yes } => {
                    let bridge = RadarBridge::new(&settings.radar, &cwd);
                    let request = ted::approvals::Approve {
                        expected,
                        confirmed: yes,
                    };
                    emit(&serde_json::to_value(
                        store.approve(&bridge, &id, &request).await?,
                    )?)?;
                }
                ApprovalsCommand::Reject { id } => {
                    emit(&serde_json::to_value(store.reject(&id)?)?)?
                }
            }
        }
        Command::Review {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let store = ted::review_task::Store::new(&state_dir);
            match command {
                ReviewCommand::Prepare {
                    project,
                    repo,
                    pr,
                    run: start,
                    terminal,
                } => {
                    let run = store
                        .prepare(
                            &RadarBridge::new(&settings.radar, &cwd),
                            &settings.prs,
                            &project,
                            &repo,
                            pr,
                        )
                        .await?;
                    println!("Run {} ({:?})", run.id, run.status);
                    println!("Folder: {}", run.dir.display());
                    println!("Task:   {}", run.dir.join("TASK.md").display());
                    if start {
                        run_agent(&settings.agent, &state_dir, &run.dir, terminal, None).await?;
                    }
                }
                ReviewCommand::Submit { run } => {
                    let run = store.submit(&ted::prs::DraftStore::new(&state_dir), &run)?;
                    println!(
                        "Run {} done: {} draft(s) stored for the PR screen.",
                        run.id, run.drafts
                    );
                }
                ReviewCommand::Status { run } => {
                    let out = match run {
                        Some(id) => serde_json::to_value(store.load(&id)?)?,
                        None => serde_json::to_value(store.list()?)?,
                    };
                    println!("{}", serde_json::to_string_pretty(&out)?);
                }
            }
        }
        Command::Compare {
            config,
            cwd,
            command,
        } => {
            use ted::compare::{Cache, api, store::Store};
            let (settings, state_dir) = load_config(&config)?;
            let cfg = &settings.compare;
            let cache = Cache::default();
            let store = Store::new(&state_dir);
            let output = match command {
                CompareCommand::Overview => {
                    serde_json::to_value(api::overview(cfg, &cache, &store.exclusions()?)?)?
                }
                CompareCommand::Diff {
                    service,
                    comparison,
                } => {
                    let mut view =
                        api::diff_view(cfg, &cache, &store.exclusions()?, &service, &comparison)?;
                    view.left.lines.clear();
                    view.right.lines.clear();
                    serde_json::to_value(view)?
                }
                CompareCommand::Apply {
                    service,
                    comparison,
                    to,
                    allow_delete,
                    dry_run,
                    keys,
                } => {
                    let request = api::ApplyRequest {
                        service,
                        comparison,
                        to,
                        keys,
                        overrides: Default::default(),
                        allow_delete,
                    };
                    if dry_run {
                        serde_json::to_value(api::preview(cfg, &cache, &request)?)?
                    } else {
                        serde_json::to_value(api::apply(cfg, &cache, &store, &request)?)?
                    }
                }
                CompareCommand::ImportExclusions { file, dry_run } => {
                    let text = std::fs::read_to_string(&file)
                        .with_context(|| format!("{} okunamadı", file.display()))?;
                    let (list, report) =
                        ted::compare::import::legacy_exclusions(cfg, &store.exclusions()?, &text)?;
                    if !dry_run && report.imported > 0 {
                        store.save_exclusions(list)?;
                    }
                    serde_json::json!({ "dry_run": dry_run, "report": report })
                }
                CompareCommand::GitState {
                    service,
                    comparison,
                    side,
                } => {
                    let file = api::side_path(cfg, &service, &comparison, &side)?;
                    let root = ted::compare::git::repo_root(&file)?;
                    serde_json::to_value(ted::compare::git::state(&root).await?)?
                }
                CompareCommand::Git {
                    service,
                    comparison,
                    side,
                    action,
                } => {
                    use ted::compare::git::{self, Choice, GitAction, Side};
                    let file = api::side_path(cfg, &service, &comparison, &side)?;
                    let root = git::repo_root(&file)?;
                    let parse_choice = |c: &str| -> Result<Choice> {
                        serde_json::from_value(serde_json::Value::String(c.to_lowercase()))
                            .with_context(|| format!("Geçersiz seçim: {c}"))
                    };
                    let (request, dry_run) = match action {
                        CompareGitCommand::Conflicts { file } => {
                            let current = git::state(&root).await?;
                            let files = match file {
                                Some(f) => vec![f],
                                None => current.conflict_files,
                            };
                            let mut views = Vec::new();
                            for f in files {
                                let text = git::conflict_text(&root, &f).await?;
                                views.push(api::conflict_view(cfg, &f, &text, 3)?);
                            }
                            println!("{}", serde_json::to_string_pretty(&views)?);
                            return Ok(());
                        }
                        CompareGitCommand::Stash {
                            message,
                            dry_run,
                            files,
                        } => (GitAction::Stash { message, files }, dry_run),
                        CompareGitCommand::StashApply {
                            index,
                            pop,
                            dry_run,
                        } => (GitAction::StashApply { index, pop }, dry_run),
                        CompareGitCommand::StashDrop { index, dry_run } => {
                            (GitAction::StashDrop { index }, dry_run)
                        }
                        CompareGitCommand::Resolve {
                            file,
                            take,
                            choices,
                            dry_run,
                        } => {
                            let action = match (take.as_deref(), choices.is_empty()) {
                                (Some("ours"), true) => GitAction::ResolveFile {
                                    file,
                                    take: Side::Ours,
                                },
                                (Some("theirs"), true) => GitAction::ResolveFile {
                                    file,
                                    take: Side::Theirs,
                                },
                                (None, false) => GitAction::ResolveBlocks {
                                    file,
                                    choices: choices
                                        .iter()
                                        .map(|c| parse_choice(c))
                                        .collect::<Result<_>>()?,
                                },
                                _ => bail!(
                                    "--take ours|theirs veya --choices gerekli (ikisi birden olmaz)"
                                ),
                            };
                            (action, dry_run)
                        }
                    };
                    if dry_run {
                        git::preview(&root, &request).await?
                    } else {
                        let message = git::run(&root, &request).await?;
                        cache.clear();
                        serde_json::json!({ "message": message, "state": git::state(&root).await? })
                    }
                }
                CompareCommand::Story { key } => serde_json::to_value(
                    ted::compare::story::check(&RadarBridge::new(&settings.radar, &cwd), cfg, &key)
                        .await?,
                )?,
                CompareCommand::History => serde_json::to_value(store.history()?)?,
                CompareCommand::Undo { id } => serde_json::to_value(store.undo(&id)?)?,
            };
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
        Command::Trace {
            config,
            cwd,
            field,
            env,
            streams,
            range,
            value,
        } => {
            let (settings, _) = load_config(&config)?;
            let request = ted::trace::SearchRequest {
                value,
                field,
                environment: env,
                streams,
                range_seconds: range,
            };
            let result = ted::trace::search(
                &RadarBridge::new(&settings.radar, &cwd),
                &settings.trace,
                &request,
            )
            .await?;
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
        Command::LogInspect {
            config,
            cwd,
            command,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let (name, args) = match command {
                LogInspectCommand::TraceConfig => ("ted_trace_config", serde_json::json!({})),
                LogInspectCommand::TraceSearch {
                    field,
                    env,
                    streams,
                    range,
                    value,
                } => (
                    "ted_trace_search",
                    serde_json::json!({
                        "field":field,"environment":env,"streams":streams,"range_seconds":range,"value":value
                    }),
                ),
                LogInspectCommand::AnalyzerConfig => ("ted_analyzer_config", serde_json::json!({})),
                LogInspectCommand::AnalyzerReportInventory { env } => (
                    "ted_analyzer_report_inventory",
                    serde_json::json!({"environment":env}),
                ),
                LogInspectCommand::AnalyzerReportSummary { env, id } => (
                    "ted_analyzer_report_summary",
                    serde_json::json!({"environment":env,"id":id}),
                ),
                LogInspectCommand::AnalyzerRun {
                    query,
                    env,
                    streams,
                    days,
                    from,
                    to,
                } => (
                    "ted_analyzer_run",
                    serde_json::json!({
                        "query_id":query,"environment":env,"streams":streams,"days":days,"from":from,"to":to
                    }),
                ),
            };
            emit(&ted::mcp_log_inspection::call(name, args, &settings, &cwd, &state_dir).await?)?;
        }
        Command::Analyze {
            config,
            cwd,
            query,
            env,
            streams,
            days,
            top,
            out,
        } => {
            let (settings, state_dir) = load_config(&config)?;
            let analyzer_config =
                ted::analyzer::QueryStore::new(&state_dir).effective(&settings.analyzer);
            let query_id = match query.as_str() {
                "" => analyzer_config
                    .queries
                    .first()
                    .map(|q| q.id.clone())
                    .context("[analyzer] has no queries")?,
                id => id.to_string(),
            };
            let request = ted::analyzer::RunRequest {
                query_id,
                environment: env,
                streams,
                days,
                ..Default::default()
            };
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let progress = |p: ted::analyzer::Progress| {
                eprintln!("{}: {} istek, {} mesaj", p.phase, p.requests, p.messages)
            };
            let mut result = ted::analyzer::run(
                &RadarBridge::new(&settings.radar, &cwd),
                &analyzer_config,
                &settings.trace.environments,
                &request,
                &cancel,
                &progress,
            )
            .await?;
            if let Some(top) = top {
                result.groups.truncate(top);
            }
            let json = serde_json::to_string_pretty(&result)?;
            match out {
                Some(path) => {
                    std::fs::write(&path, json)
                        .with_context(|| format!("Cannot write {}", path.display()))?;
                    println!("{}", path.display());
                }
                None => println!("{json}"),
            }
        }
        Command::MockRadar { fixture, args } => {
            let output = MockRadar::from_json(&read(&fixture)?)?.execute(&args)?;
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
    }
    Ok(())
}

/// Starts the freshly installed ted with the same configuration; the browser tab stays
/// valid because the new daemon reuses the session token.
fn restart_daemon(config: &std::path::Path, cwd: &std::path::Path) -> Result<()> {
    let exe = std::env::current_exe()?;
    println!("Restarting TED after the update...");
    ted::background_process::command(&exe)
        .arg("daemon")
        .arg("--config")
        .arg(std::path::absolute(config).unwrap_or_else(|_| config.to_path_buf()))
        .arg("--cwd")
        .arg(std::path::absolute(cwd).unwrap_or_else(|_| cwd.to_path_buf()))
        .args(["--no-open", "--keep-session"])
        .spawn()
        .with_context(|| format!("Cannot start {}", exe.display()))?;
    Ok(())
}

/// ./ted.toml if present, else ted.toml next to the executable; that file is created
/// from the bundled example when missing so a double-clicked ted.exe still starts.
fn default_config_path() -> Result<PathBuf> {
    let local = PathBuf::from("ted.toml");
    if local.is_file() {
        return Ok(local);
    }
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    let path = exe_dir.join("ted.toml");
    if !path.is_file() {
        fs::write(&path, include_str!("../ted.example.toml"))
            .with_context(|| format!("Cannot create {}", path.display()))?;
        eprintln!(
            "Created {} from the example; edit it, then restart TED.",
            path.display()
        );
    }
    Ok(path)
}

/// Loads and validates the configuration; returns it with the resolved state directory.
fn load_config(path: &PathBuf) -> Result<(TedConfig, PathBuf)> {
    let config = TedConfig::parse(&read(path)?)?;
    config.validate()?;
    let state_dir = if config.daemon.state_dir.is_absolute() {
        config.daemon.state_dir.clone()
    } else {
        path.parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join(&config.daemon.state_dir)
    };
    Ok((config, state_dir))
}

/// Durable workflow tasks can be created/resumed headlessly. The desktop
/// daemon alone owns automatic agent-process lifecycle; headless calls never
/// start a shell/process launcher that would die with the CLI/MCP session.
fn configured_workflow_runner<'a>(
    config: &'a TedConfig,
    state_dir: &'a std::path::Path,
    cwd: &'a std::path::Path,
) -> ted::workflow_runner::Runner<'a> {
    ted::workflow_runner::Runner {
        config,
        state_dir,
        radar_cwd: cwd,
        launcher: None,
    }
}

fn emit(value: &serde_json::Value) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}

fn print_release_report(report: &ted::releases::Report) {
    use ted::releases::Status;
    println!("checked {}", report.checked_at);
    for s in &report.services {
        let status = match s.status {
            Status::Current => "current",
            Status::Outdated => "OUTDATED",
            Status::NotFound => "not found",
            Status::NotBranch => "not a branch (skipped)",
            Status::NoRepo => "no repo configured",
            Status::Error => "ERROR",
        };
        println!("{:<28} {:<40} {status}", s.service, s.live);
        if s.status == Status::Outdated {
            println!(
                "{:<28} newer ({}): {}",
                "",
                s.newer_count,
                s.newer.join(", ")
            );
        }
        if let Some(e) = &s.error {
            println!("{:<28} {e}", "");
        }
    }
}

fn print_draft(draft: &worklog::Draft) {
    println!(
        "{}  target {}m, already logged {}m, draft {}m",
        draft.date,
        draft.target_minutes,
        draft.already_logged_minutes,
        draft.total_minutes()
    );
    for warning in &draft.warnings {
        println!("  ! {warning}");
    }
    for entry in &draft.entries {
        let status = match entry.status {
            worklog::EntryStatus::Draft => "draft",
            worklog::EntryStatus::Sent => "sent",
            worklog::EntryStatus::Failed => "FAILED",
            worklog::EntryStatus::Uncertain => "UNCERTAIN — DO NOT RETRY",
            worklog::EntryStatus::Blocked => "PREFLIGHT BLOCKED — RECHECK EXACT ONLY",
        };
        println!(
            "  {:<12} {:>4}m  {:<6} {}",
            entry.key, entry.minutes, status, entry.comment
        );
        if let Some(error) = &entry.error {
            println!("               {error}");
        }
    }
}

fn read(path: &PathBuf) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("Cannot read {}", path.display()))
}

/// Starts the configured agent command in a task folder and follows it until it ends.
async fn run_agent(
    config: &ted::agent_run::AgentConfig,
    state_dir: &std::path::Path,
    dir: &std::path::Path,
    terminal: bool,
    model: Option<&str>,
) -> Result<()> {
    use ted::agent_run::{RunMode, RunStatus};
    let launcher = std::sync::Arc::new(ted::agent_run::Launcher::new(state_dir));
    let mode = terminal.then_some(RunMode::Terminal);
    let run = launcher.start(config, dir, mode, model)?;
    println!("Agent run {} started: {}", run.id, run.command.join(" "));
    if run.mode == RunMode::Terminal {
        println!(
            "A terminal window opened in {}; waiting until it closes.",
            run.dir.display()
        );
    }
    let mut offset = 0;
    loop {
        let (text, next) = launcher.read_log(&run.id, offset)?;
        print!("{text}");
        offset = next;
        let now = launcher.get(&run.id)?;
        if now.status != RunStatus::Running {
            let (rest, _) = launcher.read_log(&run.id, offset)?;
            print!("{rest}");
            println!(
                "Agent run {}: {:?}, exit code {}, {} s.",
                now.id,
                now.status,
                now.exit_code.map_or("-".into(), |c| c.to_string()),
                now.duration_secs.unwrap_or(0)
            );
            return Ok(());
        }
        tokio::select! {
            () = tokio::time::sleep(std::time::Duration::from_millis(300)) => {}
            _ = tokio::signal::ctrl_c() => {
                let _ = launcher.stop(&run.id);
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
    }
}
