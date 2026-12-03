/** Turns an error from the backend into text for the user. */
import type { AppError } from './api.ts';

const MESSAGES: Record<string, string> = {
  invalid_input: 'Ada isian yang belum benar. Periksa lagi lalu coba ulang.',
  auth_failed: 'Access key atau secret key ditolak. Periksa keduanya, termasuk spasi yang ikut tersalin.',
  access_denied: 'Key ini tidak punya izin untuk tindakan tersebut.',
  bucket_not_found: 'Bucket atau folder itu tidak ditemukan. Periksa ejaannya.',
  endpoint_unreachable: 'Server penyimpanan tidak bisa dihubungi. Periksa alamat endpoint dan koneksi internet.',
  rclone_failed: 'Permintaan ke penyimpanan gagal.',
  rclone_missing: 'Komponen rclone tidak ditemukan. Pasang ulang Awan Drive.',
  secret_missing: 'Secret key drive ini tidak ada di penyimpanan kunci. Ubah drive lalu isi secret key lagi.',
  keyring: 'Penyimpanan kunci sistem tidak bisa diakses.',
  mount_support_missing: 'Komponen untuk memasang drive belum terpasang di komputer ini.',
  mount_failed: 'Drive gagal dipasang.',
  mount_timeout: 'Drive tidak kunjung terpasang. Periksa koneksi internet lalu coba lagi.',
  mount_point_busy: 'Lokasi drive sedang dipakai atau foldernya tidak kosong.',
  mount_point_invalid: 'Lokasi drive tidak bisa dipakai.',
  mount_point_taken: 'Lokasi itu sudah dipakai drive lain.',
  name_taken: 'Sudah ada drive dengan nama itu.',
  already_mounted: 'Drive ini sudah terpasang.',
  not_mounted: 'Drive ini belum terpasang.',
  drive_mounted: 'Lepas drive ini dulu sebelum mengubah atau menghapusnya.',
  drive_in_use: 'Drive sedang dipakai program lain.',
  unmount_failed: 'Drive gagal dilepas.',
  uploads_pending: 'Masih ada file yang sedang diunggah.',
  not_found: 'Drive itu sudah tidak ada.',
  config_corrupt: 'File pengaturan drives.json rusak dan tidak bisa dibaca.',
  autostart: 'Pengaturan jalan saat login gagal diubah.',
  open_failed: 'File manager tidak bisa dibuka.',
  browser_failed: 'Browser tidak bisa dibuka.',
  io: 'Gagal membaca atau menulis file di komputer ini.',
};

export function messageOf(error: AppError): string {
  return MESSAGES[error.code] ?? 'Terjadi kesalahan yang tidak terduga.';
}
