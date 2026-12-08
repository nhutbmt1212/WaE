use gameboost_core::config::Config;
use gameboost_core::session::Session;
use gameboost_core::process::find_game_pids_in;
use std::fs;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::{Instant, SystemTime};
use sysinfo::System;
use anyhow::Context;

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
    /// Watchdog child process handle
    watchdog_child: Option<Child>,
    /// Last time we successfully spawned a watchdog (for respawn throttling)
    last_watchdog_spawn: Option<Instant>,
    /// True if killswitch_prepare has been called - prevents any re-apply race in poll_once
    killswitch_triggered: bool,
    /// Cached CPU usage percentage (updated each poll loop)
    cpu_percent: f32,
    /// Cached RAM usage percentage (updated each poll loop)
    ram_percent: f32,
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
            watchdog_child: None,
            last_watchdog_spawn: None,
            killswitch_triggered: false,
            cpu_percent: 0.0,
            ram_percent: 0.0,
        }
    }

    /// Returns true if the coordinator currently has an active session.
    #[allow(dead_code)]
    pub fn has_active_session(&self) -> bool {
        self.session.is_some()
    }

    /// Returns the current profile name if a session is active.
    #[allow(dead_code)]
    pub fn current_profile(&self) -> Option<&str> {
        self.current_profile.as_deref()
    }

    /// Returns true if killswitch_prepare has been called.
    /// Used by the poll loop to detect killswitch and exit.
    pub fn killswitch_triggered(&self) -> bool {
        self.killswitch_triggered
    }

    /// Returns the list of applied tier IDs if a session is active.
    pub fn applied_tiers(&self) -> Vec<String> {
        self.session
            .as_ref()
            .map(|s| s.applied_tiers().to_vec())
            .unwrap_or_default()
    }

    /// Returns the current profile name if a session is active.
    pub fn profile_name(&self) -> Option<&str> {
        self.current_profile.as_deref()
    }

    /// Returns the cached system usage (cpu_percent, ram_percent).
    pub fn system_usage(&self) -> (f32, f32) {
        (self.cpu_percent, self.ram_percent)
    }

    /// Updates the cached system usage values.
    /// Called from the poll loop after refreshing sysinfo.
    pub fn update_system_usage(&mut self, cpu: f32, ram: f32) {
        self.cpu_percent = cpu;
        self.ram_percent = ram;
    }

    /// Kill-switch preparation phase: revert all optimizations and take watchdog handle.
    ///
    /// Returns (failures, watchdog_child, session_path) if session exists, or (empty_vec, None, None) if no session.
    /// Does NOT delete session file or kill watchdog - caller must do that after releasing lock.
    /// This allows the caller to release the mutex before doing slow I/O operations.
    pub fn killswitch_prepare(&mut self) -> (Vec<(String, String)>, Option<std::process::Child>, Option<PathBuf>) {
        // If no session, nothing to do
        if self.session.is_none() {
            return (Vec::new(), None, None);
        }

        // Signal that killswitch was triggered - prevents any re-apply in poll_once
        self.killswitch_triggered = true;

        // Get failures from revert_all
        let session = self.session.as_mut().unwrap();
        let failures = session.revert_all();

        // Take the watchdog child (we'll kill it after releasing the lock)
        let watchdog_child = self.watchdog_child.take();

        // Return session path for file deletion
        let session_path = Some(self.session_path.clone());

        // Note: We do NOT clear session/current_profile here - that happens in killswitch_commit
        // after the caller successfully deletes the session file.

        (failures, watchdog_child, session_path)
    }

    /// Kill-switch commit phase: delete session file, kill watchdog, clear memory.
    ///
    /// Caller must have successfully deleted the session file before calling this.
    /// Takes the watchdog child returned from killswitch_prepare and kills it.
    pub fn killswitch_commit(&mut self, watchdog_child: Option<std::process::Child>) {
        // Kill the watchdog child (after file deletion)
        if let Some(mut child) = watchdog_child {
            let _ = child.kill();
            let _ = child.wait();
        }

        // Clear memory after successful file deletion
        self.session = None;
        self.current_profile = None;
    }

    /// Kill-switch: revert all optimizations, delete session file, and kill watchdog.
    ///
    /// This implements the same "delete file before killing watchdog" ordering as
    /// the daemon's own Reverted path (Ruling 4). The operation is idempotent:
    /// if no session is active, returns Ok with empty failures.
    ///
    /// NOTE: This holds the lock for the entire operation. Use killswitch_prepare/commit
    /// for lock-free operation (used by IPC handler).
    #[allow(dead_code)]
    pub fn killswitch(&mut self) -> anyhow::Result<Vec<(String, String)>> {
        // If no session, nothing to do
        if self.session.is_none() {
            return Ok(Vec::new());
        }

        // Get failures from revert_all
        let session = self.session.as_mut().unwrap();
        let failures = session.revert_all();

        // Write-ahead: delete file FIRST (Ruling 4)
        match fs::remove_file(&self.session_path) {
            Ok(()) => {
                // File deleted successfully - proceed to kill watchdog
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // File already gone (e.g., watchdog deleted it) - treat as success
                eprintln!("info: session file already deleted (likely by watchdog), treating killswitch as success");
            }
            Err(e) => {
                // Other error (locked, permission, etc.) - log, keep memory, don't kill watchdog
                eprintln!("warning: failed to delete session file during killswitch: {}", e);
                return Err(e.into());
            }
        }

        // THEN kill the watchdog child (after file deletion)
        self.kill_watchdog();

        // Only clear memory after successful file deletion (or NotFound)
        self.session = None;
        self.current_profile = None;

        Ok(failures)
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
        // If killswitch was triggered, do nothing - prevents re-apply race
        if self.killswitch_triggered {
            return Ok(PollOutcome::Idle);
        }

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

        // Log any warnings from session start
        for warning in session.warnings() {
            eprintln!("warning: {}", warning);
        }

        self.session = Some(session);
        self.current_profile = Some(profile_name.clone());

        // Spawn watchdog after successful session start
        self.spawn_watchdog()?;

        Ok(PollOutcome::Started(profile_name))
    }

    /// Spawn the watchdog child process.
    /// Returns Ok if spawned or already running; Err only on unexpected spawn failure.
    fn spawn_watchdog(&mut self) -> anyhow::Result<()> {
        // Check if we already have a live watchdog child
        if let Some(child) = &mut self.watchdog_child {
            match child.try_wait() {
                Ok(Some(_)) => {
                    // Child has exited - we'll respawn below
                    self.watchdog_child = None;
                }
                Ok(None) => {
                    // Child is still running - nothing to do
                    return Ok(());
                }
                Err(_) => {
                    // Error checking status - treat as dead and respawn
                    self.watchdog_child = None;
                }
            }
        }

        // Throttle respawns: at most once per 30 seconds
        if let Some(last_spawn) = self.last_watchdog_spawn {
            if last_spawn.elapsed() < std::time::Duration::from_secs(30) {
                // Too soon since last spawn - don't respawn yet
                return Ok(());
            }
        }

        // Get current executable path
        let current_exe = std::env::current_exe()
            .context("failed to get current executable path")?;

        // Spawn watchdog as child process
        let child = Command::new(current_exe)
            .arg("watchdog")
            .arg("--session")
            .arg(&self.session_path)
            .arg("--parent")
            .arg(std::process::id().to_string())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .context("failed to spawn watchdog process")?;

        self.watchdog_child = Some(child);
        self.last_watchdog_spawn = Some(Instant::now());
        Ok(())
    }

    /// Kill the watchdog child process if running.
    fn kill_watchdog(&mut self) {
        if let Some(mut child) = self.watchdog_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Restore the watchdog child (used when killswitch file deletion fails).
    pub fn restore_watchdog_child(&mut self, child: Option<std::process::Child>) {
        self.watchdog_child = child;
    }

    /// Enforce the current session (re-apply pid-based tiers).
    /// Write-ahead: writes session file first, then updates in-memory state.
    /// Also ensures watchdog is alive (respawns if dead, throttled to once per 30s).
    fn enforce_session(&mut self, system: &System) -> anyhow::Result<PollOutcome> {
        // Ensure watchdog is alive (respawn if needed)
        self.spawn_watchdog()?;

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

        // Log any warnings from enforce
        for warning in session.warnings() {
            eprintln!("warning: {}", warning);
        }

        Ok(PollOutcome::Enforced(tiers))
    }

    /// Revert the current session and clean up.
    /// Write-ahead: deletes session file first, then kills watchdog, then updates in-memory state.
    /// Per Ruling 4: session file must be deleted BEFORE killing the watchdog child,
    /// so the watchdog never reverts a cleanly-reverted session.
    ///
    /// Error handling: if file deletion fails with NotFound, treat as success (watchdog already
    /// deleted it); clear memory, kill watchdog, return Ok. If file deletion fails with other
    /// errors (locked, permission), log + return Err + KEEP memory (retry next poll) + DO NOT
    /// kill watchdog; the session file still exists, so the watchdog remains a valid safety
    /// net if the daemon crashes. Double-revert is benign: `revert_all` on an already-reverted
    /// session is a no-op (successful reverts are removed from `applied`).
    fn revert_session(&mut self) -> anyhow::Result<PollOutcome> {
        let session = self.session.as_mut().unwrap();
        let failures = session.revert_all();

        // Write-ahead: delete file FIRST (Ruling 4)
        match fs::remove_file(&self.session_path) {
            Ok(()) => {
                // File deleted successfully - proceed to kill watchdog
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // File already gone (e.g., watchdog deleted it) - treat as success
                eprintln!("info: session file already deleted (likely by watchdog), treating revert as success");
            }
            Err(e) => {
                // Other error (locked, permission, etc.) - log, keep memory, don't kill watchdog
                eprintln!("warning: failed to delete session file: {}", e);
                return Err(e.into());
            }
        }

        // THEN kill the watchdog child (after file deletion)
        self.kill_watchdog();

        // Only clear memory after successful file deletion (or NotFound)
        self.session = None;
        self.current_profile = None;

        Ok(PollOutcome::Reverted(failures))
    }
}
