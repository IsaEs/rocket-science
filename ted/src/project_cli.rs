//! Typed CLI adapter for the same project use case as HTTP and MCP.
//! No arbitrary Git command, absolute worktree path or native editor launch.
use anyhow::{Context, Result, ensure};
use clap::Subcommand;
use std::{io::Read, path::PathBuf};
use ted::project_workspace::Action;

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Discover verified local worktrees of the Jira issue and its exact children.
    List,
    /// List files and changes in a worktree identified by project list.
    Inspect {
        #[arg(long)]
        tree: String,
    },
    /// Read one small regular text file and its exact revision.
    Read {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        path: String,
    },
    /// Read the local uncommitted Git diff of one changed file.
    Diff {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        path: String,
    },
    /// Literal text search (case-sensitive, one line, at most 256 bytes) in the
    /// Java/Rust/TypeScript files of a verified worktree; read-only, no index.
    SearchText {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        query: String,
        /// Result limit, 1-200 (default 50).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Find classes, interfaces, enums, records, methods and functions by name
    /// (case-insensitive substring; Java, TypeScript, TSX); read-only, no index.
    SearchSymbols {
        #[arg(long)]
        tree: String,
        /// Symbol name (or part of it), at most 128 bytes, no whitespace.
        #[arg(long)]
        query: String,
        /// Only one kind: class, interface, enum, record, annotation, type,
        /// namespace, method, constructor, function.
        #[arg(long)]
        kind: Option<String>,
        /// Result limit, 1-200 (default 50).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Impact and test candidates for one symbol name: where the name occurs
    /// besides its declaration, with evidence and confidence. Name evidence
    /// only, not a call graph or coverage; read-only, no index.
    Impact {
        #[arg(long)]
        tree: String,
        /// One identifier (letters, digits, `_`, `$`), at most 128 bytes.
        #[arg(long)]
        symbol: String,
        /// Result limit, 1-200 (default 50).
        #[arg(long)]
        limit: Option<usize>,
    },
    /// List exact configured live references matching the worktree repository.
    Baselines {
        #[arg(long)]
        tree: String,
    },
    /// List branch commits and committed changes against an exact live reference.
    History {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
    },
    /// List changes in one commit proven in the selected live-to-HEAD history.
    HistoryCommit {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
        #[arg(long)]
        commit: String,
    },
    /// Read one exact committed file diff with unchanged live baseline and HEAD.
    HistoryDiff {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
        #[arg(long)]
        path: String,
    },
    /// Read one file diff for one verified commit.
    CommitDiff {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
        #[arg(long)]
        commit: String,
        #[arg(long)]
        path: String,
    },
    /// Syntax-symbol comparison of immutable live→HEAD blobs (Java/TypeScript only).
    StructuralDiff {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
        #[arg(long)]
        path: String,
    },
    /// Syntax-symbol comparison of an exact verified commit; no working-tree edits.
    StructuralCommitDiff {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
        #[arg(long)]
        commit: String,
        #[arg(long)]
        path: String,
    },
    /// Read-only review summary of the whole live→HEAD change list (changed Java/TypeScript symbols, test candidates).
    ReviewSummary {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
    },
    /// Read-only review summary of one exact verified commit against its first parent.
    ReviewCommitSummary {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        baseline: String,
        #[arg(long)]
        base_sha: String,
        #[arg(long)]
        head_sha: String,
        #[arg(long)]
        commit: String,
    },
    /// Save approved replacement text into one exact worktree file; no Git writes.
    Save {
        #[arg(long)]
        tree: String,
        #[arg(long)]
        path: String,
        /// Revision returned by project read. A changed file is never overwritten.
        #[arg(long)]
        expected_revision: String,
        /// Reviewed UTF-8 text in a local file; at most 512 KiB.
        #[arg(long)]
        content_file: PathBuf,
        /// Required: explicitly approved the exact file, text and revision.
        #[arg(long)]
        approve: bool,
    },
}

impl ProjectCommand {
    pub fn into_action(self) -> Result<Action> {
        Ok(match self {
            Self::List => Action::List,
            Self::Inspect { tree } => Action::Inspect { tree },
            Self::Read { tree, path } => Action::Read { tree, path },
            Self::Diff { tree, path } => Action::Diff { tree, path },
            Self::SearchText { tree, query, limit } => Action::SearchText { tree, query, limit },
            Self::SearchSymbols {
                tree,
                query,
                kind,
                limit,
            } => Action::SearchSymbols {
                tree,
                query,
                kind,
                limit,
            },
            Self::Impact {
                tree,
                symbol,
                limit,
            } => Action::Impact {
                tree,
                symbol,
                limit,
            },
            Self::Baselines { tree } => Action::Baselines { tree },
            Self::History { tree, baseline } => Action::History { tree, baseline },
            Self::HistoryCommit {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
            } => Action::HistoryCommit {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
            },
            Self::HistoryDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                path,
            } => Action::HistoryDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                path,
            },
            Self::CommitDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
                path,
            } => Action::CommitDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
                path,
            },
            Self::StructuralDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                path,
            } => Action::StructuralDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                path,
            },
            Self::StructuralCommitDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
                path,
            } => Action::StructuralCommitDiff {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
                path,
            },
            Self::ReviewSummary {
                tree,
                baseline,
                base_sha,
                head_sha,
            } => Action::ReviewSummary {
                tree,
                baseline,
                base_sha,
                head_sha,
            },
            Self::ReviewCommitSummary {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
            } => Action::ReviewCommitSummary {
                tree,
                baseline,
                base_sha,
                head_sha,
                commit,
            },
            Self::Save {
                tree,
                path,
                expected_revision,
                content_file,
                approve,
            } => {
                ensure!(approve, "Dosya kaydı için --approve gerekli");
                let max = ted::project_workspace::MAX_TEXT;
                let input = std::fs::File::open(&content_file).with_context(|| {
                    format!("Onaylanmış metin okunamadı: {}", content_file.display())
                })?;
                ensure!(
                    input.metadata()?.is_file(),
                    "Onaylanmış metin normal bir dosya olmalı"
                );
                let mut bytes = Vec::new();
                input.take((max + 1) as u64).read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= max, "Dosya içeriği sınırı aşıldı");
                let content = String::from_utf8(bytes).context("UTF-8 metin gerekli")?;
                Action::Save {
                    tree,
                    path,
                    expected_revision,
                    content,
                    confirmed: true,
                }
            }
        })
    }
}
