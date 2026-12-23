#!/usr/bin/env python3
"""Builds the Awan Drive website (docs/ and docs/en/) from one template, in Indonesian and English.

Run from anywhere: python3 scripts/build-site.py [docs-folder]
It rewrites the HTML pages only. The stylesheet (docs/style.css), screenshots and media are edited
in place; the screenshots come from the app's browser preview (npm run dev).
"""
import sys, os

DOCS = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'docs')
SITE = 'https://xfrends.github.io/awan-drive/'
GH = 'https://github.com/xfrends/awan-drive'
REL = GH + '/releases/latest'

# ---------- icons ----------
def svg(body, cls=''):
    c = f' class="{cls}"' if cls else ''
    return f'<svg{c} viewBox="0 0 24 24" aria-hidden="true">{body}</svg>'
I = {
    'dl': '<path d="M12 4v11m0 0-4.5-4.5M12 15l4.5-4.5M5 19.5h14"/>',
    'arrow': '<path d="M5 12h14m-6-6 6 6-6 6"/>',
    'tick': '<path d="m5 12.5 4.5 4.5L19 7.5"/>',
    'cloud': '<path d="M7.5 18a4.5 4.5 0 0 1-.5-8.97A6 6 0 0 1 18.6 8.2 4.9 4.9 0 0 1 18 18H7.5z"/>',
    'term': '<rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="m7 9.5 3 2.5-3 2.5M13 15h4"/>',
    'files': '<path d="M3 7.5A1.5 1.5 0 0 1 4.5 6h4l2 2h9A1.5 1.5 0 0 1 21 9.5v8a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z"/><path d="M12 11v5m-2.5-2.5L12 16l2.5-2.5"/>',
    'db': '<ellipse cx="12" cy="5.5" rx="7.5" ry="2.8"/><path d="M4.5 5.5v13c0 1.5 3.4 2.8 7.5 2.8s7.5-1.3 7.5-2.8v-13"/><path d="M4.5 12c0 1.5 3.4 2.8 7.5 2.8s7.5-1.3 7.5-2.8"/>',
    'shield': '<path d="M12 3 5 6v5c0 4.5 3 8.3 7 10 4-1.7 7-5.5 7-10V6z"/><path d="m9 12 2 2 4-4"/>',
    'key': '<circle cx="8" cy="15" r="4"/><path d="m11 12 9-9m-3 3 3 3m-6 0 2 2"/>',
    'nocloud': '<path d="M7.5 18a4.5 4.5 0 0 1-.5-8.97A6 6 0 0 1 18.6 8.2 4.9 4.9 0 0 1 18 18H7.5z"/><path d="M4 4l16 16"/>',
    'undo': '<path d="M9 14 4 9l5-5"/><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11"/>',
    'pause': '<path class="i-pause" d="M8 5v14M16 5v14"/>',
    'linux': '<path d="M12 3c-2 0-3 1.7-3 4 0 1.5-.6 2.6-1.6 3.9C6.2 12.4 5 14.4 5 16.5 5 19.5 8 21 12 21s7-1.5 7-4.5c0-2.1-1.2-4.1-2.4-5.6C15.6 9.6 15 8.5 15 7c0-2.3-1-4-3-4z"/><circle cx="10.5" cy="8" r=".6"/><circle cx="13.5" cy="8" r=".6"/>',
    'win': '<path d="M3 5.5 10.5 4.5v7H3zM12 4.3 21 3v8.5h-9zM3 12.5h7.5v7L3 18.5zM12 12.5h9V21l-9-1.3z"/>',
}
def ic(name, cls=''):
    return svg(I[name], cls)
GHSVG = '<svg viewBox="0 0 16 16" aria-hidden="true"><path fill="currentColor" d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0 0 16 8c0-4.42-3.58-8-8-8z"/></svg>'
MARK = '<svg class="mark" viewBox="0 0 32 32" aria-hidden="true"><defs><linearGradient id="mk" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#3b82f6"/><stop offset="1" stop-color="#1d4ed8"/></linearGradient></defs><rect width="32" height="32" rx="8" fill="url(#mk)"/><path d="M10.5 22a4.5 4.5 0 0 1-.6-8.96A6 6 0 0 1 21.6 12.2 4.9 4.9 0 0 1 21.5 22h-11z" fill="#fff"/></svg>'

def ticks(items):
    return '<ul class="ticks">' + ''.join(f'<li>{ic("tick")}<span>{x}</span></li>' for x in items) + '</ul>'
def kb(rows):
    out = ''
    for keys, label in rows:
        out += '<li><span class="kbd">' + ''.join(f'<kbd>{k}</kbd>' for k in keys) + f'</span><span>{label}</span></li>'
    return f'<ul class="kb">{out}</ul>'

# ---------- per-language basics ----------
L = {
 'id': dict(html='id', og='id_ID', pre='', other='en/', otherlang='en', sfx='',
   nav=[('features.html', 'Drive'), ('ssh.html', 'SSH &amp; FTP'), ('db.html', 'Database'), ('./#faq', 'FAQ')],
   download='Unduh', langlabel='Pilih bahasa', ghlabel='Kode sumber di GitHub', skip='Lewati ke isi',
   dl_any='untuk Windows dan Ubuntu', dl_win='untuk Windows (.exe)', dl_linux='untuk Ubuntu (.deb)', dl_b='Unduh Awan Drive',
   foot_about='Drive dari bucket S3, terminal SSH, file SFTP/FTP, dan database dalam satu aplikasi desktop. Gratis dan open source.',
   foot_prod='Produk', foot_res='Sumber', foot_res_items=[(GH, 'Kode sumber'), (GH + '/releases', 'Rilis'), (GH + '#readme', 'Panduan lengkap (README)'), (GH + '/issues', 'Laporkan bug')],
   by='Awan Drive oleh', lic='Open source dengan <a href="' + GH + '/blob/main/LICENSE">lisensi Apache 2.0</a>. Fork wajib mempertahankan kredit di <a href="' + GH + '/blob/main/NOTICE">NOTICE</a>.',
   cta_h='Siap mencoba?', cta_p='Pasang dalam satu menit. Hubungkan bucket, server, atau database pertama Anda.', cta_small='Windows dan Ubuntu · gratis',
   back='← Beranda', more='Selengkapnya',
 ),
 'en': dict(html='en', og='en_US', pre='../', other='../', otherlang='id', sfx='-en',
   nav=[('features.html', 'Drive'), ('ssh.html', 'SSH &amp; FTP'), ('db.html', 'Database'), ('./#faq', 'FAQ')],
   download='Download', langlabel='Choose language', ghlabel='Source code on GitHub', skip='Skip to content',
   dl_any='for Windows and Ubuntu', dl_win='for Windows (.exe)', dl_linux='for Ubuntu (.deb)', dl_b='Download Awan Drive',
   foot_about='Drives from S3 buckets, SSH terminals, SFTP/FTP files, and databases in one desktop app. Free and open source.',
   foot_prod='Product', foot_res='Resources', foot_res_items=[(GH, 'Source code'), (GH + '/releases', 'Releases'), (GH + '#readme', 'Full guide (README)'), (GH + '/issues', 'Report a bug')],
   by='Awan Drive by', lic='Open source under the <a href="' + GH + '/blob/main/LICENSE">Apache 2.0 license</a>. Forks must keep the credit in <a href="' + GH + '/blob/main/NOTICE">NOTICE</a>.',
   cta_h='Ready to try it?', cta_p='Installs in a minute. Connect your first bucket, server, or database.', cta_small='Windows and Ubuntu · free',
   back='← Home', more='Learn more',
 ),
}

def shot(lang, name):
    return f'{L[lang]["pre"]}screenshots/{name}{L[lang]["sfx"]}.png'

def dl_button(lang, cls='', small=None):
    d = L[lang]
    if small is None:
        smalltag = f'<small data-dl-label data-any="{d["dl_any"]}" data-win="{d["dl_win"]}" data-linux="{d["dl_linux"]}">{d["dl_any"]}</small>'
    else:
        smalltag = f'<small>{small}</small>'
    return f'<a class="btn btn-dl {cls}" href="{REL}">{ic("dl", "ico")}<span><b>{d["dl_b"]}</b>{smalltag}</span></a>'

def head(lang, file, title, desc, image):
    d = L[lang]
    path = '' if file == 'index.html' else file
    idurl = SITE + path
    enurl = SITE + 'en/' + path
    canon = idurl if lang == 'id' else enurl
    return f'''<!doctype html>
<html lang="{d['html']}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<meta name="description" content="{desc}">
<meta name="theme-color" content="#070b14">
<link rel="canonical" href="{canon}">
<link rel="alternate" hreflang="id" href="{idurl}">
<link rel="alternate" hreflang="en" href="{enurl}">
<link rel="alternate" hreflang="x-default" href="{idurl}">
<meta property="og:title" content="{title}">
<meta property="og:description" content="{desc}">
<meta property="og:type" content="website">
<meta property="og:locale" content="{d['og']}">
<meta property="og:image" content="{SITE}screenshots/{image}{d['sfx']}.png">
<meta name="twitter:card" content="summary_large_image">
<link rel="icon" type="image/svg+xml" href="{d['pre']}icon.svg">
<link rel="stylesheet" href="{d['pre']}style.css">
</head>
<body>
<a class="skip" href="#main">{d['skip']}</a>
'''

def header(lang, file):
    d = L[lang]
    links = ''
    for href, label in d['nav']:
        cur = ' aria-current="page"' if href == file else ''
        links += f'<a class="nl" href="{href}"{cur}>{label}</a>'
    other = d['other'] + ('' if file == 'index.html' else file)
    cur_code = lang.upper(); other_code = d['otherlang'].upper()
    return f'''<header class="top">
  <div class="wrap">
    <a class="brand" href="./">{MARK}Awan Drive</a>
    <nav>
      {links}
      <span class="lang" role="group" aria-label="{d['langlabel']}"><span aria-current="true">{cur_code}</span><a href="{other}" lang="{d['otherlang']}" hreflang="{d['otherlang']}">{other_code}</a></span>
      <a class="gh" href="{GH}" aria-label="{d['ghlabel']}">{GHSVG}</a>
      <a class="btn sm" href="./#download">{ic('dl', 'ico')}{d['download']}</a>
    </nav>
  </div>
</header>
'''

def cta_band(lang):
    d = L[lang]
    return f'''  <section class="night cta-band">
    <div class="wrap">
      <h2>{d['cta_h']}</h2>
      <p>{d['cta_p']}</p>
      {dl_button(lang, 'light', d['cta_small'])}
    </div>
  </section>
'''

def footer(lang):
    d = L[lang]
    prod = ''.join(f'<li><a href="{h}">{t}</a></li>' for h, t in d['nav'][:3])
    res = ''.join(f'<li><a href="{h}">{t}</a></li>' for h, t in d['foot_res_items'])
    return f'''<footer>
  <div class="wrap">
    <div class="foot">
      <div><a class="brand" href="./">{MARK}Awan Drive</a><p>{d['foot_about']}</p></div>
      <div><h4>{d['foot_prod']}</h4><ul>{prod}<li><a href="./#download">{d['download']}</a></li></ul></div>
      <div><h4>{d['foot_res']}</h4><ul>{res}</ul></div>
    </div>
    <div class="legal">
      <span>{d['by']} <a href="https://frendi.web.id">Frendi Triarista</a></span>
      <span>{d['lic']}</span>
    </div>
  </div>
</footer>
'''

