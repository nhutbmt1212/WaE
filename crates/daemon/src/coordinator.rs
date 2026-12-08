use gameboost_core::config::Config;
use gameboost_core::session::Session;
use gameboost_core::process::find_game_pids_in;
use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;
use sysinfo::System;

/// Outcome of a single poll iteration.
#[derive(Debug, PartialEq, Eq)]
pub enum PollOutcome {
    /// No game running, no session active.
    Idle,
    /// A game was detected and a new session was started.
    Started(String),
    /// An existing session was enforced (re-applied to new PIDs).
    Enforced(Vec<String>),
    /// A session was reverted and cleaned up.
    Reverted(Vec<(String, String)>),
}

/// Coordinator manages the game optimization session lifecycle.
pub struct Coordinator {
    config_path: PathBuf,
    session_path: PathBuf,
    config: Config,
    config_mtime: Option<SystemTime>,
    session: Option<Session>,
    current_profile: Option<String>,
}

impl Coordinator {
    /// Create a new Coordinator with the given config and session file paths.
    pub fn new(config_path: PathBuf, session_path: PathBuf) -> Self {
        let config = Config::load(&config_path).unwrap_or_else(|_| Config::default());
        let config_mtime = fs::metadata(&config_path).ok().and_then(|m| m.modified().ok());

        Self {
            config_path,
            session_path,
            config,
            config_mtime,
            session: None,
            current_profile: None,
        }
    }

    /// Restore from a session file on boot.
    ///
    /// If a session file exists, deserializes it, reverts all applied tiers.
    /// On fully successful revert (no failures), deletes the session file and returns Ok(reverted_count).
    /// If revert_all has failures, returns Err listing the failed tiers and does NOT delete the file
    /// (so it can be retried on next boot).
    /// If the file doesn't exist, returns Ok(0).
    /// If the file is corrupt, deletes it and returns Ok(0).
    pub fn boot_restore(&self) -> anyhow::Result<usize> {
        if !self.session_path.exists() {
            return Ok(0);
        }

        let content = match fs::read_to_string(&self.session_path) {
            Ok(c) => c,
            Err(_) => {
                // If we can't read, try to delete and return 0
                let _ = fs::remove_file(&self.session_path);
                return Ok(0);
            }
        };

        let session_json: serde_json::Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(_) => {
                // Corrupt JSON - delete file and return 0
                let _ = fs::remove_file(&self.session_path);
                return Ok(0);
            }
        };

        let mut session = match Session::from_json(&session_json) {
            Ok(s) => s,
            Err(_) => {
                // Failed to deserialize session - delete file and return 0
                let _ = fs::remove_file(&self.session_path);
                return Ok(0);
            }
        };

        let applied_count = session.applied_tiers().len();
        let failures = session.revert_all();
        let reverted_count = applied_count - failures.len();

