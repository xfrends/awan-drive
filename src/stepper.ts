/**
 * Setup dialog for adding a drive (and changing one).
 *
 * 1. Penyedia   : pick the storage service; it presets the next step
 * 2. Kredensial : endpoint, region, keys -> "Tes koneksi" checks them and lists the buckets
 * 3. Bucket     : pick a bucket (or type it when the key may not list buckets) -> checked
 * 4. Drive      : name, location, cache size -> saved and mounted
 * 5. Selesai    : open the drive in the file manager
 *
 * Changing a drive opens at step 2 with everything filled in; the secret key may be left
 * empty to keep the saved one.
 */
import { api, asAppError, type Connection, type DriveView, type PlatformInfo } from './api.ts';
import { messageOf } from './messages.ts';
import { PROVIDERS, providerOf, type Provider } from './providers.ts';

const $ = <T extends HTMLElement>(selector: string) => document.querySelector<T>(selector)!;

const dialog = $<HTMLDialogElement>('#wizard');
const form = dialog.querySelector('form')!;
const title = $('#wz-title');
const stepItems = [...dialog.querySelectorAll<HTMLElement>('#wz-steps li')];
const panes = [...dialog.querySelectorAll<HTMLElement>('[data-pane]')];
const providerGrid = $('#wz-providers');
const providerName = $('#wz-provider-name');
const endpointField = $('#wz-endpoint-field');
const endpoint = $<HTMLInputElement>('#wz-endpoint');
const endpointHint = $('#wz-endpoint-hint');
const regionField = $('#wz-region-field');
const region = $<HTMLInputElement>('#wz-region');
const access = $<HTMLInputElement>('#wz-access');
const secret = $<HTMLInputElement>('#wz-secret');
const pathStyle = $<HTMLInputElement>('#wz-pathstyle');
const bucketLead = $('#wz-bucket-lead');
const bucketList = $('#wz-buckets');
const bucketManualField = $('#wz-bucket-manual-field');
const bucketManual = $<HTMLInputElement>('#wz-bucket-manual');
const prefix = $<HTMLInputElement>('#wz-prefix');
const nameInput = $<HTMLInputElement>('#wz-name');
const letterField = $('#wz-letter-field');
const letter = $<HTMLSelectElement>('#wz-letter');
const locationField = $('#wz-location-field');
const locationOut = $('#wz-location');
const cache = $<HTMLSelectElement>('#wz-cache');
const autoMount = $<HTMLInputElement>('#wz-automount');
const doneTitle = $('#wz-done-title');
const doneText = $('#wz-done-text');
const openBtn = $<HTMLButtonElement>('#wz-open');
const status = $('#wz-status');
const backBtn = $<HTMLButtonElement>('#wz-back');
const cancelBtn = $<HTMLButtonElement>('#wz-cancel');
const nextBtn = $<HTMLButtonElement>('#wz-next');

type Step = 1 | 2 | 3 | 4 | 5;
const NEXT_LABEL: Record<Step, string> = { 1: 'Lanjut', 2: 'Tes koneksi', 3: 'Lanjut', 4: 'Buat drive', 5: 'Selesai' };

let platform: PlatformInfo;
let onChanged: () => void = () => {};
let step: Step = 1;
let provider: Provider = PROVIDERS[0]!;
/** The drive being changed; null when adding. */
let editing: DriveView | null = null;
/** Buckets the key can list; null = it may not list them, so the name is typed. */
let buckets: string[] | null = null;
let chosenBucket = '';
/** Id of the drive once saved (step 5 opens it). */
let savedId: string | null = null;
let busy = false;

function setStatus(message: string, kind: 'info' | 'error' = 'info'): void {
  status.textContent = message;
  status.hidden = !message;
  status.classList.toggle('error', kind === 'error');
}

function setBusy(value: boolean, message = ''): void {
  busy = value;
  nextBtn.disabled = backBtn.disabled = value;
  if (value) setStatus(message);
}

function goTo(next: Step): void {
  step = next;
  for (const pane of panes) pane.hidden = Number(pane.dataset.pane) !== next;
  for (const item of stepItems) {
    const n = Number(item.dataset.step);
    item.classList.toggle('done', n < next);
    if (n === next) item.setAttribute('aria-current', 'step');
    else item.removeAttribute('aria-current');
  }
  nextBtn.textContent = editing && next === 4 ? 'Simpan' : NEXT_LABEL[next];
  nextBtn.hidden = next === 1; // step 1 advances by picking a card
  backBtn.hidden = next === 1 || next === 5;
  cancelBtn.hidden = next === 5;
  setStatus('');
  panes.find((pane) => !pane.hidden)?.querySelector<HTMLElement>('input:not([type=checkbox]), select')?.focus();
}

// ---------- Step 1 -> 2: provider presets ----------

