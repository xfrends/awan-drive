/** Turns an error from the backend into text for the user (in the chosen language). */
import type { AppError } from './api.ts';
import { has, t } from './i18n.ts';

export function messageOf(error: AppError): string {
  const key = `err.${error.code}`;
  return has(key) ? t(key) : t('common.unexpected');
}
