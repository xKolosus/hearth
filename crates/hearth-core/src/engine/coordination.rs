use super::present::{ActiveBuildLock, ActiveClaim};
use super::HearthEngine;
use crate::ledger::areas_overlap;
use crate::model::Provider;

impl HearthEngine {
    pub fn claim_area(
        &self,
        repo: &str,
        area: &str,
        provider: Provider,
        session_id: Option<String>,
        _branch: Option<String>,
        purpose: &str,
    ) -> Result<ActiveClaim, String> {
        let ledger = self.ledger();
        for existing in ledger.list_claims() {
            if existing.repo.eq_ignore_ascii_case(repo) && areas_overlap(&existing.area, area) {
                return Err(format!(
                    "Overlap with {} claim on {}:{} ({})",
                    existing.provider.short_tag(),
                    existing.repo,
                    existing.area,
                    existing.purpose
                ));
            }
        }
        let (c, _) = ledger.add_claim(repo, area, provider, session_id, purpose)?;
        Ok(ActiveClaim {
            repo: c.repo,
            area: c.area,
            provider: c.provider,
            purpose: c.purpose,
            claimed_at: c.created_at,
        })
    }

    pub fn release_claim(&self, repo: &str, area: &str) -> Result<usize, String> {
        let ledger = self.ledger();
        let mut removed = 0;
        for c in ledger.list_claims() {
            if c.repo.eq_ignore_ascii_case(repo) && c.area.eq_ignore_ascii_case(area) {
                if ledger.remove_claim(&c.id)? {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    pub fn current_lock(&self) -> Option<ActiveBuildLock> {
        self.ledger().read_build_lock().map(|l| ActiveBuildLock {
            repo: l.repo,
            provider: l.provider.unwrap_or(Provider::Google),
            command: l.command,
            pid: l.pid,
            acquired_at: l.acquired_at,
        })
    }

    pub fn acquire_lock(
        &self,
        repo: &str,
        provider: Provider,
        command: &str,
    ) -> Result<ActiveBuildLock, String> {
        match self
            .ledger()
            .acquire_build_lock("hearth", Some(provider), repo, command, 0)
        {
            Ok(l) => Ok(ActiveBuildLock {
                repo: l.repo,
                provider: l.provider.unwrap_or(provider),
                command: l.command,
                pid: l.pid,
                acquired_at: l.acquired_at,
            }),
            Err(existing) => Err(format!(
                "Anvil lock already held on {} ({}): {}",
                existing.repo, existing.holder, existing.command
            )),
        }
    }

    pub fn release_lock(&self) -> Result<bool, String> {
        self.ledger().release_build_lock()
    }
}