SCRIPT = '''<script>
// Name the visitor's system on the download buttons and put its card first.
(function () {
  var ua = navigator.userAgent;
  var os = /Windows/.test(ua) ? 'win' : /Linux|X11/.test(ua) && !/Android/.test(ua) ? 'linux' : '';
  if (!os) return;
  document.querySelectorAll('[data-dl-label]').forEach(function (el) { el.textContent = el.getAttribute('data-' + os); });
  var card = document.querySelector('.dl-card[data-os="' + os + '"]');
  if (card) { card.classList.add('mine'); card.parentNode.insertBefore(card, card.parentNode.firstChild); }
})();
// The showcase: tabs that turn by themselves until the visitor picks one, or asks for less motion.
(function () {
  var root = document.querySelector('.show');
  if (!root) return;
  var tabs = [].slice.call(root.querySelectorAll('[role="tab"]'));
  var panels = [].slice.call(root.querySelectorAll('[role="tabpanel"]'));
  var cap = root.querySelector('.show-cap');
  var toggle = root.querySelector('.motion');
  var video = root.querySelector('video');
  var still = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  var auto = !still, timer = null, current = 0;
  function show(i, fromUser) {
    current = i;
    tabs.forEach(function (t, j) {
      var on = j === i;
      t.setAttribute('aria-selected', String(on));
      t.tabIndex = on ? 0 : -1;
      var bar = t.querySelector('.bar');
      bar.classList.remove('run'); void bar.offsetWidth;
      if (on && auto) bar.classList.add('run');
    });
    panels.forEach(function (p, j) { if (j === i) p.setAttribute('data-on', ''); else p.removeAttribute('data-on'); p.setAttribute('aria-hidden', String(j !== i)); });
    cap.innerHTML = tabs[i].getAttribute('data-cap');
    if (video) { if (i === 0 && !still && auto) { video.currentTime = 0; video.play().catch(function () {}); } else video.pause(); }
    if (fromUser) stop();
    schedule();
  }
  function schedule() { clearTimeout(timer); if (auto) timer = setTimeout(function () { show((current + 1) % tabs.length); }, Number(tabs[current].getAttribute('data-dur'))); }
  function stop() { auto = false; clearTimeout(timer); toggle.setAttribute('aria-pressed', 'true'); toggle.setAttribute('aria-label', toggle.getAttribute('data-play')); tabs.forEach(function (t) { t.querySelector('.bar').classList.remove('run'); }); if (video) video.pause(); }
  function start() { auto = true; toggle.setAttribute('aria-pressed', 'false'); toggle.setAttribute('aria-label', toggle.getAttribute('data-pause')); show(current); }
  tabs.forEach(function (t, i) {
    t.addEventListener('click', function () { show(i, true); });
    t.addEventListener('keydown', function (e) {
      var n = e.key === 'ArrowRight' ? 1 : e.key === 'ArrowLeft' ? -1 : 0;
      if (!n) return;
      e.preventDefault(); var k = (i + n + tabs.length) % tabs.length; show(k, true); tabs[k].focus();
    });
  });
  toggle.addEventListener('click', function () { if (auto) stop(); else start(); });
  if (still) stop();
  show(0);
})();
</script>
'''

def page(lang, file, title, desc, image, body, script=False):
    out = head(lang, file, title, desc, image) + header(lang, file) + '<main id="main">\n' + body + cta_band(lang) + '</main>\n' + footer(lang)
    if script: out += SCRIPT
    out += '</body>\n</html>\n'
    d = os.path.join(DOCS, '' if lang == 'id' else 'en')
    with open(os.path.join(d, file), 'w') as f:
        f.write(out)

def pillar(acc, icon, title, text, chips, href, link):
    ch = ''.join(f'<li>{c}</li>' for c in chips)
    return f'<a class="pillar acc-{acc}" href="{href}"><span class="pi">{ic(icon)}</span><h3>{title}</h3><p>{text}</p><ul>{ch}</ul><span class="arrow">{link}{ic("arrow")}</span></a>'

def feat(acc, tag, title, text, media, tk=None, flip=False, id=None):
    idattr = f' id="{id}"' if id else ''
    t = ticks(tk) if tk else ''
    tg = f'<span class="tag">{tag}</span>' if tag else ''
    return f'''      <article class="feat acc-{acc}{' flip' if flip else ''}"{idattr}>
        <div class="feat-text">{tg}<h3>{title}</h3><p>{text}</p>{t}</div>
        <div class="feat-media">{media}</div>
      </article>
'''

def img(lang, name, alt, w, h, dark=False, eager=False):
    lazy = '' if eager else ' loading="lazy"'
    return f'<div class="shot-frame{" dark" if dark else ""}"><img src="{shot(lang, name)}" alt="{alt}" width="{w}" height="{h}"{lazy}></div>'

def sub_hero(lang, acc, eyebrow, h1, lead, chips, image_name, alt, w, h):
    d = L[lang]
    ch = ''.join(f'<li>{c}</li>' for c in chips)
    return f'''  <div class="night page-hero acc-{acc}">
    <div class="wrap">
      <div class="grid">
        <div><a class="crumb" href="./">{d['back']}</a></div>
        <p class="eyebrow"><i></i>{eyebrow}</p>
        <h1>{h1}</h1>
        <p class="lead">{lead}</p>
        <ul class="chips">{ch}</ul>
      </div>
      <div class="shot"><img src="{shot(lang, image_name)}" alt="{alt}" width="{w}" height="{h}"></div>
    </div>
  </div>
'''

def toc(acc, items, lang='id'):
    label = 'Isi halaman' if lang == 'id' else 'On this page'
    return f'  <nav class="toc acc-{acc}" aria-label="{label}"><div class="wrap">' + ''.join(f'<a href="#{i}">{t}</a>' for i, t in items) + '</div></nav>\n'

