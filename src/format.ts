import { locale } from './i18n.ts';

/** Sizes for people: decimal units, as the Ubuntu and Windows file managers show them. */
export function formatBytes(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let unit = 0;
  while (value >= 1000 && unit < units.length - 1) {
    value /= 1000;
    unit += 1;
  }
  const digits = unit === 0 || value >= 10 ? 0 : 1;
  return `${value.toLocaleString(locale(), { maximumFractionDigits: digits })} ${units[unit]}`;
}

/** "<needed> <free>" in bytes, as the core reports a disk that cannot hold a mirror copy. */
export function spaceShortfall(detail: string): { needed: number; free: number } | null {
  const [needed, free] = detail.split(' ').map(Number);
  return Number.isFinite(needed) && Number.isFinite(free) ? { needed: needed!, free: free! } : null;
}
