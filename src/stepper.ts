/**
 * Setup dialog for adding a drive (and changing one).
 *
 * 1. Provider    : pick the storage service; it presets the next step
 * 2. Credentials : endpoint, region, keys -> "Test connection" checks them and lists the buckets
 * 3. Bucket      : pick a bucket (or type it when the key may not list buckets) -> checked
 * 4. Drive       : stream or mirror, name, location, cache size -> saved and mounted (or synced)
 * 5. Done        : open the drive in the file manager
 *
 * Changing a drive opens at step 2 with everything filled in; the secret key may be left
 * empty to keep the saved one. Its mode (stream or mirror) cannot be changed.
 */
import {
  api,
  asAppError,
  DISK_RESERVE_BYTES,
  type Connection,
  type DriveMode,
  type DriveView,
  type MirrorSpace,
  type PlatformInfo,
} from './api.ts';
import { formatBytes } from './format.ts';
import { t, type Key } from './i18n.ts';
import { messageOf } from './messages.ts';
import { mobile } from './mobile.ts';
import { PROVIDERS, providerLabel, providerOf, regionPlaceholder, type Provider } from './providers.ts';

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
const modeInputs = [...dialog.querySelectorAll<HTMLInputElement>('input[name="wz-mode"]')];
const modeNote = $('#wz-mode-note');
const spaceOut = $('#wz-space');
const nameInput = $<HTMLInputElement>('#wz-name');
const letterField = $('#wz-letter-field');
const letter = $<HTMLSelectElement>('#wz-letter');
const locationField = $('#wz-location-field');
const locationOut = $('#wz-location');
const cacheField = $('#wz-cache-field');
const cache = $<HTMLSelectElement>('#wz-cache');
const autoMount = $<HTMLInputElement>('#wz-automount');
const autoMountLabel = $('#wz-automount-label');
const doneTitle = $('#wz-done-title');
const doneText = $('#wz-done-text');
const openBtn = $<HTMLButtonElement>('#wz-open');
const status = $('#wz-status');
const backBtn = $<HTMLButtonElement>('#wz-back');
const cancelBtn = $<HTMLButtonElement>('#wz-cancel');
const nextBtn = $<HTMLButtonElement>('#wz-next');

type Step = 1 | 2 | 3 | 4 | 5;
const NEXT_LABEL: Record<Step, Key> = { 1: 'common.next', 2: 'wz.testConnection', 3: 'common.next', 4: 'wz.create', 5: 'common.done' };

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
/** Sizing of the chosen bucket for a mirror copy, started when Mirror is chosen. */
let space: { key: string; result: Promise<MirrorSpace | null> } | null = null;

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
  nextBtn.textContent = editing && next === 4 ? t('common.save') : t(NEXT_LABEL[next]);
  nextBtn.hidden = next === 1; // step 1 advances by picking a card
  backBtn.hidden = next === 1 || next === 5;
  cancelBtn.hidden = next === 5;
  setStatus('');
  if (next === 4) showModeFields();
  panes.find((pane) => !pane.hidden)?.querySelector<HTMLElement>('input:not([type=checkbox]), select')?.focus();
}

// ---------- Step 1 -> 2: provider presets ----------

function pickProvider(next: Provider, keepValues = false): void {
  provider = next;
  providerName.textContent = providerLabel(next);
  endpointField.hidden = !next.endpoint;
  regionField.hidden = !next.region;
  if (next.endpoint) {
    endpoint.placeholder = next.endpoint.placeholder;
    endpointHint.textContent = t(next.endpoint.hint);
  }
  if (next.region) region.placeholder = regionPlaceholder(next);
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
    [endpoint, Boolean(provider.endpoint), t('wz.needEndpoint')],
    [region, Boolean(provider.region?.required), t('wz.needRegion')],
    [access, true, t('wz.needAccess')],
    [secret, !editing, t('wz.needSecret')],
  ];
  for (const [input, needed, message] of required) {
    if (needed && !input.value.trim()) {
      setStatus(message, 'error');
      input.focus();
      return;
    }
  }
  setBusy(true, t('wz.contacting'));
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
      ? t('wz.noList')
      : buckets.length === 0
        ? t('wz.noBuckets')
        : t('wz.pickOne');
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
    setStatus(manual ? t('wz.typeBucket') : t('wz.chooseBucket'), 'error');
    return;
  }
  prefix.value = prefix.value.trim().replace(/^\/+|\/+$/g, '');
  setBusy(true, t('wz.checkingBucket'));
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

function mode(): DriveMode {
  const value = modeInputs.find((input) => input.checked)?.value;
  return value === 'mirror' || value === 'direct' ? value : 'stream';
}

function setMode(value: DriveMode): void {
  for (const input of modeInputs) input.checked = input.value === value;
}

/** Mirror drives are a folder (no drive letter, no cache limit); stream drives are mounted. */
function showModeFields(): void {
  const mirror = mode() === 'mirror';
  const windows = platform.os === 'windows';
  // Only "Stream + cache" keeps a cache; direct drives keep none, mirror drives a full copy.
  cacheField.hidden = mode() !== 'stream';
  letterField.hidden = !windows || mirror;
  locationField.hidden = windows && !mirror;
  autoMountLabel.textContent = mirror ? t('wz.autoSync') : t('wz.autoMount');
  showLocation();
  spaceOut.hidden = !mirror || step !== 4;
  if (mirror && step === 4) void measureSpace();
}

function showSpace(text: string, short = false): void {
  spaceOut.textContent = text;
  spaceOut.classList.toggle('short', short);
}