# =====================================================================
# Text
# =====================================================================
T = {}
T['id'] = dict(
 home_title='Awan Drive: drive S3, terminal SSH, file SFTP/FTP, dan database dalam satu aplikasi',
 home_desc='Awan Drive memasang bucket S3-compatible sebagai drive di file manager Windows dan Ubuntu, lengkap dengan terminal SSH, jendela file SFTP/FTP/FTPS, dan klien database MariaDB, MySQL, PostgreSQL, dan SQLite. Gratis dan open source.',
 pill='<b>Baru</b>Desain tabel, impor, ekspor, dan dump database',
 h1='Bucket, server, dan database Anda.<br><span class="gradtext">Satu aplikasi.</span>',
 lead='Awan Drive memasang bucket S3 sebagai drive di file manager, lalu melengkapinya dengan terminal SSH, jendela file SFTP/FTP, dan klien database. Tanpa akun dan tanpa langganan. Data tetap di tempat Anda.',
 see='Lihat fiturnya',
 trust=['Tanpa akun', 'Password dan key di keyring sistem', 'Open source, Apache 2.0'],
 tabs=[('Drive', 'drive', '<b>Drive:</b> menambah drive Cloudflare R2 dalam lima langkah, lalu drive muncul di file manager.'),
       ('Terminal', 'ssh', '<b>Terminal:</b> sesi lokal dan SSH dalam tab, dibagi menjadi beberapa panel seperti Terminator.'),
       ('File', 'files', '<b>File:</b> komputer ini di kiri, server di kanan, dan antrean transfer di bawah.'),
       ('Database', 'db', '<b>Database:</b> tabel MariaDB dengan satu perubahan yang menunggu Commit di mode aman.')],
 pause='Jeda putaran otomatis', play='Putar otomatis',
 video_alt='Rekaman Awan Drive: menambah drive Cloudflare R2 dalam lima langkah, lalu drive muncul terpasang di daftar',
 term_alt='Jendela terminal dengan dua tab; tab pertama dibagi tiga panel',
 files_alt='Jendela file dua panel: komputer ini dan server-kantor lewat SFTP, dengan transfer tiga item sedang berjalan',
 db_alt='Jendela database: tabel barang di MariaDB, satu perubahan belum di-commit dengan tombol Rollback dan Commit',
 p_eyebrow='Empat alat, satu aplikasi',
 p_h='Semua yang Anda buka setiap hari untuk bekerja dengan cloud dan server',
 p_sub='Mulai dari drive, lalu tambahkan yang lain bila perlu. Setiap bagian terpisah di menu kiri, jadi yang tidak dipakai tidak mengganggu.',
 pillars=[
   ('drive', 'cloud', 'Bucket S3 sebagai drive', 'Bucket muncul di file manager seperti disk biasa. Stream langsung, stream + cache, atau mirror yang bisa dipakai offline.', ['S3', 'R2', 'B2', 'Wasabi', 'Spaces', 'MinIO'], 'features.html', 'Fitur drive'),
   ('ssh', 'term', 'Terminal SSH dan lokal', 'Tab dan panel split seperti Terminator. Daftar server tersinkron dua arah dengan <code>~/.ssh/config</code>.', ['Password', 'Private key', 'Split'], 'ssh.html', 'Fitur terminal'),
   ('files', 'files', 'File lewat SFTP, FTP, FTPS', 'Dua panel, seret untuk memindahkan, antrean transfer yang bisa dihentikan. Ganti nama, hapus, dan chmod di server.', ['SFTP', 'FTP', 'FTPS'], 'ssh.html#files', 'Fitur file'),
   ('db', 'db', 'Database dengan mode aman', 'Ubah data, rancang tabel, jalankan SQL, impor CSV, dan dump database. Langsung atau lewat host SSH, dengan Commit dan Rollback.', ['MariaDB', 'MySQL', 'PostgreSQL', 'SQLite'], 'db.html', 'Fitur database'),
 ],
 q_h='Mulai dalam tiga langkah',
 q_sub='Yang Anda perlukan: bucket di penyedia S3-compatible beserta access key-nya. Server dan database bisa ditambahkan kapan saja.',
 quick=[('Unduh dan pasang', 'Ambil installer untuk Windows atau Ubuntu dari <a href="#download">bagian Unduh</a>, lalu pasang seperti aplikasi lain.'),
        ('Hubungkan', 'Tambahkan bucket lewat stepper lima langkah, simpan server SSH/FTP, atau isi koneksi database. Semuanya dites sebelum disimpan.'),
        ('Pakai seperti biasa', 'Drive tampil di file manager, terminal dan jendela file terbuka dari daftar host, dan database dari daftar koneksi.')],
 s_eyebrow='Aman dari awal', s_h='Kunci Anda tetap milik Anda',
 s_sub='Awan Drive tidak punya server. Aplikasi terhubung langsung dari komputer Anda ke penyimpanan, server, dan database.',
 safe=[('nocloud', 'drive', 'Tanpa perantara', 'Tidak ada akun, server, atau layanan Awan Drive di tengah. Koneksi berjalan langsung dari komputer Anda.'),
       ('key', 'ssh', 'Rahasia di keyring', 'Secret key, password, dan passphrase disimpan di GNOME Keyring atau Windows Credential Manager, tidak di file biasa.'),
       ('shield', 'files', 'Kunci server dicek', 'Sidik jari kunci SSH dan sertifikat FTPS yang tidak dikenal ditanyakan dulu. Bila berubah, koneksi ditolak.'),
       ('undo', 'db', 'Bisa dibatalkan', 'Mode aman menjalankan perubahan database di dalam transaksi. Nilai selalu dikirim sebagai parameter.')],
 h_h='Cara kerja', h_sub='Antarmuka ringan di atas core Rust. Tiap bagian memakai pustaka yang sudah teruji.',
 h_win=('Jendela', 'Vite + TypeScript: daftar drive, host, koneksi, terminal, file, database'),
 h_core=('Rust core', 'pengaturan, keyring, siklus mount, sesi, transfer, transaksi'),
 outs=[('drive', 'rclone', '<b>Bucket S3</b> · di-mount lewat FUSE (Ubuntu) atau WinFsp (Windows), mirror lewat <code>bisync</code>'),
       ('ssh', 'russh', '<b>Server SSH</b> · terminal dan SFTP'),
       ('files', 'suppaftp', '<b>Server FTP / FTPS</b> · TLS explicit'),
       ('db', 'sqlx', '<b>MariaDB, PostgreSQL, SQLite</b> · langsung atau lewat tunnel SSH')],
 h_note='Rclone ikut dibundel di installer. Di Ubuntu drive muncul di <code>~/AwanDrive/&lt;nama&gt;</code> dan sidebar Files; di Windows memakai huruf drive pilihan Anda, misalnya <code>S:</code>.',
 d_h='Unduh Awan Drive', d_sub='Gratis, tanpa akun. Pilih sistem operasi Anda; semua berkas ada di halaman Releases GitHub.',
 mine='Perangkat Anda',
 ub_fmt='Paket <code>.deb</code> (juga ada <code>.AppImage</code>) · 64-bit', ub_btn='Unduh untuk Ubuntu', from_gh='dari GitHub Releases',
 ub_how=['Unduh berkas <code>.deb</code>.', 'Pasang dari folder unduhan:<pre>sudo apt install ./Awan*Drive_*_amd64.deb</pre>', 'Buka <b>Awan Drive</b> dari menu aplikasi. Paket <code>fuse3</code> ikut terpasang otomatis.'],
 win_fmt='Installer <code>.exe</code> · Windows 10 dan 11, 64-bit', win_btn='Unduh untuk Windows',
 win_how=['Unduh berkas <code>.exe</code>.', 'Jalankan installer-nya. Bila <a href="https://winfsp.dev">WinFsp</a> belum ada, installer memasangnya dan Windows meminta izin administrator.', 'Buka <b>Awan Drive</b> dari menu Start.'],
 src_sum='Membangun sendiri dari kode sumber', src_p='Butuh Rust, Node.js, dan library sistem untuk Tauri (daftarnya ada di README). Perintah ini mengunduh rclone sekali lalu membuat installer untuk sistem Anda.',
 status='<b>Status: versi awal.</b> Aplikasi sudah diuji dengan tangan di Ubuntu 24.04. Jendela file dan database dicakup tes otomatis. Paket installer belum diuji dengan tangan, dan Windows belum diuji sama sekali. Panduan lengkap dan troubleshooting ada di <a href="' + GH + '#readme">README</a>.',
 f_h='Pertanyaan umum', f_sub='Tidak menemukan jawabannya? Buka <a href="' + GH + '/issues">Issues</a> di GitHub.',
 faq=[('Apa itu bucket S3?', 'Bucket adalah wadah file di layanan penyimpanan cloud seperti Amazon S3, Cloudflare R2, Backblaze B2, atau Wasabi. Anda membuatnya di dashboard penyedia, bersama access key dan secret key yang dipakai Awan Drive untuk masuk.'),
      ('Apakah Awan Drive gratis?', 'Ya, gratis dan open source dengan lisensi Apache 2.0. Yang Anda bayar hanya biaya penyimpanan ke penyedia bucket Anda, sesuai tarif mereka.'),
      ('Apakah file atau password saya dikirim ke server Awan Drive?', 'Tidak. Awan Drive tidak punya server. Aplikasi terhubung langsung ke penyedia penyimpanan, server, dan database Anda, dan rahasianya tersimpan di penyimpanan kunci sistem.'),
      ('Bisa dipakai hanya untuk SSH atau database, tanpa drive?', 'Bisa. Drive, SSH &amp; FTP, dan Database adalah bagian terpisah di menu kiri. Pakai yang Anda perlukan saja.'),
      ('Apakah <code>~/.ssh/config</code> saya diubah?', 'Hanya blok host yang Anda tambah, ubah, atau hapus dari aplikasi; komentar dan blok lain dibiarkan. Sebelum perubahan pertama, salinan aslinya disimpan sebagai <code>~/.ssh/config.awan-drive.bak</code>. Host bisa juga disimpan di aplikasi saja.'),
      ('Bagaimana kalau saya salah mengubah data di database?', 'Dengan mode aman (menyala di tiap jendela baru), perubahan berjalan di dalam transaksi dan baru tersimpan setelah Anda menekan <b>Commit</b>. <b>Rollback</b> membatalkannya. Sebagian perintah langsung tersimpan, seperti <code>ALTER</code> di MariaDB atau menjalankan file <code>.sql</code>; app mengatakannya sebelum dijalankan.'),
      ('Apakah perlu <code>mysqldump</code> atau <code>pg_dump</code> untuk menyalin database?', 'Tidak. App menulis satu file SQL berisi tabel, data, view, fungsi, dan trigger, lalu memuatnya kembali di database lain. User dan hak akses tidak ikut. Untuk cadangan penting, coba muat dulu hasilnya ke database kosong.'),
      ('Apakah bisa dipakai tanpa internet?', 'Drive mode <b>mirror</b> menyalin seluruh isi bucket ke komputer dan tetap bisa dibuka offline; perubahan dikirim saat koneksi kembali. Mode stream butuh internet untuk file yang belum ada di cache.'),
      ('Apakah ada versi macOS?', 'Belum. Saat ini Awan Drive tersedia untuk Windows dan Ubuntu.')],
 l_h='Batasan yang perlu diketahui',
 limits=['Mode stream bukan sinkronisasi: tanpa internet, stream langsung tidak bisa membuka apa pun dan stream + cache hanya file yang ada di cache.',
         'Mode mirror butuh ruang disk sebesar isi bucket; Awan Drive menolak membuatnya bila tidak muat.',
         'Tidak ada ikon status per file di file manager, dan tidak ada link berbagi.',
         'S3 bukan filesystem: mengganti nama folder besar berarti menyalin lalu menghapus setiap objek, jadi lambat.',
         'Terminal belum memakai opsi ssh config lain seperti <code>ProxyJump</code>.',
         'Tabel database tanpa primary key, dan view, hanya bisa dibaca di jendela tabel; ubah lewat SQL.'],
)
T['en'] = dict(
 home_title='Awan Drive: S3 drives, SSH terminals, SFTP/FTP files, and databases in one app',
 home_desc='Awan Drive mounts S3-compatible buckets as drives in the Windows and Ubuntu file manager, with an SSH terminal, SFTP/FTP/FTPS file windows, and a MariaDB, MySQL, PostgreSQL, and SQLite client. Free and open source.',
 pill='<b>New</b>Design tables, import, export, and dump databases',
 h1='Your buckets, servers, and databases.<br><span class="gradtext">One app.</span>',
 lead='Awan Drive mounts S3 buckets as drives in your file manager, then rounds them out with an SSH terminal, SFTP/FTP file windows, and a database client. No account, no subscription. Your data stays where it is.',
 see='See the features',
 trust=['No account', 'Passwords and keys in the system keychain', 'Open source, Apache 2.0'],
 tabs=[('Drive', 'drive', '<b>Drive:</b> adding a Cloudflare R2 drive in five steps, then it shows up in the file manager.'),
       ('Terminal', 'ssh', '<b>Terminal:</b> local and SSH sessions in tabs, split into panes like Terminator.'),
       ('Files', 'files', '<b>Files:</b> this computer on the left, the server on the right, and the transfer queue below.'),
       ('Database', 'db', '<b>Database:</b> a MariaDB table with one change waiting for Commit in safe mode.')],
 pause='Pause the tour', play='Play the tour',
 video_alt='Screen recording of Awan Drive: adding a Cloudflare R2 drive in five steps, then the drive shows up mounted in the list',
 term_alt='Terminal window with two tabs; the first tab is split into three panes',
 files_alt='Two-pane file window: this computer and server-kantor over SFTP, with a three-item transfer running',
 db_alt='Database window: the barang table in MariaDB, one change not yet committed, with Rollback and Commit buttons',
 p_eyebrow='Four tools, one app',
 p_h='Everything you open every day to work with clouds and servers',
 p_sub='Start with a drive and add the rest when you need it. Each part has its own section in the left menu, so what you do not use stays out of the way.',
 pillars=[
   ('drive', 'cloud', 'S3 buckets as drives', 'Buckets show up in your file manager like any disk. Direct stream, stream + cache, or a mirror that works offline.', ['S3', 'R2', 'B2', 'Wasabi', 'Spaces', 'MinIO'], 'features.html', 'Drive features'),
   ('ssh', 'term', 'SSH and local terminals', 'Tabs and split panes like Terminator. The server list syncs both ways with <code>~/.ssh/config</code>.', ['Password', 'Private key', 'Split'], 'ssh.html', 'Terminal features'),
   ('files', 'files', 'Files over SFTP, FTP, FTPS', 'Two panes, drag to move, a transfer queue you can stop. Rename, delete, and chmod on the server.', ['SFTP', 'FTP', 'FTPS'], 'ssh.html#files', 'File features'),
   ('db', 'db', 'Databases with safe mode', 'Edit data, design tables, run SQL, import CSV, and dump databases. Direct or through an SSH host, with Commit and Rollback.', ['MariaDB', 'MySQL', 'PostgreSQL', 'SQLite'], 'db.html', 'Database features'),
 ],
 q_h='Get started in three steps',
 q_sub='All you need is a bucket at an S3-compatible provider and its access key. Servers and databases can be added any time.',
 quick=[('Download and install', 'Get the installer for Windows or Ubuntu from the <a href="#download">Download section</a>, and install it like any other app.'),
        ('Connect', 'Add a bucket with the five-step setup, save an SSH/FTP server, or fill in a database connection. Each one is tested before it is saved.'),
        ('Work as usual', 'Drives show up in the file manager, terminals and file windows open from the host list, databases from the connection list.')],
 s_eyebrow='Safe from the start', s_h='Your keys stay yours',
 s_sub='Awan Drive has no server. The app connects straight from your computer to your storage, servers, and databases.',
 safe=[('nocloud', 'drive', 'Nothing in between', 'No Awan Drive account, server, or service in the middle. Connections go straight from your computer.'),
       ('key', 'ssh', 'Secrets in the keychain', 'Secret keys, passwords, and passphrases live in GNOME Keyring or Windows Credential Manager, not in plain files.'),
       ('shield', 'files', 'Server keys checked', 'Unknown SSH host keys and FTPS certificates are shown with their fingerprint first. If one changes, the connection is refused.'),
       ('undo', 'db', 'Undo is possible', 'Safe mode runs database changes inside a transaction. Values are always sent as parameters.')],
 h_h='How it works', h_sub='A light interface on a Rust core. Each part relies on a well-tested library.',
 h_win=('Window', 'Vite + TypeScript: drive, host, and connection lists, terminal, files, database'),
 h_core=('Rust core', 'settings, keychain, mount lifecycle, sessions, transfers, transactions'),
 outs=[('drive', 'rclone', '<b>S3 bucket</b> · mounted via FUSE (Ubuntu) or WinFsp (Windows), mirror via <code>bisync</code>'),
       ('ssh', 'russh', '<b>SSH server</b> · terminal and SFTP'),
       ('files', 'suppaftp', '<b>FTP / FTPS server</b> · explicit TLS'),
       ('db', 'sqlx', '<b>MariaDB, PostgreSQL, SQLite</b> · direct or through an SSH tunnel')],
 h_note='Rclone ships inside the installer. On Ubuntu a drive shows up at <code>~/AwanDrive/&lt;name&gt;</code> and in the Files sidebar; on Windows it takes the letter you choose, such as <code>S:</code>.',
 d_h='Download Awan Drive', d_sub='Free, no account. Pick your operating system; every file is on the GitHub Releases page.',
 mine='Your device',
 ub_fmt='<code>.deb</code> package (<code>.AppImage</code> too) · 64-bit', ub_btn='Download for Ubuntu', from_gh='from GitHub Releases',
 ub_how=['Download the <code>.deb</code> file.', 'Install it from your downloads folder:<pre>sudo apt install ./Awan*Drive_*_amd64.deb</pre>', 'Open <b>Awan Drive</b> from the app menu. The <code>fuse3</code> package is installed along with it.'],
 win_fmt='<code>.exe</code> installer · Windows 10 and 11, 64-bit', win_btn='Download for Windows',
 win_how=['Download the <code>.exe</code> file.', 'Run the installer. If <a href="https://winfsp.dev">WinFsp</a> is missing, the installer adds it and Windows asks for administrator permission.', 'Open <b>Awan Drive</b> from the Start menu.'],
 src_sum='Build it yourself from source', src_p='You need Rust, Node.js, and the system libraries for Tauri (listed in the README). These commands download rclone once and build an installer for your system.',
 status='<b>Status: early version.</b> The app has been tested by hand on Ubuntu 24.04. The file and database windows are covered by automated tests. The installer packages have not been tested by hand, and Windows has not been tested at all. The full guide and troubleshooting are in the <a href="' + GH + '#readme">README</a>.',
 f_h='Questions', f_sub='Did not find the answer? Open an <a href="' + GH + '/issues">issue</a> on GitHub.',
 faq=[('What is an S3 bucket?', 'A bucket is a container for files at a cloud storage service such as Amazon S3, Cloudflare R2, Backblaze B2, or Wasabi. You create it in the provider dashboard, along with the access key and secret key that Awan Drive uses to sign in.'),
      ('Is Awan Drive free?', 'Yes, free and open source under the Apache 2.0 license. The only thing you pay for is storage at your bucket provider, at their rates.'),
      ('Are my files or passwords sent to an Awan Drive server?', 'No. Awan Drive has no server. The app connects straight to your storage provider, servers, and databases, and the secrets stay in your system keychain.'),
      ('Can I use only SSH or databases, without drives?', 'Yes. Drive, SSH &amp; FTP, and Database are separate sections in the left menu. Use only what you need.'),
      ('Does it change my <code>~/.ssh/config</code>?', 'Only the host blocks you add, edit, or remove in the app; comments and other blocks are left alone. Before the first change, the original is saved as <code>~/.ssh/config.awan-drive.bak</code>. Hosts can also be kept in the app only.'),
      ('What if I change the wrong data in a database?', 'With safe mode (on in every new window), changes run inside a transaction and are saved only when you press <b>Commit</b>. <b>Rollback</b> undoes them. Some things are saved at once, such as <code>ALTER</code> on MariaDB or running a <code>.sql</code> file; the app says so before it runs them.'),
      ('Do I need <code>mysqldump</code> or <code>pg_dump</code> to copy a database?', 'No. The app writes one SQL file with the tables, rows, views, functions, and triggers, and loads it into another database. Users and privileges are not included. For a backup that matters, load the file into an empty database first to check it.'),
      ('Does it work without internet?', 'A <b>mirror</b> drive copies the whole bucket to your computer and stays usable offline; changes are sent when the connection is back. Stream modes need internet for files that are not in the cache yet.'),
      ('Is there a macOS version?', 'Not yet. Awan Drive is available for Windows and Ubuntu for now.')],
 l_h='Limits worth knowing',
 limits=['Stream modes are not sync: without internet, direct stream opens nothing and stream + cache only what is already cached.',
         'Mirror mode needs as much disk space as the bucket holds; Awan Drive refuses to create one that does not fit.',
         'No per-file status icons in the file manager, and no share links.',
         'S3 is not a filesystem: renaming a big folder copies and deletes every object, so it is slow.',
         'The terminal does not use other ssh config options such as <code>ProxyJump</code> yet.',
         'Database tables without a primary key, and views, are read-only in the table view; change them with SQL.'],
)

