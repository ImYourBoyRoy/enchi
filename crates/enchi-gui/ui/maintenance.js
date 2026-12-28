// ./crates/enchi-gui/ui/maintenance.js
// Fleet maintenance: upgrade installed runtimes to the newest patch (venvs follow) and update
// outdated packages across every runtime and venv. Loaded after app.js; uses its globals
// (invoke, t, showToast, announce, loadInstalled, loadVenvs) plus window.Activity / Motion.
//
// Both actions are plan-first: the panel shows exactly what will change, then one button applies it.
// Progress arrives as `operation-progress` events from the Rust side and feeds the Activity tray.

(function initMaintenance() {
    'use strict';

    const doc = document;
    let counter = 0;

    function h(tag, className, text) {
        const el = doc.createElement(tag);
        if (className) el.className = className;
        if (text !== undefined) el.textContent = text;
        return el;
    }

    function nextId(prefix) {
        counter += 1;
        return `${prefix}-${Date.now().toString(36)}-${counter}`;
    }

    function parseReport(raw) {
        return typeof raw === 'string' ? JSON.parse(raw) : raw;
    }

    /** Run a backend command while mirroring its progress events into the Activity tray. */
    async function runTracked(command, args, label) {
        const operationId = nextId(command);
        const activity = window.Activity?.start(operationId, label);
        let unlisten = null;
        try {
            const listen = window.__TAURI__?.event?.listen;
            if (typeof listen === 'function') {
                unlisten = await listen('operation-progress', (event) => {
                    const payload = event.payload || {};
                    if (payload.id !== operationId || !activity) return;
                    const step = String(payload.step || '');
                    const counted = /^\[(\d+)\/(\d+)\]/.exec(step);
                    if (counted) {
                        activity.progress(((Number(counted[1]) - 1) / Number(counted[2])) * 100, step);
                    } else {
                        activity.progress(null, step);
                    }
                });
            }
            const raw = await invoke(command, { ...args, operationId });
            return { report: parseReport(raw), activity };
        } catch (error) {
            activity?.fail(String(error).split('\n')[0], String(error));
            throw error;
        } finally {
            if (typeof unlisten === 'function') unlisten();
        }
    }

    function statusBadge(status) {
        const map = {
            up_to_date: ['gui-status-up-to-date', 'Up to date', 'muted'],
            available: ['gui-status-available', 'Upgrade available', 'info'],
            upgraded: ['gui-status-upgraded', 'Upgraded', 'success'],
            partial: ['gui-status-partial', 'Partly done', 'warn'],
            failed: ['gui-status-failed', 'Failed', 'warn'],
            skipped: ['gui-status-skipped', 'Skipped', 'muted'],
            planned: ['gui-status-outdated', 'Outdated', 'info'],
            updated: ['gui-status-updated', 'Updated', 'success'],
            rolled_back: ['gui-status-rolled-back', 'Rolled back', 'warn'],
        };
        const [key, fallback, tone] = map[status] || ['gui-status-unknown', status, 'muted'];
        return h('span', `badge badge-${tone}`, t(key, null, fallback));
    }

    function row(name, status, detail, extra) {
        const el = h('div', 'maint-row');
        const head = h('div', 'maint-row-head');
        head.append(h('span', 'maint-row-name', name), statusBadge(status));
        el.appendChild(head);
        if (detail) el.appendChild(h('div', 'maint-row-detail', detail));
        if (extra) el.appendChild(extra);
        return el;
    }

    function packageList(packages) {
        if (!packages || packages.length === 0) return null;
        const list = h('ul', 'maint-packages');
        packages.forEach((pkg) => {
            list.appendChild(h('li', '', `${pkg.name}  ${pkg.version} → ${pkg.latest_version}`));
        });
        return list;
    }

    function panelShell(panel, title) {
        panel.replaceChildren();
        panel.hidden = false;
        panel.classList.remove('is-hidden');
        panel.appendChild(h('div', 'maint-title', title));
        return panel;
    }

    function actionBar(note, buttonLabel, onClick) {
        const bar = h('div', 'maint-actions');
        bar.appendChild(h('p', 'maint-note', note));
        const button = h('button', 'btn btn-primary', buttonLabel);
        button.type = 'button';
        button.addEventListener('click', onClick);
        bar.appendChild(button);
        return { bar, button };
    }

    // ── runtimes ──────────────────────────────────────────────
    function renderUpgradePlan(panel, items, onApply) {
        panelShell(panel, t('gui-upgrade-panel-title', null, 'Runtime upgrades'));
        const available = items.filter((item) => item.status === 'available');
        if (items.length === 0 || available.length === 0) {
            panel.appendChild(h('p', 'maint-note', t('gui-upgrade-none', null, 'Every runtime is already on the newest patch release.')));
        }
        const rows = h('div', 'maint-rows');
        items.forEach((item) => {
            const target = item.latest && item.latest !== item.installed ? ` → ${item.latest}` : '';
            rows.appendChild(row(`${item.installed}${target}`, item.status, item.status === 'available' ? '' : item.message));
        });
        panel.appendChild(rows);
        if (available.length > 0) {
            const { bar, button } = actionBar(
                t('gui-upgrade-note', null, 'Installs the newest patch, moves the managed venvs onto it, and updates your global and local pins. Old runtimes are kept.'),
                t('gui-upgrade-all', { count: available.length }, `Upgrade ${available.length}`),
                () => onApply(button),
            );
            panel.appendChild(bar);
        }
    }

    function renderUpgradeResult(panel, report) {
        panelShell(panel, t('gui-upgrade-panel-title', null, 'Runtime upgrades'));
        const rows = h('div', 'maint-rows');
        report.items.forEach((item) => {
            const detail = [item.message];
            item.venvs.forEach((venv) => detail.push(`${venv.ok ? '✓' : '✗'} ${venv.spec}: ${venv.message}`));
            item.repinned.forEach((file) => detail.push(`${t('gui-upgrade-repinned', null, 're-pinned')} ${file}`));
            rows.appendChild(row(`${item.installed}${item.latest ? ` → ${item.latest}` : ''}`, item.status, detail.join('\n')));
        });
        panel.appendChild(rows);
    }

    async function checkUpgrades(button) {
        const panel = doc.getElementById('upgrade-panel');
        if (!panel) return;
        panelShell(panel, t('gui-upgrade-panel-title', null, 'Runtime upgrades'));
        panel.appendChild(h('p', 'maint-note', t('gui-upgrade-checking', null, 'Checking for newer patch releases…')));
        const work = async () => {
            const items = parseReport(await invoke('plan_runtime_upgrades', { workspaceDir: window.getWorkspaceDir?.() || null }));
            renderUpgradePlan(panel, items, applyUpgrades);
            window.announce?.(t('gui-upgrade-announce', { count: items.filter((i) => i.status === 'available').length }, 'Upgrade check finished'));
        };
        try {
            await (window.withBusy ? window.withBusy(button, work) : work());
        } catch (error) {
            panelShell(panel, t('gui-upgrade-panel-title', null, 'Runtime upgrades'));
            panel.appendChild(h('p', 'maint-note maint-error', String(error)));
        }
    }

    async function applyUpgrades(button) {
        const panel = doc.getElementById('upgrade-panel');
        const label = t('gui-upgrade-running', null, 'Upgrading runtimes');
        const work = async () => {
            const { report, activity } = await runTracked(
                'run_runtime_upgrades',
                { workspaceDir: window.getWorkspaceDir?.() || null, targets: [], removeOld: false },
                label,
            );
            const ok = !report.items.some((item) => item.status === 'failed' || item.status === 'partial');
            if (ok) activity?.done(t('gui-upgrade-done', null, 'Runtimes upgraded'));
            else activity?.fail(t('gui-upgrade-runtimes-failed', null, 'Some upgrades did not finish'), JSON.stringify(report.items, null, 2));
            renderUpgradeResult(panel, report);
            window.loadInstalled?.();
            window.loadVenvs?.();
        };
        try {
            await (window.withBusy ? window.withBusy(button, work) : work());
        } catch (error) {
            panelShell(panel, t('gui-upgrade-panel-title', null, 'Runtime upgrades'));
            panel.appendChild(h('p', 'maint-note maint-error', String(error).split('\n')[0]));
        }
    }

    // ── packages ──────────────────────────────────────────────
    function renderBulkPlan(panel, report, onApply) {
        panelShell(panel, t('gui-bulk-panel-title', null, 'Package updates'));
        const outdated = report.targets.filter((target) => target.status === 'planned');
        const total = outdated.reduce((sum, target) => sum + target.outdated.length, 0);
        if (outdated.length === 0) {
            panel.appendChild(h('p', 'maint-note', t('gui-bulk-none', null, 'Every package in every environment is current.')));
            return;
        }
        panel.appendChild(h('p', 'maint-note', t('gui-bulk-count', { envs: outdated.length, packages: total }, `${outdated.length} environment(s) have ${total} outdated package(s).`)));
        const rows = h('div', 'maint-rows');
        outdated.forEach((target) => rows.appendChild(row(target.spec, target.status, '', packageList(target.outdated))));
        panel.appendChild(rows);
        const { bar, button } = actionBar(
            t('gui-bulk-note', null, 'Each environment is checked with pip check afterwards and rolled back if the update breaks something.'),
            t('gui-bulk-run', null, 'Update everything'),
            () => onApply(button),
        );
        panel.appendChild(bar);
    }

    function renderBulkResult(panel, report) {
        panelShell(panel, t('gui-bulk-panel-title', null, 'Package updates'));
        const rows = h('div', 'maint-rows');
        report.targets
            .filter((target) => target.status !== 'up_to_date')
            .forEach((target) => rows.appendChild(row(target.spec, target.status, target.message, packageList(target.outdated))));
        panel.appendChild(rows);
        const s = report.summary;
        panel.appendChild(h('p', 'maint-note', t('gui-bulk-summary', {
            packages: s.packages_updated, envs: s.updated, rolled: s.rolled_back, failed: s.failed,
        }, `${s.packages_updated} package(s) updated in ${s.updated} environment(s); ${s.rolled_back} rolled back, ${s.failed} failed.`)));
    }

    async function checkBulk(button) {
        const panel = doc.getElementById('bulk-panel');
        if (!panel) return;
        panelShell(panel, t('gui-bulk-panel-title', null, 'Package updates'));
        panel.appendChild(h('p', 'maint-note', t('gui-bulk-checking', null, 'Checking every environment…')));
        const work = async () => {
            const report = parseReport(await invoke('plan_bulk_package_updates', { workspaceDir: window.getWorkspaceDir?.() || null }));
            renderBulkPlan(panel, report, applyBulk);
        };
        try {
            await (window.withBusy ? window.withBusy(button, work) : work());
        } catch (error) {
            panelShell(panel, t('gui-bulk-panel-title', null, 'Package updates'));
            panel.appendChild(h('p', 'maint-note maint-error', String(error)));
        }
    }

    async function applyBulk(button) {
        const panel = doc.getElementById('bulk-panel');
        const label = t('gui-bulk-running', null, 'Updating packages');
        const work = async () => {
            const { report, activity } = await runTracked(
                'run_bulk_package_updates',
                { workspaceDir: window.getWorkspaceDir?.() || null, only: [] },
                label,
            );
            if (report.summary.failed === 0 && report.summary.rolled_back === 0) {
                activity?.done(t('gui-bulk-done', null, 'Packages updated'));
            } else {
                activity?.fail(t('gui-bulk-attention', null, 'Some environments need attention'), JSON.stringify(report.targets, null, 2));
            }
            renderBulkResult(panel, report);
        };
        try {
            await (window.withBusy ? window.withBusy(button, work) : work());
        } catch (error) {
            panelShell(panel, t('gui-bulk-panel-title', null, 'Package updates'));
            panel.appendChild(h('p', 'maint-note maint-error', String(error).split('\n')[0]));
        }
    }

    // ── migrating from pyenv-native or pyenv ───────────
    // Optional and never automatic: the panel only appears when there is something to bring over,
    // or while a move is unfinished or its backup is still around. A 'move' takes a pyenv-native
    // folder to ~/.enchi; an 'import' only reads another pyenv. Plan first, confirm, then apply.
    let moveDismissed = false;

    function moveTitle(kind) {
        return kind === 'import'
            ? t('gui-import-title', null, 'Import from pyenv')
            : t('gui-move-title', null, 'Move to the Enchi folder');
    }

    function moveArgs() {
        return { workspaceDir: window.getWorkspaceDir?.() || null, skip: [], noCache: false, noCompatLink: false };
    }

    function busy(button, work) {
        const wrap = window.Motion?.withBusy || window.withBusy;
        return wrap ? wrap(button, work) : work();
    }

    function movePanel() {
        return doc.getElementById('move-panel');
    }

    function hideMovePanel(panel) {
        panel.replaceChildren();
        panel.hidden = true;
    }

    function moveButton(label, className, onClick) {
        const button = h('button', `btn ${className}`, label);
        button.type = 'button';
        button.addEventListener('click', () => onClick(button));
        return button;
    }

    function moveError(panel, error, kind) {
        panelShell(panel, moveTitle(kind));
        panel.appendChild(h('p', 'maint-note maint-error', String(error).split('\n')[0]));
    }

    function renderMoveOffer(panel, status) {
        panelShell(panel, moveTitle(status.kind));
        const offer = status.kind === 'import'
            ? t('gui-import-offer', { from: status.from, to: status.to }, `pyenv in ${status.from} has Python versions. Enchi can install the same versions in ${status.to}. pyenv is only read, never changed.`)
            : t('gui-move-offer', { from: status.from, to: status.to }, `Your Python runtimes live in ${status.from}. Enchi can move them to ${status.to}. This is optional, and nothing changes until you confirm.`);
        panel.appendChild(h('p', 'maint-note', offer));
        const bar = h('div', 'maint-actions maint-buttons');
        bar.append(
            moveButton(t('gui-move-later', null, 'Not now'), 'btn-outline', () => {
                moveDismissed = true;
                hideMovePanel(panel);
            }),
            moveButton(t('gui-move-review', null, 'Review the plan'), 'btn-primary', (button) => reviewMove(button, status)),
        );
        panel.appendChild(bar);
    }

    function actionBadge(action) {
        const tones = { install: 'info', reinstall: 'info', rebuild: 'info', copy: 'muted', leave: 'warn' };
        const fallback = { install: 'Install', reinstall: 'Reinstall', rebuild: 'Rebuild', copy: 'Copy', leave: 'Left behind' };
        return h('span', `badge badge-${tones[action] || 'muted'}`, t(`gui-move-action-${action}`, null, fallback[action] || action));
    }

    function renderMovePlan(panel, status, plan) {
        const importing = plan.kind === 'import';
        panelShell(panel, moveTitle(plan.kind));
        const rows = h('div', 'maint-rows');
        plan.items.forEach((item) => {
            const el = h('div', 'maint-row');
            const head = h('div', 'maint-row-head');
            head.append(h('span', 'maint-row-name', item.name), actionBadge(item.action));
            el.appendChild(head);
            if (item.reason) el.appendChild(h('div', 'maint-row-detail', item.reason));
            rows.appendChild(el);
        });
        if (plan.items.length > 0) panel.appendChild(rows);
        if (plan.bytes_free !== null && plan.bytes_free !== undefined) {
            panel.appendChild(h('p', 'maint-note', t('gui-move-space', {
                needed: humanBytes(plan.bytes_needed), free: humanBytes(plan.bytes_free),
            }, `About ${humanBytes(plan.bytes_needed)} needed, ${humanBytes(plan.bytes_free)} free.`)));
        }
        plan.warnings.forEach((text) => panel.appendChild(h('p', 'maint-note', t('gui-move-warning', { text }, `Warning: ${text}`))));
        plan.blockers.forEach((reason) => panel.appendChild(h('p', 'maint-note maint-error', t('gui-move-blocked', { reason }, `Cannot start: ${reason}`))));
        const note = importing
            ? t('gui-import-plan-note', null, 'Nothing has been changed yet. pyenv and its folder are only read.')
            : plan.compat_link
            ? t('gui-move-plan-note', null, 'Nothing has been changed yet. The old folder is kept as a backup, and its old path becomes a link to the new folder.')
            : t('gui-move-plan-note-nolink', null, 'Nothing has been changed yet. The old folder stays where it is.');
        const bar = h('div', 'maint-actions');
        bar.appendChild(h('p', 'maint-note', note));
        const buttons = h('div', 'maint-buttons');
        const start = moveButton(startLabel(plan.kind), 'btn-primary', (button) => confirmMove(button, status, plan));
        start.disabled = plan.blockers.length > 0;
        buttons.append(
            moveButton(t('gui-move-later', null, 'Not now'), 'btn-outline', () => {
                moveDismissed = true;
                hideMovePanel(panel);
            }),
            start,
        );
        bar.appendChild(buttons);
        panel.appendChild(bar);
        panel.scrollIntoView({ block: 'nearest' });
    }

    function startLabel(kind) {
        return kind === 'import'
            ? t('gui-import-start', null, 'Import now')
            : t('gui-move-start', null, 'Move now');
    }

    function humanBytes(bytes) {
        const units = ['B', 'KB', 'MB', 'GB', 'TB'];
        let value = Number(bytes) || 0;
        let unit = 0;
        while (value >= 1024 && unit < units.length - 1) {
            value /= 1024;
            unit += 1;
        }
        return `${unit === 0 ? value : value.toFixed(1)} ${units[unit]}`;
    }

    async function reviewMove(button, status) {
        const panel = movePanel();
        panelShell(panel, moveTitle(status.kind));
        panel.appendChild(h('p', 'maint-note', t('gui-move-checking', null, 'Working out what would move…')));
        try {
            const plan = await busy(button, async () => parseReport(await invoke('plan_migration', moveArgs())));
            renderMovePlan(panel, status, plan);
        } catch (error) {
            moveError(panel, error, status.kind);
        }
    }

    async function confirmMove(button, status, plan) {
        const importing = plan.kind === 'import';
        const ok = await showModal(
            importing
                ? t('gui-import-confirm-title', { from: plan.from }, `Import from ${plan.from}?`)
                : t('gui-move-confirm-title', { to: plan.to }, `Move to ${plan.to}?`),
            importing
                ? t('gui-import-confirm-body', null, 'This installs your Python versions and rebuilds your virtual environments in Enchi, which can take several minutes. pyenv is not changed.')
                : t('gui-move-confirm-body', null, 'This installs your runtimes again and rebuilds your virtual environments in the new folder, which can take several minutes. Your old folder is kept as a backup.'),
            [
                { label: startLabel(plan.kind), style: 'btn-primary', primary: true },
                { label: t('gui-cancel', null, 'Cancel'), style: 'btn-outline' },
            ],
        );
        if (ok) runMove(button, 'apply', plan.kind);
    }

    function renderMoveRecord(panel, record) {
        panelShell(panel, moveTitle());
        const unfinished = record.phase === 'running' || record.phase === 'needs_attention' || record.phase === 'rewired';
        if (unfinished) {
            panel.appendChild(h('p', 'maint-note', t('gui-move-unfinished', { to: record.to }, `A move to ${record.to} did not finish. Continue it, or roll it back.`)));
        } else {
            panel.appendChild(h('p', 'maint-note', t('gui-move-complete', null, 'The move is complete. Open a new terminal: terminals that are already running still use the old paths.')));
        }
        const rows = h('div', 'maint-rows');
        record.failures.forEach((failure) => rows.appendChild(row(failure.item, 'failed', failure.message)));
        if (record.failures.length > 0) panel.appendChild(rows);
        record.notes.forEach((text) => panel.appendChild(h('p', 'maint-note', text)));
        if (record.backup_exists) {
            panel.appendChild(h('p', 'maint-note', t('gui-move-backup', { path: record.backup }, `The old folder is kept at ${record.backup}.`)));
        }
        const bar = h('div', 'maint-actions maint-buttons');
        bar.appendChild(moveButton(t('gui-move-rollback', null, 'Roll back'), 'btn-outline', (button) => confirmRollback(button)));
        if (unfinished) {
            bar.appendChild(moveButton(t('gui-move-continue', null, 'Continue'), 'btn-primary', (button) => runMove(button, 'apply')));
        } else if (record.backup_exists) {
            bar.appendChild(moveButton(t('gui-move-cleanup', null, 'Remove the backup'), 'btn-outline', (button) => confirmCleanup(button, record)));
        }
        panel.appendChild(bar);
    }

    async function confirmRollback(button) {
        const ok = await showModal(
            t('gui-move-rollback-title', null, 'Roll back the move?'),
            t('gui-move-rollback-body', null, 'Your old folder is put back and your shell is pointed at it again. The new folder is left in place.'),
            [
                { label: t('gui-move-rollback', null, 'Roll back'), style: 'btn-primary', primary: true },
                { label: t('gui-cancel', null, 'Cancel'), style: 'btn-outline' },
            ],
        );
        if (ok) runMove(button, 'rollback');
    }

    async function confirmCleanup(button, record) {
        // Deleting the backup is permanent, so it uses the destructive confirm (Cancel is the default).
        const ok = await showConfirm(
            t('gui-move-cleanup-title', null, 'Remove the backup?'),
            t('gui-move-cleanup-body', { path: record.backup }, `This permanently deletes ${record.backup}. It cannot be undone.`),
        );
        if (ok) runMove(button, 'cleanup');
    }

    async function runMove(button, action, kind) {
        const panel = movePanel();
        const labels = {
            apply: kind === 'import'
                ? ['gui-import-running', 'Importing from pyenv', 'gui-import-done', 'Import complete']
                : ['gui-move-running', 'Moving to the new folder', 'gui-move-done', 'Move complete'],
            rollback: ['gui-move-rolling-back', 'Rolling back the move', 'gui-move-rolled-back', 'Move rolled back'],
            cleanup: ['gui-move-cleaning', 'Removing the backup', 'gui-move-cleaned', 'Backup removed'],
        }[action];
        const work = async () => {
            const { report, activity } = await runTracked(
                'run_migration',
                { ...moveArgs(), action },
                t(labels[0], null, labels[1]),
            );
            const failed = report.failures && report.failures.length > 0;
            if (failed || report.phase === 'needs_attention') {
                activity?.fail(t('gui-move-attention', null, 'Some items need attention'), JSON.stringify(report.failures, null, 2));
            } else {
                activity?.done(t(labels[2], null, labels[3]));
            }
            window.announce?.(t(labels[2], null, labels[3]));
            window.loadInstalled?.();
            window.loadVenvs?.();
            await refreshMove();
        };
        try {
            await busy(button, work);
        } catch (error) {
            moveError(panel, error, kind);
        }
    }

    async function refreshMove() {
        const panel = movePanel();
        if (!panel) return;
        try {
            const status = parseReport(await invoke('get_migration_status', { workspaceDir: window.getWorkspaceDir?.() || null }));
            const record = status.record;
            const keepRecord = record && (record.phase === 'running' || record.phase === 'needs_attention'
                || record.phase === 'rewired' || (record.phase === 'complete' && record.backup_exists));
            if (keepRecord) renderMoveRecord(panel, record);
            else if (status.offer && !moveDismissed) renderMoveOffer(panel, status);
            else hideMovePanel(panel);
        } catch (error) {
            // The offer is optional; a failure to look must never get in the way of the dashboard.
            console.warn('migration status unavailable:', error);
            hideMovePanel(panel);
        }
    }

    // The dashboard calls this each time it loads, once translations are ready.
    window.refreshMovePanel = refreshMove;

    function bind(id, handler) {
        const button = doc.getElementById(id);
        if (button) button.addEventListener('click', () => handler(button));
    }

    bind('btn-check-upgrades', checkUpgrades);
    bind('btn-bulk-update', checkBulk);
})();
