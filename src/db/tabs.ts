/** The tabs of the window: tables, queries and table designs. */
import { t } from '../i18n.ts';
import { markActive } from './tree.ts';
import { $, ask, button, el } from './ui.ts';

const tabsEl = $('#tabs');
const pagesEl = $('#pages');
const welcome = $('#welcome');

// ---------- Tabs ----------

export interface Tab {
  kind: 'table' | 'query' | 'design' | 'object' | 'users' | 'queries' | 'processes' | 'diagram';
  key: string;
  tabEl: HTMLElement;
  page: HTMLElement;
  title: string;
  reload(): Promise<void>;
  /** Something typed here would be lost by closing. */
  dirty?(): boolean;
  /** What it shows was given another name elsewhere. */
  renamed?(name: string): void;
  /** Called once the tab is gone. */
  closed?(): void;
  setTitle(title: string): void;
  /** Close, after asking when something would be lost. */
  close(): void;
  /** Close without asking. */
  discard(): void;
}

export const openTabs: Tab[] = [];
export let activeTab: Tab | null = null;

export function activate(tab: Tab | null): void {
  activeTab = tab;
  for (const other of openTabs) {
    const on = other === tab;
    other.tabEl.classList.toggle('active', on);
    other.tabEl.setAttribute('aria-selected', String(on));
    other.page.hidden = !on;
  }
  welcome.hidden = tab !== null;
  document.body.classList.toggle('tree-open', tab === null); // on a phone they share the screen
  markActive();
}

export function addTab(tab: Omit<Tab, 'tabEl' | 'close' | 'discard' | 'setTitle'>, icon: string): Tab {
  const tabEl = el('div', 'tab');
  tabEl.setAttribute('role', 'tab');
  const label = el('span', 'tab-label', tab.title);
  const iconEl = el('span', 'tab-icon', icon);
  const closeButton = button('×', 'tab-close', () => full.close());
  closeButton.setAttribute('aria-label', t('dbw.closeTab'));
  tabEl.append(iconEl, label, closeButton);
  tabEl.title = tab.title;
  tabEl.addEventListener('mousedown', (event) => {
    if (event.button === 1) {
      event.preventDefault();
      full.close();
    } else if (event.button === 0 && event.target !== closeButton) {
      activate(full);
    }
  });
  const full: Tab = {
    ...tab,
    tabEl,
    setTitle(title) {
      full.title = tabEl.title = label.textContent = title;
    },
    close() {
      if (!full.dirty?.()) return full.discard();
      activate(full);
      void ask({ title: t('dbw.discardTitle', { name: full.title }), text: t('dbw.discardText'), confirm: t('dbw.discard'), danger: true }).then((sure) => {
        if (sure) full.discard();
      });
    },
    discard() {
      const index = openTabs.indexOf(full);
      if (index < 0) return;
      openTabs.splice(index, 1);
      tabEl.remove();
      tab.page.remove();
      tab.closed?.();
      if (activeTab === full) activate(openTabs[Math.min(index, openTabs.length - 1)] ?? null);
    },
  };
  tabsEl.insertBefore(tabEl, $('#new-query'));
  pagesEl.append(tab.page);
  openTabs.push(full);
  activate(full);
  return full;
}
