import '../css/app.css';
import { PerfChartCanvas } from './canvas_perf';
import { RssiOverlayCanvas } from './canvas_rssi';
import { setupMacCombobox } from './combobox';
import { setupCommandPalette } from './command_palette';
import {
  filterScopeMenuOptions,
  TelemetrySocketClient,
  type PerfPoint,
} from './ws_viewport';

function csrfToken(): string {
  return document.querySelector<HTMLMetaElement>('meta[name="csrf-token"]')?.content ?? '';
}

function showToast(level: string, message: string): void {
  const stack = document.getElementById('toastStack');
  if (!stack || !message) return;
  const card = document.createElement('div');
  card.className = `toast-card tone-${level}`;
  card.textContent = message;
  stack.appendChild(card);
  window.setTimeout(() => card.remove(), 4200);
}

async function postJson(url: string, body: unknown): Promise<Record<string, unknown>> {
  const res = await fetch(url, {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'X-CSRF-TOKEN': csrfToken(),
      Accept: 'application/json',
    },
    body: JSON.stringify(body),
  });
  return (await res.json()) as Record<string, unknown>;
}

function toggleTheme(onRedraw: () => void): void {
  const root = document.documentElement;
  root.classList.add('theme-switching');
  const next = root.getAttribute('data-theme') === 'light' ? 'dark' : 'light';
  if (next === 'light') root.setAttribute('data-theme', 'light');
  else root.removeAttribute('data-theme');
  try {
    localStorage.setItem('cb_theme', next);
  } catch (_e) {
  }
  window.requestAnimationFrame(() => {
    root.classList.remove('theme-switching');
    onRedraw();
  });
}

function updateExportLinks(scope: string, mac: string, win: number): void {
  document.querySelectorAll<HTMLAnchorElement>('[data-export-base]').forEach((a) => {
    const base = a.dataset.exportBase ?? '';
    const qs = new URLSearchParams();
    if (scope && scope !== 'all') qs.set('scope', scope);
    if (mac) qs.set('mac', mac);
    qs.set('window', String(win));
    a.href = `${base}?${qs.toString()}`;
  });
}