# =====================================================================
# Home
# =====================================================================
def home(lang):
    t = T[lang]; d = L[lang]
    tabs = ''; panels = ''
    for i, (label, acc, cap) in enumerate(t['tabs']):
        sel = 'true' if i == 0 else 'false'
        dur = 22000 if i == 0 else 6500
        tabs += f'<button type="button" role="tab" id="tab-{acc}" aria-controls="panel-{acc}" aria-selected="{sel}" data-dur="{dur}" data-cap="{cap.replace(chr(34), "&quot;")}" style="--acc: var(--{acc}); --dur: {dur}ms"><i></i>{label}<span class="bar"></span></button>'
    sfx = d['sfx']; pre = d['pre']
    panels = f'''<div class="show-panel light" role="tabpanel" id="panel-drive" aria-labelledby="tab-drive" data-on>
            <video muted loop playsinline preload="metadata" poster="{pre}media/demo-poster{sfx}.jpg" width="1440" height="1140" aria-label="{t['video_alt']}"><source src="{pre}media/demo{sfx}.webm" type="video/webm"><source src="{pre}media/demo{sfx}.mp4" type="video/mp4"></video>
          </div>
          <div class="show-panel" role="tabpanel" id="panel-ssh" aria-labelledby="tab-ssh"><img src="{shot(lang, 'terminal-split')}" alt="{t['term_alt']}" width="2000" height="1120" loading="lazy"></div>
          <div class="show-panel" role="tabpanel" id="panel-files" aria-labelledby="tab-files"><img src="{shot(lang, 'files')}" alt="{t['files_alt']}" width="2000" height="1240" loading="lazy"></div>
          <div class="show-panel" role="tabpanel" id="panel-db" aria-labelledby="tab-db"><img src="{shot(lang, 'db')}" alt="{t['db_alt']}" width="2000" height="1240" loading="lazy"></div>'''
    trust = ''.join(f'<li>{ic("tick")}{x}</li>' for x in t['trust'])
    pillars = ''.join(pillar(*p) for p in t['pillars'])
    quick = ''.join(f'<li><h3>{a}</h3><p>{b}</p></li>' for a, b in t['quick'])
    safe = ''.join(f'<div style="--acc: var(--{acc})">{ic(icon)}<h3>{h}</h3><p>{p}</p></div>' for icon, acc, h, p in t['safe'])
    outs = ''.join(f'<div class="out" style="--acc: var(--{acc})"><code>{lib}</code><span>{txt}</span></div>' for acc, lib, txt in t['outs'])
    faq = ''.join(f'<details><summary><span>{q}</span></summary><p>{a}</p></details>' for q, a in t['faq'])
    limits = ''.join(f'<li>{x}</li>' for x in t['limits'])
    ubhow = ''.join(f'<li>{x}</li>' for x in t['ub_how']); winhow = ''.join(f'<li>{x}</li>' for x in t['win_how'])
    body = f'''  <div class="night hero">
    <div class="wrap">
      <span class="pill">{t['pill']}</span>
      <h1>{t['h1']}</h1>
      <p class="lead">{t['lead']}</p>
      <div class="cta">
        {dl_button(lang)}
        <a class="btn ghost" href="#features" style="padding: 14px 22px">{t['see']}</a>
      </div>
      <ul class="trust">{trust}</ul>
      <div class="show">
        <div class="show-tabs" role="tablist" aria-label="{t['p_eyebrow']}">{tabs}</div>
        <div class="window">
          <div class="window-bar"><i></i><i></i><i></i><span>Awan Drive</span>
            <button class="motion" type="button" aria-pressed="false" data-pause="{t['pause']}" data-play="{t['play']}" aria-label="{t['pause']}"><svg class="i-pause" viewBox="0 0 24 24" aria-hidden="true"><path d="M8 5v14M16 5v14"/></svg><svg class="i-play" viewBox="0 0 24 24" aria-hidden="true"><path d="M7 5l12 7-12 7z"/></svg></button>
          </div>
          <div class="show-panels">
          {panels}
          </div>
          <p class="show-cap" aria-live="polite">{t['tabs'][0][2]}</p>
        </div>
      </div>
    </div>
  </div>

  <section id="features">
    <div class="wrap">
      <div class="center"><p class="eyebrow"><i></i>{t['p_eyebrow']}</p><h2>{t['p_h']}</h2><p class="sub">{t['p_sub']}</p></div>
      <div class="pillars">{pillars}</div>
    </div>
  </section>

  <section id="start" class="soft">
    <div class="wrap">
      <h2>{t['q_h']}</h2>
      <p class="sub">{t['q_sub']}</p>
      <ol class="quick">{quick}</ol>
    </div>
  </section>

  <section class="night" id="security">
    <div class="wrap">
      <p class="eyebrow" style="--acc: #6ee7b7"><i></i>{t['s_eyebrow']}</p>
      <h2>{t['s_h']}</h2>
      <p class="sub" style="color: var(--night-muted)">{t['s_sub']}</p>
      <div class="safe">{safe}</div>
    </div>
  </section>

  <section id="how">
    <div class="wrap">
      <h2>{t['h_h']}</h2>
      <p class="sub">{t['h_sub']}</p>
      <div class="flow">
        <div class="node"><b>{t['h_win'][0]}</b>{t['h_win'][1]}</div>
        <div class="node core"><b>{t['h_core'][0]}</b>{t['h_core'][1]}</div>
        <div class="outs">{outs}</div>
      </div>
      <p class="flow-note">{t['h_note']}</p>
    </div>
  </section>

  <section id="download" class="soft">
    <div class="wrap">
      <h2>{t['d_h']}</h2>
      <p class="sub">{t['d_sub']}</p>
      <div class="dl-cards">
        <div class="dl-card" data-os="linux">
          <span class="mine-tag">{t['mine']}</span>
          <h3>{ic('linux')}Ubuntu</h3>
          <p class="fmt">{t['ub_fmt']}</p>
          <a class="btn btn-dl" href="{REL}">{ic('dl', 'ico')}<span><b>{t['ub_btn']}</b><small>{t['from_gh']}</small></span></a>
          <ol class="how">{ubhow}</ol>
        </div>
        <div class="dl-card" data-os="win">
          <span class="mine-tag">{t['mine']}</span>
          <h3>{ic('win')}Windows</h3>
          <p class="fmt">{t['win_fmt']}</p>
          <a class="btn btn-dl" href="{REL}">{ic('dl', 'ico')}<span><b>{t['win_btn']}</b><small>{t['from_gh']}</small></span></a>
          <ol class="how">{winhow}</ol>
        </div>
      </div>
      <details class="source">
        <summary>{t['src_sum']}</summary>
        <p>{t['src_p']}</p>
<pre>git clone https://github.com/xfrends/awan-drive.git
cd awan-drive
npm install
npm run app:build</pre>
      </details>
      <p class="need">{t['status']}</p>
    </div>
  </section>

  <section id="faq">
    <div class="wrap faq-grid">
      <div><h2>{t['f_h']}</h2><p class="sub">{t['f_sub']}</p></div>
      <div class="faq">{faq}</div>
    </div>
  </section>

  <section id="limits" class="soft">
    <div class="wrap">
      <h2>{t['l_h']}</h2>
      <ul class="limits">{limits}</ul>
    </div>
  </section>

'''
    page(lang, 'index.html', t['home_title'], t['home_desc'], 'daftar-drive', body, script=True)

