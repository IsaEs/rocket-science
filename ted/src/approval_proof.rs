//! One-time, expiring proof that a person approved one exact analysis in the
//! TED desktop window.
//!
//! The proof lives only in the memory of the desktop process (the daemon runs in
//! the same process). It is minted by a Tauri IPC command that only the bundled
//! dashboard webview can call, so nothing on disk, over HTTP, in the CLI or in an
//! MCP call can create or reveal one. Every other process (`ted work`, stdio MCP)
//! has an empty table, so analysis approval there fails closed.
//!
//! Shared by every action that needs a person's approval (analysis approval now;
//! handoff, `ted workspace`, worklog and Jira apply attach the same way): the
//! feature builds a `binding`, a Tauri command in the dashboard mints, and the
//! daemon-side handler calls `redeem` before any write.
//!
//! The proof is opaque random bytes. Only its SHA-256 is kept, next to the SHA-256
//! of the binding (key, revision, canonical draft hash, provider, mode, analysis
//! session). A proof is consumed by the first attempt, right or wrong.
use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

const TTL: Duration = Duration::from_secs(120);
const MAX_PENDING: usize = 8;

struct Entry {
    proof: [u8; 32],
    binding: [u8; 32],
    expires: Instant,
}

type Table = Mutex<Vec<Entry>>;
static TABLE: Table = Mutex::new(Vec::new());
static EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Changes whenever pending proofs are cancelled. Capture it before a dialog and
/// pass it to `mint_in_epoch` so a dialog that outlives a cancel mints nothing.
pub fn epoch() -> u64 {
    EPOCH.load(std::sync::atomic::Ordering::SeqCst)
}

fn sha(parts: &[&str]) -> [u8; 32] {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    h.finalize().into()
}

/// Digest of everything a person approves. `purpose` names the action
/// (for example `analysis.approve`) so a proof for one feature never works for
/// another; `parts` are the exact values the person saw (ids, revision, content
/// hash, target...). Each caller binds whatever its own action needs.
pub fn binding(purpose: &str, parts: &[&str]) -> [u8; 32] {
    let mut all = vec![purpose];
    all.extend_from_slice(parts);
    sha(&all)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Called only from the trusted desktop IPC command (and tests).
#[cfg(test)]
pub fn mint(binding: [u8; 32]) -> Result<String> {
    mint_in(&TABLE, binding, TTL, None)
}

fn mint_in(table: &Table, binding: [u8; 32], ttl: Duration, epoch: Option<u64>) -> Result<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|_| anyhow::anyhow!("Onay kanıtı üretilemedi"))?;
    let proof = hex(&raw);
    let mut table = table
        .lock()
        .map_err(|_| anyhow::anyhow!("Onay kanıtı kilidi"))?;
    if epoch.is_some_and(|e| e != self::epoch()) {
        bail!("Onaylar iptal edildi; yeniden onaylayın");
    }
    let now = Instant::now();
    table.retain(|e| e.expires > now);
    if table.len() >= MAX_PENDING {
        table.remove(0);
    }
    table.push(Entry {
        proof: sha(&[&proof]),
        binding,
        expires: now + ttl,
    });
    Ok(proof)
}

/// Drops every pending proof (explicit cancel). A daemon restart does the same.
pub fn cancel_all() {
    if let Ok(mut t) = TABLE.lock() {
        EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        t.clear();
    }
}

/// Like `mint`, but fails if proofs were cancelled since `epoch` was read.
pub fn mint_in_epoch(binding: [u8; 32], epoch: u64) -> Result<String> {
    mint_in(&TABLE, binding, TTL, Some(epoch))
}

/// Consumes the proof. Fails closed when it is missing, unknown, expired, used,
/// or issued for anything other than this exact binding. A request that is
/// rejected before this call (stale revision, bad input) does not burn a proof.
pub fn redeem(proof: Option<&str>, binding: [u8; 32]) -> Result<()> {
    redeem_in(&TABLE, proof, binding)
}

fn redeem_in(table: &Table, proof: Option<&str>, binding: [u8; 32]) -> Result<()> {
    let denied = || {
        anyhow::anyhow!(
            "Analiz onayı yalnız kullanıcıdan gelebilir: TED masaüstünde analizi inceleyip Onayla'ya basın (CLI, MCP ve ajanlar onaylayamaz)"
        )
    };
    let Some(proof) = proof.filter(|p| p.len() == 32) else {
        return Err(denied());
    };
    let wanted = sha(&[proof]);
    let mut table = table.lock().map_err(|_| denied())?;
    let now = Instant::now();
    table.retain(|e| e.expires > now);
    let Some(pos) = table.iter().position(|e| e.proof == wanted) else {
        return Err(denied());
    };
    let entry = table.remove(pos);
    if entry.binding != binding {
        bail!(
            "Onay kanıtı bu revizyon, taslak, sağlayıcı, mod veya oturum için üretilmemiş; yeniden onaylayın"
        );
    }
    Ok(())
}

/// Fixture-private instance of the real proof machinery. No production caller,
/// global table, native dialog, network or cross-process identity is implied.
#[cfg(test)]
pub(crate) struct TestProofTable(Table);

#[cfg(test)]
impl TestProofTable {
    pub(crate) fn new() -> Self {
        Self(Table::new(Vec::new()))
    }

    pub(crate) fn mint(&self, binding: [u8; 32]) -> Result<String> {
        mint_in(&self.0, binding, TTL, None)
    }

    pub(crate) fn redeem(&self, proof: Option<&str>, binding: [u8; 32]) -> Result<()> {
        redeem_in(&self.0, proof, binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn b(purpose: &str, rev: &str, draft: &str, prov: &str) -> [u8; 32] {
        binding(purpose, &["K-1", rev, draft, prov])
    }
    #[test]
    fn proof_is_one_time_and_exactly_bound() {
        let base = b("a", "1", "{}", "claude");
        assert!(redeem(None, base).is_err());
        assert!(redeem(Some("00000000000000000000000000000000"), base).is_err());
        let p = mint(base).unwrap();
        redeem(Some(&p), base).unwrap();
        assert!(redeem(Some(&p), base).is_err(), "replay");
        for other in [
            b("a", "2", "{}", "claude"),
            b("a", "1", "{\"a\":1}", "claude"),
            b("a", "1", "{}", "copilot"),
            b("other-feature", "1", "{}", "claude"),
        ] {
            let p = mint(base).unwrap();
            assert!(redeem(Some(&p), other).is_err());
            assert!(redeem(Some(&p), base).is_err(), "mismatch burns the proof");
        }
    }
    #[test]
    fn proof_expires_and_can_be_cancelled_on_a_private_table() {
        let local = Table::new(Vec::new());
        let base = b("a", "1", "{}", "claude");
        let p = mint_in(&local, base, Duration::ZERO, None).unwrap();
        assert!(redeem_in(&local, Some(&p), base).is_err(), "expired");
        let p = mint_in(&local, base, TTL, None).unwrap();
        local.lock().unwrap().clear();
        assert!(redeem_in(&local, Some(&p), base).is_err(), "cancelled");
        let p = mint_in(&local, base, TTL, None).unwrap();
        redeem_in(&local, Some(&p), base).unwrap();
        // A dialog that started before a cancel (older epoch) mints nothing.
        // (Private table: never touch the global one from parallel tests.)
        assert!(mint_in(&local, base, TTL, Some(epoch().wrapping_add(1))).is_err());
        assert!(mint_in(&local, base, TTL, Some(epoch())).is_ok());
    }
}