        if failures.is_empty() {
            // Fully successful revert - delete session file
            let _ = fs::remove_file(&self.session_path);
            Ok(reverted_count)
        } else {
            // Some reverts failed - keep file for retry, return error with failed tiers
            let failed_tiers: Vec<String> = failures.iter().map(|(t, _)| t.clone()).collect();
            Err(anyhow::anyhow!(
                "boot restore: {} tier(s) failed to revert: {:?}",
                failures.len(),
                failed_tiers
            ))
        }
    }

    /// Perform a single poll iteration using the provided System instance.
    ///
    /// Checks for config reload, detects game state transitions, and manages sessions.
    pub fn poll_once(&mut self, system: &System) -> anyhow::Result<PollOutcome> {
        // Check config reload
        self.maybe_reload_config()?;

        // Find the first enabled profile with a running game
        let (_profile_name, game_running) = self.find_running_game(system);

        match (self.session.as_ref(), game_running) {
            (None, Some(profile_name)) => {
                // Transition: no session -> game running
                self.start_session(profile_name)
            }
            (Some(_), Some(profile_name)) => {
                // Session exists, game still running (possibly same or different profile)
                if self.current_profile.as_ref() == Some(&profile_name) {
                    // Same profile - enforce
                    self.enforce_session(system)
                } else {
                    // Different profile - revert old, start new
                    self.revert_session()?;
                    self.start_session(profile_name)
                }
            }
            (Some(_), None) => {
                // Transition: game running -> no game
                self.revert_session()
            }
            (None, None) => {
                // No session, no game
                Ok(PollOutcome::Idle)
            }
        }
    }

    /// Check if config file has been modified and reload if needed.
    fn maybe_reload_config(&mut self) -> anyhow::Result<()> {
        let metadata = match fs::metadata(&self.config_path) {
            Ok(m) => m,
            Err(_) => return Ok(()), // Can't stat, keep current config
        };

        let mtime = match metadata.modified() {
            Ok(t) => t,
            Err(_) => return Ok(()), // Can't get mtime, keep current config
        };

        if self.config_mtime == Some(mtime) {
            return Ok(()); // Not modified
        }

        // Try to load new config
        match Config::load(&self.config_path) {
            Ok(new_config) => {
                self.config = new_config;
                self.config_mtime = Some(mtime);
                eprintln!("info: config reloaded from {:?}", self.config_path);
            }
            Err(e) => {
                // Log error but keep old config
                eprintln!("warning: failed to reload config: {}", e);
            }
        }

        Ok(())
    }

    /// Find the first enabled profile that has a running game process.
    fn find_running_game(&self, system: &System) -> (Option<String>, Option<String>) {
        for profile in &self.config.games {
            let pids = find_game_pids_in(system, &profile.exes);
            if !pids.is_empty() {
                return (Some(profile.name.clone()), Some(profile.name.clone()));
            }
        }
        (None, None)
    }

    /// Start a new session for the given profile.
    /// Write-ahead: writes session file first, then updates in-memory state.
    fn start_session(&mut self, profile_name: String) -> anyhow::Result<PollOutcome> {
        let profile = self
            .config
            .games
            .iter()
            .find(|p| p.name == profile_name)
            .ok_or_else(|| anyhow::anyhow!("profile not found: {}", profile_name))?;

        let session = Session::start(profile, &self.config.settings)?;
        let json = session.to_json();
        let content = serde_json::to_string_pretty(&json)?;

        // Write-ahead: persist first, then mutate state
        std::fs::write(&self.session_path, content)?;

        self.session = Some(session);
        self.current_profile = Some(profile_name.clone());

        Ok(PollOutcome::Started(profile_name))
    }

    /// Enforce the current session (re-apply pid-based tiers).
    /// Write-ahead: writes session file first, then updates in-memory state.
    fn enforce_session(&mut self, system: &System) -> anyhow::Result<PollOutcome> {
        // Get the profile first (immutable borrow of self)
        let profile_name = self.current_profile.as_ref().unwrap().clone();
        let profile = self
            .config
            .games
            .iter()
            .find(|p| p.name == profile_name)
            .unwrap();
        let settings = self.config.settings.clone();

        // Now mutably borrow session
        let session = self.session.as_mut().unwrap();

        // Clone the session for rollback on write failure
        let old_session = session.clone();

        let tiers = match session.enforce_with_system(profile, &settings, system) {
            Ok(t) => t,
            Err(e) => {
                // Restore session state on enforce failure
                *session = old_session;
                return Err(e);
            }
        };

        // Write-ahead: persist first
        let json = session.to_json();
        let content = serde_json::to_string_pretty(&json)?;
        if let Err(e) = std::fs::write(&self.session_path, content) {
            // On write failure, restore session state
            *session = old_session;
            return Err(e.into());
        }

        Ok(PollOutcome::Enforced(tiers))
    }

    /// Revert the current session and clean up.
    /// Write-ahead: deletes session file first, then updates in-memory state.
    /// If file deletion fails, logs error and returns Err WITHOUT clearing memory
    /// (so the next poll retries the revert; revert_all is idempotent).
    fn revert_session(&mut self) -> anyhow::Result<PollOutcome> {
        let session = self.session.as_mut().unwrap();
        let failures = session.revert_all();

        // Write-ahead: delete file first
        if let Err(e) = fs::remove_file(&self.session_path) {
            eprintln!("warning: failed to delete session file: {}", e);
            return Err(e.into());
        }

        // Only clear memory after successful file deletion
        self.session = None;
        self.current_profile = None;

        Ok(PollOutcome::Reverted(failures))
    }
}
