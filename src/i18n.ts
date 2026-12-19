/**
 * Interface text in English (the default) and Indonesian.
 *
 * Static markup names its text with `data-i18n` (text), `data-i18n-html` (text with `<code>`;
 * only for strings written here, never for user data), `data-i18n-placeholder`,
 * `data-i18n-title`, `data-i18n-tip` (sidebar tooltips) and `data-i18n-label` (aria-label);
 * `applyI18n` fills them in. Code calls `t(key, params)`, where `{name}` in a string is replaced
 * by `params.name`.
 *
 * The choice is kept in localStorage, which every window of the app shares.
 */

const EN = {
  // Main window
  'nav.label': 'Sections',
  'nav.drives': 'My drives',
  'nav.drives.tip': 'Connected buckets',
  'nav.ssh': 'SSH',
  'nav.ssh.tip': 'Local terminal and remote servers',
  'nav.settings': 'Settings',
  'nav.settings.tip': 'Language, start at login, and quit',
  'credit.title': 'Open frendi.web.id',

  'drives.title': 'My drives',
  'drives.lead':
    'Connect a bucket from S3-compatible storage, and it shows up as a drive in your file manager, next to your local disks.',
  'drives.add': 'Add drive',
  'drives.empty': 'No drives yet. Add your first bucket to get started.',
  'drives.list': 'Drive list',

  'ssh.title': 'SSH',
  'ssh.lead':
    'Save servers with their credentials, then open a terminal to them right from Awan Drive. Every session is a tab in one terminal window, and tabs split like Terminator.',
  'ssh.note': 'Synced both ways with <code>~/.ssh/config</code>: hosts there show up here, and changes made here are written there.',
  'ssh.local': 'Local terminal',
  'ssh.import': 'Import',
  'ssh.export': 'Export',
  'ssh.add': 'Add host',
  'ssh.empty': 'No hosts yet. Add your first server to get started.',
  'ssh.list': 'Host list',
  'ssh.search': 'Search hosts (name, address, user)',
  'ssh.noMatch': 'No host matches “{query}”.',

  'settings.title': 'Settings',
  'settings.lead': 'Choose how Awan Drive runs on this computer.',
  'settings.language': 'Language',
  'settings.languageHint': 'Used by every window of the app.',
  'settings.autostart': 'Start Awan Drive at login',
  'settings.quitTitle': 'Quit Awan Drive',
  'settings.quitText': 'Unmounts every drive, then closes the app.',
  'settings.quit': 'Quit',

  'common.cancel': 'Cancel',
  'common.save': 'Save',
  'common.back': 'Back',
  'common.next': 'Next',
  'common.done': 'Done',
  'common.unexpected': 'Something unexpected went wrong.',

  // Startup and quitting
  'startup.winfsp':
    'WinFsp is not installed, so drives cannot appear in File Explorer yet. Install it from winfsp.dev, then reopen Awan Drive.',
  'startup.fuse': 'FUSE 3 is not installed, so drives cannot be mounted yet. Run "sudo apt install fuse3", then reopen Awan Drive.',
  'quit.title': 'Quit Awan Drive?',
  'quit.sessions': '{count} terminal sessions are still open. Quitting now closes them all.',
  'quit.uploads': '{count} files have not finished uploading. If you quit now, their upload continues when the drive is mounted again.',
  'quit.inUse': 'A program still has files open on one of the drives. If you quit now, unsaved changes in that program may be lost.',
  'quit.confirm': 'Quit now',

  // Drive list
  'drive.working': 'Working…',
  'drive.offline': 'Offline',
  'drive.offlineNote': 'The storage cannot be reached. The folder still works; changes are sent once the connection is back.',
  'drive.lastSynced': 'Last synced at {time}',
  'drive.diskShort': 'Not enough disk',
  'drive.diskShortSizes': ' Still to download: {needed}, free space: {free}.',
  'drive.diskShortDetail': '{message}{sizes} Free up disk space and click Sync, or remove this drive and use Stream mode.',
  'drive.diskFull': 'Disk full',
  'drive.diskFullDetail': '{message} Once there is room, click Sync.',
  'drive.syncHeld': 'Sync on hold',
  'drive.syncHeldDetail': '{message} Click Sync to decide.',
  'drive.syncFailed': 'Sync failed',
  'drive.syncing': 'Syncing…',
  'drive.syncWaiting': 'Waiting to sync',
  'drive.synced': 'Synced',
  'drive.mounting': 'Mounting…',
  'drive.uploading': 'Uploading {count} files',
  'drive.mounted': 'Mounted',
  'drive.mountFailed': 'Mount failed',
  'drive.syncStopped': 'Sync stopped',
  'drive.notMounted': 'Not mounted',
  'drive.modeMirror': ' · mirror',
  'drive.modeDirect': ' · direct stream',
  'drive.open': 'Open',
  'drive.sync': 'Sync',
  'drive.stop': 'Stop',
  'drive.start': 'Start',
  'drive.edit': 'Edit',
  'drive.remove': 'Remove',
  'drive.unmount': 'Unmount',
  'drive.mount': 'Mount',
  'drive.uploadsTitle': 'Files are still uploading',
  'drive.uploadsText':
    '{count} files on "{name}" have not finished uploading. If you unmount now, their upload continues when the drive is mounted again.',
  'drive.inUseTitle': 'The drive is in use',
  'drive.inUseText':
    'A program still has files open on "{name}". Close them first, or force the unmount (unsaved changes in that program may be lost).',
  'drive.unmountNow': 'Unmount now',
  'drive.redownloadTitle': 'Download the bucket again?',
  'drive.redownloadText':
    'The folder "{name}" on this computer is empty, but the bucket still has files. Download them all again? If you meant to empty the bucket, delete its files through your storage provider.',
  'drive.redownload': 'Download again',
  'drive.reuploadTitle': 'Upload to the bucket again?',
  'drive.reuploadText':
    'The bucket "{bucket}" is empty, but the folder "{name}" on this computer still has files. Upload them all again? If the bucket was emptied on purpose, empty this folder too.',
  'drive.reupload': 'Upload again',
  'drive.bigChangeTitle': 'Pass on a large change?',
  'drive.bigChangeText':
    'Most files in "{name}" changed or were deleted at once. If that was intended, continue so the same happens on the other side, deletions included.',
  'drive.continue': 'Continue',
  'drive.removeTitle': 'Remove drive "{name}"?',
  'drive.removeMirror':
    "This drive's settings, saved secret key and sync records are removed. The folder {path} and its files stay on this computer, and the bucket is not touched.",
  'drive.removeStream': "This drive's settings, saved secret key and cache are removed from this computer. The bucket is not touched.",
  'drive.removeConfirm': 'Remove drive',

  // Setup dialog
  'wz.add': 'Add drive',
  'wz.edit': 'Edit drive "{name}"',
  'wz.steps': 'Steps',
  'wz.step1': 'Provider',
  'wz.step2': 'Credentials',
  'wz.step3': 'Bucket',
  'wz.step4': 'Drive',
  'wz.step5': 'Done',
  'wz.pickProvider': 'Pick a provider',
  'wz.whereStored': 'Where is your bucket stored?',
  'wz.credentials': 'Credentials',
  'wz.credentialsFor': 'Credentials for',
  'wz.endpoint': 'Endpoint',
  'wz.region': 'Region',
  'wz.accessKey': 'Access key ID',
  'wz.secretKey': 'Secret access key',
  'wz.secretHint': "Kept in the system's key store, not in a plain file.",
  'wz.secretKeep': 'Leave empty to keep the saved one',
  'wz.advanced': 'Advanced',
  'wz.pathStyle':
    'Use path-style addresses (<code>endpoint/bucket</code>), for servers that do not support bucket subdomains',
  'wz.pickBucket': 'Pick a bucket',
  'wz.buckets': 'Bucket',
  'wz.bucketName': 'Bucket name',
  'wz.prefix': 'Folder inside the bucket (optional)',
  'wz.prefixPlaceholder': 'e.g. team/documents',
  'wz.prefixHint': 'Leave empty to use the whole bucket.',
  'wz.driveSettings': 'Drive settings',
  'wz.modes': 'How it works',
  'wz.direct': 'Direct stream',
  'wz.directText':
    'Files are read straight from the bucket each time they are opened; nothing is downloaded to this computer. Saves the most disk, but always needs internet, and opening the same file again fetches it again.',
  'wz.stream': 'Stream + cache',
  'wz.streamText':
    'Files are downloaded when opened and kept in a size-limited cache, so opening them again is fast. Needs internet for files not in the cache yet.',
  'wz.mirror': 'Mirror',
  'wz.mirrorText':
    'The whole bucket is copied to a folder on this computer and synced both ways. Works offline; needs as much disk space as the bucket holds.',
  'wz.name': 'Drive name',
  'wz.nameHint': 'This name is shown in the file manager.',
  'wz.letter': 'Drive letter',
  'wz.location': 'Location',
  'wz.cache': 'Cache limit on this computer',
  'wz.cacheHint': 'Files opened or just copied are kept here for a while so they are fast.',
  'wz.autoMount': 'Mount this drive automatically when Awan Drive starts',
  'wz.autoSync': 'Sync this drive automatically when Awan Drive starts',
  'wz.openFiles': 'Open in file manager',
  'wz.testConnection': 'Test connection',
  'wz.create': 'Create drive',
  'wz.needEndpoint': 'Fill in the endpoint first.',
  'wz.needRegion': 'Fill in the region first.',
  'wz.needAccess': 'Fill in the access key ID first.',
  'wz.needSecret': 'Fill in the secret access key first.',
  'wz.contacting': 'Contacting the storage…',
  'wz.noList': 'Connected, but this key may not list buckets. Type the name of a bucket it may access.',
  'wz.noBuckets': 'Connected, but there are no buckets yet. Create one at your provider, or type its name.',
  'wz.pickOne': 'Connected. Pick the bucket to use as a drive.',
  'wz.typeBucket': 'Type the bucket name first.',
  'wz.chooseBucket': 'Pick a bucket first.',
  'wz.checkingBucket': 'Checking the bucket…',
  'wz.measuring': 'Measuring the bucket…',
  'wz.measureFailed': 'The bucket size could not be measured: {message}',
  'wz.contentsFolder': 'Folder holds {size}',
  'wz.contentsBucket': 'Bucket holds {size}',
  'wz.freeSpace': ', free disk space {size}',
  'wz.enough': '{contents}{free}. Enough for a full copy.',
  'wz.notEnough':
    '{contents}{free}. Not enough for a full copy: about {needed} is needed (including {reserve} kept free so the disk does not fill up). Use Stream mode, or go back and pick a folder inside the bucket.',
  'wz.needName': 'Fill in the drive name first.',
  'wz.badName': 'A drive name cannot contain \\ / : * ? " < > |',
  'wz.noLetter': 'There is no free drive letter.',
  'wz.mirrorNoSpace': 'Not enough disk space for a mirror. Pick Stream, or pick a folder inside the bucket.',
  'wz.saving': 'Saving the drive…',
  'wz.startingSync': 'Starting the sync…',
  'wz.mounting': 'Mounting the drive…',
  'wz.mirrorReady': '"{name}" is ready',
  'wz.mirrorReadyText':
    'The bucket is being copied to the folder {path}. The folder works offline: changes there are sent to the bucket automatically, and changes in the bucket come in too.',
  'wz.mounted': '"{name}" is mounted',
  'wz.mountedWindows': 'Drive {letter} now shows up in File Explorer, next to your local disks. Copy files to and from it like any folder.',
  'wz.mountedLinux': 'The drive now shows up in Files, next to your local disks. Copy files to and from it like any folder.',
  'wz.savedNotSynced': '"{name}" is saved, but not synced yet',
  'wz.savedNotMounted': '"{name}" is saved, but not mounted yet',
  'wz.tryAgainLater': '{message} ({detail}) You can try mounting it again from the drive list.',
  'wz.mirrorLocked': 'A mirror drive cannot be switched to another mode.',
  'wz.modeSwitch': 'Can switch between Direct stream and Stream + cache. Mirror can only be picked for a new drive.',

  // Providers
  'provider.aws': 'AWS',
  'provider.r2': 'No egress fees',
  'provider.r2Hint': 'Found in the R2 dashboard, under "S3 API".',
  'provider.b2': 'Through the S3 API',
  'provider.b2Hint': "The endpoint is shown on the bucket's details page.",
  'provider.wasabi': 'Hot storage',
  'provider.wasabiHint': "Use the endpoint of your bucket's region.",
  'provider.do': 'Spaces',
  'provider.doHint': 'The address of your Space’s region, without the Space name in front.',
  'provider.minio': 'Self-hosted',
  'provider.minioHint': 'The MinIO API address, not its console address.',
  'provider.other': 'Other',
  'provider.otherNote': 'Any S3-compatible service',
  'provider.otherHint': "Your provider's S3 API address.",
  'provider.otherRegion': 'leave empty unless asked for',

  // SSH host dialog and list
  'hd.add': 'Add host',
  'hd.edit': 'Edit host "{name}"',
  'hd.alias': 'Alias',
  'hd.name': 'Name',
  'hd.aliasPlaceholder': 'e.g. office-server',
  'hd.namePlaceholder': 'e.g. Office server',
  'hd.aliasHint': 'The name after <code>Host</code>, so it also works as: <code>ssh office-server</code>.',
  'hd.host': 'Host address',
  'hd.hostPlaceholder': 'e.g. 203.0.113.10 or server.example.com',
  'hd.port': 'Port',
  'hd.user': 'Username',
  'hd.userPlaceholder': 'e.g. root',
  'hd.method': 'Login method',
  'hd.password': 'Password',
  'hd.key': 'Private key (PEM)',
  'hd.keyFile': 'Private key file',
  'hd.keyPlaceholder': 'e.g. /home/you/.ssh/id_ed25519',
  'hd.pickFile': 'Choose file',
  'hd.keyHint': 'Only the file location is saved; the file is read at each connection.',
  'hd.passphrase': 'Key passphrase (optional)',
  'hd.passphraseHint': "Fill in if the private key is locked with a passphrase. Kept in the system's key store.",
  'hd.passwordHint': "Kept in the system's key store, not in a plain file.",
  'hd.keepSecret': 'Leave empty if unchanged',
  'hd.sshConfig': 'Save in <code>~/.ssh/config</code> (also used by the <code>ssh</code> command in a terminal)',
  'hd.needAlias': 'Fill in the host alias.',
  'hd.needName': 'Fill in the host name.',
  'hd.badAlias': 'An alias for ~/.ssh/config cannot contain spaces or the characters * ? ! # " =.',
  'hd.badHost': 'Fill in the host address, without spaces.',
  'hd.badPort': 'The port must be a number from 1 to 65535.',
  'hd.needUser': 'Fill in the username.',
  'hd.needKey': 'Choose the private key file.',
  'hd.needPassword': 'Fill in the password.',
  'hd.pickKeyTitle': 'Choose the private key file',
  'hd.pickFailed': 'The file could not be chosen ({detail}). Type its location instead.',
  'hosts.sourceConfig': '~/.ssh/config',
  'hosts.sourceReadOnly': '~/.ssh/config · read-only',
  'hosts.sourceApp': 'app only',
  'hosts.loginKey': 'private key',
  'hosts.loginPassword': 'password',
  'hosts.connect': 'Connect',
  'hosts.edit': 'Edit',
  'hosts.remove': 'Remove',
  'hosts.removeTitle': 'Remove host "{name}"?',
  'hosts.whereConfig': 'The "Host {name}" block is removed from ~/.ssh/config',
  'hosts.whereApp': "The host's settings are removed",
  'hosts.removeKey': '{where}, along with the saved passphrase. The private key file is not touched, and open terminals keep running.',
  'hosts.removePassword': '{where}, along with the saved password. Open terminals keep running.',
  'hosts.removeConfirm': 'Remove host',
  'hosts.importTitle': 'Import hosts from an ssh config file',
  'hosts.exportTitle': 'Export hosts to an ssh config file',
  'hosts.imported': '{count} hosts added to ~/.ssh/config: {names}.',
  'hosts.importedNone': 'No new hosts were added.',
  'hosts.skipped': ' Skipped because the name exists already: {names}.',
  'hosts.exported': '{count} hosts exported to {path}. Passwords and passphrases are not included.',

  // Terminal window
  'term.windowTitle': 'Terminal — Awan Drive',
  'term.tabs': 'Terminal tabs',
  'term.newTab': 'New tab',
  'term.splitH': 'Split top and bottom (Ctrl+Shift+O)',
  'term.splitV': 'Split left and right (Ctrl+Shift+E)',
  'term.closePane': 'Close pane (Ctrl+Shift+W)',
  'term.closeTab': 'Close tab',
  'term.local': 'Local',
  'term.localTerminal': 'Local terminal',
  'term.sshHosts': 'SSH hosts',
  'term.copy': 'Copy',
  'term.paste': 'Paste',
  'term.splitHShort': 'Split top and bottom',
  'term.splitVShort': 'Split left and right',
  'term.samePane': 'Same as this pane',
  'term.newLocalTab': 'New local terminal tab',
  'term.clear': 'Clear screen',
  'term.zoomIn': 'Larger text',
  'term.zoomOut': 'Smaller text',
  'term.zoomReset': 'Normal text size',
  'term.zoomLevel': 'Text size {percent}%',
  'term.closePaneShort': 'Close pane',
  'term.connecting': 'Connecting…',
  'term.loggingIn': 'Logging in to {address}.',
  'term.server': 'server',
  'term.disconnected': 'Connection lost',
  'term.ended': 'Session ended',
  'term.exited': 'Process exited with code {code}',
  'term.reopen': '[{why}. Press Enter to open it again, or Ctrl+Shift+W to close.]',
  'term.trustTitle': 'Trust this server?',
  'term.trustText':
    '{address} has never been contacted from this computer. Make sure the server key fingerprint below matches your server\'s (for example with "ssh-keygen -lf" on the server), then continue.',
  'term.trust': 'Trust and connect',
  'term.changedTitle': 'The server key changed',
  'term.changedText': '{message} Continue only if you are sure the server {address} was just reinstalled. The new key fingerprint:',
  'term.forget': 'Forget the old key and connect',
  'term.cannotConnect': 'Could not connect',
  'term.cannotOpen': 'The terminal could not be opened',
  'term.retry': 'Try again',
  'term.closeWindowTitle': 'Close the terminal window?',
  'term.closeWindowText':
    '{count} terminal sessions are still open. They will all be closed, and programs running in them will stop.',
  'term.closeAll': 'Close all',
  'term.preview': 'Preview without a backend: what you type is only echoed. Ctrl+D to exit.',

  // Errors from the backend, by code
  'err.invalid_input': 'Something is not filled in correctly. Check it and try again.',
  'err.auth_failed': 'The access key or secret key was refused. Check both, including spaces that came along when copying.',
  'err.access_denied': 'This key has no permission for that.',
  'err.bucket_not_found': 'That bucket or folder was not found. Check the spelling.',
  'err.endpoint_unreachable': 'The storage server cannot be reached. Check the endpoint address and the internet connection.',
  'err.rclone_failed': 'The request to the storage failed.',
  'err.rclone_missing': 'The rclone component was not found. Reinstall Awan Drive.',
  'err.secret_missing': "This drive's secret key is not in the key store. Edit the drive and fill in the secret key again.",
  'err.keyring': "The system's key store cannot be reached.",
  'err.mount_support_missing': 'The component for mounting drives is not installed on this computer.',
  'err.mount_failed': 'The drive could not be mounted.',
  'err.mount_timeout': 'The drive does not finish mounting. Check the internet connection and try again.',
  'err.mount_point_busy': 'The drive location is in use, or its folder is not empty.',
  'err.mount_point_invalid': 'The drive location cannot be used.',
  'err.mount_point_taken': 'Another drive uses that location already.',
  'err.name_taken': 'A drive with that name exists already.',
  'err.already_mounted': 'This drive is mounted already.',
  'err.not_mounted': 'This drive is not mounted.',
  'err.drive_mounted': 'Unmount this drive before changing or removing it.',
  'err.drive_in_use': 'The drive is in use by another program.',
  'err.unmount_failed': 'The drive could not be unmounted.',
  'err.uploads_pending': 'Files are still uploading.',
  'err.not_found': 'That drive no longer exists.',
  'err.config_corrupt': 'A settings file is damaged and cannot be read.',
  'err.autostart': 'The start-at-login setting could not be changed.',
  'err.open_failed': 'The file manager could not be opened.',
  'err.browser_failed': 'The browser could not be opened.',
  'err.io': 'A file on this computer could not be read or written.',
  'err.mirror_failed': 'The sync failed.',
  'err.disk_space_low': 'There is not enough free disk space to copy the bucket.',
  'err.disk_full': 'The disk on this computer is nearly full. Syncing is on hold until there is room again.',
  'err.mirror_local_empty':
    'The folder on this computer is empty, but the bucket still has files. Syncing is on hold so the bucket is not emptied too.',
  'err.mirror_bucket_empty':
    'The bucket is empty, but the folder on this computer still has files. Syncing is on hold so the folder is not emptied too.',
  'err.mirror_too_many_changes': 'Most files changed or were deleted at once. Syncing is on hold to be safe.',
  'err.host_not_found': 'That host no longer exists.',
  'err.host_name_taken': 'A host with that name exists already.',
  'err.host_alias_invalid': 'An alias for ~/.ssh/config cannot contain spaces or the characters * ? ! # " =. Use e.g. office-server.',
  'err.host_read_only':
    'This host cannot be changed from Awan Drive: it is in an included file, or its block names several hosts. Change it in the configuration file itself.',
  'err.import_empty': 'That file names no hosts (Host blocks with a plain name).',
  'err.ssh_secret_missing': "This host's password is not in the key store. Edit the host and fill in the password again.",
  'err.ssh_key_file': 'The private key file cannot be read. Check its location, or choose the file again.',
  'err.ssh_key_invalid': 'That file is not a private key Awan Drive recognizes (PEM, OpenSSH or PuTTY).',
  'err.ssh_key_passphrase':
    'This private key is locked with a passphrase, and the saved passphrase is empty or wrong. Edit the host and fill in its passphrase.',
  'err.ssh_auth': 'The server refused the login. Check the username and password, or whether this key is registered on the server.',
  'err.ssh_connect': 'The SSH server cannot be reached. Check the address, the port and the internet connection.',
  'err.ssh_timeout': 'The SSH server does not answer. Check the address, the port and the firewall.',
  'err.term_closed': 'The terminal session has ended.',
  'err.term_failed': 'The terminal could not be started on this computer.',
  'err.hostkey_unknown': 'This server has never been contacted from this computer.',
  'err.hostkey_changed':
    'The server key differs from the one recorded before. The server may have been reinstalled, but someone may also be intercepting the connection.',
  'err.window_failed': 'The terminal window could not be opened.',
} as const;