function bootDashboard(): void {
  const perfEl = document.getElementById('perfChartCanvas') as HTMLCanvasElement | null;
  const rssiEl = document.getElementById('rssiChartCanvas') as HTMLCanvasElement | null;

  let perfChart: PerfChartCanvas | null = null;
  let rssiChart: RssiOverlayCanvas | null = null;
  let activeScope = 'all';
  let activeMac = '';
  let activeWin = 60;
  let overlayAll = true;

  const redrawCharts = () => {
    perfChart?.requestDraw();
    rssiChart?.requestDraw();
  };

  document.addEventListener('click', (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;

    if (target.closest('[data-act="toggle-theme"]')) {
      toggleTheme(redrawCharts);
      return;
    }

    const testBrokerBtn = target.closest<HTMLElement>('[data-act="test-broker"]');
    if (testBrokerBtn && testBrokerBtn.dataset.id) {
      void testBroker(testBrokerBtn.dataset.id);
      return;
    }
  });

  if (!perfEl || !rssiEl) {
    setupCommandPalette(null, () => undefined);
    return;
  }

  let initialPerf: PerfPoint[] = [];
  const initScript = document.getElementById('initialPerfData');
  if (initScript?.textContent) {
    try {
      initialPerf = JSON.parse(initScript.textContent) as PerfPoint[];
    } catch (_e) {
    }
  }

  const viewCfg = document.getElementById('telemetryViewConfig');
  const wsEndpoint = viewCfg?.dataset.wsEndpoint ?? '/ws/telemetry';
  const filterApplyUrl = viewCfg?.dataset.filterApply ?? '/filters/apply';
  const filterResetUrl = viewCfg?.dataset.filterReset ?? '/filters/reset';
  const overlayDefaultLabel = viewCfg?.dataset.overlayDefault ?? 'All Scanners';
  const rssiEmptyText =
    viewCfg?.dataset.rssiEmpty ?? 'Select a MAC address or wait for incoming advertisements';

  perfChart = new PerfChartCanvas(
    perfEl,
    initialPerf,
    document.getElementById('perfChartTooltip'),
  );
  rssiChart = new RssiOverlayCanvas(
    rssiEl,
    document.getElementById('rssiStatsStrip'),
    document.getElementById('rssiChartTooltip'),
    rssiEmptyText,
  );

  const client = new TelemetrySocketClient((msg) => {
    if (msg.kind === 'toast' && msg.message) {
      showToast(msg.level ?? 'info', msg.message);
      return;
    }
    if (msg.perf_60s) perfChart?.update(msg.perf_60s);
    if (msg.rssi_series !== undefined) {
      rssiChart?.update(msg.rssi_series);
      const macInput = document.getElementById('macSearchInput') as HTMLInputElement | null;
      if (msg.rssi_series?.mac) {
        if (msg.rssi_series.mac !== activeMac) {
          activeMac = msg.rssi_series.mac;
          if (macInput && document.activeElement !== macInput) {
            macInput.value = activeMac;
          }
        }
      } else if (activeMac && msg.rssi_series === null) {
        activeMac = '';
        if (macInput && document.activeElement !== macInput) {
          macInput.value = '';
        }
      }
    }
    if (msg.active_scope) {
      activeScope = msg.active_scope;
      updateExportLinks(activeScope, activeMac, activeWin);
    }
  }, wsEndpoint);
  client.connect();

  setupMacCombobox(client);

  const filterDrawer = document.getElementById('filterDrawerBackdrop');
  const openFilters = () => {
    if (filterDrawer) filterDrawer.hidden = false;
  };
  const closeFilters = () => {
    if (filterDrawer) filterDrawer.hidden = true;
  };
  setupCommandPalette(client, openFilters);

  document.addEventListener('cubeacon:mac-changed', (ev) => {
    const custom = ev as CustomEvent<string>;
    activeMac = custom.detail ?? '';
    updateExportLinks(activeScope, activeMac, activeWin);
  });

  const searchInput = document.getElementById('inspectorSearchInput') as HTMLInputElement | null;
  if (searchInput) {
    let searchTimer: number | null = null;
    searchInput.addEventListener('input', () => {
      if (searchTimer !== null) window.clearTimeout(searchTimer);
      searchTimer = window.setTimeout(() => {
        client.sendIntent({ search_query: searchInput.value });
      }, 160);
    });
  }

  const closeScopeMenu = () => {
    const menu = document.getElementById('fleetScopeMenu');
    const toggle = document.getElementById('fleetScopeToggle');
    const search = document.getElementById('fleetScopeSearch') as HTMLInputElement | null;
    if (menu) menu.hidden = true;
    if (toggle) toggle.setAttribute('aria-expanded', 'false');
    if (search && search.value) {
      search.value = '';
      filterScopeMenuOptions();
    }
  };

  document.addEventListener('input', (ev) => {
    const target = ev.target as HTMLElement | null;
    if (target?.id === 'fleetScopeSearch') {
      filterScopeMenuOptions();
    }
  });

  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape') {
      closeScopeMenu();
    }
  });

  document.addEventListener('change', (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;

    const scopeCheck = target.closest<HTMLInputElement>('[data-scope-check]');
    if (scopeCheck) {
      const menu = document.getElementById('fleetScopeMenu');
      if (!menu) return;
      const allBox = menu.querySelector<HTMLInputElement>('[data-scope-check="all"]');
      const gwBoxes = Array.from(
        menu.querySelectorAll<HTMLInputElement>('[data-scope-check]:not([data-scope-check="all"])'),
      );
      if (scopeCheck.dataset.scopeCheck === 'all') {
        if (scopeCheck.checked) {
          gwBoxes.forEach((b) => {
            b.checked = false;
          });
          activeScope = 'all';
        } else {
          scopeCheck.checked = true;
          return;
        }
      } else {
        const checked = gwBoxes.filter((b) => b.checked);
        if (checked.length === 0) {
          if (allBox) allBox.checked = true;
          activeScope = 'all';
        } else {
          if (allBox) allBox.checked = false;
          activeScope = checked
            .map((b) => b.dataset.scopeCheck ?? '')
            .filter(Boolean)
            .sort()
            .join(',');
        }
      }

      const summary = document.getElementById('fleetScopeSummary');
      if (summary) {
        if (activeScope === 'all') {
          const allRow = menu.querySelector<HTMLElement>('.scope-option-all');
          summary.textContent = allRow?.dataset.allLabel ?? 'All Gateways';
        } else {
          const checked = gwBoxes.filter((b) => b.checked);
          if (checked.length === 1) {
            const row = checked[0].closest<HTMLElement>('[data-scope-label]');
            summary.textContent = row?.dataset.scopeLabel ?? activeScope;
          } else {
            summary.textContent = `${checked.length} Gateways`;
          }
        }
      }

      updateExportLinks(activeScope, activeMac, activeWin);
      client.setPendingScope(activeScope);
      client.sendIntent({ scope: activeScope });
      return;
    }

    const select = target.closest<HTMLSelectElement>('[data-act="scope"]');
    if (select) {
      activeScope = select.value;
      updateExportLinks(activeScope, activeMac, activeWin);
      client.setPendingScope(activeScope);
      client.sendIntent({ scope: select.value });
    }
  });

  const filterForm = document.getElementById('filterForm') as HTMLFormElement | null;
  if (filterForm) {
    filterForm.addEventListener('submit', async (ev) => {
      ev.preventDefault();
      const payload =
        filterForm.dataset.mode === 'reader'
          ? readReaderFilterForm(filterForm)
          : readFilterForm(filterForm);
      const res = await postJson(filterApplyUrl, payload);
      if (res.ok) {
        showToast('success', 'Filter rules applied');
        closeFilters();
      }
    });
  }

  document.addEventListener('click', async (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;

    if (target.closest('[data-act="toggle-scope-menu"]')) {
      const menu = document.getElementById('fleetScopeMenu');
      const toggle = document.getElementById('fleetScopeToggle');
      if (menu) {
        const nextHidden = !menu.hidden;
        menu.hidden = nextHidden;
        if (toggle) toggle.setAttribute('aria-expanded', String(!nextHidden));
        if (!nextHidden) {
          filterScopeMenuOptions();
          const search = document.getElementById('fleetScopeSearch') as HTMLInputElement | null;
          search?.focus();
        } else {
          closeScopeMenu();
        }
      }
      return;
    }
    if (!target.closest('#fleetScopeWrap')) {
      closeScopeMenu();
    }

    const exportMenu = document.getElementById('exportMenu');
    if (target.closest('[data-act="toggle-export"]')) {
      if (exportMenu) exportMenu.hidden = !exportMenu.hidden;
      return;
    }
    if (exportMenu && !exportMenu.hidden && !target.closest('.dropdown-wrap')) {
      exportMenu.hidden = true;
    }

    if (target.closest('[data-act="open-filters"]')) {
      openFilters();
      return;
    }
    if (target.closest('[data-act="close-filters"]') || target === filterDrawer) {
      closeFilters();
      return;
    }

    if (target.closest('[data-act="save-preset"]') && filterForm) {
      const name = window.prompt('Preset name:');
      if (!name) return;
      const body = { ...readFilterForm(filterForm), name, scope: activeScope };
      const res = await postJson('/filters/presets', body);
      showToast(res.ok ? 'success' : 'warn', res.ok ? `Saved preset: ${name}` : 'Save failed');
      return;
    }

    const presetBtn = target.closest<HTMLElement>('.preset-btn');
    if (presetBtn && presetBtn.dataset.rules && filterForm) {
      try {
        const r = JSON.parse(presetBtn.dataset.rules) as {
          rssi_min?: number;
          uuid?: string;
          majors?: number[];
          reject_unknown?: boolean;
          max_drift_sec?: number;
        };
        setInputVal(filterForm, 'f_rssi_min', String(r.rssi_min ?? -100));
        setInputVal(filterForm, 'f_uuid', r.uuid ?? '');
        setInputVal(filterForm, 'f_majors', (r.majors ?? []).join(','));
        setInputVal(filterForm, 'f_max_drift', String(r.max_drift_sec ?? 300));
        const chk = document.getElementById('f_reject_unknown') as HTMLInputElement | null;
        if (chk) chk.checked = Boolean(r.reject_unknown);
      } catch (_e) {
      }
      return;
    }

    if (target.closest('[data-act="reset-view"]')) {
      const res = await postJson(filterResetUrl, {});
      if (res.ok) showToast('info', 'Telemetry view reset');
      return;
    }

    const tabBtn = target.closest<HTMLElement>('[data-tab]');
    if (tabBtn && tabBtn.dataset.tab) {
      const tab = tabBtn.dataset.tab as 'fifo' | 'unique' | 'ibeacon' | 'dropped' | 'gateways' | 'readers';
      document.querySelectorAll<HTMLElement>('[data-tab]').forEach((el) => {
        const isCurrent = el === tabBtn;
        el.classList.toggle('is-active', isCurrent);
        el.setAttribute('aria-selected', String(isCurrent));
      });
      client.sendIntent({ active_tab: tab });
      return;
    }

    const macBtn = target.closest<HTMLElement>('[data-act="toggle-mac"]');
    if (macBtn?.dataset.mac) {
      client.sendIntent({ toggle_mac: macBtn.dataset.mac });
      return;
    }

    const ibeaconBtn = target.closest<HTMLElement>('[data-act="toggle-ibeacon"]');
    if (ibeaconBtn?.dataset.key) {
      client.sendIntent({ toggle_ibeacon: ibeaconBtn.dataset.key });
      return;
    }

    const beaconBtn = target.closest<HTMLElement>('[data-act="toggle-beacon"]');
    if (beaconBtn?.dataset.key) {
      client.sendIntent({ toggle_beacon: beaconBtn.dataset.key });
      return;
    }

    const frameBtn = target.closest<HTMLElement>('[data-act="toggle-frame"]');
    if (frameBtn?.dataset.key) {
      client.sendIntent({ toggle_frame: frameBtn.dataset.key });
      return;
    }

    const rawBtn = target.closest<HTMLElement>('[data-act="toggle-raw"]');
    if (rawBtn?.dataset.key) {
      client.sendIntent({ toggle_raw: rawBtn.dataset.key });
      return;
    }

    const pageBtn = target.closest<HTMLElement>('[data-act="page"]');
    if (pageBtn?.dataset.page) {
      const page = Number(pageBtn.dataset.page);
      if (Number.isFinite(page) && page >= 1) {
        client.sendIntent({ unique_page: page });
      }
      return;
    }

    const dropBtn = target.closest<HTMLElement>('[data-act="drop-reason"]');
    if (dropBtn?.dataset.code !== undefined) {
      client.sendIntent({ drop_reason_filter: Number(dropBtn.dataset.code) });
      return;
    }

    const winBtn = target.closest<HTMLElement>('[data-act="rssi-window"]');
    if (winBtn?.dataset.win) {
      activeWin = Number(winBtn.dataset.win) <= 10 ? 10 : 60;
      document.querySelectorAll<HTMLElement>('[data-act="rssi-window"]').forEach((b) => {
        b.classList.toggle('is-active', b === winBtn);
      });
      updateExportLinks(activeScope, activeMac, activeWin);
      client.sendIntent({ rssi_window_sec: activeWin });
      return;
    }

    const overlayBtn = target.closest<HTMLElement>('[data-act="rssi-overlay"]');
    if (overlayBtn) {
      overlayAll = !overlayAll;
      overlayBtn.classList.toggle('is-active', overlayAll);
      overlayBtn.textContent = overlayAll ? overlayDefaultLabel : 'Active Scope Only';
      client.sendIntent({ rssi_overlay_all: overlayAll });
      return;
    }

    const focusBtn = target.closest<HTMLElement>('[data-act="scope-set"]');
    if (focusBtn?.dataset.scope) {
      activeScope = focusBtn.dataset.scope;
      updateExportLinks(activeScope, activeMac, activeWin);
      client.setPendingScope(activeScope);
      client.sendIntent({ scope: focusBtn.dataset.scope });
      return;
    }

    const cmdBtn = target.closest<HTMLElement>('[data-act="gw-cmd"]');
    if (cmdBtn?.dataset.prefix && cmdBtn.dataset.gw && cmdBtn.dataset.cmd) {
      const url = `/gateways/${encodeURIComponent(cmdBtn.dataset.prefix)}/${encodeURIComponent(cmdBtn.dataset.gw)}/command`;
      const res = await postJson(url, { cmd: cmdBtn.dataset.cmd });
      if (!res.res) {
        showToast(
          res.ok ? 'success' : 'warn',
          String(res.message ?? `Command ${cmdBtn.dataset.cmd} completed`),
        );
      }
      return;
    }

    const copyBtn = target.closest<HTMLElement>('[data-act="copy-hex"]');
    if (copyBtn?.dataset.hex) {
      try {
        await navigator.clipboard.writeText(copyBtn.dataset.hex);
        showToast('success', 'Raw 44B hex copied');
      } catch (_e) {
      }
    }
  });
}

