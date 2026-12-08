use crate::config::{GameProfile, Settings};
use crate::optimizer::ApplyCtx;
use crate::process::{descendant_pids, descendant_pids_in, find_game_pids, find_game_pids_in};
use crate::registry_map::all_optimizers;
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};
use sysinfo::System;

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

    /// Re-apply pid-based tiers for newly spawned game/background PIDs.
    ///
    /// Re-resolves game PIDs (from profile exes + descendants) and background PIDs
    /// (from settings.background_processes). For each pid-based tier that was already
    /// applied in this session, applies it again with the current PIDs. Keeps only
    /// entries whose PID does not already exist in the existing undo blob, merges them,
    /// and returns the list of tier IDs that received new entries.
    ///
    /// Pid-based tiers that participate: cpu_priority, cpu_ecoqos, cpu_affinity (game side);
    /// cpu_priority_bg, cpu_ecoqos_bg, sys_suspend_bg (background side).
    ///
    /// Registry/system tiers (gamedvr, mmcss, services, ram, parking, etc.) are NOT
    /// re-applied. Tiers enabled later that were never applied are out of scope.
    ///
    /// Existing undo entries are NEVER overwritten (pid-dedupe merge).
    ///
    /// Error handling:
    /// - Game-side tiers (cpu_priority, cpu_ecoqos, cpu_affinity): errors from apply()
    ///   are surfaced (return Err) because these tiers error on protected PIDs.
    /// - Background-side tiers (cpu_priority_bg, cpu_ecoqos_bg, sys_suspend_bg):
    ///   errors are logged and skipped (they skip protected PIDs internally).
    pub fn enforce(&mut self, profile: &GameProfile, settings: &Settings) -> Result<Vec<String>> {
        // Re-resolve game PIDs
        let game_pids = find_game_pids(&profile.exes);
        let descendant = descendant_pids(&game_pids);
        let mut all_game_pids = game_pids;
        all_game_pids.extend(descendant);

        // Re-resolve background PIDs
        let background_pids = find_game_pids(&settings.background_processes);

        // Build ApplyCtx with current PIDs
        let ctx = ApplyCtx {
            game_pids: all_game_pids,
            background_pids,
            profile,
            settings,
        };

        // Pid-based tier IDs that participate in enforce
        const ENFORCE_TIERS: &[&str] = &[
            "cpu_priority",
            "cpu_ecoqos",
            "cpu_affinity",
            "cpu_priority_bg",
            "cpu_ecoqos_bg",
            "sys_suspend_bg",
        ];

        // Game-side tiers that surface errors on protected PIDs
        const GAME_SIDE_TIERS: &[&str] = &["cpu_priority", "cpu_ecoqos", "cpu_affinity"];

        let mut tiers_with_new_entries = Vec::new();

        // Get all optimizers
        let optimizers = all_optimizers();

        // First pass: collect changes (index, tier_id, merged_undo) to avoid borrow conflicts
        struct PendingChange {
            index: usize,
            tier_id: String,
            merged_undo: Value,
        }
        let mut pending_changes = Vec::new();

        for (i, (tier_id, old_undo)) in self.applied.iter().enumerate() {

            // Skip non-enforce tiers
            if !ENFORCE_TIERS.contains(&tier_id.as_str()) {
                continue;
            }

            // Find the optimizer
            let optimizer = match optimizers.iter().find(|o| o.id() == tier_id) {
                Some(o) => o,
                None => continue, // Unknown tier, skip silently
            };

            // Skip unsupported optimizers
            if !optimizer.is_supported() {
                continue;
            }

            // Apply optimizer with current PIDs
            let new_undo = match optimizer.apply(&ctx) {
                Ok(undo) => undo,
                Err(e) => {
                    // Game-side tiers: surface the error (protected PID = Err from apply)
                    // Background-side tiers: log and continue (they skip protected internally)
                    let is_game_side = GAME_SIDE_TIERS.contains(&tier_id.as_str());
                    if is_game_side {
                        return Err(anyhow::anyhow!(
                            "game-side tier '{}' failed during enforce: {}",
                            tier_id,
                            e
                        ));
                    } else {
                        eprintln!("warning: optimizer '{}' failed during enforce: {}", tier_id, e);
                        continue;
                    }
                }
            };

            // Extract existing PIDs from old undo blob
            let existing_pids: HashSet<u32> = old_undo
                .get("entries")
                .and_then(|e| e.as_array())
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| entry.get("pid").and_then(|v| v.as_u64()))
                        .map(|pid| pid as u32)
                        .collect()
                })
                .unwrap_or_default();

            // Extract new entries from new undo, filtering out PIDs that already exist
            let new_entries = new_undo
                .get("entries")
                .and_then(|e| e.as_array())
                .map(|entries| {
                    entries
                        .iter()
                        .filter(|entry| {
                            entry
                                .get("pid")
                                .and_then(|v| v.as_u64())
                                .map(|pid| !existing_pids.contains(&(pid as u32)))
                                .unwrap_or(false)
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            // If no new entries, skip this tier
            if new_entries.is_empty() {
                continue;
            }

            // Merge: old entries + new entries
            let mut merged_entries = Vec::new();

            // Add all old entries first (preserving order and original undo data)
            if let Some(old_entries) = old_undo.get("entries").and_then(|e| e.as_array()) {
                merged_entries.extend(old_entries.iter().cloned());
            }

            // Add new entries
            merged_entries.extend(new_entries);

            // Create merged undo blob
            let merged_undo = serde_json::json!({ "entries": merged_entries });

            pending_changes.push(PendingChange {
                index: i,
                tier_id: tier_id.clone(),
                merged_undo,
            });
        }

        // Second pass: apply all changes
        for change in pending_changes {
            self.applied[change.index].1 = change.merged_undo;
            tiers_with_new_entries.push(change.tier_id);
        }

        Ok(tiers_with_new_entries)
    }

    /// Re-apply pid-based tiers for newly spawned game/background PIDs,
    /// using the provided System instance (which should already be refreshed).
    ///
    /// This is a variant of `enforce` that reuses a System instance for
    /// process detection, avoiding the overhead of creating a new System each poll.
    ///
    /// See `enforce` for detailed semantics.
    pub fn enforce_with_system(
        &mut self,
        profile: &GameProfile,
        settings: &Settings,
        system: &System,
    ) -> Result<Vec<String>> {
        // Re-resolve game PIDs using shared system
        let game_pids = find_game_pids_in(system, &profile.exes);
        let descendant = descendant_pids_in(system, &game_pids);
        let mut all_game_pids = game_pids;
        all_game_pids.extend(descendant);

        // Re-resolve background PIDs using shared system
        let background_pids = find_game_pids_in(system, &settings.background_processes);

        // Build ApplyCtx with current PIDs
        let ctx = ApplyCtx {
            game_pids: all_game_pids,
            background_pids,
            profile,
            settings,
        };

        // Pid-based tier IDs that participate in enforce
        const ENFORCE_TIERS: &[&str] = &[
            "cpu_priority",
            "cpu_ecoqos",
            "cpu_affinity",
            "cpu_priority_bg",
            "cpu_ecoqos_bg",
            "sys_suspend_bg",
        ];

        // Game-side tiers that surface errors on protected PIDs
        const GAME_SIDE_TIERS: &[&str] = &["cpu_priority", "cpu_ecoqos", "cpu_affinity"];

        let mut tiers_with_new_entries = Vec::new();

        // Get all optimizers
        let optimizers = all_optimizers();

        // First pass: collect changes (index, tier_id, merged_undo) to avoid borrow conflicts
        struct PendingChange {
            index: usize,
            tier_id: String,
            merged_undo: Value,
        }
        let mut pending_changes = Vec::new();

        for (i, (tier_id, old_undo)) in self.applied.iter().enumerate() {

            // Skip non-enforce tiers
            if !ENFORCE_TIERS.contains(&tier_id.as_str()) {
                continue;
            }

            // Find the optimizer
            let optimizer = match optimizers.iter().find(|o| o.id() == tier_id) {
                Some(o) => o,
                None => continue, // Unknown tier, skip silently
            };

            // Skip unsupported optimizers
            if !optimizer.is_supported() {
                continue;
            }

            // Apply optimizer with current PIDs
            let new_undo = match optimizer.apply(&ctx) {
                Ok(undo) => undo,
                Err(e) => {
                    // Game-side tiers: surface the error (protected PID = Err from apply)
                    // Background-side tiers: log and continue (they skip protected internally)
                    let is_game_side = GAME_SIDE_TIERS.contains(&tier_id.as_str());
                    if is_game_side {
                        return Err(anyhow::anyhow!(
                            "game-side tier '{}' failed during enforce: {}",
                            tier_id,
                            e
                        ));
                    } else {
                        eprintln!("warning: optimizer '{}' failed during enforce: {}", tier_id, e);
                        continue;
                    }
                }
            };

            // Extract existing PIDs from old undo blob
            let existing_pids: HashSet<u32> = old_undo
                .get("entries")
                .and_then(|e| e.as_array())
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|entry| entry.get("pid").and_then(|v| v.as_u64()))
                        .map(|pid| pid as u32)
                        .collect()
                })
                .unwrap_or_default();

            // Extract new entries from new undo, filtering out PIDs that already exist
            let new_entries = new_undo
                .get("entries")
                .and_then(|e| e.as_array())
                .map(|entries| {
                    entries
                        .iter()
                        .filter(|entry| {
                            entry
                                .get("pid")
                                .and_then(|v| v.as_u64())
                                .map(|pid| !existing_pids.contains(&(pid as u32)))
                                .unwrap_or(false)
                        })
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();

            // If no new entries, skip this tier
            if new_entries.is_empty() {
                continue;
            }

            // Merge: old entries + new entries
            let mut merged_entries = Vec::new();

            // Add all old entries first (preserving order and original undo data)
            if let Some(old_entries) = old_undo.get("entries").and_then(|e| e.as_array()) {
                merged_entries.extend(old_entries.iter().cloned());
            }

            // Add new entries
            merged_entries.extend(new_entries);

            // Create merged undo blob
            let merged_undo = serde_json::json!({ "entries": merged_entries });

            pending_changes.push(PendingChange {
                index: i,
                tier_id: tier_id.clone(),
                merged_undo,
            });
        }

        // Second pass: apply all changes
        for change in pending_changes {
            self.applied[change.index].1 = change.merged_undo;
            tiers_with_new_entries.push(change.tier_id);
        }

        Ok(tiers_with_new_entries)
    }
}
