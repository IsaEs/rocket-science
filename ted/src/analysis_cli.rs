//! Local analysis CLI adapter; operations are dispatched to the same workspace
//! use case as authenticated HTTP and stdio MCP. No provider process is launched.
use anyhow::{Context, Result, ensure};
use clap::{Subcommand, ValueEnum};
use std::{fs, io::Read, path::PathBuf};
use ted::{
    analysis_work::{AnalysisDraft, DevelopmentMode},
    workspace::{CliProvider, Request},
};

// 40,000 decoded bytes maximum; JSON may use up to six escaped bytes per
// decoded ASCII byte. Bound the input before parsing; domain limits still apply.
const MAX_DRAFT_JSON: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Provider {
    Claude,
    Copilot,
}
impl From<Provider> for CliProvider {
    fn from(value: Provider) -> Self {
        match value {
            Provider::Claude => Self::Claude,
            Provider::Copilot => Self::Copilot,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Mode {
    SameSession,
    NewSession,
}
impl From<Mode> for DevelopmentMode {
    fn from(value: Mode) -> Self {
        match value {
            Mode::SameSession => Self::SameSession,
            Mode::NewSession => Self::NewSession,
        }
    }
}

#[derive(Subcommand)]
pub enum AnalysisCommand {
    /// Read local analysis, current approval, and manual instructions (JSON).
    Get { key: String },
    /// Prepare the analysis record; never launch a native provider process.
    Start {
        key: String,
        #[arg(long, value_enum)]
        provider: Option<Provider>,
        /// Optional absolute analysis session directory (not the Radar cwd).
        #[arg(long)]
        session_cwd: Option<PathBuf>,
    },
    /// Save the full structured draft using its exact current revision.
    Save {
        key: String,
        #[arg(long)]
        expected_revision: u64,
        /// JSON file containing all six draft fields.
        #[arg(long)]
        draft: PathBuf,
    },
    /// Fails closed: only the user can approve, in the TED desktop window.
    Approve {
        key: String,
        #[arg(long)]
        expected_revision: u64,
        /// Kept for compatibility. Approval needs a proof only the TED desktop window can
        /// mint, so this command always fails closed; the user approves in the window.
        #[arg(long)]
        confirmed: bool,
        #[arg(long, value_enum)]
        provider: Option<Provider>,
        /// Existing choice is retained; new approvals require the desktop.
        #[arg(long, value_enum)]
        mode: Option<Mode>,
        #[arg(long)]
        accept_questions: bool,
        #[arg(long, default_value = "")]
        question_reason: String,
    },
    /// Prepare a failed first launch again only when explicitly confirmed.
    Retry {
        key: String,
        #[arg(long)]
        id: String,
        #[arg(long)]
        external_id: String,
        #[arg(long)]
        confirmed: bool,
    },
}

fn read_draft(path: PathBuf) -> Result<AnalysisDraft> {
    let meta = fs::symlink_metadata(&path).context("Analiz JSON dosyası okunamadı")?;
    ensure!(
        meta.is_file(),
        "Analiz JSON girdisi normal bir dosya olmalı"
    );
    ensure!(
        meta.len() <= MAX_DRAFT_JSON,
        "Analiz JSON dosyası çok büyük"
    );
    let file = fs::File::open(path).context("Analiz JSON dosyası açılamadı")?;
    ensure!(
        file.metadata()?.is_file(),
        "Analiz JSON girdisi normal bir dosya olmalı"
    );
    let mut bytes = Vec::new();
    file.take(MAX_DRAFT_JSON + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_DRAFT_JSON,
        "Analiz JSON dosyası çok büyük"
    );
    serde_json::from_slice(&bytes).context("Geçersiz analiz JSON taslağı")
}

impl AnalysisCommand {
    pub fn into_request(self) -> Result<Request> {
        Ok(match self {
            Self::Get { key } => Request::AnalysisGet { key },
            Self::Start {
                key,
                provider,
                session_cwd,
            } => Request::AnalysisStart {
                key,
                provider: provider.map(Into::into),
                cwd: session_cwd,
            },
            Self::Save {
                key,
                expected_revision,
                draft,
            } => Request::AnalysisSave {
                key,
                expected_revision,
                draft: read_draft(draft)?,
            },
            Self::Approve {
                key,
                expected_revision,
                confirmed,
                provider,
                mode,
                accept_questions,
                question_reason,
            } => Request::AnalysisApprove {
                expected_same_session: None,
                key,
                expected_revision,
                confirmed,
                provider: provider.map(Into::into),
                mode: mode.map(Into::into),
                accept_questions,
                question_reason,
            },
            Self::Retry {
                key,
                id,
                external_id,
                confirmed,
            } => Request::AnalysisRetry {
                key,
                id,
                external_id,
                confirmed,
            },
        })
    }
}
