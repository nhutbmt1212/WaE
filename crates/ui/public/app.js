// GameBoost UI - Frontend Logic
// Uses Tauri 2 invoke API: window.__TAURI__.core.invoke("command_name", { args })

(function() {
    'use strict';

    // ============================================================================
    // State
    // ============================================================================
    const state = {
        // Dashboard
        daemonConnected: false,
        currentProfile: null,
        appliedTiers: [],
        cpuPercent: 0,
        ramPercent: 0,
        killswitchConfirmArmed: false,

        // Games
        games: [],
        editingGameName: null,
        availableTiers: [],
        processes: [],

        // Settings
        autostartEnabled: false,
        autostartDaemonConnected: false,
        configPath: '',

        // Polling
        statusPollTimer: null,
    };

    // ============================================================================
    // DOM Elements
    // ============================================================================
    const els = {};

    function cacheElements() {
        // Tabs
        els.tabs = document.querySelectorAll('.tab');
        els.pages = document.querySelectorAll('.page');

        // Dashboard
        els.daemonBadge = document.getElementById('daemon-badge');
        els.statusIndicator = document.getElementById('status-indicator');
        els.statusText = els.statusIndicator ? els.statusIndicator.querySelector('.status-indicator__text') : null;
        els.btnStartDaemon = document.getElementById('btn-start-daemon');
        els.currentProfile = document.getElementById('current-profile');
        els.appliedTiers = document.getElementById('applied-tiers');
        els.cpuStat = document.getElementById('cpu-stat');
        els.ramStat = document.getElementById('ram-stat');
        els.btnKillswitch = document.getElementById('btn-killswitch');
        els.killswitchConfirmHint = document.getElementById('killswitch-confirm-hint');

        // Games
        els.btnAddGame = document.getElementById('btn-add-game');
        els.btnPickProcess = document.getElementById('btn-pick-process');
        els.processPickerModal = document.getElementById('process-picker-modal');
        els.processPickerClose = document.getElementById('process-picker-close');
        els.processSearch = document.getElementById('process-search');
        els.processList = document.getElementById('process-list');
        els.processPickerStatus = document.getElementById('process-picker-status');
        els.gamesList = document.getElementById('games-list');
        els.gameTierModal = document.getElementById('game-tier-modal');
        els.modalGameName = document.getElementById('modal-game-name');
        els.tierCheckboxes = document.getElementById('tier-checkboxes');
        els.reservedCoresField = document.getElementById('reserved-cores-field');
        els.reservedCoresInput = document.getElementById('reserved-cores');
        els.reservedCoresError = document.getElementById('reserved-cores-error');

        // Settings
        els.autostartToggle = document.getElementById('autostart-toggle');
        els.autostartHint = document.getElementById('autostart-hint');
        els.configPath = document.getElementById('config-path');
        els.btnCopyConfigPath = document.getElementById('btn-copy-config-path');
    }

    // ============================================================================
    // Tauri Invoke Helper
    // ============================================================================
    async function invoke(command, args = {}) {
        try {
            return await window.__TAURI__.core.invoke(command, args);
        } catch (error) {
            // Tauri rejects with the error string from Rust
            throw typeof error === 'string' ? error : String(error);
        }
    }

    // ============================================================================
    // Tab Navigation
    // ============================================================================
    function initTabs() {
        els.tabs.forEach(tab => {
            tab.addEventListener('click', () => {
                const tabName = tab.dataset.tab;
                switchTab(tabName);
            });
        });
    }

    function switchTab(tabName) {
        els.tabs.forEach(tab => {
            const isActive = tab.dataset.tab === tabName;
            tab.setAttribute('aria-selected', isActive);
            tab.classList.toggle('tab--active', isActive);
        });
        els.pages.forEach(page => {
            const isActive = page.id === `page-${tabName}`;
            page.classList.toggle('page--active', isActive);
        });
    }

    // ============================================================================
    // Dashboard - Status Polling
    // ============================================================================
    async function pollDaemonStatus() {
        try {
            const status = await invoke('daemon_status');
            updateDashboardStatus(status);
        } catch (error) {
            console.error('Failed to poll daemon status:', error);
            // daemon_status should never throw - it returns connected:false on error
            // But just in case:
            updateDashboardStatus({
                connected: false,
                applied_tiers: [],
                profile: null,
                cpu_percent: 0,
                ram_percent: 0
            });
        }
    }

    function updateDashboardStatus(status) {
        const wasConnected = state.daemonConnected;
        state.daemonConnected = status.connected;
        state.currentProfile = status.profile;
        state.appliedTiers = status.applied_tiers || [];
        state.cpuPercent = status.cpu_percent || 0;
        state.ramPercent = status.ram_percent || 0;

        // Update connection badge (header)
        updateConnectionBadge(status.connected);

        // Update status card
        updateStatusCard(status);

        // Update profile
        updateProfileDisplay(status.profile);

        // Update applied tiers
        updateAppliedTiers(status.applied_tiers || []);

        // Update system stats
        updateSystemStats(status.cpu_percent || 0, status.ram_percent || 0);

        // Update killswitch button state
        updateKillswitchButton();

        // Update autostart toggle availability (if on settings page)
        if (state.autostartDaemonConnected !== status.connected) {
            state.autostartDaemonConnected = status.connected;
            updateAutostartToggleState();
        }

        // If daemon just connected, fetch config path and autostart status
        if (!wasConnected && status.connected) {
            fetchConfigPath();
            fetchAutostartStatus();
        }
    }

    function updateConnectionBadge(connected) {
        if (!els.daemonBadge) return;
        els.daemonBadge.classList.toggle('badge--connected', connected);
        els.daemonBadge.classList.toggle('badge--disconnected', !connected);
        const textEl = els.daemonBadge.querySelector('.badge__text');
        if (textEl) {
            textEl.textContent = connected ? 'Đã kết nối' : 'Daemon không chạy';
        }
    }

    function updateStatusCard(status) {
        if (!els.statusIndicator || !els.statusText || !els.btnStartDaemon) return;

        if (status.connected) {
            els.statusIndicator.classList.add('status-indicator--connected');
            els.statusIndicator.classList.remove('status-indicator--disconnected');
            els.statusText.textContent = 'Đã kết nối';
            els.btnStartDaemon.style.display = 'none';
        } else {
            els.statusIndicator.classList.add('status-indicator--disconnected');
            els.statusIndicator.classList.remove('status-indicator--connected');
            els.statusText.textContent = 'Daemon không chạy';
            els.btnStartDaemon.style.display = 'inline-flex';
        }
    }

    function updateProfileDisplay(profile) {
        if (!els.currentProfile) return;
        if (profile) {
            els.currentProfile.textContent = profile;
            els.currentProfile.style.color = 'var(--accent-primary)';
        } else {
            els.currentProfile.textContent = '—';
            els.currentProfile.style.color = 'var(--fg-muted)';
        }
    }

    function updateAppliedTiers(tiers) {
        if (!els.appliedTiers) return;
        if (tiers.length === 0) {
            els.appliedTiers.innerHTML = '<span class="tier-list__empty">Không có tier nào được áp dụng</span>';
            return;
        }
        els.appliedTiers.innerHTML = tiers.map(tier =>
            `<span class="tier-tag tier-tag--applied"><span class="tier-tag__name">${escapeHtml(tier)}</span></span>`
        ).join('');
    }

    function updateSystemStats(cpu, ram) {
        if (els.cpuStat) els.cpuStat.textContent = `${Math.round(cpu)}%`;
        if (els.ramStat) els.ramStat.textContent = `${Math.round(ram)}%`;
    }

    function updateKillswitchButton() {
        if (!els.btnKillswitch) return;
        els.btnKillswitch.disabled = !state.daemonConnected;
        if (!state.daemonConnected) {
            els.btnKillswitch.textContent = 'Kill-switch (cần daemon)';
            els.btnKillswitch.title = 'Khởi động daemon để sử dụng Kill-switch';
        } else {
            els.btnKillswitch.innerHTML = '<span class="btn__icon">⚠</span><span class="btn__text">Kill-switch</span>';
            els.btnKillswitch.title = '';
        }
        // Reset confirm state when daemon disconnects
        if (!state.daemonConnected) {
            state.killswitchConfirmArmed = false;
            if (els.killswitchConfirmHint) els.killswitchConfirmHint.classList.add('hidden');
        }
    }

    // ============================================================================
    // Dashboard - Event Handlers
    // ============================================================================
    function initDashboardEvents() {
        if (els.btnStartDaemon) {
            els.btnStartDaemon.addEventListener('click', handleStartDaemon);
        }
        if (els.btnKillswitch) {
            els.btnKillswitch.addEventListener('click', handleKillswitch);
        }
    }

    async function handleStartDaemon() {
        try {
            els.btnStartDaemon.disabled = true;
            els.btnStartDaemon.textContent = 'Đang khởi động...';
            const configPath = await invoke('get_default_config_path');
            await invoke('start_daemon', { config_path: configPath });
            // Poll will update UI shortly
        } catch (error) {
            alert(`Không thể khởi động daemon: ${error}`);
        } finally {
            els.btnStartDaemon.disabled = false;
            els.btnStartDaemon.textContent = 'Khởi động daemon';
        }
    }

    async function handleKillswitch() {
        if (!state.daemonConnected) return;

        if (!state.killswitchConfirmArmed) {
            // First click - arm confirm
            state.killswitchConfirmArmed = true;
            if (els.killswitchConfirmHint) els.killswitchConfirmHint.classList.remove('hidden');
            els.btnKillswitch.classList.add('btn--armed');
            // Auto-disarm after 3 seconds
            setTimeout(() => {
                if (state.killswitchConfirmArmed) {
                    state.killswitchConfirmArmed = false;
                    if (els.killswitchConfirmHint) els.killswitchConfirmHint.classList.add('hidden');
                    els.btnKillswitch.classList.remove('btn--armed');
                }
            }, 3000);
            return;
        }

        // Second click - execute
        state.killswitchConfirmArmed = false;
        if (els.killswitchConfirmHint) els.killswitchConfirmHint.classList.add('hidden');
        els.btnKillswitch.classList.remove('btn--armed');

        try {
            els.btnKillswitch.disabled = true;
            els.btnKillswitch.innerHTML = '<span class="btn__icon">⏳</span><span class="btn__text">Đang thực hiện...</span>';
            await invoke('killswitch');
            // Status poll will update UI
        } catch (error) {
            alert(`Kill-switch thất bại: ${error}`);
        } finally {
            els.btnKillswitch.disabled = false;
            updateKillswitchButton();
        }
    }

    // ============================================================================
    // Games Page
    // ============================================================================
    async function initGamesPage() {
        await loadAvailableTiers();
        await refreshGamesList();
        initGamesEvents();
    }

    async function loadAvailableTiers() {
        try {
            state.availableTiers = await invoke('list_tiers');
        } catch (error) {
            console.error('Failed to load tiers:', error);
            state.availableTiers = [];
            const msg = isDaemonNotRunningError(error)
                ? 'Không thể tải danh sách tier: Daemon chưa chạy. Hãy khởi động daemon trước.'
                : `Không thể tải danh sách tier: ${error}`;
            showError(msg);
        }
    }

    async function refreshGamesList() {
        try {
            const configPath = await invoke('get_default_config_path');
            const config = await invoke('get_config', { path: configPath });
            state.games = config.games || [];
            renderGamesList();
        } catch (error) {
            console.error('Failed to load games:', error);
            state.games = [];
            renderGamesList();
            const msg = isDaemonNotRunningError(error)
                ? 'Không thể tải danh sách game: Daemon chưa chạy. Hãy khởi động daemon trước.'
                : `Không thể tải danh sách game: ${error}`;
            showError(msg);
        }
    }

    function renderGamesList() {
        if (!els.gamesList) return;
        if (state.games.length === 0) {
            els.gamesList.innerHTML = '<div class="games-list__empty">Chưa có game nào. Nhấn "Thêm game" để bắt đầu.</div>';
            return;
        }
        els.gamesList.innerHTML = state.games.map(game => `
            <div class="game-item" data-game-name="${escapeHtml(game.name)}">
                <div class="game-item__info">
                    <span class="game-item__name">${escapeHtml(game.name)}</span>
                    <div class="game-item__tiers">
                        ${renderGameTiers(game.enabled_tiers || [])}
                    </div>
                </div>
                <div class="game-item__actions">
                    <button class="btn btn--secondary btn--small game-item__btn btn-edit-tiers" data-game-name="${escapeHtml(game.name)}">Tier</button>
                    <button class="btn btn--danger btn--small game-item__btn btn-remove-game" data-game-name="${escapeHtml(game.name)}">Xóa</button>
                </div>
            </div>
        `).join('');

        // Attach event listeners
        els.gamesList.querySelectorAll('.btn-edit-tiers').forEach(btn => {
            btn.addEventListener('click', () => openTierModal(btn.dataset.gameName));
        });
        els.gamesList.querySelectorAll('.btn-remove-game').forEach(btn => {
            btn.addEventListener('click', () => handleRemoveGame(btn.dataset.gameName));
        });
    }

    function renderGameTiers(tiers) {
        if (!tiers || tiers.length === 0) {
            return '<span style="color: var(--fg-muted); font-size: 0.7rem;">Không có tier</span>';
        }
        return tiers.map(tier =>
            `<span class="tier-tag tier-tag--applied"><span class="tier-tag__name">${escapeHtml(tier)}</span></span>`
        ).join('');
    }

    function initGamesEvents() {
        if (els.btnAddGame) {
            els.btnAddGame.addEventListener('click', handleAddGame);
        }
        if (els.btnPickProcess) {
            els.btnPickProcess.addEventListener('click', openProcessPicker);
        }
        if (els.processPickerModal) {
            els.processPickerClose.addEventListener('click', closeProcessPicker);
            els.processPickerModal.addEventListener('click', (e) => {
                if (e.target === els.processPickerModal) closeProcessPicker();
            });
        }
        if (els.processSearch) {
            els.processSearch.addEventListener('input', renderProcessList);
        }
        if (els.gameTierModal) {
            els.gameTierModal.addEventListener('close', onTierModalClose);
            const form = els.gameTierModal.querySelector('form');
            if (form) {
                form.addEventListener('submit', handleSaveGameTiers);
            }
        }
        if (els.reservedCoresInput) {
            els.reservedCoresInput.addEventListener('input', validateReservedCores);
        }
    }

    // --- Process picker (Task-Manager-style) -----------------------------------

    async function openProcessPicker() {
        if (!els.processPickerModal) return;
        els.processPickerModal.showModal();
        els.processSearch.value = '';
        els.processPickerStatus.textContent = 'Đang tải tiến trình…';
        els.processList.innerHTML = '';
        try {
            state.processes = await invoke('list_running_processes');
            els.processPickerStatus.textContent =
                `${state.processes.length} tiến trình đang chạy — nhấn vào tiến trình để thêm làm game`;
        } catch (error) {
            state.processes = [];
            els.processPickerStatus.textContent = `Không tải được danh sách tiến trình: ${error}`;
            return;
        }
        renderProcessList();
    }

    function closeProcessPicker() {
        if (els.processPickerModal) els.processPickerModal.close();
    }

    function processMatchesSearch(proc, query) {
        const q = query.toLowerCase();
        return proc.name.toLowerCase().includes(q) || proc.exe.toLowerCase().includes(q);
    }

    function renderProcessList() {
        const query = els.processSearch ? els.processSearch.value.trim() : '';
        const filtered = query
            ? state.processes.filter(p => processMatchesSearch(p, query))
            : state.processes;

        if (filtered.length === 0) {
            els.processList.innerHTML =
                '<div class="process-list__empty">Không có tiến trình nào khớp.</div>';
            return;
        }

        els.processList.innerHTML = filtered.map(p =>
            `<div class="process-list__row" data-exe="${escapeHtml(p.exe)}">` +
                `<span class="process-list__name" title="${escapeHtml(p.exe)}">${escapeHtml(p.name)}</span>` +
                `<span class="process-list__pid">PID ${p.pid}</span>` +
                `<span class="process-list__path">${escapeHtml(p.exe)}</span>` +
            `</div>`
        ).join('');

        els.processList.querySelectorAll('.process-list__row').forEach(row => {
            row.addEventListener('click', () => addGameFromProcess(row.dataset.exe));
        });
    }

    async function addGameFromProcess(exePath) {
        if (!exePath) return;
        try {
            const configPath = await invoke('get_default_config_path');
            await invoke('add_game', { path: configPath, exe_path: exePath });
            closeProcessPicker();
            await refreshGamesList();
        } catch (error) {
            alert(`Thêm game thất bại: ${error}`);
        }
    }

    // ---------------------------------------------------------------------------

    async function handleAddGame() {
        try {
            // File picker runs on the Rust side (pick_game_exe) — no JS plugin API dependency.
            const filePath = await invoke('pick_game_exe');

            if (!filePath) return; // User cancelled

            const configPath = await invoke('get_default_config_path');
            await invoke('add_game', { path: configPath, exe_path: filePath });
            await refreshGamesList();
        } catch (error) {
            const msg = String(error);
            if (!msg.includes('cancelled') && !msg.includes('Canceled')) {
                alert(`Thêm game thất bại: ${msg}`);
            }
        }
    }

    async function handleRemoveGame(gameName) {
        if (!confirm(`Xóa game "${gameName}"?`)) return;
        try {
            const configPath = await invoke('get_default_config_path');
            await invoke('remove_game', { path: configPath, name: gameName });
            await refreshGamesList();
        } catch (error) {
            alert(`Xóa game thất bại: ${error}`);
        }
    }

    function openTierModal(gameName) {
        state.editingGameName = gameName;
        if (!els.modalGameName || !els.tierCheckboxes || !els.reservedCoresField || !els.reservedCoresInput) return;

        // Find game config
        const game = state.games.find(g => g.name === gameName);
        const enabledTiers = new Set(game?.enabled_tiers || []);
        const reservedCores = game?.tier_settings?.cpu_affinity?.reserved_cores || [];

        els.modalGameName.textContent = gameName;

        // Render tier checkboxes
        els.tierCheckboxes.innerHTML = state.availableTiers.map(tier => {
            const isEnabled = enabledTiers.has(tier.id);
            const isCpuAffinity = tier.id === 'cpu_affinity';
            return `
                <label class="tier-checkbox ${tier.supported ? 'tier-checkbox--supported' : 'tier-checkbox--unsupported'}" data-tier-id="${escapeHtml(tier.id)}">
                    <input type="checkbox" value="${escapeHtml(tier.id)}" ${isEnabled ? 'checked' : ''} ${!tier.supported ? 'disabled' : ''} ${isCpuAffinity ? 'data-cpu-affinity="true"' : ''}>
                    <span>${escapeHtml(tier.id)}</span>
                </label>
            `;
        }).join('');

        // Attach change listeners for cpu_affinity
        els.tierCheckboxes.querySelectorAll('input[data-cpu-affinity="true"]').forEach(input => {
            input.addEventListener('change', (e) => {
                els.reservedCoresField.classList.toggle('hidden', !e.target.checked);
            });
        });

        // Set reserved cores value
        if (enabledTiers.has('cpu_affinity') && reservedCores.length > 0) {
            els.reservedCoresInput.value = reservedCores.join(',');
            els.reservedCoresField.classList.remove('hidden');
        } else {
            els.reservedCoresInput.value = '';
            els.reservedCoresField.classList.add('hidden');
        }

        // Clear error
        if (els.reservedCoresError) {
            els.reservedCoresError.textContent = '';
            els.reservedCoresError.classList.add('hidden');
        }
        els.reservedCoresInput.classList.remove('error');

        els.gameTierModal.showModal();
    }

    function onTierModalClose(event) {
        if (event.target === els.gameTierModal && els.gameTierModal.returnValue === 'cancel') {
            state.editingGameName = null;
        }
    }

    function validateReservedCores() {
        if (!els.reservedCoresInput || !els.reservedCoresError) return;
        const value = els.reservedCoresInput.value.trim();
        if (!value) {
            els.reservedCoresError.textContent = '';
            els.reservedCoresError.classList.add('hidden');
            els.reservedCoresInput.classList.remove('error');
            return true;
        }
        const parts = value.split(',').map(s => s.trim()).filter(s => s);
        const invalid = parts.find(p => !/^\d+$/.test(p) || parseInt(p, 10) < 0 || parseInt(p, 10) > 15);
        if (invalid) {
            els.reservedCoresError.textContent = `Core "${invalid}" không hợp lệ. Chỉ chấp nhận số 0-15.`;
            els.reservedCoresError.classList.remove('hidden');
            els.reservedCoresInput.classList.add('error');
            return false;
        }
        els.reservedCoresError.textContent = '';
        els.reservedCoresError.classList.add('hidden');
        els.reservedCoresInput.classList.remove('error');
        return true;
    }

    async function handleSaveGameTiers(event) {
        event.preventDefault();
        if (!state.editingGameName) return;

        if (!validateReservedCores()) return;

        try {
            // Collect selected tiers
            const tierInputs = els.tierCheckboxes.querySelectorAll('input[type="checkbox"]:checked:not(:disabled)');
            const tiers = Array.from(tierInputs).map(input => input.value);

            // Parse reserved cores
            let reservedCores = null;
            const cpuAffinityChecked = tiers.includes('cpu_affinity');
            const reservedValue = els.reservedCoresInput.value.trim();

            if (cpuAffinityChecked) {
                if (reservedValue) {
                    reservedCores = reservedValue.split(',').map(s => parseInt(s.trim(), 10)).filter(n => !isNaN(n));
                } else {
                    reservedCores = []; // Empty array = remove key
                }
            } else {
                reservedCores = null; // Don't touch tier_settings
            }

            const configPath = await invoke('get_default_config_path');
            await invoke('set_game_tiers', {
                path: configPath,
                name: state.editingGameName,
                tiers: tiers,
                reserved_cores: reservedCores
            });

            els.gameTierModal.close();
            state.editingGameName = null;
            await refreshGamesList();
        } catch (error) {
            alert(`Lưu tier thất bại: ${error}`);
        }
    }

    // ============================================================================
    // Settings Page
    // ============================================================================
    async function initSettingsPage() {
        await fetchConfigPath();
        await fetchAutostartStatus();
        initSettingsEvents();
    }

    async function fetchConfigPath() {
        try {
            const path = await invoke('get_default_config_path');
            state.configPath = path;
            if (els.configPath) {
                els.configPath.textContent = path;
            }
        } catch (error) {
            console.error('Failed to get config path:', error);
            if (els.configPath) {
                els.configPath.textContent = 'Lỗi khi tải đường dẫn';
            }
        }
    }

    async function fetchAutostartStatus() {
        if (!state.autostartDaemonConnected) {
            updateAutostartToggleState();
            return;
        }
        try {
            const installed = await invoke('autostart_status');
            state.autostartEnabled = installed;
            updateAutostartToggleState();
        } catch (error) {
            console.error('Failed to get autostart status:', error);
            updateAutostartToggleState();
            const msg = isDaemonNotRunningError(error)
                ? 'Không thể kiểm tra tự khởi động: Daemon chưa chạy. Hãy khởi động daemon trước.'
                : `Không thể kiểm tra tự khởi động: ${error}`;
            showError(msg);
        }
    }

    function updateAutostartToggleState() {
        if (!els.autostartToggle || !els.autostartHint) return;
        els.autostartToggle.disabled = !state.autostartDaemonConnected;
        els.autostartToggle.checked = state.autostartEnabled;
        if (!state.autostartDaemonConnected) {
            els.autostartHint.textContent = 'Khởi động daemon trước để thay đổi cài đặt này';
            els.autostartHint.classList.remove('warning');
        } else {
            els.autostartHint.textContent = state.autostartEnabled ? 'Sẽ tự động chạy khi đăng nhập Windows' : 'Sẽ không tự động chạy khi đăng nhập Windows';
            els.autostartHint.classList.toggle('warning', !state.autostartEnabled);
        }
    }

    function initSettingsEvents() {
        if (els.autostartToggle) {
            els.autostartToggle.addEventListener('change', handleAutostartToggle);
        }
        if (els.btnCopyConfigPath) {
            els.btnCopyConfigPath.addEventListener('click', copyConfigPath);
        }
    }

    async function handleAutostartToggle() {
        if (!state.autostartDaemonConnected) return;

        const newValue = els.autostartToggle.checked;
        try {
            els.autostartToggle.disabled = true;
            await invoke('autostart_set', { on: newValue });
            state.autostartEnabled = newValue;
            updateAutostartToggleState();
        } catch (error) {
            alert(`Thay đổi tự khởi động thất bại: ${error}`);
            els.autostartToggle.checked = state.autostartEnabled; // Revert
        } finally {
            els.autostartToggle.disabled = !state.autostartDaemonConnected;
        }
    }

    async function copyConfigPath() {
        if (!state.configPath) return;
        try {
            await navigator.clipboard.writeText(state.configPath);
            const originalText = els.btnCopyConfigPath.textContent;
            els.btnCopyConfigPath.textContent = '✓';
            setTimeout(() => { els.btnCopyConfigPath.textContent = originalText; }, 1500);
        } catch (error) {
            console.error('Failed to copy:', error);
        }
    }

    // ============================================================================
    // Polling Management
    // ============================================================================
    function startStatusPolling() {
        if (state.statusPollTimer) return;
        pollDaemonStatus(); // Initial poll
        state.statusPollTimer = setInterval(pollDaemonStatus, 1000);
    }

    function stopStatusPolling() {
        if (state.statusPollTimer) {
            clearInterval(state.statusPollTimer);
            state.statusPollTimer = null;
        }
    }

    // ============================================================================
    // Error Banner
    // ============================================================================
    let errorBannerHideTimer = null;

    function showError(message) {
        const banner = document.getElementById('error-banner');
        if (!banner) return;

        // Clear any existing hide timer
        if (errorBannerHideTimer) {
            clearTimeout(errorBannerHideTimer);
            errorBannerHideTimer = null;
        }

        banner.querySelector('.error-banner__message').textContent = message;
        banner.classList.remove('hidden');

        // Auto-hide after 5 seconds
        errorBannerHideTimer = setTimeout(() => {
            hideError();
        }, 5000);
    }

    function hideError() {
        const banner = document.getElementById('error-banner');
        if (!banner) return;
        banner.classList.add('hidden');
        if (errorBannerHideTimer) {
            clearTimeout(errorBannerHideTimer);
            errorBannerHideTimer = null;
        }
    }

    // Initialize error banner dismiss button
    function initErrorBanner() {
        const banner = document.getElementById('error-banner');
        if (!banner) return;
        const dismissBtn = banner.querySelector('.error-banner__dismiss');
        if (dismissBtn) {
            dismissBtn.addEventListener('click', hideError);
        }
    }

    function isDaemonNotRunningError(error) {
        const msg = String(error).toLowerCase();
        return msg.includes('daemon not running') ||
               msg.includes('pipe') ||
               msg.includes('connection refused') ||
               msg.includes('not connected');
    }

    // ============================================================================
    // Utility Functions
    // ============================================================================
    function escapeHtml(text) {
        if (text === null || text === undefined) return '';
        return String(text)
            .replace(/&/g, '&amp;')
            .replace(/</g, '&lt;')
            .replace(/>/g, '&gt;')
            .replace(/"/g, '&quot;')
            .replace(/'/g, '&#039;');
    }

    // ============================================================================
    // Initialization
    // ============================================================================
    async function init() {
        cacheElements();
        initTabs();
        initDashboardEvents();
        initErrorBanner();
        await initGamesPage();
        await initSettingsPage();
        startStatusPolling();

        // Handle page visibility change to pause/resume polling
        document.addEventListener('visibilitychange', () => {
            if (document.hidden) {
                stopStatusPolling();
            } else {
                startStatusPolling();
            }
        });
    }

    // Start when DOM is ready
    if (document.readyState === 'loading') {
        document.addEventListener('DOMContentLoaded', init);
    } else {
        init();
    }
})();