def nexts(lang, cards):
    return '  <section class="soft"><div class="wrap"><div class="nexts">' + ''.join(pillar(*c) for c in cards) + '</div></div></section>\n'

# =====================================================================
# Drive page
# =====================================================================
def drive_page(lang):
    id_ = lang == 'id'
    acc = 'drive'
    hero = sub_hero(lang, acc, 'Drive',
        'Bucket S3 Anda,<br>muncul sebagai drive.' if id_ else 'Your S3 bucket,<br>showing up as a drive.',
        'Simpan file di penyimpanan cloud milik Anda sendiri, lalu buka langsung dari file manager seperti folder biasa. Seperti Google Drive for desktop, tetapi datanya ada di bucket Anda.' if id_ else
        'Keep files in cloud storage you own, then open them straight from your file manager like any folder. Like Google Drive for desktop, but the data lives in your bucket.',
        ['Amazon S3', 'Cloudflare R2', 'Backblaze B2', 'Wasabi', 'DigitalOcean Spaces', 'MinIO'],
        'daftar-drive', 'Jendela Awan Drive dengan tiga drive: terpasang, tersinkron, dan tidak terpasang' if id_ else 'The Awan Drive window with three drives: mounted, synced, and not mounted', 1720, 1200)
    tc = toc(acc, [('setup', 'Penyiapan' if id_ else 'Setup'), ('modes', 'Cara kerja' if id_ else 'Modes'), ('mirror', 'Mirror'), ('providers', 'Penyedia' if id_ else 'Providers'), ('daily', 'Sehari-hari' if id_ else 'Day to day')], lang)
    steps_id = [('Pilih penyedia', 'Menentukan isian berikutnya, misalnya endpoint untuk R2 atau region untuk Amazon S3.', 'stepper-penyedia'),
                ('Isi kredensial, lalu tes', 'Access key dan secret key dicek langsung ke penyedia sebelum lanjut.', 'stepper-kredensial'),
                ('Pilih bucket', 'Dari daftar, atau ketik namanya bila key tidak boleh melihat daftar. Bisa satu folder saja.', 'stepper-bucket'),
                ('Pilih cara kerja, beri nama', 'Stream langsung, stream + cache, atau mirror. Nama ini yang tampil di file manager.', 'stepper-drive'),
                ('Selesai', 'Drive dipasang dan muncul di file manager, berdampingan dengan disk lokal.', 'stepper-selesai')]
    steps_en = [('Pick a provider', 'Decides what comes next, such as an endpoint for R2 or a region for Amazon S3.', 'stepper-penyedia'),
                ('Fill in keys, then test', 'The access key and secret key are checked with the provider before you go on.', 'stepper-kredensial'),
                ('Pick a bucket', 'From the list, or type its name if the key cannot list buckets. One folder is fine too.', 'stepper-bucket'),
                ('Choose a mode, name it', 'Direct stream, stream + cache, or mirror. The name is what the file manager shows.', 'stepper-drive'),
                ('Done', 'The drive is mounted and shows up in the file manager, next to your local disks.', 'stepper-selesai')]
    strip = ''.join(f'<li><img src="{shot(lang, n)}" alt="{a}" width="1720" height="1640" loading="lazy"><h4>{a}</h4><p>{b}</p></li>' for a, b, n in (steps_id if id_ else steps_en))
    cloud = ic('cloud'); pc = svg('<rect x="4" y="5" width="16" height="11" rx="1.5"/><path d="M2 19h20"/>')
    if id_:
        modes = [('Stream langsung', 'Dibaca dari bucket setiap kali dibuka. Tidak ada yang diunduh.', f'{cloud}<span class="dash"></span><em>langsung</em><span class="dash"></span>{pc}', [('Ruang disk', 'hampir nol'), ('Membuka lagi', 'diambil ulang'), ('Tanpa internet', 'tidak bisa')], False),
                 ('Stream + cache', 'File diunduh saat dibuka dan disimpan di cache terbatas (default 10 GB per drive).', f'{cloud}<span></span><em>cache</em><span></span>{pc}', [('Ruang disk', 'sampai batas cache'), ('Membuka lagi', 'dari cache'), ('Tanpa internet', 'file di cache')], True),
                 ('Mirror', 'Seluruh bucket disalin ke folder biasa dan disinkronkan dua arah.', f'{cloud}<span></span><em>2 arah</em><span></span>{pc}', [('Ruang disk', 'sebesar bucket'), ('Membuka lagi', 'dari disk'), ('Tanpa internet', 'semua file')], False)]
        default = 'Bawaan'
    else:
        modes = [('Direct stream', 'Read from the bucket every time it is opened. Nothing is downloaded.', f'{cloud}<span class="dash"></span><em>direct</em><span class="dash"></span>{pc}', [('Disk space', 'almost none'), ('Opening again', 'fetched again'), ('Offline', 'not possible')], False),
                 ('Stream + cache', 'Files are downloaded when opened and kept in a limited cache (10 GB per drive by default).', f'{cloud}<span></span><em>cache</em><span></span>{pc}', [('Disk space', 'up to the cache limit'), ('Opening again', 'from the cache'), ('Offline', 'cached files')], True),
                 ('Mirror', 'The whole bucket is copied to a normal folder and synced both ways.', f'{cloud}<span></span><em>2-way</em><span></span>{pc}', [('Disk space', 'as big as the bucket'), ('Opening again', 'from disk'), ('Offline', 'every file')], False)]
        default = 'Default'
    mhtml = ''
    for name, text, line, rows, star in modes:
        dl = ''.join(f'<div><dt>{a}</dt><dd>{b}</dd></div>' for a, b in rows)
        badge = f'<span class="badge">{default}</span>' if star else ''
        mhtml += f'<div class="mode{" star" if star else ""}">{badge}<div class="flowline">{line}</div><h4>{name}</h4><p>{text}</p><dl>{dl}</dl></div>'
    if id_:
        states = [('ok', 'Tersinkron', 'Folder dan bucket sama'), ('wait', 'Menunggu sinkron', 'Perubahan dikirim begitu berhenti berubah'), ('off', 'Offline', 'Folder tetap bisa dipakai'), ('hold', 'Sinkron ditahan', 'Folder kosong mendadak? Anda yang memutuskan')]
    else:
        states = [('ok', 'Synced', 'Folder and bucket match'), ('wait', 'Waiting to sync', 'Changes go out once they settle'), ('off', 'Offline', 'The folder keeps working'), ('hold', 'Sync held', 'Folder suddenly empty? You decide')]
    st = '<div class="ill acc-drive"><div class="states">' + ''.join(f'<div class="state"><b class="{c}">{a}</b><span>{b}</span></div>' for c, a, b in states) + '</div></div>'
    if id_:
        upl = f'<div class="ill acc-drive"><div class="card"><span class="ci">{ic("cloud")}</span><h4>Masih ada file yang diunggah</h4><p>Ada 7 file di "Foto Keluarga" yang belum selesai diunggah. Kalau dilepas sekarang, unggahannya dilanjutkan saat drive dipasang lagi.</p><div class="acts"><span class="b">Batal</span><span class="b warn">Lepas sekarang</span></div></div></div>'
    else:
        upl = f'<div class="ill acc-drive"><div class="card"><span class="ci">{ic("cloud")}</span><h4>Files are still uploading</h4><p>7 files in "Foto Keluarga" have not finished uploading. If you unmount now, the uploads resume when the drive is mounted again.</p><div class="acts"><span class="b">Cancel</span><span class="b warn">Unmount now</span></div></div></div>'
    prov = [('Amazon S3', 'tidak perlu diisi' if id_ else 'leave empty', 'wajib, mis. <code>ap-southeast-3</code>' if id_ else 'required, e.g. <code>ap-southeast-3</code>'),
            ('Cloudflare R2', '<code>https://&lt;account-id&gt;.r2.cloudflarestorage.com</code>', '<code>auto</code>'),
            ('Backblaze B2', ('mis. ' if id_ else 'e.g. ') + '<code>https://s3.us-west-004.backblazeb2.com</code>', 'tidak ada' if id_ else 'none'),
            ('Wasabi', ('mis. ' if id_ else 'e.g. ') + '<code>https://s3.ap-southeast-1.wasabisys.com</code>', 'opsional' if id_ else 'optional'),
            ('DigitalOcean Spaces', ('mis. ' if id_ else 'e.g. ') + '<code>https://sgp1.digitaloceanspaces.com</code>', 'tidak ada' if id_ else 'none'),
            ('MinIO', 'alamat API MinIO Anda' if id_ else 'your MinIO API address', 'tidak ada' if id_ else 'none'),
            ('Lainnya' if id_ else 'Other', 'alamat S3 API penyedia Anda' if id_ else "your provider's S3 API address", 'opsional' if id_ else 'optional')]
    ptable = '<div class="table-wrap"><table><thead><tr><th>' + ('Penyedia' if id_ else 'Provider') + '</th><th>Endpoint</th><th>Region</th></tr></thead><tbody>' + ''.join(f'<tr><td>{a}</td><td>{b}</td><td>{c}</td></tr>' for a, b, c in prov) + '</tbody></table></div>'
    where = [('Ubuntu', '<code>~/AwanDrive/&lt;nama drive&gt;</code>, ' + ('tampil di sidebar Files' if id_ else 'shown in the Files sidebar') if id_ else '<code>~/AwanDrive/&lt;drive name&gt;</code>, shown in the Files sidebar', ('folder ' if id_ else 'folder ') + '<code>~/AwanDrive/&lt;' + ('nama' if id_ else 'name') + '&gt;</code>'),
             ('Windows', ('huruf drive pilihan Anda (mis. <code>S:</code>) di <i>This PC</i>' if id_ else 'a drive letter you choose (e.g. <code>S:</code>) in <i>This PC</i>'), 'folder <code>%USERPROFILE%\\AwanDrive\\&lt;' + ('nama' if id_ else 'name') + '&gt;</code>')]
    wtable = '<div class="table-wrap"><table><thead><tr><th>' + ('Sistem' if id_ else 'System') + '</th><th>Stream</th><th>Mirror</th></tr></thead><tbody>' + ''.join(f'<tr><td>{a}</td><td>{b}</td><td>{c}</td></tr>' for a, b, c in where) + '</tbody></table></div>'

    body = hero + tc
    body += f'''  <section id="setup" class="acc-drive">
    <div class="wrap">
      <div class="sec-head"><p class="eyebrow"><i></i>{'Penyiapan' if id_ else 'Setup'}</p><h2>{'Lima langkah, kredensial dites di awal' if id_ else 'Five steps, keys tested up front'}</h2>
      <p class="sub">{'Salah ketik ketahuan sebelum drive dibuat. Geser untuk melihat semua langkah.' if id_ else 'Typos are caught before the drive is created. Scroll to see every step.'}</p></div>
      <ol class="strip">{strip}</ol>
    </div>
  </section>
  <section id="modes" class="soft acc-drive">
    <div class="wrap">
      <div class="sec-head"><p class="eyebrow"><i></i>{'Cara kerja' if id_ else 'Modes'}</p><h2>{'Tiga cara kerja, pilih per drive' if id_ else 'Three modes, chosen per drive'}</h2>
      <p class="sub">{'Hemat disk, cepat dibuka, atau bisa dipakai offline. Drive stream bisa berpindah antara stream langsung dan stream + cache kapan saja.' if id_ else 'Save disk, open fast, or work offline. A stream drive can switch between direct stream and stream + cache at any time.'}</p></div>
      <div class="modes">{mhtml}</div>
    </div>
  </section>
  <section id="mirror">
    <div class="wrap">
'''
    if id_:
        body += feat(acc, 'Mirror', 'Kerja offline, sinkron dua arah', 'Folder diperiksa tiap 3 detik dan bucket tiap menit. Perubahan dibandingkan menurut isi (ukuran dan MD5), bukan waktu.', st,
            ['Satu file diubah di dua tempat? Keduanya disimpan: <code>nama.dari-bucket1.ext</code>', 'Pengaman menahan sinkron bila folder atau bucket mendadak kosong, atau sebagian besar file berubah', 'Disk tidak pernah diisi sampai penuh: sisa cadangan 2 GB selalu dijaga'])
        body += feat(acc, 'Stream + cache', 'Unggahan tidak hilang diam-diam', 'File yang disalin ke drive diunggah di latar belakang. Daftar drive menampilkan jumlah file yang masih diunggah, dan Awan Drive bertanya dulu sebelum melepas drive atau keluar.', upl,
            ['Unggahan yang terputus dilanjutkan saat drive dipasang lagi', 'Program yang masih membuka file di drive juga ditanyakan'], flip=True)
    else:
        body += feat(acc, 'Mirror', 'Work offline, sync both ways', 'The folder is checked every 3 seconds and the bucket every minute. Changes are compared by content (size and MD5), not by time.', st,
            ['A file changed in two places? Both are kept: <code>name.dari-bucket1.ext</code>', 'Safeguards hold the sync if the folder or bucket is suddenly empty, or most files change at once', 'The disk is never filled up: 2 GB is always kept free'])
        body += feat(acc, 'Stream + cache', 'Uploads never vanish quietly', 'Files copied to the drive upload in the background. The drive list shows how many are still uploading, and Awan Drive asks before unmounting or quitting.', upl,
            ['Interrupted uploads resume when the drive is mounted again', 'Programs that still have files open on the drive are asked about too'], flip=True)
    body += f'''    </div>
  </section>
  <section id="providers" class="soft acc-drive">
    <div class="wrap">
      <div class="sec-head"><p class="eyebrow"><i></i>{'Penyedia' if id_ else 'Providers'}</p><h2>{'Semua layanan S3-compatible' if id_ else 'Any S3-compatible service'}</h2>
      <p class="sub">{'Yang diminta di langkah Kredensial, per penyedia. MinIO dan "Lainnya" memakai alamat gaya path secara default.' if id_ else 'What the Credentials step asks for, per provider. MinIO and "Other" use path-style addresses by default.'}</p></div>
      {ptable}
      {wtable}
    </div>
  </section>
  <section id="daily">
    <div class="wrap">
'''
    if id_:
        body += feat(acc, 'Sehari-hari', 'Jalan di tray, mulai saat login', 'Menutup jendela tidak melepas drive. Awan Drive bisa dijalankan saat login, langsung ke tray, lalu memasang drive yang ditandai pasang otomatis.',
            img(lang, 'pengaturan', 'Halaman Pengaturan: pilihan bahasa, jalankan saat login, dan tombol Keluar', 1720, 1200),
            ['Pilihan bahasa English atau Bahasa Indonesia', 'Menu tray untuk membuka jendela atau keluar', '<b>Hapus</b> drive tidak pernah menyentuh isi bucket'])
    else:
        body += feat(acc, 'Day to day', 'Lives in the tray, starts at login', 'Closing the window does not unmount anything. Awan Drive can start at login, go straight to the tray, and mount the drives marked to mount automatically.',
            img(lang, 'pengaturan', 'The Settings page: language, start at login, and the Quit button', 1720, 1200),
            ['English or Bahasa Indonesia', 'A tray menu to open the window or quit', '<b>Remove</b> on a drive never touches what is in the bucket'])
    body += '    </div>\n  </section>\n'
    t = T[lang]['pillars']
    body += nexts(lang, [t[1], t[3]])
    title = 'Drive S3 di Awan Drive: bucket sebagai drive di Windows dan Ubuntu' if id_ else 'Drives in Awan Drive: S3 buckets as drives on Windows and Ubuntu'
    desc = 'Pasang bucket S3-compatible sebagai drive: stepper lima langkah, tiga cara kerja (stream langsung, stream + cache, mirror offline), dan penyedia seperti Amazon S3, R2, B2, Wasabi, Spaces, MinIO.' if id_ else \
           'Mount S3-compatible buckets as drives: a five-step setup, three modes (direct stream, stream + cache, offline mirror), and providers such as Amazon S3, R2, B2, Wasabi, Spaces, MinIO.'
    page(lang, 'features.html', title, desc, 'daftar-drive', body)