async function testBroker(id: string): Promise<void> {
  const res = await postJson(`/brokers/${encodeURIComponent(id)}/test`, {});
  showToast(res.ok ? 'success' : 'warn', String(res.message ?? 'Connection check completed'));
}

function readFilterForm(form: HTMLFormElement) {
  const fd = new FormData(form);
  return {
    rssi_min: Number(fd.get('rssi_min') ?? -100),
    uuid: String(fd.get('uuid') ?? ''),
    majors: String(fd.get('majors') ?? ''),
    reject_unknown: (document.getElementById('f_reject_unknown') as HTMLInputElement | null)?.checked ?? false,
    max_drift_sec: Number(fd.get('max_drift_sec') ?? 300),
  };
}

function readReaderFilterForm(form: HTMLFormElement) {
  const fd = new FormData(form);
  return {
    rssi_min: Number(fd.get('rssi_min') ?? -100),
    majors: String(fd.get('majors') ?? ''),
    minors: String(fd.get('minors') ?? ''),
  };
}

function setInputVal(_form: HTMLFormElement, id: string, val: string): void {
  const el = document.getElementById(id) as HTMLInputElement | null;
  if (el) el.value = val;
}

if (document.readyState === 'loading') {
  document.addEventListener('DOMContentLoaded', bootDashboard);
} else {
  bootDashboard();
}