export type Key = keyof typeof EN;

const ID: Record<Key, string> = {
  'nav.label': 'Bagian',
  'nav.drives': 'Drive saya',
  'nav.drives.tip': 'Bucket yang terhubung',
  'nav.ssh': 'SSH',
  'nav.ssh.tip': 'Terminal lokal dan server remote',
  'nav.settings': 'Pengaturan',
  'nav.settings.tip': 'Bahasa, jalan saat login, dan keluar',
  'credit.title': 'Buka frendi.web.id',

  'drives.title': 'Drive saya',
  'drives.lead':
    'Hubungkan bucket dari penyimpanan S3-compatible, lalu bucket itu muncul sebagai drive di file manager, berdampingan dengan disk lokal.',
  'drives.add': 'Tambah drive',
  'drives.empty': 'Belum ada drive. Tambahkan bucket pertama Anda untuk memulai.',
  'drives.list': 'Daftar drive',

  'ssh.title': 'SSH',
  'ssh.lead':
    'Simpan server beserta kredensialnya, lalu buka terminal ke server itu langsung dari Awan Drive. Tiap sesi jadi tab di satu jendela terminal, dan bisa dibagi (split) seperti Terminator.',
  'ssh.note': 'Tersinkron dua arah dengan <code>~/.ssh/config</code>: host di sana muncul di sini, dan perubahan dari sini ditulis ke sana.',
  'ssh.local': 'Terminal lokal',
  'ssh.import': 'Impor',
  'ssh.export': 'Ekspor',
  'ssh.add': 'Tambah host',
  'ssh.empty': 'Belum ada host. Tambahkan server pertama Anda untuk memulai.',
  'ssh.list': 'Daftar host',
  'ssh.search': 'Cari host (nama, alamat, user)',
  'ssh.noMatch': 'Tidak ada host yang cocok dengan “{query}”.',

  'settings.title': 'Pengaturan',
  'settings.lead': 'Atur cara Awan Drive berjalan di komputer ini.',
  'settings.language': 'Bahasa',
  'settings.languageHint': 'Dipakai di semua jendela aplikasi.',
  'settings.autostart': 'Jalankan Awan Drive saat login',
  'settings.quitTitle': 'Keluar dari Awan Drive',
  'settings.quitText': 'Melepas semua drive lalu menutup aplikasi.',
  'settings.quit': 'Keluar',

  'common.cancel': 'Batal',
  'common.save': 'Simpan',
  'common.back': 'Kembali',
  'common.next': 'Lanjut',
  'common.done': 'Selesai',
  'common.unexpected': 'Terjadi kesalahan yang tidak terduga.',

  'startup.winfsp':
    'WinFsp belum terpasang, jadi drive belum bisa dimunculkan di Explorer. Pasang dari winfsp.dev lalu buka ulang Awan Drive.',
  'startup.fuse': 'FUSE 3 belum terpasang, jadi drive belum bisa dipasang. Jalankan "sudo apt install fuse3" lalu buka ulang Awan Drive.',
  'quit.title': 'Keluar dari Awan Drive?',
  'quit.sessions': 'Masih ada {count} sesi terminal yang terbuka. Kalau keluar sekarang, semuanya ditutup.',
  'quit.uploads':
    'Masih ada {count} file yang belum selesai diunggah. Kalau keluar sekarang, unggahannya dilanjutkan saat drive dipasang lagi.',
  'quit.inUse':
    'Ada program yang masih membuka file di salah satu drive. Kalau keluar sekarang, perubahan yang belum disimpan di program itu bisa hilang.',
  'quit.confirm': 'Keluar sekarang',

  'drive.working': 'Memproses…',
  'drive.offline': 'Offline',
  'drive.offlineNote': 'Penyimpanan tidak bisa dihubungi. Folder tetap bisa dipakai; perubahan dikirim saat koneksi kembali.',
  'drive.lastSynced': 'Terakhir tersinkron pukul {time}',
  'drive.diskShort': 'Disk tidak cukup',
  'drive.diskShortSizes': ' Masih perlu diunduh {needed}, ruang kosong {free}.',
  'drive.diskShortDetail': '{message}{sizes} Kosongkan ruang disk lalu klik Sinkronkan, atau hapus drive ini dan pakai mode Stream.',
  'drive.diskFull': 'Disk penuh',
  'drive.diskFullDetail': '{message} Setelah ada ruang, klik Sinkronkan.',
  'drive.syncHeld': 'Sinkron ditahan',
  'drive.syncHeldDetail': '{message} Klik Sinkronkan untuk memutuskan.',
  'drive.syncFailed': 'Sinkron gagal',
  'drive.syncing': 'Menyinkronkan…',
  'drive.syncWaiting': 'Menunggu sinkron',
  'drive.synced': 'Tersinkron',
  'drive.mounting': 'Memasang…',
  'drive.uploading': 'Mengunggah {count} file',
  'drive.mounted': 'Terpasang',
  'drive.mountFailed': 'Gagal dipasang',
  'drive.syncStopped': 'Sinkron berhenti',
  'drive.notMounted': 'Tidak terpasang',
  'drive.modeMirror': ' · mirror',
  'drive.modeDirect': ' · stream langsung',
  'drive.open': 'Buka',
  'drive.sync': 'Sinkronkan',
  'drive.stop': 'Hentikan',
  'drive.start': 'Mulai',
  'drive.edit': 'Ubah',
  'drive.remove': 'Hapus',
  'drive.unmount': 'Lepas',
  'drive.mount': 'Pasang',
  'drive.uploadsTitle': 'Masih ada file yang diunggah',
  'drive.uploadsText':
    'Ada {count} file di "{name}" yang belum selesai diunggah. Kalau dilepas sekarang, unggahannya dilanjutkan saat drive dipasang lagi.',
  'drive.inUseTitle': 'Drive sedang dipakai',
  'drive.inUseText':
    'Ada program yang masih membuka file di "{name}". Tutup file itu dulu, atau lepas paksa (perubahan yang belum disimpan di program itu bisa hilang).',
  'drive.unmountNow': 'Lepas sekarang',
  'drive.redownloadTitle': 'Unduh ulang isi bucket?',
  'drive.redownloadText':
    'Folder "{name}" di komputer ini kosong, padahal bucket masih berisi file. Unduh ulang semua file dari bucket? Bila Anda memang ingin mengosongkan bucket, hapus filenya lewat penyedia penyimpanan.',
  'drive.redownload': 'Unduh ulang',
  'drive.reuploadTitle': 'Unggah ulang ke bucket?',
  'drive.reuploadText':
    'Bucket "{bucket}" kosong, padahal folder "{name}" di komputer ini masih berisi file. Unggah ulang semuanya ke bucket? Bila bucket memang sengaja dikosongkan, hapus juga isi folder ini.',
  'drive.reupload': 'Unggah ulang',
  'drive.bigChangeTitle': 'Teruskan perubahan besar?',
  'drive.bigChangeText':
    'Sebagian besar file di "{name}" berubah atau terhapus sekaligus. Bila memang disengaja, teruskan supaya perubahan yang sama terjadi di sisi lain, termasuk penghapusannya.',
  'drive.continue': 'Teruskan',
  'drive.removeTitle': 'Hapus drive "{name}"?',
  'drive.removeMirror':
    'Pengaturan, secret key tersimpan, dan catatan sinkronisasi drive ini dihapus. Folder {path} beserta isinya tetap ada di komputer ini, dan isi bucket tidak disentuh.',
  'drive.removeStream': 'Pengaturan, secret key tersimpan, dan cache drive ini dihapus dari komputer. Isi bucket tidak disentuh.',
  'drive.removeConfirm': 'Hapus drive',

  'wz.add': 'Tambah drive',
  'wz.edit': 'Ubah drive "{name}"',
  'wz.steps': 'Langkah',
  'wz.step1': 'Penyedia',
  'wz.step2': 'Kredensial',
  'wz.step3': 'Bucket',
  'wz.step4': 'Drive',
  'wz.step5': 'Selesai',
  'wz.pickProvider': 'Pilih penyedia',
  'wz.whereStored': 'Di mana bucket Anda disimpan?',
  'wz.credentials': 'Kredensial',
  'wz.credentialsFor': 'Kredensial',
  'wz.endpoint': 'Endpoint',
  'wz.region': 'Region',
  'wz.accessKey': 'Access key ID',
  'wz.secretKey': 'Secret access key',
  'wz.secretHint': 'Disimpan di penyimpanan kunci sistem, bukan di file biasa.',
  'wz.secretKeep': 'Kosongkan untuk memakai yang tersimpan',
  'wz.advanced': 'Lanjutan',
  'wz.pathStyle':
    'Pakai alamat gaya path (<code>endpoint/bucket</code>), untuk server yang tidak mendukung subdomain bucket',
  'wz.pickBucket': 'Pilih bucket',
  'wz.buckets': 'Bucket',
  'wz.bucketName': 'Nama bucket',
  'wz.prefix': 'Folder di dalam bucket (opsional)',
  'wz.prefixPlaceholder': 'mis. tim/dokumen',
  'wz.prefixHint': 'Kosongkan untuk memakai seluruh isi bucket.',
  'wz.driveSettings': 'Pengaturan drive',
  'wz.modes': 'Cara kerja',
  'wz.direct': 'Stream langsung',
  'wz.directText':
    'File dibaca langsung dari bucket setiap kali dibuka; tidak ada yang diunduh ke komputer ini. Paling hemat disk, tetapi selalu butuh internet dan membuka file yang sama berulang kali selalu mengambilnya lagi.',
  'wz.stream': 'Stream + cache',
  'wz.streamText':
    'File diunduh saat dibuka dan disimpan di cache yang dibatasi, jadi membukanya lagi cepat. Butuh internet untuk file yang belum ada di cache.',
  'wz.mirror': 'Mirror',
  'wz.mirrorText':
    'Seluruh isi bucket disalin ke folder di komputer ini dan disinkronkan dua arah. Bisa dipakai tanpa internet; butuh ruang disk sebesar isi bucket.',
  'wz.name': 'Nama drive',
  'wz.nameHint': 'Nama ini yang tampil di file manager.',
  'wz.letter': 'Huruf drive',
  'wz.location': 'Lokasi',
  'wz.cache': 'Batas cache di komputer ini',
  'wz.cacheHint': 'File yang dibuka atau baru disalin disimpan sementara di sini supaya cepat.',
  'wz.autoMount': 'Pasang drive ini otomatis saat Awan Drive dijalankan',
  'wz.autoSync': 'Sinkronkan drive ini otomatis saat Awan Drive dijalankan',
  'wz.openFiles': 'Buka di file manager',
  'wz.testConnection': 'Tes koneksi',
  'wz.create': 'Buat drive',
  'wz.needEndpoint': 'Isi endpoint dulu.',
  'wz.needRegion': 'Isi region dulu.',
  'wz.needAccess': 'Isi access key ID dulu.',
  'wz.needSecret': 'Isi secret access key dulu.',
  'wz.contacting': 'Menghubungi penyimpanan…',
  'wz.noList': 'Koneksi berhasil, tetapi key ini tidak boleh melihat daftar bucket. Ketik nama bucket yang boleh diaksesnya.',
  'wz.noBuckets': 'Koneksi berhasil, tetapi belum ada bucket. Buat bucket di penyedia Anda, atau ketik namanya.',
  'wz.pickOne': 'Koneksi berhasil. Pilih bucket yang akan dijadikan drive.',
  'wz.typeBucket': 'Ketik nama bucket dulu.',
  'wz.chooseBucket': 'Pilih satu bucket dulu.',
  'wz.checkingBucket': 'Memeriksa bucket…',
  'wz.measuring': 'Menghitung ukuran bucket…',
  'wz.measureFailed': 'Ukuran bucket tidak bisa dihitung: {message}',
  'wz.contentsFolder': 'Isi folder {size}',
  'wz.contentsBucket': 'Isi bucket {size}',
  'wz.freeSpace': ', ruang kosong di disk {size}',
  'wz.enough': '{contents}{free}. Cukup untuk salinan penuh.',
  'wz.notEnough':
    '{contents}{free}. Tidak cukup untuk salinan penuh: butuh sekitar {needed} (termasuk cadangan {reserve} agar disk tidak penuh). Pakai mode Stream, atau kembali dan pilih satu folder di dalam bucket.',
  'wz.needName': 'Isi nama drive dulu.',
  'wz.badName': 'Nama drive tidak boleh memuat \\ / : * ? " < > |',
  'wz.noLetter': 'Tidak ada huruf drive yang kosong.',
  'wz.mirrorNoSpace': 'Ruang disk tidak cukup untuk mirror. Pilih Stream, atau pilih satu folder di dalam bucket.',
  'wz.saving': 'Menyimpan drive…',
  'wz.startingSync': 'Memulai sinkronisasi…',
  'wz.mounting': 'Memasang drive…',
  'wz.mirrorReady': '"{name}" siap',
  'wz.mirrorReadyText':
    'Isi bucket sedang disalin ke folder {path}. Folder itu tetap bisa dipakai tanpa internet: perubahan di sana dikirim ke bucket otomatis, dan perubahan di bucket ikut masuk.',
  'wz.mounted': '"{name}" sudah terpasang',
  'wz.mountedWindows':
    'Drive {letter} sekarang muncul di File Explorer, berdampingan dengan disk lokal. Salin file dari dan ke sana seperti folder biasa.',
  'wz.mountedLinux':
    'Drive sekarang muncul di aplikasi Files, berdampingan dengan disk lokal. Salin file dari dan ke sana seperti folder biasa.',
  'wz.savedNotSynced': '"{name}" tersimpan, tetapi belum disinkronkan',
  'wz.savedNotMounted': '"{name}" tersimpan, tetapi belum terpasang',
  'wz.tryAgainLater': '{message} ({detail}) Anda bisa mencoba memasangnya lagi dari daftar drive.',
  'wz.mirrorLocked': 'Drive mirror tidak bisa diubah ke cara kerja lain.',
  'wz.modeSwitch': 'Bisa berpindah antara Stream langsung dan Stream + cache. Mirror hanya bisa dipilih untuk drive baru.',

  'provider.aws': 'AWS',
  'provider.r2': 'Tanpa biaya egress',
  'provider.r2Hint': 'Ada di dashboard R2, bagian "S3 API".',
  'provider.b2': 'Lewat S3 API',
  'provider.b2Hint': 'Endpoint tertulis di halaman detail bucket.',
  'provider.wasabi': 'Hot storage',
  'provider.wasabiHint': 'Pakai endpoint sesuai region bucket Anda.',
  'provider.do': 'Spaces',
  'provider.doHint': 'Alamat region Space Anda, tanpa nama Space di depannya.',
  'provider.minio': 'Server sendiri',
  'provider.minioHint': 'Alamat API MinIO, bukan alamat konsolnya.',
  'provider.other': 'Lainnya',
  'provider.otherNote': 'S3-compatible apa pun',
  'provider.otherHint': 'Alamat S3 API dari penyedia Anda.',
  'provider.otherRegion': 'kosongkan bila tidak diminta',

  'hd.add': 'Tambah host',
  'hd.edit': 'Ubah host "{name}"',
  'hd.alias': 'Alias',
  'hd.name': 'Nama',
  'hd.aliasPlaceholder': 'mis. server-kantor',
  'hd.namePlaceholder': 'mis. Server kantor',
  'hd.aliasHint': 'Nama setelah <code>Host</code>, jadi bisa juga dipakai: <code>ssh server-kantor</code>.',
  'hd.host': 'Alamat host',
  'hd.hostPlaceholder': 'mis. 203.0.113.10 atau server.contoh.id',
  'hd.port': 'Port',
  'hd.user': 'Username',
  'hd.userPlaceholder': 'mis. root',
  'hd.method': 'Cara login',
  'hd.password': 'Password',
  'hd.key': 'Private key (PEM)',
  'hd.keyFile': 'File private key',
  'hd.keyPlaceholder': 'mis. /home/anda/.ssh/id_ed25519',
  'hd.pickFile': 'Pilih file',
  'hd.keyHint': 'Hanya lokasi file yang disimpan; file dibaca setiap kali terhubung.',
  'hd.passphrase': 'Passphrase key (opsional)',
  'hd.passphraseHint': 'Isi bila private key dikunci passphrase. Disimpan di penyimpanan kunci sistem.',
  'hd.passwordHint': 'Disimpan di penyimpanan kunci sistem, bukan di file biasa.',
  'hd.keepSecret': 'Kosongkan bila tidak berubah',
  'hd.sshConfig': 'Simpan di <code>~/.ssh/config</code> (dipakai juga oleh perintah <code>ssh</code> di terminal)',
  'hd.needAlias': 'Isi alias host.',
  'hd.needName': 'Isi nama host.',
  'hd.badAlias': 'Alias untuk ~/.ssh/config tidak boleh berisi spasi atau karakter * ? ! # " =.',
  'hd.badHost': 'Isi alamat host tanpa spasi.',
  'hd.badPort': 'Port harus angka 1 sampai 65535.',
  'hd.needUser': 'Isi username.',
  'hd.needKey': 'Pilih file private key.',
  'hd.needPassword': 'Isi password.',
  'hd.pickKeyTitle': 'Pilih file private key',
  'hd.pickFailed': 'File tidak bisa dipilih ({detail}). Ketik lokasinya secara manual.',
  'hosts.sourceConfig': '~/.ssh/config',
  'hosts.sourceReadOnly': '~/.ssh/config · baca saja',
  'hosts.sourceApp': 'hanya di app',
  'hosts.loginKey': 'private key',
  'hosts.loginPassword': 'password',
  'hosts.connect': 'Hubungkan',
  'hosts.edit': 'Ubah',
  'hosts.remove': 'Hapus',
  'hosts.removeTitle': 'Hapus host "{name}"?',
  'hosts.whereConfig': 'Blok "Host {name}" dihapus dari ~/.ssh/config',
  'hosts.whereApp': 'Pengaturan host dihapus',
  'hosts.removeKey':
    '{where}, beserta passphrase tersimpan. File private key tidak disentuh, dan terminal yang sedang terbuka tetap berjalan.',
  'hosts.removePassword': '{where}, beserta password tersimpan. Terminal yang sedang terbuka tetap berjalan.',
  'hosts.removeConfirm': 'Hapus host',
  'hosts.importTitle': 'Impor host dari file ssh config',
  'hosts.exportTitle': 'Ekspor host ke file ssh config',
  'hosts.imported': '{count} host ditambahkan ke ~/.ssh/config: {names}.',
  'hosts.importedNone': 'Tidak ada host baru yang ditambahkan.',
  'hosts.skipped': ' Dilewati karena namanya sudah ada: {names}.',
  'hosts.exported': '{count} host diekspor ke {path}. Password dan passphrase tidak ikut diekspor.',

  'term.windowTitle': 'Terminal — Awan Drive',
  'term.tabs': 'Tab terminal',
  'term.newTab': 'Tab baru',
  'term.splitH': 'Bagi atas-bawah (Ctrl+Shift+O)',
  'term.splitV': 'Bagi kiri-kanan (Ctrl+Shift+E)',
  'term.closePane': 'Tutup panel (Ctrl+Shift+W)',
  'term.closeTab': 'Tutup tab',
  'term.local': 'Lokal',
  'term.localTerminal': 'Terminal lokal',
  'term.sshHosts': 'Host SSH',
  'term.copy': 'Salin',
  'term.paste': 'Tempel',
  'term.splitHShort': 'Bagi atas-bawah',
  'term.splitVShort': 'Bagi kiri-kanan',
  'term.samePane': 'Sama seperti panel ini',
  'term.newLocalTab': 'Tab terminal lokal baru',
  'term.clear': 'Bersihkan layar',
  'term.zoomIn': 'Perbesar teks',
  'term.zoomOut': 'Perkecil teks',
  'term.zoomReset': 'Ukuran teks normal',
  'term.zoomLevel': 'Ukuran teks {percent}%',
  'term.closePaneShort': 'Tutup panel',
  'term.connecting': 'Menghubungkan…',
  'term.loggingIn': 'Masuk ke {address}.',
  'term.server': 'server',
  'term.disconnected': 'Koneksi terputus',
  'term.ended': 'Sesi berakhir',
  'term.exited': 'Proses keluar dengan kode {code}',
  'term.reopen': '[{why}. Tekan Enter untuk membuka lagi, atau Ctrl+Shift+W untuk menutup.]',
  'term.trustTitle': 'Percayai server ini?',
  'term.trustText':
    '{address} belum pernah dihubungi dari komputer ini. Pastikan sidik jari kunci server di bawah sama dengan milik server Anda (mis. lewat "ssh-keygen -lf" di server), lalu lanjutkan.',
  'term.trust': 'Percayai dan hubungkan',
  'term.changedTitle': 'Kunci server berubah',
  'term.changedText': '{message} Lanjutkan hanya bila Anda yakin server {address} memang baru dipasang ulang. Sidik jari kunci yang baru:',
  'term.forget': 'Lupakan kunci lama dan hubungkan',
  'term.cannotConnect': 'Tidak bisa terhubung',
  'term.cannotOpen': 'Terminal tidak bisa dibuka',
  'term.retry': 'Coba lagi',
  'term.closeWindowTitle': 'Tutup jendela terminal?',
  'term.closeWindowText':
    'Masih ada {count} sesi terminal yang terbuka. Semuanya akan ditutup, dan program yang sedang berjalan di dalamnya ikut berhenti.',
  'term.closeAll': 'Tutup semua',
  'term.preview': 'Pratinjau tanpa backend: yang diketik hanya dipantulkan. Ctrl+D untuk keluar.',

  'err.invalid_input': 'Ada isian yang belum benar. Periksa lagi lalu coba ulang.',
  'err.auth_failed': 'Access key atau secret key ditolak. Periksa keduanya, termasuk spasi yang ikut tersalin.',
  'err.access_denied': 'Key ini tidak punya izin untuk tindakan tersebut.',
  'err.bucket_not_found': 'Bucket atau folder itu tidak ditemukan. Periksa ejaannya.',
  'err.endpoint_unreachable': 'Server penyimpanan tidak bisa dihubungi. Periksa alamat endpoint dan koneksi internet.',
  'err.rclone_failed': 'Permintaan ke penyimpanan gagal.',
  'err.rclone_missing': 'Komponen rclone tidak ditemukan. Pasang ulang Awan Drive.',
  'err.secret_missing': 'Secret key drive ini tidak ada di penyimpanan kunci. Ubah drive lalu isi secret key lagi.',
  'err.keyring': 'Penyimpanan kunci sistem tidak bisa diakses.',
  'err.mount_support_missing': 'Komponen untuk memasang drive belum terpasang di komputer ini.',
  'err.mount_failed': 'Drive gagal dipasang.',
  'err.mount_timeout': 'Drive tidak kunjung terpasang. Periksa koneksi internet lalu coba lagi.',
  'err.mount_point_busy': 'Lokasi drive sedang dipakai atau foldernya tidak kosong.',
  'err.mount_point_invalid': 'Lokasi drive tidak bisa dipakai.',
  'err.mount_point_taken': 'Lokasi itu sudah dipakai drive lain.',
  'err.name_taken': 'Sudah ada drive dengan nama itu.',
  'err.already_mounted': 'Drive ini sudah terpasang.',
  'err.not_mounted': 'Drive ini belum terpasang.',
  'err.drive_mounted': 'Lepas drive ini dulu sebelum mengubah atau menghapusnya.',
  'err.drive_in_use': 'Drive sedang dipakai program lain.',
  'err.unmount_failed': 'Drive gagal dilepas.',
  'err.uploads_pending': 'Masih ada file yang sedang diunggah.',
  'err.not_found': 'Drive itu sudah tidak ada.',
  'err.config_corrupt': 'File pengaturan rusak dan tidak bisa dibaca.',
  'err.autostart': 'Pengaturan jalan saat login gagal diubah.',
  'err.open_failed': 'File manager tidak bisa dibuka.',
  'err.browser_failed': 'Browser tidak bisa dibuka.',
  'err.io': 'Gagal membaca atau menulis file di komputer ini.',
  'err.mirror_failed': 'Sinkronisasi gagal.',
  'err.disk_space_low': 'Ruang kosong di disk tidak cukup untuk menyalin isi bucket.',
  'err.disk_full': 'Disk komputer ini hampir penuh. Sinkronisasi ditahan sampai ada ruang kosong lagi.',
  'err.mirror_local_empty':
    'Folder di komputer ini kosong, padahal bucket masih berisi file. Sinkronisasi ditahan supaya isi bucket tidak ikut terhapus.',
  'err.mirror_bucket_empty':
    'Bucket kosong, padahal folder di komputer ini masih berisi file. Sinkronisasi ditahan supaya isi folder tidak ikut terhapus.',
  'err.mirror_too_many_changes': 'Sebagian besar file berubah atau terhapus sekaligus. Sinkronisasi ditahan untuk berjaga-jaga.',
  'err.host_not_found': 'Host itu sudah tidak ada.',
  'err.host_name_taken': 'Sudah ada host dengan nama itu.',
  'err.host_alias_invalid': 'Alias untuk ~/.ssh/config tidak boleh berisi spasi atau karakter * ? ! # " =. Pakai mis. server-kantor.',
  'err.host_read_only':
    'Host ini tidak bisa diubah dari Awan Drive karena ada di file Include atau satu bloknya berisi beberapa host. Ubah langsung di file konfigurasinya.',
  'err.import_empty': 'File itu tidak berisi host apa pun (blok Host dengan nama yang jelas).',
  'err.ssh_secret_missing': 'Password host ini tidak ada di penyimpanan kunci. Ubah host lalu isi password lagi.',
  'err.ssh_key_file': 'File private key tidak bisa dibaca. Periksa lokasinya, atau pilih ulang filenya.',
  'err.ssh_key_invalid': 'File itu bukan private key yang dikenali (PEM, OpenSSH, atau PuTTY).',
  'err.ssh_key_passphrase':
    'Private key ini terkunci passphrase, dan passphrase yang tersimpan kosong atau salah. Ubah host lalu isi passphrase-nya.',
  'err.ssh_auth': 'Server menolak login. Periksa username dan password, atau apakah key ini sudah didaftarkan di server.',
  'err.ssh_connect': 'Server SSH tidak bisa dihubungi. Periksa alamat, port, dan koneksi internet.',
  'err.ssh_timeout': 'Server SSH tidak menjawab. Periksa alamat, port, dan firewall.',
  'err.term_closed': 'Sesi terminal sudah berakhir.',
  'err.term_failed': 'Terminal tidak bisa dijalankan di komputer ini.',
  'err.hostkey_unknown': 'Server ini belum pernah dihubungi dari komputer ini.',
  'err.hostkey_changed':
    'Kunci server berbeda dari yang tercatat sebelumnya. Bisa jadi server dipasang ulang, tetapi bisa juga ada pihak yang menyadap koneksi.',
  'err.window_failed': 'Jendela terminal tidak bisa dibuka.',
};

