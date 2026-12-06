/**
 * The storage services offered in the first step. Each one presets what the credentials step
 * asks for; "Other" covers any other S3-compatible service. Notes and hints are i18n keys.
 */
import { t, type Key } from './i18n.ts';

export interface Provider {
  id: string;
  label: string;
  note: Key;
  /** rclone's `provider` value for the S3 backend. */
  rclone: string;
  /** null = no endpoint field (the service has a fixed address). */
  endpoint: { placeholder: string; hint: Key; value?: string } | null;
  /** null = no region field. */
  region: { placeholder: string | Key; value?: string; required: boolean } | null;
  forcePathStyle: boolean;
}

export const PROVIDERS: Provider[] = [
  {
    id: 'aws',
    label: 'Amazon S3',
    note: 'provider.aws',
    rclone: 'AWS',
    endpoint: null,
    region: { placeholder: 'ap-southeast-3', required: true },
    forcePathStyle: false,
  },
  {
    id: 'r2',
    label: 'Cloudflare R2',
    note: 'provider.r2',
    rclone: 'Cloudflare',
    endpoint: {
      placeholder: 'https://<account-id>.r2.cloudflarestorage.com',
      hint: 'provider.r2Hint',
    },
    region: { placeholder: 'auto', value: 'auto', required: true },
    forcePathStyle: false,
  },
  {
    id: 'b2',
    label: 'Backblaze B2',
    note: 'provider.b2',
    rclone: 'Other',
    endpoint: {
      placeholder: 'https://s3.us-west-004.backblazeb2.com',
      hint: 'provider.b2Hint',
    },
    region: null,
    forcePathStyle: false,
  },
  {
    id: 'wasabi',
    label: 'Wasabi',
    note: 'provider.wasabi',
    rclone: 'Wasabi',
    endpoint: {
      placeholder: 'https://s3.ap-southeast-1.wasabisys.com',
      hint: 'provider.wasabiHint',
    },
    region: { placeholder: 'ap-southeast-1', required: false },
    forcePathStyle: false,
  },
  {
    id: 'do',
    label: 'DigitalOcean Spaces',
    note: 'provider.do',
    rclone: 'DigitalOcean',
    endpoint: {
      placeholder: 'https://sgp1.digitaloceanspaces.com',
      hint: 'provider.doHint',
    },
    region: null,
    forcePathStyle: false,
  },
  {
    id: 'minio',
    label: 'MinIO',
    note: 'provider.minio',
    rclone: 'Minio',
    endpoint: { placeholder: 'https://minio.kantor.example:9000', hint: 'provider.minioHint' },
    region: null,
    forcePathStyle: true,
  },
  {
    id: 'other',
    label: 'Other',
    note: 'provider.otherNote',
    rclone: 'Other',
    endpoint: { placeholder: 'https://s3.penyedia.example', hint: 'provider.otherHint' },
    region: { placeholder: 'provider.otherRegion', required: false },
    forcePathStyle: true,
  },
];

/** The preset a saved drive was most likely created with (its id is not stored). */
export function providerOf(drive: { provider: string; endpoint: string }): Provider {
  const byEndpoint: [RegExp, string][] = [
    [/backblazeb2\.com/i, 'b2'],
    [/r2\.cloudflarestorage\.com/i, 'r2'],
  ];
  const hit = byEndpoint.find(([pattern]) => pattern.test(drive.endpoint));
  const id = hit?.[1] ?? PROVIDERS.find((provider) => provider.rclone === drive.provider && provider.id !== 'b2')?.id ?? 'other';
  return PROVIDERS.find((provider) => provider.id === id)!;
}

/** A provider's label: "Other" is the one that is translated. */
export function providerLabel(provider: Provider): string {
  return provider.id === 'other' ? t('provider.other') : provider.label;
}

/** A region placeholder: an example value, or an i18n key for a sentence. */
export function regionPlaceholder(provider: Provider): string {
  const placeholder = provider.region?.placeholder ?? '';
  return placeholder.startsWith('provider.') ? t(placeholder as Key) : placeholder;
}
