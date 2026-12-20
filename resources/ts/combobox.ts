import type { TelemetrySocketClient } from './ws_viewport';

export function setupMacCombobox(client: TelemetrySocketClient): void {
  const wrap = document.getElementById('macComboboxWrap');
  const input = document.getElementById('macSearchInput') as HTMLInputElement | null;
  const list = document.getElementById('macOptions');
  if (!wrap || !input || !list) return;

  let timer: number | null = null;

  input.addEventListener('focus', () => {
    list.hidden = false;
  });

  input.addEventListener('click', () => {
    list.hidden = false;
  });

  input.addEventListener('input', () => {
    list.hidden = false;
    if (timer !== null) window.clearTimeout(timer);
    timer = window.setTimeout(() => {
      client.sendIntent({ mac_combobox_query: input.value });
    }, 120);
  });

  document.addEventListener('click', (ev) => {
    const target = ev.target as HTMLElement | null;
    if (!target) return;

    const item = target.closest<HTMLElement>('[data-act="select-mac"]');
    if (item && item.dataset.mac) {
      input.value = item.dataset.mac;
      list.hidden = true;
      client.sendIntent({ rssi_mac: item.dataset.mac });
      document.dispatchEvent(
        new CustomEvent('cubeacon:mac-changed', { detail: item.dataset.mac }),
      );
      return;
    }

    if (!wrap.contains(target)) {
      list.hidden = true;
    }
  });
}