function pickProvider(next: Provider, keepValues = false): void {
  provider = next;
  providerName.textContent = next.label;
  endpointField.hidden = !next.endpoint;
  regionField.hidden = !next.region;
  if (next.endpoint) {
    endpoint.placeholder = next.endpoint.placeholder;
    endpointHint.textContent = next.endpoint.hint;
  }
  if (next.region) region.placeholder = next.region.placeholder;
  if (!keepValues) {
    endpoint.value = next.endpoint?.value ?? '';
    region.value = next.region?.value ?? '';
    pathStyle.checked = next.forcePathStyle;
  }
}

function connection(): Connection {
  let address = provider.endpoint ? endpoint.value.trim().replace(/\/+$/, '') : '';
  // A bare host is the common way to paste an endpoint; assume https for it.
  if (address && !/^https?:\/\//i.test(address)) address = `https://${address}`;
  return {
    provider: provider.rclone,
    endpoint: address,
    region: provider.region ? region.value.trim() : '',
    accessKeyId: access.value.trim(),
    forcePathStyle: pathStyle.checked,
  };
}

/** The typed secret, or null to use the saved one of the drive being changed. */
const typedSecret = () => secret.value || null;

// ---------- Step 2: test the credentials ----------

async function testConnection(): Promise<void> {
  const required: [HTMLInputElement, boolean, string][] = [
    [endpoint, Boolean(provider.endpoint), 'Isi endpoint dulu.'],
    [region, Boolean(provider.region?.required), 'Isi region dulu.'],
    [access, true, 'Isi access key ID dulu.'],
    [secret, !editing, 'Isi secret access key dulu.'],
  ];
  for (const [input, needed, message] of required) {
    if (needed && !input.value.trim()) {
      setStatus(message, 'error');
      input.focus();
      return;
    }
  }
  setBusy(true, 'Menghubungi penyimpanan…');
  try {
    buckets = await api.listBuckets(connection(), typedSecret(), editing?.id ?? null);
  } catch (err) {
    const error = asAppError(err);
    // A key limited to one bucket cannot list buckets, but it is still a working key.
    if (error.code !== 'access_denied') {
      setBusy(false);
      setStatus(`${messageOf(error)} (${error.detail})`, 'error');
      return;
    }
    buckets = null;
  }
  setBusy(false);
  showBuckets();
  goTo(3);
}

// ---------- Step 3: bucket ----------

function showBuckets(): void {
  const manual = buckets === null || buckets.length === 0;
  bucketManualField.hidden = !manual;
  bucketList.hidden = manual;
  bucketLead.textContent =
    buckets === null
      ? 'Koneksi berhasil, tetapi key ini tidak boleh melihat daftar bucket. Ketik nama bucket yang boleh diaksesnya.'
      : buckets.length === 0
        ? 'Koneksi berhasil, tetapi belum ada bucket. Buat bucket di penyedia Anda, atau ketik namanya.'
        : 'Koneksi berhasil. Pilih bucket yang akan dijadikan drive.';
  if (!chosenBucket && buckets?.length) chosenBucket = buckets[0]!;
  bucketManual.value = chosenBucket;
  bucketList.replaceChildren(
    ...(buckets ?? []).map((name) => {
      const label = document.createElement('label');
      label.className = 'bucket';
      const radio = document.createElement('input');
      radio.type = 'radio';
      radio.name = 'wz-bucket';
      radio.value = name;
      radio.checked = name === chosenBucket;
      const text = document.createElement('span');
      text.textContent = name; // bucket names come from the server
      label.append(radio, text);
      return label;
    }),
  );
}

async function checkBucket(): Promise<void> {
  const manual = !bucketManualField.hidden;
  chosenBucket = manual
    ? bucketManual.value.trim()
    : (bucketList.querySelector<HTMLInputElement>('input:checked')?.value ?? '');
  if (!chosenBucket) {
    setStatus(manual ? 'Ketik nama bucket dulu.' : 'Pilih satu bucket dulu.', 'error');
    return;
  }
  prefix.value = prefix.value.trim().replace(/^\/+|\/+$/g, '');
  setBusy(true, 'Memeriksa bucket…');
  try {
    await api.checkBucket(connection(), typedSecret(), editing?.id ?? null, chosenBucket, prefix.value);
  } catch (err) {
    const error = asAppError(err);
    setBusy(false);
    setStatus(`${messageOf(error)} (${error.detail})`, 'error');
    return;
  }
  setBusy(false);
  if (!nameInput.value) nameInput.value = suggestName(chosenBucket);
  showLocation();
  goTo(4);
}

/** "foto-keluarga" -> "Foto Keluarga", within what a drive name allows. */
function suggestName(bucket: string): string {
  const words = bucket.replace(/[._-]+/g, ' ').trim().split(/\s+/);
  return words.map((word) => word.charAt(0).toUpperCase() + word.slice(1)).join(' ').slice(0, 40);
}

// ---------- Step 4: drive ----------

function mountPoint(): string {
  return platform.os === 'windows' ? letter.value : `${platform.mountBase}/${nameInput.value.trim()}`;
}

function showLocation(): void {
  locationOut.textContent = nameInput.value.trim() ? mountPoint() : `${platform.mountBase}/…`;
}

async function saveAndMount(): Promise<void> {
  const name = nameInput.value.trim();
  if (!name) {
    setStatus('Isi nama drive dulu.', 'error');
    nameInput.focus();
    return;
  }
  if (/[\\/:*?"<>|]/.test(name)) {
    setStatus('Nama drive tidak boleh memuat \\ / : * ? " < > |', 'error');
    nameInput.focus();
    return;
  }
  if (platform.os === 'windows' && !letter.value) {
    setStatus('Tidak ada huruf drive yang kosong.', 'error');
    return;
  }
  setBusy(true, 'Menyimpan drive…');
  let id: string;
  try {
    const saved = await api.saveDrive({
      ...connection(),
      id: editing?.id ?? null,
      name,
      secretAccessKey: typedSecret(),
      bucket: chosenBucket,
      prefix: prefix.value,
      mountPoint: mountPoint(),
      cacheGb: Number(cache.value),
      autoMount: autoMount.checked,
    });
    id = saved.id;
  } catch (err) {
    const error = asAppError(err);
    setBusy(false);
    setStatus(`${messageOf(error)} (${error.detail})`, 'error');
    return;
  }
  savedId = id;
  onChanged();

  setStatus('Memasang drive…');
  try {
    await api.mountDrive(id);
    doneTitle.textContent = `"${name}" sudah terpasang`;
    doneText.textContent =
      platform.os === 'windows'
        ? `Drive ${letter.value} sekarang muncul di File Explorer, berdampingan dengan disk lokal. Salin file dari dan ke sana seperti folder biasa.`
        : 'Drive sekarang muncul di aplikasi Files, berdampingan dengan disk lokal. Salin file dari dan ke sana seperti folder biasa.';
    openBtn.hidden = false;
  } catch (err) {
    const error = asAppError(err);
    doneTitle.textContent = `"${name}" tersimpan, tetapi belum terpasang`;
    doneText.textContent = `${messageOf(error)} (${error.detail}) Anda bisa mencoba memasangnya lagi dari daftar drive.`;
    openBtn.hidden = true;
  }
  setBusy(false);
  onChanged();
  goTo(5);
}

// ---------- Open / close ----------

function fillLetters(current: string | null): void {
  const letters = current && !platform.freeLetters.includes(current) ? [current, ...platform.freeLetters] : platform.freeLetters;
  letter.replaceChildren(...letters.map((value) => new Option(value, value, false, value === current)));
}

export async function openWizard(drive: DriveView | null = null): Promise<void> {
  editing = drive;
  buckets = null;
  savedId = null;
  form.reset();
  // Drive letters come and go (USB sticks), so ask again each time.
  platform = await api.platformInfo();
  letterField.hidden = platform.os !== 'windows';
  locationField.hidden = platform.os === 'windows';
  fillLetters(drive?.mountPoint ?? null);
  title.textContent = drive ? `Ubah drive "${drive.name}"` : 'Tambah drive';
  secret.placeholder = drive ? 'Kosongkan untuk memakai yang tersimpan' : '';

  if (drive) {
    pickProvider(providerOf(drive), true);
    endpoint.value = drive.endpoint;
    region.value = drive.region;
    access.value = drive.accessKeyId;
    pathStyle.checked = drive.forcePathStyle;
    chosenBucket = drive.bucket;
    prefix.value = drive.prefix;
    nameInput.value = drive.name;
    cache.value = String(drive.cacheGb);
    autoMount.checked = drive.autoMount;
    goTo(2);
  } else {
    chosenBucket = '';
    goTo(1);
  }
  dialog.showModal();
}

export function initWizard(options: { onChanged: () => void }): void {
  onChanged = options.onChanged;
  providerGrid.replaceChildren(
    ...PROVIDERS.map((item) => {
      const card = document.createElement('button');
      card.type = 'button';
      card.className = 'provider';
      const label = document.createElement('strong');
      label.textContent = item.label;
      const note = document.createElement('span');
      note.textContent = item.note;
      card.append(label, note);
      card.addEventListener('click', () => {
        pickProvider(item);
        goTo(2);
      });
      return card;
    }),
  );

  // The form's submit button is "next"; Enter in any field does the same.
  form.addEventListener('submit', (event) => {
    event.preventDefault();
    if (busy) return;
    if (step === 2) void testConnection();
    else if (step === 3) void checkBucket();
    else if (step === 4) void saveAndMount();
    else if (step === 5) dialog.close();
  });
  backBtn.addEventListener('click', () => {
    if (!busy && step > 1 && step < 5) goTo((step - 1) as Step);
  });
  cancelBtn.addEventListener('click', () => {
    if (!busy) dialog.close();
  });
  // Esc must not close the dialog in the middle of saving.
  dialog.addEventListener('cancel', (event) => {
    if (busy) event.preventDefault();
  });
  nameInput.addEventListener('input', showLocation);
  openBtn.addEventListener('click', () => {
    if (savedId) void api.openDrive(savedId).catch(() => undefined);
    dialog.close();
  });
}
