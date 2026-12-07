use crate::config::{GameProfile, Settings};
use crate::optimizer::ApplyCtx;
use crate::process::{descendant_pids, find_game_pids};
use crate::registry_map::all_optimizers;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

/// Session represents an active optimization session with applied tiers and their undo blobs.
#[derive(Debug, Clone)]
pub struct Session {
    /// Applied tiers with their undo blobs, in order of application.
    applied: Vec<(String, Value)>,
    /// Cached tier IDs for efficient `applied_tiers()` access.
    tier_ids: Vec<String>,
    /// Name of the game profile this session is for.
    profile_name: String,
    /// Timestamp when the session was started (Unix epoch seconds as string).
    timestamp: String,
}

impl Session {
    /// Start a new optimization session for the given profile and settings.
    ///
    /// Resolves game PIDs from the profile's executable names, finds descendant PIDs,
    /// resolves background PIDs from settings, then applies all enabled and supported
    /// optimizers in order. Returns a Session with the applied tiers and undo blobs.
    pub fn start(profile: &GameProfile, settings: &Settings) -> Result<Session> {
        // Resolve game PIDs from profile exes
        let game_pids = find_game_pids(&profile.exes);
        if game_pids.is_empty() {
            anyhow::bail!("no processes found for game '{}' (exes: {:?})", profile.name, profile.exes);
        }

        // Find descendant PIDs and append
        let descendant = descendant_pids(&game_pids);
        let mut all_game_pids = game_pids;
        all_game_pids.extend(descendant);

        // Resolve background PIDs from settings.background_processes
        let background_pids = find_game_pids(&settings.background_processes);

        // Determine which tiers are enabled
        let enabled_tiers: BTreeSet<String> = profile.enabled_tiers.clone();

        // Build ApplyCtx
        let ctx = ApplyCtx {
            game_pids: all_game_pids,
            background_pids,
            profile,
            settings,
        };

        // Apply optimizers in order
        let mut applied = Vec::new();
        let mut tier_ids = Vec::new();
        for optimizer in all_optimizers() {
            let tier_id = optimizer.id();

            // Skip if enabled_tiers is not empty and tier is not in it
            if !enabled_tiers.is_empty() && !enabled_tiers.contains(tier_id) {
                continue;
            }

            // Skip unsupported optimizers silently
            if !optimizer.is_supported() {
                continue;
            }

            // Apply the optimizer
            match optimizer.apply(&ctx) {
                Ok(undo) => {
                    applied.push((tier_id.to_string(), undo));
                    tier_ids.push(tier_id.to_string());
                }
                Err(e) => {
                    // Warn to stderr but continue with remaining tiers (graceful degradation)
                    eprintln!("warning: optimizer '{}' failed to apply: {}", tier_id, e);
                }
            }
        }

        // Generate timestamp as Unix epoch seconds string
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs().to_string())
            .unwrap_or_else(|_| "0".to_string());

        Ok(Session {
            applied,
            tier_ids,
            profile_name: profile.name.clone(),
            timestamp,
        })
    }

    /// Revert all applied optimizations in reverse order.
    ///
    /// Returns a vector of (tier_id, error_message) for any failed reverts.
    /// Successful reverts are removed from `applied`; failed reverts remain
    /// so a later retry can attempt them. Idempotent: reverting an empty
    /// session returns an empty vector.
    pub fn revert_all(&mut self) -> Vec<(String, String)> {
        let mut failures = Vec::new();

        // Iterate in reverse order
        let mut i = self.applied.len();
        while i > 0 {
            i -= 1;
            let (tier_id, undo) = &self.applied[i];

            // Get the optimizer by id
            let optimizer = all_optimizers()
                .into_iter()
                .find(|o| o.id() == tier_id);

            let result = match optimizer {
                Some(opt) => opt.revert(undo),
                None => {
                    // Unknown tier id - report failure but continue
                    Err(anyhow::anyhow!("unknown optimizer tier: {}", tier_id))
                }
            };

            if let Err(e) = result {
                failures.push((tier_id.clone(), e.to_string()));
                // Keep failed revert in applied (don't remove)
            } else {
                // Successful revert - remove from applied and tier_ids
                self.applied.remove(i);
                self.tier_ids.remove(i);
            }
        }

        failures
    }

    /// Returns the list of applied tier IDs in order of application.
    pub fn applied_tiers(&self) -> &[String] {
        &self.tier_ids
    }

    /// Serialize the session to JSON for persistence.
    pub fn to_json(&self) -> Value {
        let applied_json: Vec<Value> = self
            .applied
            .iter()
            .map(|(tier, undo)| {
                serde_json::json!({
                    "tier": tier,
                    "undo": undo
                })
            })
            .collect();

        serde_json::json!({
            "profile_name": self.profile_name,
            "timestamp": self.timestamp,
            "applied": applied_json
        })
    }

    /// Deserialize a session from JSON.
    pub fn from_json(v: &Value) -> Result<Session> {
        let profile_name = v
            .get("profile_name")
            .and_then(|x| x.as_str())
            .context("missing profile_name")?
            .to_string();

        let timestamp = v
            .get("timestamp")
            .and_then(|x| x.as_str())
            .context("missing timestamp")?
            .to_string();

        let applied = v
            .get("applied")
            .and_then(|x| x.as_array())
            .context("missing applied array")?
            .iter()
            .map(|entry| {
                let tier = entry
                    .get("tier")
                    .and_then(|x| x.as_str())
                    .context("missing tier in applied entry")?
                    .to_string();
                let undo = entry
                    .get("undo")
                    .context("missing undo in applied entry")?
                    .clone();
                Ok((tier, undo))
            })
            .collect::<Result<Vec<_>>>()?;

        let tier_ids = applied.iter().map(|(tier, _)| tier.clone()).collect();

        Ok(Session {
            applied,
            tier_ids,
            profile_name,
            timestamp,
        })
    }
}
