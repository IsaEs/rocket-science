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

static TABLE: Mutex<Vec<Entry>> = Mutex::new(Vec::new());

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
pub fn mint(binding: [u8; 32]) -> Result<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|_| anyhow::anyhow!("Onay kanıtı üretilemedi"))?;
    let proof = hex(&raw);
    let mut table = TABLE
        .lock()
        .map_err(|_| anyhow::anyhow!("Onay kanıtı kilidi"))?;
    let now = Instant::now();
    table.retain(|e| e.expires > now);
    if table.len() >= MAX_PENDING {
        table.remove(0);
    }
    table.push(Entry {
        proof: sha(&[&proof]),
        binding,
        expires: now + TTL,
    });
    Ok(proof)
}

/// Consumes the proof. Fails closed when it is missing, unknown, expired, used,
/// or issued for anything other than this exact binding.
pub fn redeem(proof: Option<&str>, binding: [u8; 32]) -> Result<()> {
    let denied = || {
        anyhow::anyhow!(
            "Analiz onayı yalnız kullanıcıdan gelebilir: TED masaüstünde analizi inceleyip Onayla'ya basın (CLI, MCP ve ajanlar onaylayamaz)"
        )
    };
    let Some(proof) = proof.filter(|p| p.len() == 32) else {
        return Err(denied());
    };
    let wanted = sha(&[proof]);
    let mut table = TABLE.lock().map_err(|_| denied())?;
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
    fn proof_expires() {
        let base = b("a", "1", "{}", "claude");
        let p = mint(base).unwrap();
        TABLE
            .lock()
            .unwrap()
            .iter_mut()
            .for_each(|e| e.expires = Instant::now());
        assert!(redeem(Some(&p), base).is_err());
    }
}
