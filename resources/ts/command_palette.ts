import type { TelemetrySocketClient } from './ws_viewport';

interface PaletteAction {
  label: string;
  hint: string;
  run: () => void;
}

export function setupCommandPalette(
  client: TelemetrySocketClient | null,
  onOpenFilters: () => void,
): void {
  const backdrop = document.getElementById('cmdPaletteBackdrop');
  const input = document.getElementById('cmdPaletteInput') as HTMLInputElement | null;
  const list = document.getElementById('cmdPaletteList');
  if (!backdrop || !input || !list) return;

  const actions = (): PaletteAction[] => {
    const base: PaletteAction[] = [];
    const viewCfg = document.getElementById('telemetryViewConfig');
    const isReader = Boolean(viewCfg);
    if (client) {
      base.push(
        {
          label: isReader ? 'Scope: All Readers' : 'Scope: All Gateways',
          hint: 'Fleet',
          run: () => client.sendIntent({ scope: 'all' }),
        },
        {
          label: 'Tab: FIFO Stream',
          hint: 'Inspector',
          run: () => switchTabFromPalette(client, 'fifo'),
        },
        {
          label: isReader ? 'Tab: Unique iBeacons' : 'Tab: Unique Beacons',
          hint: 'Inspector',
          run: () => switchTabFromPalette(client, 'unique'),
        },
        ...(isReader
          ? []
          : [
              {
                label: 'Tab: Unique iBeacons',
                hint: 'Inspector',
                run: () => switchTabFromPalette(client, 'ibeacon'),
              },
            ]),
        {
          label: isReader ? 'Tab: Readers' : 'Tab: Gateways',
          hint: 'Inspector',
          run: () => switchTabFromPalette(client, isReader ? 'readers' : 'gateways'),
        },
        {
          label: 'Open Filter Drawer',
          hint: 'Rules',
          run: onOpenFilters,
        },
        {
          label: isReader ? 'Export Reader iBeacons (CSV)' : 'Export Unique Beacons (CSV)',
          hint: 'Download',
          run: () =>
            window.location.assign(
              isReader ? '/reader/export/beacons.csv' : '/export/beacons.csv',
            ),
        },
        {
          label: isReader ? 'Export Reader Workbook (Excel)' : 'Export Telemetry Workbook (Excel)',
          hint: 'Download',
          run: () =>
            window.location.assign(
              isReader ? '/reader/export/beacons.xlsx' : '/export/beacons.xlsx',
            ),
        },
      );
      const scopeMenu = document.getElementById('fleetScopeMenu');
      if (scopeMenu) {
        scopeMenu.querySelectorAll<HTMLElement>('[data-scope-key]').forEach((item) => {
          const key = item.dataset.scopeKey ?? '';
          const lbl = item.dataset.scopeLabel ?? key;
          if (key) {
            base.push({
              label: `Scope: ${lbl}`,
              hint: key,
              run: () => client.sendIntent({ scope: key }),
            });
          }
        });
      } else {
        const scopeSelect = document.getElementById('readerScopeSelect') as HTMLSelectElement | null;
        if (scopeSelect) {
          for (const opt of Array.from(scopeSelect.options)) {
            if (opt.value !== 'all') {
              base.push({
                label: `Scope: ${opt.textContent ?? opt.value}`,
                hint: opt.value,
                run: () => client.sendIntent({ scope: opt.value }),
              });
            }
          }
        }
      }
    }
    base.push(
      {
        label: 'Navigate: Overview',
        hint: '/',
        run: () => window.location.assign('/'),
      },
      {
        label: 'Navigate: Reader',
        hint: '/reader',
        run: () => window.location.assign('/reader'),
      },
      {
        label: 'Navigate: MQTT Brokers',
        hint: '/brokers',
        run: () => window.location.assign('/brokers'),
      },
      {
        label: 'Navigate: Audit Log',
        hint: '/audit',
        run: () => window.location.assign('/audit'),
      },
    );
    return base;
  };

  const render = (query: string) => {
    const q = query.trim().toLowerCase();
    const matched = actions().filter(
      (a) => !q || a.label.toLowerCase().includes(q) || a.hint.toLowerCase().includes(q),
    );
    list.innerHTML = '';
    for (const item of matched.slice(0, 12)) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'palette-item';
      const lbl = document.createElement('span');
      lbl.textContent = item.label;
      const hint = document.createElement('span');
      hint.className = 'kbd-chip';
      hint.textContent = item.hint;
      btn.append(lbl, hint);
      btn.addEventListener('click', () => {
        backdrop.hidden = true;
        item.run();
      });
      list.appendChild(btn);
    }
  };

  const open = () => {
    backdrop.hidden = false;
    input.value = '';
    render('');
    input.focus();
  };

  input.addEventListener('input', () => render(input.value));

  backdrop.addEventListener('click', (ev) => {
    if (ev.target === backdrop) backdrop.hidden = true;
  });

  document.addEventListener('keydown', (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === 'k') {
      ev.preventDefault();
      if (backdrop.hidden) open();
      else backdrop.hidden = true;
    } else if (ev.key === 'Escape' && !backdrop.hidden) {
      backdrop.hidden = true;
    }
  });

  document.addEventListener('click', (ev) => {
    const t = ev.target as HTMLElement | null;
    if (t?.closest('[data-act="open-palette"]')) {
      open();
    }
  });
}

function switchTabFromPalette(
  client: TelemetrySocketClient,
  tab: 'fifo' | 'unique' | 'ibeacon' | 'dropped' | 'gateways' | 'readers',
): void {
  document.querySelectorAll<HTMLElement>('[data-tab]').forEach((el) => {
    const active = el.dataset.tab === tab;
    el.classList.toggle('is-active', active);
    el.setAttribute('aria-selected', String(active));
  });
  client.sendIntent({ active_tab: tab });
}