/**
 * Size the bucket against the free disk space, once per bucket and folder. Listing a large
 * bucket takes a while, so this starts as soon as Mirror is chosen; "Buat drive" waits for it.
 */
function measureSpace(): Promise<MirrorSpace | null> {
  const key = `${chosenBucket}/${prefix.value}`;
  if (space?.key === key) return space.result;
  showSpace(t('wz.measuring'));
  const result = api
    .mirrorSpace(connection(), typedSecret(), editing?.id ?? null, chosenBucket, prefix.value, mountPoint())
    .then((found) => {
      if (space?.key === key) describeSpace(found);
      return found;
    })
    .catch((err) => {
      const error = asAppError(err);
      // Not knowing must not block: the sync checks again before it downloads anything.
      if (space?.key === key) showSpace(t('wz.measureFailed', { message: messageOf(error) }));
      return null;
    });
  space = { key, result };
  return result;
}

function describeSpace(found: MirrorSpace): void {
  const contents = t(prefix.value ? 'wz.contentsFolder' : 'wz.contentsBucket', { size: formatBytes(found.bucketBytes) });
  const free = found.freeBytes === null ? '' : t('wz.freeSpace', { size: formatBytes(found.freeBytes) });
  if (found.enough) {
    showSpace(t('wz.enough', { contents, free }));
    return;
  }
  const needed = formatBytes(found.neededBytes + DISK_RESERVE_BYTES);
  showSpace(t('wz.notEnough', { contents, free, needed, reserve: formatBytes(DISK_RESERVE_BYTES) }), true);
}

/** Where the drive goes: `<base>/<name>` for a folder, or the chosen letter on Windows. */
function locationBase(): { base: string; sep: string } {
  const sep = platform.os === 'windows' ? '\\' : '/';
  return { base: mode() === 'mirror' ? platform.mirrorBase : platform.mountBase, sep };
}

function mountPoint(): string {
  if (platform.os === 'windows' && mode() !== 'mirror') return letter.value;
  const { base, sep } = locationBase();
  return `${base}${sep}${nameInput.value.trim()}`;
}

function showLocation(): void {
  const { base, sep } = locationBase();
  locationOut.textContent = nameInput.value.trim() ? mountPoint() : `${base}${sep}…`;
}

async function saveAndMount(): Promise<void> {
  const name = nameInput.value.trim();
  if (!name) {
    setStatus(t('wz.needName'), 'error');
    nameInput.focus();
    return;
  }
  if (/[\\/:*?"<>|]/.test(name)) {
    setStatus(t('wz.badName'), 'error');
    nameInput.focus();
    return;
  }
  if (platform.os === 'windows' && mode() !== 'mirror' && !letter.value) {
    setStatus(t('wz.noLetter'), 'error');
    return;
  }
  if (mode() === 'mirror') {
    setBusy(true, t('wz.measuring'));
    const found = await measureSpace();
    setBusy(false);
    if (found && !found.enough) {
      setStatus(t('wz.mirrorNoSpace'), 'error');
      return;
    }
  }
  setBusy(true, t('wz.saving'));
  let id: string;
  try {
    const saved = await api.saveDrive({
      ...connection(),
      id: editing?.id ?? null,
      name,
      mode: mode(),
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

  const mirror = mode() === 'mirror';
  if (!mobile) setStatus(mirror ? t('wz.startingSync') : t('wz.mounting'));
  try {
    await api.mountDrive(id);
    if (mobile) {
      doneTitle.textContent = t('wz.bucketReady', { name });
      doneText.textContent = t('wz.bucketReadyText');
    } else if (mirror) {
      doneTitle.textContent = t('wz.mirrorReady', { name });
      doneText.textContent = t('wz.mirrorReadyText', { path: mountPoint() });
    } else {
      doneTitle.textContent = t('wz.mounted', { name });
      doneText.textContent = platform.os === 'windows' ? t('wz.mountedWindows', { letter: letter.value }) : t('wz.mountedLinux');
    }
    openBtn.hidden = false;
  } catch (err) {
    const error = asAppError(err);
    doneTitle.textContent = mirror ? t('wz.savedNotSynced', { name }) : t('wz.savedNotMounted', { name });
    doneText.textContent = t('wz.tryAgainLater', { message: messageOf(error), detail: error.detail });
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
  space = null;
  form.reset();
  // Drive letters come and go (USB sticks), so ask again each time.
  platform = await api.platformInfo();
  fillLetters(drive && drive.mode !== 'mirror' ? drive.mountPoint : null);
  setMode(drive?.mode ?? 'stream');
  // Stream langsung and Stream + cache are both mounts and may be swapped; mirror is a folder.
  for (const input of modeInputs) {
    input.disabled = drive !== null && (drive.mode === 'mirror' || input.value === 'mirror');
  }
  modeNote.hidden = drive === null;
  modeNote.textContent = drive?.mode === 'mirror' ? t('wz.mirrorLocked') : t('wz.modeSwitch');
  title.textContent = drive ? t('wz.edit', { name: drive.name }) : t('wz.add');
  secret.placeholder = drive ? t('wz.secretKeep') : '';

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
      label.textContent = providerLabel(item);
      const note = document.createElement('span');
      note.textContent = t(item.note);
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
  for (const input of modeInputs) input.addEventListener('change', showModeFields);
  openBtn.addEventListener('click', () => {
    if (savedId) void api.openDrive(savedId).catch(() => undefined);
    dialog.close();
  });
}
