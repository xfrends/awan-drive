/**
 * The storage services offered in the first step. Each one presets what the credentials step
 * asks for; "Lainnya" covers any other S3-compatible service.
 */
export interface Provider {
  id: string;
  label: string;
  note: string;
  /** rclone's `provider` value for the S3 backend. */
  rclone: string;
  /** null = no endpoint field (the service has a fixed address). */
  endpoint: { placeholder: string; hint: string; value?: string } | null;
  /** null = no region field. */
  region: { placeholder: string; value?: string; required: boolean } | null;
  forcePathStyle: boolean;
}

export const PROVIDERS: Provider[] = [
  {
    id: 'aws',
    label: 'Amazon S3',
    note: 'AWS',
    rclone: 'AWS',
    endpoint: null,
    region: { placeholder: 'ap-southeast-3', required: true },
    forcePathStyle: false,
  },
  {
    id: 'r2',
    label: 'Cloudflare R2',
    note: 'Tanpa biaya egress',
    rclone: 'Cloudflare',
    endpoint: {
      placeholder: 'https://<account-id>.r2.cloudflarestorage.com',
      hint: 'Ada di dashboard R2, bagian "S3 API".',
    },
    region: { placeholder: 'auto', value: 'auto', required: true },
    forcePathStyle: false,
  },
  {
    id: 'b2',
    label: 'Backblaze B2',
    note: 'Lewat S3 API',
    rclone: 'Other',
    endpoint: {
      placeholder: 'https://s3.us-west-004.backblazeb2.com',
      hint: 'Endpoint tertulis di halaman detail bucket.',
    },
    region: null,
    forcePathStyle: false,
  },
  {
    id: 'wasabi',
    label: 'Wasabi',
    note: 'Hot storage',
    rclone: 'Wasabi',
    endpoint: {
      placeholder: 'https://s3.ap-southeast-1.wasabisys.com',
      hint: 'Pakai endpoint sesuai region bucket Anda.',
    },
    region: { placeholder: 'ap-southeast-1', required: false },
    forcePathStyle: false,
  },
  {
    id: 'do',
    label: 'DigitalOcean Spaces',
    note: 'Spaces',
    rclone: 'DigitalOcean',
    endpoint: {
      placeholder: 'https://sgp1.digitaloceanspaces.com',
      hint: 'Alamat region Space Anda, tanpa nama Space di depannya.',
    },
    region: null,
    forcePathStyle: false,
  },
  {
    id: 'minio',
    label: 'MinIO',
    note: 'Server sendiri',
    rclone: 'Minio',
    endpoint: { placeholder: 'https://minio.kantor.example:9000', hint: 'Alamat API MinIO, bukan alamat konsolnya.' },
    region: null,
    forcePathStyle: true,
  },
  {
    id: 'other',
    label: 'Lainnya',
    note: 'S3-compatible apa pun',
    rclone: 'Other',
    endpoint: { placeholder: 'https://s3.penyedia.example', hint: 'Alamat S3 API dari penyedia Anda.' },
    region: { placeholder: 'kosongkan bila tidak diminta', required: false },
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