# =====================================================================
# SSH & FTP page
# =====================================================================
def ssh_page(lang):
    id_ = lang == 'id'
    acc = 'ssh'
    hero = sub_hero(lang, acc, 'SSH &amp; FTP',
        'Terminal dan file server,<br>di aplikasi yang sama.' if id_ else 'Terminals and server files,<br>in the same app.',
        'Simpan server sekali, lalu buka terminal atau jendela file ke sana. Daftar host tersinkron dengan <code>~/.ssh/config</code>, mirip Termius tanpa akun dan langganan.' if id_ else
        'Save a server once, then open a terminal or a file window to it. The host list syncs with <code>~/.ssh/config</code>, like Termius without an account or subscription.',
        ['SSH', 'SFTP', 'FTP', 'FTPS', 'Password', 'Private key'],
        'ssh-host', 'Panel SSH &amp; FTP dengan empat host: tiga host SSH dan satu host FTPS, dengan kolom cari' if id_ else 'The SSH &amp; FTP panel with four hosts: three SSH hosts and one FTPS host, with a search box', 1720, 1520)
    tc = toc(acc, [('hosts', 'Host'), ('terminal', 'Terminal'), ('files', 'File' if id_ else 'Files'), ('keys', 'Pintasan' if id_ else 'Shortcuts')], lang)
    fp_id = f'<div class="ill acc-ssh"><div class="ghost-text">$ ssh deploy@web-01\n\n\n\n\n\n\n</div><div class="card"><span class="ci">{ic("shield")}</span><h4>Percayai server ini?</h4><p>203.0.113.10 belum pernah dihubungi dari komputer ini. Bandingkan sidik jarinya dengan milik server.</p><code>SHA256:Wq3nY0b+7cT2kE5vR9aL1xM8dF4hJ6sP0uZ2iO7gN3e</code><div class="acts"><span class="b">Tutup panel</span><span class="b on">Percayai dan hubungkan</span></div></div></div>'
    fp_en = f'<div class="ill acc-ssh"><div class="ghost-text">$ ssh deploy@web-01\n\n\n\n\n\n\n</div><div class="card"><span class="ci">{ic("shield")}</span><h4>Trust this server?</h4><p>203.0.113.10 has never been contacted from this computer. Compare the fingerprint with the server\'s own.</p><code>SHA256:Wq3nY0b+7cT2kE5vR9aL1xM8dF4hJ6sP0uZ2iO7gN3e</code><div class="acts"><span class="b">Close pane</span><span class="b on">Trust and connect</span></div></div></div>'
    body = hero + tc + '  <section id="hosts"><div class="wrap">\n'
    if id_:
        body += feat('ssh', 'Host', 'Satu daftar, tersinkron dengan <code>~/.ssh/config</code>', 'Host yang sudah ada di <code>~/.ssh/config</code> langsung muncul, dan yang Anda tambah atau ubah di aplikasi ditulis balik ke sana. Hanya blok host itu yang disentuh; komentar, <code>Include</code>, dan opsi lain dibiarkan.',
            img(lang, 'ssh-dialog', 'Dialog Tambah host: protokol SSH, alias, alamat, username, dan login dengan private key', 1720, 1600),
            ['Login dengan password atau private key (PEM, OpenSSH, PuTTY <code>.ppk</code>)', 'Salinan asli disimpan sebagai <code>~/.ssh/config.awan-drive.bak</code> sebelum perubahan pertama', 'Impor dan ekspor file berformat ssh config', 'Server banyak? Ketik di kolom cari, atau tekan <kbd>Ctrl+F</kbd>'])
    else:
        body += feat('ssh', 'Hosts', 'One list, synced with <code>~/.ssh/config</code>', 'Hosts already in <code>~/.ssh/config</code> show up right away, and the ones you add or change in the app are written back. Only that host block is touched; comments, <code>Include</code>, and other options are left alone.',
            img(lang, 'ssh-dialog', 'The Add host dialog: SSH protocol, alias, address, username, and login with a private key', 1720, 1600),
            ['Log in with a password or a private key (PEM, OpenSSH, PuTTY <code>.ppk</code>)', 'The original is saved as <code>~/.ssh/config.awan-drive.bak</code> before the first change', 'Import and export ssh config files', 'Lots of servers? Type in the search box, or press <kbd>Ctrl+F</kbd>'])
    body += '  </div></section>\n  <section id="terminal" class="soft"><div class="wrap">\n'
    if id_:
        body += feat('ssh', 'Terminal', 'Tab dan split seperti Terminator', 'Semua sesi ada di satu jendela, masing-masing di tab. Bagi panel atas-bawah atau kiri-kanan, lalu pilih isinya: host yang sama, host lain, atau terminal lokal.',
            img(lang, 'terminal-split', 'Jendela terminal dengan dua tab; tab pertama dibagi tiga panel dan menu pilihan isi panel baru terbuka', 2000, 1120, dark=True),
            ['Terminal lokal: shell bawaan di Ubuntu, <code>cmd</code> di Windows', 'Koneksi putus? Panel tetap ada dan Enter membukanya lagi', 'Ukuran teks diingat untuk semua panel'], flip=True)
        body += feat('ssh', 'Keamanan', 'Kunci server dicek', 'Saat pertama terhubung, sidik jari kunci server ditampilkan untuk Anda bandingkan dan setujui. Bila kemudian kuncinya berubah, koneksi ditolak sampai Anda memutuskan.', fp_id,
            ['Kunci yang disetujui disimpan per host dan port', 'Password, passphrase, dan isi key tidak pernah ditulis ke file aplikasi'])
    else:
        body += feat('ssh', 'Terminal', 'Tabs and splits like Terminator', 'Every session lives in one window, each in a tab. Split a pane top-bottom or left-right, then choose what goes in it: the same host, another host, or a local terminal.',
            img(lang, 'terminal-split', 'Terminal window with two tabs; the first tab is split into three panes and the menu for the new pane is open', 2000, 1120, dark=True),
            ['Local terminal: your shell on Ubuntu, <code>cmd</code> on Windows', 'Connection lost? The pane stays, and Enter opens it again', 'Text size is remembered for every pane'], flip=True)
        body += feat('ssh', 'Security', 'Server keys checked', 'On the first connection, the server key fingerprint is shown for you to compare and accept. If the key changes later, the connection is refused until you decide.', fp_en,
            ['Accepted keys are kept per host and port', 'Passwords, passphrases, and key contents are never written to app files'])
    body += '  </div></section>\n'
    fimg = f'<div class="shot-frame dark" style="margin-top: 34px"><img src="{shot(lang, "files")}" alt="{"Jendela file dua panel lewat SFTP dengan transfer tiga item sedang berjalan" if id_ else "Two-pane file window over SFTP with a three-item transfer running"}" width="2000" height="1240" loading="lazy"></div>'
    if id_:
        body += f'''  <section id="files" class="acc-files">
    <div class="wrap">
      <div class="sec-head"><p class="eyebrow"><i></i>File lewat SFTP, FTP, FTPS</p><h2>Pindahkan file seperti di file manager</h2>
      <p class="sub">Tombol <b>File</b> di tiap host membuka jendela dua panel: komputer ini di kiri, server di kanan, dan antrean transfer di bawah. Host SSH dibuka lewat SFTP; host FTP dan FTPS ditambahkan lewat pilihan <b>Protokol</b> di dialog host.</p></div>
      {fimg}
'''
        body += feat('files', 'Transfer', 'Seret, klik dua kali, atau Unggah/Unduh', 'Folder disalin beserta isinya, dan app bertanya dulu sebelum menimpa nama yang sudah ada. Transfer bisa dihentikan; file yang setengah tersalin dihapus.',
            f'<div class="ill acc-files"><div class="card"><span class="ci">{ic("shield")}</span><h4>Percayai sertifikat ini?</h4><p>Sertifikat <b>ftp.example.com</b> tidak dijamin otoritas publik (misalnya self-signed). Bandingkan sidik jarinya sebelum lanjut.</p><code>SHA256:9f:3c:a1:0e:77:4b:d2:58:c6:1a:ee:05:b9:4f:62:d0</code><div class="acts"><span class="b">Batal</span><span class="b on">Percayai dan hubungkan</span></div></div></div>',
            ['Ganti nama, hapus, folder baru, salin lokasi, dan <b>Izin</b> (chmod) dari menu klik kanan', 'FTP memakai koneksi terpisah untuk tiap transfer, jadi menjelajah tetap jalan', 'FTPS memakai TLS explicit; sertifikat self-signed ditanyakan dulu dengan sidik jarinya', 'FTP biasa tidak terenkripsi, dan diberi tanda di daftar host'])
    else:
        body += f'''  <section id="files" class="acc-files">
    <div class="wrap">
      <div class="sec-head"><p class="eyebrow"><i></i>Files over SFTP, FTP, FTPS</p><h2>Move files like in a file manager</h2>
      <p class="sub">The <b>Files</b> button on each host opens a two-pane window: this computer on the left, the server on the right, and the transfer queue below. SSH hosts open over SFTP; add FTP and FTPS hosts with the <b>Protocol</b> choice in the host dialog.</p></div>
      {fimg}
'''
        body += feat('files', 'Transfers', 'Drag, double-click, or Upload/Download', 'Folders are copied with everything in them, and the app asks before replacing a name that exists. Transfers can be stopped; half-copied files are removed.',
            f'<div class="ill acc-files"><div class="card"><span class="ci">{ic("shield")}</span><h4>Trust this certificate?</h4><p>The certificate of <b>ftp.example.com</b> is not vouched for by a public authority (it may be self-signed). Compare its fingerprint before going on.</p><code>SHA256:9f:3c:a1:0e:77:4b:d2:58:c6:1a:ee:05:b9:4f:62:d0</code><div class="acts"><span class="b">Cancel</span><span class="b on">Trust and connect</span></div></div></div>',
            ['Rename, delete, new folder, copy path, and <b>Permissions</b> (chmod) from the right-click menu', 'FTP uses a separate connection for each transfer, so browsing keeps working', 'FTPS uses explicit TLS; a self-signed certificate is shown with its fingerprint first', 'Plain FTP is not encrypted, and is marked in the host list'])
    body += '    </div>\n  </section>\n'
    if id_:
        cols = [('Terminal', [(['Ctrl', 'Shift', 'T'], 'Tab lokal baru'), (['Ctrl', 'Shift', 'O'], 'Bagi atas-bawah'), (['Ctrl', 'Shift', 'E'], 'Bagi kiri-kanan'), (['Ctrl', 'Shift', 'W'], 'Tutup panel'), (['Alt', '←↑↓→'], 'Pindah panel'), (['Ctrl', 'PgUp/PgDn'], 'Pindah tab'), (['Ctrl', '+ − 0'], 'Ukuran teks'), (['Ctrl', 'Shift', 'C / V'], 'Salin / tempel'), (['Ctrl', 'Shift', 'Q'], 'Tutup jendela terminal')]),
                ('Jendela file', [(['Enter'], 'Buka / salin'), (['Backspace'], 'Naik folder'), (['F2'], 'Ganti nama'), (['F5'], 'Muat ulang'), (['Ctrl', 'A'], 'Pilih semua'), (['Ctrl', 'L'], 'Lokasi folder'), (['Tab'], 'Pindah panel')]),
                ('Host dan split', [(['Ctrl', 'F'], 'Cari host'), (['Esc'], 'Kosongkan pencarian'), (['↑', '↓'], 'Pilih isi panel baru saat split'), (['Enter'], 'Sama seperti panel ini')])]
        kh, ks = 'Kerja cepat dengan keyboard', 'Pintasan terminal mengikuti Terminator, jadi terasa familier bila Anda sudah terbiasa.'
    else:
        cols = [('Terminal', [(['Ctrl', 'Shift', 'T'], 'New local tab'), (['Ctrl', 'Shift', 'O'], 'Split top-bottom'), (['Ctrl', 'Shift', 'E'], 'Split left-right'), (['Ctrl', 'Shift', 'W'], 'Close pane'), (['Alt', '←↑↓→'], 'Move between panes'), (['Ctrl', 'PgUp/PgDn'], 'Switch tabs'), (['Ctrl', '+ − 0'], 'Text size'), (['Ctrl', 'Shift', 'C / V'], 'Copy / paste'), (['Ctrl', 'Shift', 'Q'], 'Close the terminal window')]),
                ('File window', [(['Enter'], 'Open / copy'), (['Backspace'], 'Up a folder'), (['F2'], 'Rename'), (['F5'], 'Reload'), (['Ctrl', 'A'], 'Select all'), (['Ctrl', 'L'], 'Folder path'), (['Tab'], 'Switch panes')]),
                ('Hosts and splits', [(['Ctrl', 'F'], 'Search hosts'), (['Esc'], 'Clear the search'), (['↑', '↓'], 'Choose the new pane when splitting'), (['Enter'], 'Same as this pane')])]
        kh, ks = 'Fast with the keyboard', 'Terminal shortcuts follow Terminator, so they feel familiar if you already use it.'
    kc = ''.join(f'<div><h4>{h}</h4>{kb(rows)}</div>' for h, rows in cols)
    body += f'''  <section id="keys" class="soft acc-ssh">
    <div class="wrap">
      <div class="sec-head"><h2>{kh}</h2><p class="sub">{ks}</p></div>
      <div class="kb-cols">{kc}</div>
    </div>
  </section>
'''
    t = T[lang]['pillars']
    body += nexts(lang, [t[0], t[3]])
    title = 'SSH &amp; FTP di Awan Drive: terminal SSH, SFTP, FTP, dan FTPS' if id_ else 'SSH &amp; FTP in Awan Drive: SSH terminals, SFTP, FTP, and FTPS'
    desc = 'Simpan server SSH tersinkron dengan ~/.ssh/config, buka terminal dalam tab dan panel split, dan pindahkan file lewat SFTP, FTP, atau FTPS di jendela dua panel.' if id_ else \
           'Save SSH servers synced with ~/.ssh/config, open terminals in tabs and split panes, and move files over SFTP, FTP, or FTPS in a two-pane window.'
    page(lang, 'ssh.html', title, desc, 'terminal-split', body)