export type Lang = 'en' | 'id';

export const LANGS: { id: Lang; label: string }[] = [
  { id: 'en', label: 'English' },
  { id: 'id', label: 'Bahasa Indonesia' },
];

const STORAGE_KEY = 'awan-drive.lang';
const DICTIONARIES: Record<Lang, Record<Key, string>> = { en: EN, id: ID };

function stored(): Lang {
  try {
    return localStorage.getItem(STORAGE_KEY) === 'id' ? 'id' : 'en';
  } catch {
    return 'en';
  }
}

let current: Lang = stored();

export function lang(): Lang {
  return current;
}

/** For dates and numbers. */
export function locale(): string {
  return current === 'id' ? 'id-ID' : 'en-US';
}

export function setLang(next: Lang): void {
  current = next;
  try {
    localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // Not kept for the next start; this window still switches.
  }
}

export function t(key: Key, params: Record<string, string | number> = {}): string {
  const text = DICTIONARIES[current][key] ?? EN[key];
  return text.replace(/\{(\w+)\}/g, (whole, name: string) => (name in params ? String(params[name]) : whole));
}

/** Whether `key` names a string (error codes come from the backend and may be new). */
export function has(key: string): key is Key {
  return key in EN;
}

/** Fill in the text of the static markup under `root`. */
export function applyI18n(root: ParentNode = document): void {
  document.documentElement.lang = current;
  const each = (attribute: string, apply: (el: HTMLElement, text: string) => void) => {
    for (const el of root.querySelectorAll<HTMLElement>(`[${attribute}]`)) {
      const key = el.getAttribute(attribute)!;
      if (has(key)) apply(el, t(key));
    }
  };
  each('data-i18n', (el, text) => (el.textContent = text));
  // Only strings from this file, which hold nothing but <code>.
  each('data-i18n-html', (el, text) => (el.innerHTML = text));
  each('data-i18n-placeholder', (el, text) => ((el as HTMLInputElement).placeholder = text));
  each('data-i18n-title', (el, text) => (el.title = text));
  each('data-i18n-tip', (el, text) => {
    el.dataset.tip = text;
    el.setAttribute('aria-description', text);
  });
  each('data-i18n-label', (el, text) => el.setAttribute('aria-label', text));
}

/** Another window switched the language: follow it. */
export function onLangChange(handler: () => void): void {
  addEventListener('storage', (event) => {
    if (event.key !== STORAGE_KEY) return;
    current = stored();
    handler();
  });
}