# =====================================================================
# Database page
# =====================================================================
def db_page(lang):
    id_ = lang == 'id'
    acc = 'db'
    hero = sub_hero(lang, acc, 'Database',
        'Ubah data dengan tenang.<br>Commit saat sudah yakin.' if id_ else 'Change data calmly.<br>Commit when you are sure.',
        'Ubah data, rancang tabel, jalankan SQL, lalu impor, ekspor, atau dump. Untuk MariaDB, MySQL, PostgreSQL, dan SQLite, dengan mode aman yang menunggu Commit Anda.' if id_ else
        'Edit data, design tables, run SQL, then import, export, or dump. For MariaDB, MySQL, PostgreSQL, and SQLite, with a safe mode that waits for your Commit.',
        ['MariaDB', 'MySQL', 'PostgreSQL', 'SQLite', 'Tunnel SSH' if id_ else 'SSH tunnel', 'TLS'],
        'db', 'Jendela database: tabel barang di MariaDB dengan satu perubahan menunggu Commit' if id_ else 'Database window: the barang table in MariaDB with one change waiting for Commit', 2000, 1240)
    tc = toc(acc, [('connections', 'Koneksi' if id_ else 'Connections'), ('safe', 'Mode aman' if id_ else 'Safe mode'), ('tables', 'Data'), ('design', 'Desain' if id_ else 'Design'), ('relations', 'Relasi' if id_ else 'Relations'), ('sql', 'SQL'), ('move', 'Impor &amp; dump' if id_ else 'Import &amp; dump'), ('keys', 'Pintasan' if id_ else 'Shortcuts')], lang)
    if id_:
        txs = [('begin', 'BEGIN', 'otomatis'), ('pend', "UPDATE barang SET harga = 15750", 'menunggu'), ('pend', "DELETE FROM barang WHERE id = 24", 'menunggu')]
        txe = '<div class="tx-end"><span class="no">Rollback</span><span class="ok">Commit</span></div>'
    else:
        txs = [('begin', 'BEGIN', 'automatic'), ('pend', "UPDATE barang SET harga = 15750", 'pending'), ('pend', "DELETE FROM barang WHERE id = 24", 'pending')]
        txe = '<div class="tx-end"><span class="no">Rollback</span><span class="ok">Commit</span></div>'
    tx = '<div class="ill acc-db"><div class="tx">' + ''.join(f'<div class="tx-row {c}"><span class="dot"></span>{a}<small>{b}</small></div>' for c, a, b in txs) + txe + '</div></div>'
    body = hero + tc + '  <section id="connections"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'Koneksi', 'Langsung, atau lewat host SSH yang sudah ada', 'Bagian <b>Database</b> menyimpan koneksi: server, port, user, database awal, dan enkripsi TLS. <b>Tes koneksi</b> mencoba menghubungkan sebelum disimpan.',
            img(lang, 'db-list', 'Bagian Database dengan tiga koneksi: MariaDB, PostgreSQL lewat db-staging, dan file SQLite', 1720, 1200),
            ['Lewat SSH: pilih host tersimpan, app meneruskan koneksi lewat SSH dengan pemeriksaan kunci yang sama', 'Password di penyimpanan kunci sistem', 'SQLite cukup memilih file di komputer ini', 'Kolom cari dan <kbd>Ctrl+F</kbd> untuk daftar yang panjang'])
    else:
        body += feat(acc, 'Connections', 'Direct, or through an SSH host you already have', 'The <b>Database</b> section keeps your connections: server, port, user, starting database, and TLS. <b>Test connection</b> tries to connect before saving.',
            img(lang, 'db-list', 'The Database section with three connections: MariaDB, PostgreSQL through db-staging, and an SQLite file', 1720, 1200),
            ['Through SSH: pick a saved host, and the app forwards the connection over SSH with the same key checks', 'Passwords in the system keychain', 'For SQLite, just pick a file on this computer', 'A search box and <kbd>Ctrl+F</kbd> for long lists'])
    body += '  </div></section>\n  <section id="safe" class="soft"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'Mode aman', 'Tidak ada yang final sampai Commit', 'Mode aman menyala di setiap jendela baru. Setiap perubahan, dari tabel maupun SQL, berjalan di dalam transaksi dan belum tersimpan sampai Anda menekan <b>Commit</b> di bar atas. <b>Rollback</b> membatalkan semuanya.', tx,
            ['Perubahan yang gagal dibatalkan sendiri tanpa merusak transaksinya', 'Menutup jendela atau keluar dengan perubahan tertunda, atau saat impor dan dump masih berjalan, akan ditanyakan dulu', 'MariaDB langsung menyimpan <code>CREATE</code>, <code>ALTER</code>, <code>DROP</code>; app bertanya dulu sebelum menjalankannya', 'Membuat atau menghapus database dan membuat ulang tabel SQLite juga langsung tersimpan, dan app mengatakannya dulu', 'PostgreSQL dan SQLite bisa me-rollback perubahan struktur lainnya'], flip=True)
    else:
        body += feat(acc, 'Safe mode', 'Nothing is final until Commit', 'Safe mode is on in every new window. Every change, from a table or from SQL, runs inside a transaction and is not saved until you press <b>Commit</b> in the top bar. <b>Rollback</b> undoes it all.', tx,
            ['A change that fails is undone by itself without breaking the transaction', 'Closing the window or quitting asks first when changes are pending, or an import or dump is still running', 'MariaDB saves <code>CREATE</code>, <code>ALTER</code>, <code>DROP</code> at once; the app asks before running them', 'Creating or dropping a database and rebuilding an SQLite table are saved at once too, and the app says so first', 'PostgreSQL and SQLite can roll back other schema changes'], flip=True)
    body += '  </div></section>\n  <section id="tables"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'Data', 'Ubah baris langsung di tabel', 'Tab <b>Data</b> menampilkan 100 baris per halaman: urutkan dengan klik judul kolom, saring dengan kondisi <code>WHERE</code>. Tab <b>Struktur</b> dan <b>SQL</b> menampilkan kolom, indeks, dan perintah pembuatnya.',
            img(lang, 'db', 'Tab Data tabel barang dengan kolom id, nama, harga, dan foto', 2000, 1240, dark=True),
            ['Klik dua kali sel untuk mengubahnya; klik kanan untuk NULL atau formulir baris', '<b>Tambah baris</b> dan <b>Hapus</b> untuk baris yang dipilih', 'Baris ditemukan lewat primary key; nilai selalu dikirim sebagai parameter', 'Tempel baris dari spreadsheet, atau isi satu kolom di banyak baris sekaligus', 'Simpan nilai biner ke file, atau isi dari file'])
    else:
        body += feat(acc, 'Data', 'Edit rows right in the table', 'The <b>Data</b> tab shows 100 rows per page: sort by clicking a column header, filter with a <code>WHERE</code> condition. The <b>Structure</b> and <b>SQL</b> tabs show its columns, indexes, and the statement that creates it.',
            img(lang, 'db', 'The Data tab of the barang table with id, nama, harga, and foto columns', 2000, 1240, dark=True),
            ['Double-click a cell to edit it; right-click for NULL or the row form', '<b>Add row</b> and <b>Delete</b> for the selected rows', 'Rows are found by their primary key; values are always sent as parameters', 'Paste rows from a spreadsheet, or set one column in many rows at once', 'Save binary values to a file, or load them from one'])
    body += '  </div></section>\n  <section id="design" class="soft"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'Desain', 'Buat dan ubah tabel tanpa menghafal SQL', 'Desainer tabel mengatur kolom, indeks, foreign key, dan check. SQL yang akan dijalankan selalu ditampilkan dulu, jadi Anda tahu persis apa yang berubah.',
            img(lang, 'db-design', 'Desainer tabel barang: lima kolom dengan tipe, null, bawaan, nomor otomatis, dan komentar', 2000, 1240, dark=True),
            ['Buat, ubah, dan hapus database; ganti nama, duplikat, kosongkan, dan hapus tabel', 'View, fungsi, prosedur, trigger, event, dan sequence dibuat dan diubah sebagai SQL', 'Opsi dan status objek tetap setelah diubah: trigger yang nonaktif, misalnya, tetap nonaktif', 'User dan hak akses untuk MariaDB, MySQL, dan PostgreSQL'], flip=True)
    else:
        body += feat(acc, 'Design', 'Create and change tables without memorising SQL', 'The table designer covers columns, indexes, foreign keys, and checks. The SQL it is about to run is always shown first, so you know exactly what changes.',
            img(lang, 'db-design', 'The designer for the barang table: five columns with type, null, default, auto number, and comment', 2000, 1240, dark=True),
            ['Create, edit, and drop databases; rename, duplicate, empty, and drop tables', 'Views, functions, procedures, triggers, events, and sequences, created and edited as SQL', 'An edited object keeps its options and state: a disabled trigger, for example, stays disabled', 'Users and privileges for MariaDB, MySQL, and PostgreSQL'], flip=True)
    body += '  </div></section>\n  <section id="relations"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'Relasi', 'Lihat bagaimana tabel saling terhubung', 'Diagram menggambar tabel dan foreign key-nya. Geser, perbesar, dan klik dua kali sebuah tabel untuk membukanya.',
            img(lang, 'db-diagram', 'Diagram empat tabel: pembelian merujuk barang dan pelanggan, barang merujuk pemasok', 2000, 1240, dark=True),
            ['Klik kanan sel untuk membuka baris yang dirujuk, atau baris tabel lain yang merujuk ke sini', '<b>Saring…</b> menyusun syarat per kolom tanpa menulis SQL'])
    else:
        body += feat(acc, 'Relations', 'See how the tables connect', 'The diagram draws the tables and their foreign keys. Drag, zoom, and double-click a table to open it.',
            img(lang, 'db-diagram', 'A diagram of four tables: pembelian refers to barang and pelanggan, barang refers to pemasok', 2000, 1240, dark=True),
            ['Right-click a cell to open the row it refers to, or the rows elsewhere that refer to it', '<b>Filter…</b> builds a condition per column without writing SQL'])
    body += '  </div></section>\n  <section id="sql" class="soft"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'SQL', 'Query di tab sendiri', 'Buka tab SQL dengan tombol + atau <kbd>Ctrl+T</kbd>. <kbd>Ctrl+Enter</kbd> menjalankan perintah di kursor atau yang dipilih, <kbd>Ctrl+Shift+Enter</kbd> semuanya.',
            img(lang, 'db-query', 'Tab SQL dengan query COUNT dan hasilnya satu baris', 2000, 1240, dark=True),
            ['Tiap hasil tampil sebagai tabel (maksimal 1000 baris) atau jumlah baris yang terpengaruh', 'Pewarnaan SQL, cari dan ganti, serta pelengkap nama tabel dan kolom', 'Hentikan query yang terlalu lama, lihat rencananya dengan Explain, rapikan SQL-nya', 'Query tersimpan dan riwayat per koneksi; riwayat bisa dimatikan', 'Lihat proses di server dan hentikan query yang mengganggu', 'Waktu eksekusi dan status transaksi di bar bawah'], flip=True)
    else:
        body += feat(acc, 'SQL', 'Queries in their own tab', 'Open a SQL tab with the + button or <kbd>Ctrl+T</kbd>. <kbd>Ctrl+Enter</kbd> runs the statement at the cursor or the selection, <kbd>Ctrl+Shift+Enter</kbd> runs everything.',
            img(lang, 'db-query', 'A SQL tab with a COUNT query and its one-row result', 2000, 1240, dark=True),
            ['Each result shows as a table (up to 1000 rows) or the number of affected rows', 'SQL colours, find and replace, and completion of table and column names', 'Stop a query that takes too long, see its plan with Explain, format the SQL', 'Saved queries and history per connection; the history can be turned off', 'See what the server is doing and stop a query that gets in the way', 'Run time and transaction state in the bottom bar'], flip=True)
    body += '  </div></section>\n  <section id="move"><div class="wrap">\n'
    if id_:
        body += feat(acc, 'Impor &amp; dump', 'Data masuk dan keluar tanpa alat tambahan', 'Ekspor tabel atau hasil query, impor CSV, dan salin seluruh database lewat satu file SQL. Tidak perlu memasang <code>mysqldump</code> atau <code>pg_dump</code>.',
            img(lang, 'db-export', 'Dialog ekspor tabel barang dengan pilihan format CSV, JSON, atau SQL', 2000, 1240, dark=True),
            ['Ekspor semua baris ke CSV, JSON, atau SQL <code>INSERT</code>, mengikuti saringan dan urutannya', 'Impor CSV dengan pratinjau dan pemetaan kolom: semua baris masuk atau tidak sama sekali', 'Dump database beserta view, fungsi, dan trigger; user dan hak akses tidak ikut', 'Jalankan file <code>.sql</code> sebesar apa pun. Perubahannya langsung tersimpan, jadi app meminta persetujuan dulu', 'Kemajuannya terlihat dan bisa dihentikan'])
    else:
        body += feat(acc, 'Import &amp; dump', 'Data in and out, no extra tools', 'Export a table or a query result, import CSV, and copy a whole database through one SQL file. No need to install <code>mysqldump</code> or <code>pg_dump</code>.',
            img(lang, 'db-export', 'The export dialog of the barang table with a choice of CSV, JSON, or SQL', 2000, 1240, dark=True),
            ['Export every row to CSV, JSON, or SQL <code>INSERT</code>, with the filter and order applied', 'Import CSV with a preview and column mapping: all rows go in, or none', 'Dump a database with its views, functions, and triggers; users and privileges are not included', 'Run <code>.sql</code> files of any size. Their changes are saved at once, so the app asks for your agreement first', 'Progress is shown, and you can stop it'])
    body += '  </div></section>\n'
    if id_:
        rows = [(['Ctrl', 'Enter'], 'Jalankan perintah di kursor'), (['Ctrl', 'Shift', 'Enter'], 'Jalankan semua'), (['Ctrl', 'T'], 'Query SQL baru'), (['Ctrl', 'W'], 'Tutup tab'), (['F5'], 'Muat ulang tab'), (['Enter', 'Esc'], 'Simpan / batal mengubah sel'), (['Delete'], 'Hapus baris yang dipilih')]
        kh = 'Pintasan jendela database'
    else:
        rows = [(['Ctrl', 'Enter'], 'Run the statement at the cursor'), (['Ctrl', 'Shift', 'Enter'], 'Run everything'), (['Ctrl', 'T'], 'New SQL query'), (['Ctrl', 'W'], 'Close tab'), (['F5'], 'Reload tab'), (['Enter', 'Esc'], 'Save / cancel a cell edit'), (['Delete'], 'Delete the selected rows')]
        kh = 'Database window shortcuts'
    body += f'''  <section id="keys" class="soft acc-db">
    <div class="wrap" style="max-width: 760px">
      <h2>{kh}</h2>
      {kb(rows)}
    </div>
  </section>
'''
    t = T[lang]['pillars']
    body += nexts(lang, [t[0], t[1]])
    title = 'Database di Awan Drive: MariaDB, MySQL, PostgreSQL, dan SQLite dengan mode aman' if id_ else 'Databases in Awan Drive: MariaDB, MySQL, PostgreSQL, and SQLite with safe mode'
    desc = 'Klien database di Awan Drive: ubah data, rancang tabel, jalankan SQL, impor CSV, dan dump database, langsung atau lewat host SSH. Mode aman menahan setiap perubahan sampai Commit.' if id_ else \
           'The database client in Awan Drive: edit data, design tables, run SQL, import CSV, and dump databases, directly or through an SSH host. Safe mode holds every change until Commit.'
    page(lang, 'db.html', title, desc, 'db', body)

for lang in ('id', 'en'):
    home(lang); drive_page(lang); ssh_page(lang); db_page(lang)
print('built')
