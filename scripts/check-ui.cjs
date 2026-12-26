const { app, BrowserWindow } = require('electron');
const fs = require('node:fs/promises'),
  path = require('node:path'),
  { pathToFileURL } = require('node:url'),
  { execFileSync } = require('node:child_process');
app.disableHardwareAcceleration();
require('node:fs').mkdirSync(path.resolve('build/ui-profile-v1'), { recursive: true });
app.setPath('userData', path.resolve('build/ui-profile-v1'));
app.on('window-all-closed', () => {});
const delay = (ms) => new Promise((r) => setTimeout(r, ms));
app.whenReady().then(async () => {
  let backend,
    w,
    phase = 'setup';
  const logs = [];
  try {
    const root = path.resolve('build/ui-data-v1');
    await fs.mkdir(root, { recursive: true });
    const ffmpeg = path.resolve('tools/ffmpeg.exe'),
      jobs = [];
    for (let i = 0; i < 6; i++) {
      const id = '44444444-4444-4444-4444-' + String(i + 1).padStart(12, '0'),
        dir = path.join(root, id);
      await fs.mkdir(dir, { recursive: true });
      const file = path.join(dir, 'audio.mp3');
      execFileSync(
        ffmpeg,
        [
          '-v',
          'error',
          '-y',
          '-f',
          'lavfi',
          '-i',
          'sine=frequency=' + (220 + i * 80) + ':duration=12',
          '-c:a',
          'libmp3lame',
          file,
        ],
        { windowsHide: true },
      );
      jobs.push({
        id,
        title:
          i === 0
            ? '[FREE] Очень длинное название трека + experimental type beat "9223372036854775806" (prod. by @test-fixture)'
            : 'Тестовая запись ' + (i + 1),
        artist: i === 1 ? 'Очень длинное имя исполнителя без сокращения' : 'Локальный файл',
        track: 'Тестовая запись ' + (i + 1),
        format: 'mp3',
        quality: '192',
        file: 'audio.mp3',
        size: (await fs.stat(file)).size,
        status: 'done',
        duration: 12,
        service: i % 2 ? 'soundcloud' : 'youtube',
        favorite: i === 0,
        created: 100 - i,
        descriptionAnalysis: { source: 'description', bpm: 120 + i * 5, key: 'C', scale: 'minor' },
        tags: i === 0 ? ['пример'] : [],
      });
    }
    await fs.writeFile(path.join(root, 'library.json'), JSON.stringify(jobs));
    await fs.writeFile(
      path.join(root, 'preferences.json'),
      JSON.stringify({
        'intro-complete': 'true',
        'app-mode': 'studio',
        'mode-chosen': 'true',
        'library-view': '"grid"',
        volume: '0.65',
        'seek-step': '5',
      }),
    );
    process.env.PORT = '0';
    process.env.YOUMP3_DOWNLOADS = root;
    process.env.FFMPEG_PATH = ffmpeg;
    process.env.YTDLP_PATH = path.resolve('tools/yt-dlp.exe');
    backend = await import(pathToFileURL(path.resolve('server.mjs')).href);
    const port = await backend.listening;
    w = new BrowserWindow({
      show: false,
      width: 1440,
      height: 960,
      frame: false,
      webPreferences: {
        sandbox: true,
        contextIsolation: true,
        backgroundThrottling: false,
        offscreen: true,
      },
    });
    w.setContentSize(1440, 960);
    w.webContents.on('console-message', (event) => {
      if (event.level === 'error' && String(event.sourceId).includes('127.0.0.1'))
        logs.push(event.message);
    });
    w.webContents.on('render-process-gone', (_e, d) => logs.push('Renderer exited: ' + d.reason));
    w.webContents.session.webRequest.onBeforeRequest(
      { urls: ['*://*.youtube-nocookie.com/*', '*://w.soundcloud.com/*'] },
      (_d, callback) => callback({ cancel: true }),
    );
    await w.loadURL('http://127.0.0.1:' + port);
    const run = (fn) => w.webContents.executeJavaScript('(' + fn.toString() + ')()');
    phase = 'load';
    await run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      for (let i = 0; i < 160 && document.querySelector('#count').textContent !== '6'; i++)
        await wait(50);
      if (document.querySelector('#count').textContent !== '6')
        throw Error('Library failed to load');
      localStorage.setItem('intro-complete', 'true');
      document.querySelector('.intro-dialog')?.close();
    });
    phase = 'library';
    await run(async () => {
      const assert = (v, m) => {
          if (!v) throw Error(m);
        },
        wait = (ms) => new Promise((r) => setTimeout(r, ms));
      document.querySelector('[data-page=library]').click();
      await wait(200);
      assert(document.querySelectorAll('.track-tile').length === 6, 'six tracks');
      document.querySelector('.tile-title').click();
      assert(
        document.querySelector('#track-inspector').textContent.includes('Изменить данные'),
        'visible actions',
      );
      assert(!document.querySelector('.mini-wave'), 'small trim editor removed');
      assert(
        document.querySelector('.metric-source').textContent.includes('Из описания'),
        'analysis source',
      );
      document.querySelector('[aria-label="Исправить BPM / ключ"]').click();
      assert(document.querySelector('#correction-dialog').open, 'correction dialog');
      // Verify custom select trigger synced with value & popup positioned near trigger inside dialog
      const keyTrigger = document
        .querySelector('#correct-key')
        .parentElement.querySelector('.select-trigger');
      assert(
        keyTrigger.textContent.trim() === document.querySelector('#correct-key').value,
        'correction select trigger synced',
      );
      keyTrigger.click();
      const keyPopup = document.querySelector('.select-popup');
      assert(keyPopup, 'dialog select popup opened');
      const trigRect = keyTrigger.getBoundingClientRect(),
        popRect = keyPopup.getBoundingClientRect();
      assert(
        Math.abs(popRect.left - trigRect.left) < 40 &&
          Math.abs(popRect.top - trigRect.bottom) < 280,
        'dialog select popup aligned to trigger',
      );
      document.querySelector('#correct-close').click();
      [...document.querySelectorAll('.visible-track-actions button')]
        .find((b) => b.textContent === 'Изменить данные')
        .click();
      assert(document.querySelector('#metadata-dialog').open, 'metadata dialog');
      document.querySelector('#meta-close').click();
      document.querySelector('[aria-label=Список]').click();
      assert(document.querySelector('#jobs').classList.contains('view-list'), 'list view');
      document.querySelector('[aria-label=Таблица]').click();
      assert(document.querySelector('#jobs').classList.contains('view-table'), 'table view');
      document.querySelector('[aria-label=Обложки]').click();
      document.querySelector('.track-select').click();
      assert(!document.querySelector('.bulk-actions').hidden, 'bulk actions');
      document.querySelector('[aria-label="Снять выделение"]').click();
      document.querySelector('.tile-cover').click();
      for (let i = 0; i < 100 && document.querySelector('#audio').readyState < 1; i++)
        await wait(50);
      assert(document.querySelector('#audio').src.includes('/api/stream/'), 'real audio');
      assert(
        Number.isFinite(document.querySelector('#audio').duration),
        'playback metadata loaded',
      );
      document.querySelector('#audio').pause();
      document.querySelector('#audio').currentTime = 1;
      document.body.focus();
      const before = document.querySelector('#audio').currentTime;
      document.body.dispatchEvent(
        new KeyboardEvent('keydown', { code: 'ArrowRight', key: 'ArrowRight', bubbles: true }),
      );
      assert(
        document.querySelector('#audio').currentTime >= before + 4,
        'seek hotkey ' +
          JSON.stringify({
            before,
            after: document.querySelector('#audio').currentTime,
            duration: document.querySelector('#audio').duration,
            dialogs: [...document.querySelectorAll('dialog[open]')].map((d) => d.id),
            page: document.querySelector('main > section:not([hidden])')?.id,
          }),
      );
      assert(
        getComputedStyle(document.querySelector('.tile-title')).outlineStyle === 'none',
        'no focus outline',
      );
      const audio = document.querySelector('#audio'),
        volume = document.querySelector('.volume-control');
      audio.volume = 0.4;
      volume.dispatchEvent(new WheelEvent('wheel', { deltaY: -100, cancelable: true }));
      assert(Math.abs(audio.volume - 0.45) < 0.001, 'volume wheel up');
      audio.volume = 0.99;
      volume.dispatchEvent(new WheelEvent('wheel', { deltaY: -100, cancelable: true }));
      assert(audio.volume === 1, 'volume wheel clamps upper bound');
      audio.volume = 0.01;
      volume.dispatchEvent(new WheelEvent('wheel', { deltaY: 100, cancelable: true }));
      assert(audio.volume === 0, 'volume wheel clamps lower bound');
      document.querySelector('#mute').click();
      assert(audio.volume > 0 && !audio.muted, 'mute button restores sound after zero volume');
      audio.volume = 0.65;
      assert(
        document.querySelector('[aria-label="Перемешивание"] use').getAttribute('href') ===
          '/lucide.svg#shuffle',
        'official shuffle icon',
      );
      const playRect = document.querySelector('.transport-play').getBoundingClientRect();
      assert(
        Math.abs(playRect.width - playRect.height) < 1 && playRect.width >= 34,
        'play-pause button is circular',
      );
      assert(
        document.querySelector('.view-switch button.active'),
        'active library view button highlighted',
      );
      for (const selector of ['#ym-player-bar', '#context-panel']) {
        const color = getComputedStyle(document.querySelector(selector))
          .backgroundColor.match(/\d+/g)
          .map(Number);
        assert(color[0] === color[1] && color[1] === color[2], 'neutral background ' + selector);
      }
    });
    await delay(200);
    await fs.writeFile(
      path.resolve('build/design-library.png'),
      (await w.webContents.capturePage()).toPNG(),
    );
    phase = 'dropdown';
    await run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      document.querySelector('[data-page=download]').click();
      if (document.querySelector('#message').textContent)
        throw Error(
          'Unexpected download status error: ' + document.querySelector('#message').textContent,
        );
      const wavBtn = [...document.querySelectorAll('#formats button')].find(
        (b) => b.textContent === 'WAV',
      );
      wavBtn.click();
      await wait(60);
      const pill = document.querySelector('#formats .liquid-chip-pill');
      if (!pill || !pill.isConnected || pill.getBoundingClientRect().width < 20)
        throw Error('Format capsule pill disappeared after switching format');
      const select = document
        .querySelector('#quality')
        .parentElement.querySelector('.select-trigger');
      select.click();
      if (!document.querySelector('.select-popup')) throw Error('Custom dropdown missing');
      const option = document.querySelector('.select-option');
      option.click();
      document.querySelector('#url').value = 'https://soundcloud.com/example/track';
      document.querySelector('#url').dispatchEvent(new Event('input'));
      if (document.body.dataset.service !== 'soundcloud') throw Error('Source detection');
      document.querySelector('[data-service=youtube]').click();
      if (document.body.dataset.service !== 'youtube')
        throw Error('Could not switch back to YouTube after SoundCloud auto-detect');
      document.querySelector('[data-service=soundcloud]').click();
      if (!document.querySelector('#url').value.includes('soundcloud')) throw Error('Draft lost');
    });
    await delay(150);
    await fs.writeFile(
      path.resolve('build/design-download.png'),
      (await w.webContents.capturePage()).toPNG(),
    );
    phase = 'trim';
    await run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      document.querySelector('[data-page=library]').click();
      document.querySelector('.tile-title').click();
      [...document.querySelectorAll('.visible-track-actions button')]
        .find((b) => b.textContent === 'Обрезать трек')
        .click();
      for (
        let n = 0;
        n < 80 && !document.querySelector('#trim-wave-status').textContent.includes('Тяните');
        n++
      )
        await wait(50);
      if (!document.querySelector('#trim-dialog').open || !document.querySelector('#trim-fade-in'))
        throw Error('Trim editor/fades missing');
      // Verify 2-decimal trim values pass HTML5 constraint validation
      document.querySelector('#trim-start').value = '1.23';
      document.querySelector('#trim-end').value = '5.67';
      if (!document.querySelector('#trim-form').checkValidity())
        throw Error('Trim form failed HTML5 validity with 2-decimal timestamps');
      document.querySelector('[data-close=trim-dialog]').click();
    });
    phase = 'delete';
    await run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      document.querySelector('[data-page=library]').click();
      document.querySelector('.tile-title').click();
      [...document.querySelectorAll('.visible-track-actions button')]
        .find((b) => b.textContent === 'Удалить из библиотеки')
        .click();
      for (let n = 0; n < 100 && !document.querySelector('.undo-toast'); n++) await wait(50);
      if (document.querySelectorAll('.track-tile').length !== 5)
        throw Error('Trash did not remove track');
      document.querySelector('.undo-toast button').click();
      for (let n = 0; n < 100 && document.querySelectorAll('.track-tile').length !== 6; n++)
        await wait(50);
      if (document.querySelectorAll('.track-tile').length !== 6)
        throw Error('Undo did not restore');
      if (document.querySelector('#library-message').textContent)
        throw Error('False playback error after stopping a track');
    });
    phase = 'online-controls';
    await run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms)),
        assert = (v, m) => {
          if (!v) throw Error(m);
        };
      const originalFetch = window.fetch,
        events = {
          READY: 'ready',
          PLAY: 'play',
          PAUSE: 'pause',
          PLAY_PROGRESS: 'progress',
          ERROR: 'error',
          FINISH: 'finish',
        };
      const factory = () => {
        const handlers = {},
          w = {
            volume: 65,
            position: 0,
            bind: (name, fn) => {
              handlers[name] = fn;
              if (name === 'ready') setTimeout(fn, 20);
            },
            setVolume: (v) => (w.volume = v),
            getVolume: (fn) => fn(w.volume),
            getDuration: (fn) => fn(120000),
            getPosition: (fn) => fn(w.position),
            seekTo: (v) => (w.position = v),
            pause: () => handlers.pause?.(),
            play: () => handlers.play?.(),
            toggle: () => handlers.play?.(),
          };
        window.__qaWidget = w;
        return w;
      };
      factory.Events = events;
      window.SC = { Widget: factory };
      const items = [1, 2].map((i) => ({
        id: 'qa' + i,
        url: 'https://soundcloud.com/test-fixture/track-' + i,
        title:
          'Тестовый результат ' +
          i +
          ' — Очень длинное название SoundCloud track / experimental + producer + collaboration '.repeat(
            3,
          ),
        artist: 'Тест поиска ' + 'Очень длинное имя исполнителя '.repeat(4),
        service: 'soundcloud',
        duration: 120,
        views: 0,
      }));
      window.fetch = async (url, options) =>
        url === '/api/search'
          ? new Response(JSON.stringify({ id: 'qa' }))
          : url === '/api/search/qa'
            ? new Response(JSON.stringify({ status: 'done', items }))
            : originalFetch(url, options);
      document.querySelector('[data-page=discover]').click();
      document.querySelector('[data-search-source=soundcloud]').click();
      document.querySelector('#discover-query').value = 'test';
      document.querySelector('#discover-form').requestSubmit();
      for (let n = 0; n < 80 && document.querySelectorAll('.result-visual').length !== 2; n++)
        await wait(50);
      assert(document.querySelectorAll('.result-visual').length === 2, 'search result flow');
      document.querySelector('.result-visual').click();
      for (
        let n = 0;
        n < 80 &&
        (!document.querySelector('[aria-label="Громкость SoundCloud"]') ||
          document.querySelector('[aria-label="Громкость SoundCloud"]').disabled);
        n++
      )
        await wait(50);
      const volume = document.querySelector('[aria-label="Громкость SoundCloud"]');
      assert(volume && !volume.disabled, 'SoundCloud controls ready');
      volume.value = 0.27;
      volume.dispatchEvent(new Event('input'));
      assert(Math.abs(window.__qaWidget.volume - 27) < 0.1, 'widget volume');
      assert(
        document.querySelector('#player-favorite').disabled,
        'online favorite cannot edit a local track',
      );
      document.body.dispatchEvent(
        new KeyboardEvent('keydown', { key: 'ArrowUp', code: 'ArrowUp', bubbles: true }),
      );
      assert(Math.abs(window.__qaWidget.volume - 32) < 0.1, 'online volume hotkey');
      document
        .querySelector('.online-volume')
        .dispatchEvent(new WheelEvent('wheel', { deltaY: 100, cancelable: true }));
      assert(Math.abs(window.__qaWidget.volume - 27) < 0.1, 'online wheel volume');
      assert(
        document.querySelector('.online-volume output').textContent === '27%',
        'online volume label synchronized',
      );
      const result = document.querySelector('.search-card');
      assert(
        result.querySelector('.result-body').getBoundingClientRect().right <=
          result.querySelector('.result-actions').getBoundingClientRect().left,
        'SoundCloud text/action overlap',
      );
      for (const p of ['.online-heading', '.online-bottom', '.online-volume']) {
        const n = document.querySelector(p);
        assert(n.scrollWidth <= n.clientWidth + 1, 'SoundCloud overflow ' + p);
      }
      document.querySelector('#seek').value = 10;
      document.querySelector('#seek').dispatchEvent(new Event('input'));
      assert(window.__qaWidget.position === 10000, 'online seek');
      window.fetch = originalFetch;
    });
    await delay(400);
    await fs.writeFile(
      path.resolve('build/design-soundcloud.png'),
      (await w.webContents.capturePage()).toPNG(),
    );
    await run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms)),
        assert = (v, m) => {
          if (!v) throw Error(m);
        };
      document.querySelector('#online-close').click();
      assert(
        !document.querySelector('#player-title').textContent.includes('Тестовый результат'),
        'online close restores local player',
      );
      window.__qaDownloads = 0;
      let update = {
        status: 'available',
        version: '1.0.0',
        next: '1.0.1',
        message: 'Скачать обновление?',
      };
      window.desktop = {
        updateState: async () => update,
        checkUpdate: async () => update,
        downloadUpdate: async () => {
          window.__qaDownloads++;
          update = { ...update, status: 'ready', message: 'Готово к установке' };
          return update;
        },
        installUpdate: async () => ({ ok: true }),
      };
      for (let n = 0; n < 100 && document.querySelector('.update-notice').hidden; n++)
        await wait(50);
      assert(!document.querySelector('.update-notice').hidden, 'startup update notice');
      assert(window.__qaDownloads === 0, 'no automatic download');
      document.querySelector('.update-notice .primary').click();
      await wait(100);
      assert(window.__qaDownloads === 1, 'explicit update download');
      document.querySelector('.update-notice [aria-label="Позже"]').click();
    });
    phase = 'settings';
    await run(() => document.querySelector('[data-page=settings]').click());
    await delay(450);
    await fs.writeFile(
      path.resolve('build/design-settings.png'),
      (await w.webContents.capturePage()).toPNG(),
    );
    for (const width of [1440, 1360, 1000, 760]) {
      phase = 'width-' + width;
      w.setContentSize(width, 800);
      await run(() => document.querySelector('[data-page=library]').click());
      await delay(150);
      await run(() => {
        if (document.documentElement.scrollWidth > innerWidth) throw Error('Horizontal overflow');
        if (innerWidth <= 820) {
          const sb = document.querySelector('.sidebar').getBoundingClientRect();
          const ws = document.querySelector('#workspace').getBoundingClientRect();
          if (sb.width > 80) throw Error('Sidebar did not collapse at narrow width: ' + sb.width);
          if (ws.width < innerWidth - 120)
            throw Error('Workspace crushed at narrow width: ' + ws.width);
        }
      });
      for (const view of ['Список', 'Таблица']) {
        await run(() => document.querySelector('[aria-label="Список"]').click());
        if (view === 'Таблица')
          await run(() => document.querySelector('[aria-label="Таблица"]').click());
        await delay(400);
        await run(() => {
          const assert = (v, m) => {
              if (!v) throw Error(m);
            },
            root = document.querySelector('#jobs');
          if (root.classList.contains('view-list')) {
            assert(!root.querySelector('table'), 'list is not a table');
            for (const row of root.querySelectorAll('.library-row')) {
              const boxes = [...row.children].map((n) => n.getBoundingClientRect());
              assert(
                Math.abs(row.getBoundingClientRect().width - root.clientWidth) < 2,
                'list row full width',
              );
              for (let i = 1; i < boxes.length; i++)
                assert(boxes[i].left >= boxes[i - 1].right, 'list columns overlap');
              const title = row.querySelector('.tile-title'),
                by = row.querySelector('.track-artist');
              assert(
                title.getBoundingClientRect().bottom <= by.getBoundingClientRect().top,
                'title and artist overlap',
              );
              assert(
                title.clientWidth < title.scrollWidth || title.clientWidth > 0,
                'title visible',
              );
            }
          } else {
            assert(root.querySelectorAll('thead th').length === 8, 'table headings');
            for (const row of root.querySelectorAll('tbody tr')) {
              const cells = [...row.children].map((n) => n.getBoundingClientRect());
              for (let i = 1; i < cells.length; i++)
                assert(cells[i].left >= cells[i - 1].right - 1, 'table cells overlap');
              const art = row.querySelector('.tile-cover').getBoundingClientRect(),
                title = row.querySelector('.tile-title').getBoundingClientRect();
              assert(
                title.left >= art.right && title.right <= cells[1].right,
                'table title contained',
              );
            }
            assert(
              document.documentElement.scrollWidth <= innerWidth,
              'table scroll stays within library',
            );
          }
          const player = document.querySelector('#ym-player-bar'),
            sections = [...player.children]
              .filter((n) => n.tagName !== 'AUDIO')
              .map((n) => n.getBoundingClientRect());
          assert(player.clientHeight >= 60 && player.clientHeight <= 92, 'compact player');
          assert(
            sections[0].right <= sections[1].left && sections[1].right <= sections[2].left,
            'player sections overlap',
          );
        });
        await fs.writeFile(
          path.resolve(
            'build/design-' + width + '-' + (view === 'Список' ? 'list' : 'table') + '.png',
          ),
          (await w.webContents.capturePage()).toPNG(),
        );
      }
      await run(() => {
        const search = document.querySelector('#search');
        search.value = 'Тестовая запись 6';
        search.dispatchEvent(new Event('input'));
        document.querySelector('[aria-label="Список"]').click();
        const rows = document.querySelectorAll('.library-row');
        if (
          rows.length !== 1 ||
          Math.abs(
            rows[0].getBoundingClientRect().width - document.querySelector('#jobs').clientWidth,
          ) > 2
        )
          throw Error('Single SoundCloud row shrinks');
        search.value = '';
        search.dispatchEvent(new Event('input'));
        document.querySelector('[data-page=settings]').click();
        const actions = [...document.querySelectorAll('.settings-actions')];
        for (const group of actions) {
          const buttons = [...group.children].map((n) => n.getBoundingClientRect());
          for (let i = 1; i < buttons.length; i++) {
            const a = buttons[i - 1],
              b = buttons[i];
            if (!(b.left >= a.right + 6 || b.top >= a.bottom + 6))
              throw Error('Settings buttons touch');
          }
        }
        document.querySelector('[data-page=library]').click();
      });
      await fs.writeFile(
        path.resolve('build/design-' + width + '.png'),
        (await w.webContents.capturePage()).toPNG(),
      );
    }
    phase = 'listener-playback';
    await run(async () => {
      const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
      const assert = (ok, message) => {
        if (!ok) throw Error(message);
      };
      const get = (selector) => document.querySelector(selector);
      const originalFetch = window.fetch;
      const local = (await (await originalFetch('/api/jobs')).json()).find(
        (job) => job.status === 'done' && !job.deletedAt,
      );
      const track = {
        id: 'dz:999990001',
        source: 'deezer',
        title: 'Тест каталога',
        artist: 'Исполнитель',
        artist_id: 1,
        contributors: [
          { id: 1, name: 'Исполнитель' },
          { id: 3, name: 'Участник' },
        ],
        album_id: 2,
        album: 'Альбом',
        duration_sec: 12,
        cover_url: '/logo.svg',
        source_url: 'https://www.deezer.com/track/999990001',
        stream_url: '/api/stream/' + local.id,
      };
      let offline = true;
      const albumRequests = [];
      let holdDownload;
      let waiting = false;
      window.fetch = async (url, opts) => {
        if (offline && String(url).startsWith('/api/catalog/search?'))
          return new Response('', { status: 503 });
        if (String(url).startsWith('/api/catalog/search?'))
          return Response.json({
            tracks: [
              track,
              { ...track, id: 'dz:999990002', title: 'Второй' },
              { ...track, id: 'dz:999990003', title: 'Третий' },
            ],
          });
        if (String(url).startsWith('/api/music/sources/')) {
          if (opts?.method === 'POST') return Response.json({ ok: true });
          return Response.json({
            candidates: [{ title: 'Другая запись', artist: 'Артист', duration_sec: 12 }],
          });
        }
        if (url === '/api/catalog/home?genre=0')
          return Response.json({
            genreId: 0,
            genres: [
              { id: 0, name: 'Всё' },
              { id: 132, name: 'Поп' },
            ],
            tracks: [track],
            playlists: [{ id: 500, title: 'Топ дня', creator: 'Редакция', nb_tracks: 1 }],
            albums: [{ id: 2, title: track.album, artist: track.artist }],
            artists: [{ id: 1, name: track.artist }],
          });
        if (url === '/api/catalog/playlist/500')
          return Response.json({
            playlist: { id: 500, title: 'Топ дня', creator: 'Редакция', nb_tracks: 1 },
            tracks: [track],
          });
        if (url === '/api/catalog/artist/1')
          return Response.json({
            artist: { id: 1, name: track.artist },
            topTracks: [track],
            albums: [{ id: 2, title: track.album, artist: track.artist }],
          });
        if (url === '/api/catalog/album/2')
          return Response.json({
            album: { id: 2, title: track.album, artist: track.artist },
            tracks: [
              track,
              { ...track, id: 'dz:999990002', title: 'Второй' },
              { ...track, id: 'dz:999990003', title: 'Третий' },
            ],
          });
        if (String(url).startsWith('/api/music/download/')) {
          const { track: entry } = JSON.parse(opts.body);
          albumRequests.push({ id: entry.id, mode: opts.headers.get('X-YouMP3-Mode') });
          if (waiting)
            await new Promise((resolve) => {
              holdDownload = resolve;
            });
          if (albumRequests.length === 2)
            return Response.json({ error: 'Нет источника' }, { status: 404 });
          return Response.json({ id: entry.id, duplicate: albumRequests.length === 3 });
        }
        if (url === '/api/music/prepare') return Response.json({ ok: true });
        return originalFetch(url, opts);
      };
      get('[data-page=discover]').click();
      get('[data-search-source=catalog]').click();
      const deviceInput = get('#catalog-search-input');
      deviceInput.value = 'Тестовая запись';
      deviceInput.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      await wait(150);
      assert(
        get('#device-matches [data-play-track]') && get('[data-retry-catalog]'),
        'local tracks survive catalogue failure',
      );
      get('#sidebar-create-playlist').click();
      const studioPanel = get('.playlist-name-panel');
      const studioTitle = studioPanel.querySelector('input');
      studioTitle.value = 'Офлайн-подборка';
      studioTitle.dispatchEvent(new Event('input'));
      studioPanel.querySelector('[type=submit]').click();
      for (let i = 0; i < 80 && !get('#playlist-quick-find'); i++) await wait(50);
      const studioSearch = get('#playlist-quick-find');
      studioSearch.value = 'Тестовая запись';
      studioSearch.dispatchEvent(new Event('input'));
      const localAdd = get('#playlist-quick-results [data-quick-add]');
      assert(
        localAdd && !localAdd.dataset.quickAdd.startsWith('dz:'),
        'device results before network',
      );
      localAdd.click();
      for (let i = 0; i < 80 && !get('#playlist-tracks-box .music-track-row'); i++) await wait(50);
      await wait(350);
      assert(
        get('#playlist-tracks-box .music-track-row')?.dataset.trackId ===
          localAdd.dataset.quickAdd &&
          localAdd.disabled &&
          studioSearch.isConnected,
        'offline playlist addition survives failed catalogue',
      );
      get('[data-page=discover]').click();
      offline = false;
      get('[data-retry-catalog]').click();
      await wait(150);
      assert(
        get('#device-matches') && get('#catalog-results-body [data-play-track]'),
        'retry restores catalogue alongside local songs',
      );
      get('#set-mode-listener').click();
      assert(!get('#device-matches'), 'studio device matches cleared on profile change');
      get('[data-page=discover]').click();
      get('[data-search-source=catalog]').click();
      const input = get('#catalog-search-input');
      input.value = 'Тест каталога';
      input.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      await wait(350);
      const row = get('#catalog-results-body .music-track-row');
      assert(row && row.offsetHeight <= 60 && row.offsetHeight >= 42, 'compact track height');
      assert(
        !get('#toggle-context-panel').offsetWidth && !get('.source-switcher').offsetWidth,
        'single queue and unified listener search',
      );
      assert(row.querySelectorAll('[data-open-artist]').length === 2, 'clickable credits');
      const art = row.querySelector('.music-track-cover img');
      art.dispatchEvent(new Event('error'));
      assert(
        row.querySelector('.music-track-cover > .icon') && row.querySelector('.cover-overlay'),
        'failed artwork retains usable play overlay',
      );
      row.querySelector('[data-play-track]').click();
      const audio = get('#audio');
      for (let i = 0; i < 100 && (audio.paused || audio.currentTime < 0.15); i++) await wait(50);
      assert(
        !audio.paused && audio.currentTime >= 0.15 && audio.src.includes(local.id),
        'catalog audio survives play event',
      );
      get('.transport-play').click();
      await wait(80);
      assert(audio.paused, 'pause from player bar');
      get('.transport-play').click();
      await wait(180);
      assert(!audio.paused, 'resume from player bar');
      get('[data-track-more="dz:999990003"]').click();
      get('#song-actions [data-action=enqueue-next]').click();
      get('.player-extras [data-action=queue]').click();
      await wait(400);
      const cover = get('#playback-queue .compact-track-cover');
      assert(
        cover && cover.offsetWidth === 35 && cover.offsetHeight === 35,
        'queue thumbnail size',
      );
      cover.dispatchEvent(new Event('error'));
      const fallbackArt = get('#playback-queue .compact-track-cover.art-placeholder');
      assert(
        fallbackArt?.offsetWidth === 35 && fallbackArt.offsetHeight === 35,
        'queue placeholder preserves size',
      );
      const pendingTitles = () =>
        [...document.querySelectorAll('#playback-queue .queue-panel-list strong')]
          .map((n) => n.textContent)
          .join(',');
      assert(pendingTitles() === 'Третий,Второй', 'switch the next song from its menu');
      const position = audio.currentTime;
      get('#playback-queue [data-action=queue-down]').click();
      assert(pendingTitles() === 'Второй,Третий', 'queue reorder');
      get('#playback-queue [data-action=queue-remove]').click();
      assert(pendingTitles() === 'Третий', 'remove upcoming item');
      get('#playback-queue [data-action=queue-clear]').click();
      assert(!pendingTitles(), 'clear upcoming items only');
      get('#playback-queue [data-action=queue-undo]').click();
      assert(
        pendingTitles() === 'Третий' && !audio.paused && audio.currentTime >= position,
        'undo without restarting',
      );
      get('#playback-queue [data-action=close-queue]').click();
      get('.player-art').click();
      await wait(550);
      assert(
        get('#ym-full-player').open &&
          get('.expanded-cover-frame').offsetWidth > 100 &&
          get('.cover-ripple-canvas'),
        'expanded desktop player with water ripple canvas',
      );
      get('[data-action=collapse-player]').click();
      for (let i = 0; i < 60 && get('#ym-full-player').open; i++) await wait(50);
      assert(!get('#ym-full-player').open, 'collapse expanded player');
      row.querySelector('[data-open-artist]').click();
      await wait(150);
      assert(get('#detail-page h1')?.textContent === track.artist, 'artist header');
      const discographyRail = get('#detail-page .music-rail');
      assert(
        discographyRail && parseFloat(getComputedStyle(discographyRail).paddingTop) >= 4,
        'artist discography rail has top hover headroom',
      );
      // Verify Like button syncs row + player bar + dedicated Favorites page
      const rowLike = get('#detail-page [data-like-id="dz:999990001"]');
      rowLike.click();
      for (let i = 0; i < 60 && !rowLike.classList.contains('liked'); i++) await wait(40);
      assert(
        rowLike.classList.contains('liked') &&
          get('#ym-player-bar .player-like')?.classList.contains('liked'),
        'like button updates both track row and player bar',
      );
      // Verify Open Original button uses desktop.openSource instead of blocked <a target=_blank>
      let openedUrl = '';
      const prevOpenSource = window.desktop?.openSource;
      window.desktop = {
        ...(window.desktop || {}),
        openSource: async (u) => {
          openedUrl = u;
        },
      };
      get('#detail-page [data-track-more="dz:999990001"]').click();
      const origBtn = get('#song-actions [data-action="open-original"]');
      if (origBtn) {
        origBtn.click();
        await wait(50);
        assert(openedUrl.startsWith('https://'), 'open original invokes desktop.openSource');
      }
      if (prevOpenSource) window.desktop.openSource = prevOpenSource;
      // Verify dedicated Favorites page (separate from Library)
      get('[data-page=favorites]').click();
      await wait(150);
      assert(
        !get('#favorites-page').hidden &&
          get('#library-page').hidden &&
          get('#favorites-page [data-track-id="dz:999990001"]'),
        'dedicated favorites page renders liked track',
      );
      // Verify Home page with curated playlists and genre filters
      get('[data-page=home]').click();
      for (let i = 0; i < 60 && !get('#home-page [data-open-catalog-playlist="500"]'); i++)
        await wait(40);
      assert(
        !get('#home-page').hidden &&
          get('.home-wave-hero') &&
          get('.account-widget-pill') &&
          get('#home-page [data-open-catalog-playlist="500"]') &&
          get('#home-page [data-home-genre="132"]'),
        'home page renders My Wave, account widget, curated playlists and genres',
      );
      // Return to Artist -> Album for existing album download assertions
      get('[data-page=discover]').click();
      await wait(80);
      get('#catalog-results-body [data-open-artist="1"]').click();
      await wait(150);
      get('#detail-page [data-open-album]').click();
      await wait(150);
      assert(get('#detail-page h1')?.textContent === track.album, 'album header');
      const albumButton = get('#detail-download-album');
      const summary = get('#album-download-status');
      albumButton.click();
      await wait(120);
      assert(
        albumRequests.length === 3 &&
          summary.textContent.includes('ошибок 1') &&
          summary.textContent.includes('уже есть 1') &&
          summary.textContent.includes('Нет источника'),
        'partial album download',
      );
      albumButton.click();
      await wait(100);
      assert(
        albumRequests.length === 4 &&
          albumRequests[3].id === albumRequests[1].id &&
          !summary.textContent.includes('ошибок'),
        'retry only failed tracks',
      );
      waiting = true;
      albumButton.click();
      albumButton.click();
      holdDownload();
      await wait(100);
      assert(
        albumRequests.length === 5 &&
          summary.textContent.includes('Остановлено') &&
          albumRequests.every((entry) => entry.mode === 'listener'),
        'cancel remaining requests, fixed profile',
      );
      waiting = false;
      get('#detail-back').click();
      assert(get('#detail-page h1')?.textContent === track.artist, 'album returns to artist');
      get('[data-page=library]').click();
      await wait(150);
      assert(
        get('#listener-library-view').offsetWidth > 0 &&
          !get('#studio-library-view').offsetWidth &&
          !get('.music-library-tabs'),
        'single-page listener library without legacy tab bar',
      );
      for (let i = 0; i < 60 && !get('#listener-library-body time'); i++) await wait(50);
      assert(get('#listener-library-body time'), 'listening date');
      get('#lib-history-pause').click();
      assert(
        localStorage.getItem('history-paused-listener') === 'true' &&
          localStorage.getItem('history-paused-studio') !== 'true',
        'independent history pause',
      );
      get('#lib-history-clear').click();
      get('.history-confirm [data-dismiss]').click();
      await wait(50);
      assert(get('#listener-library-body time'), 'cancel clearing history');
      get('#lib-history-clear').click();
      get('.history-confirm [data-confirm]').click();
      for (let i = 0; i < 60 && get('#listener-library-body time'); i++) await wait(50);
      assert(
        !get('#listener-library-body time') && get('#lib-history-clear').disabled,
        'clear history',
      );
      get('#lib-history-pause').click();
      get('#lib-new-playlist-card').click();
      const panel = get('.playlist-name-panel');
      assert(panel?.matches(':popover-open') && !get('dialog[open]'), 'non-modal playlist editor');
      const name = panel.querySelector('input');
      name.value = 'Тест подборки';
      name.dispatchEvent(new Event('input'));
      panel.querySelector('[type=submit]').click();
      for (let i = 0; i < 60 && !get('#playlist-quick-find'); i++) await wait(50);
      const finder = get('#playlist-quick-find');
      finder.value = 'Тест';
      finder.dispatchEvent(new Event('input'));
      await wait(450);
      for (const id of ['dz:999990002', 'dz:999990003']) {
        const add = get(`[data-quick-add="${id}"]`);
        add.click();
        for (let i = 0; i < 60 && add.textContent !== 'Добавлен'; i++) await wait(50);
        assert(
          add.disabled && add.textContent === 'Добавлен',
          'saved song protected from duplicate clicks',
        );
        add.click();
        assert(finder.isConnected && finder.value === 'Тест', 'playlist search stays open');
      }
      assert(
        document.querySelectorAll('#playlist-tracks-box .music-track-row').length === 2,
        'two songs from one search',
      );
      const playlistOrder = () =>
        [...document.querySelectorAll('#playlist-tracks-box .music-track-row')]
          .map((r) => r.dataset.trackId)
          .join(',');
      get('[data-close-finder]').click();
      assert(
        get('.playlist-finder').hidden &&
          get('#detail-add-pl').getAttribute('aria-expanded') === 'false',
        'collapse playlist finder',
      );
      get('#detail-add-pl').click();
      assert(
        document.activeElement === finder &&
          finder.value === 'Тест' &&
          get('#detail-page .detail-sub').textContent.includes('24 с'),
        'reopen playlist finder with query and duration',
      );
      const beforeOrder = playlistOrder();
      const reverseOrder = beforeOrder.split(',').reverse().join(',');
      get('#playlist-tracks-box [data-play-track]').dispatchEvent(
        new KeyboardEvent('keydown', {
          altKey: true,
          key: 'ArrowDown',
          bubbles: true,
          cancelable: true,
        }),
      );
      for (let i = 0; i < 80 && playlistOrder() !== reverseOrder; i++) await wait(50);
      assert(
        playlistOrder() === reverseOrder && finder.value === 'Тест',
        'playlist keyboard reorder',
      );
      const dragRows = document.querySelectorAll('#playlist-tracks-box .music-track-row');
      const dataTransfer = new DataTransfer();
      for (const type of ['dragstart', 'dragover', 'drop', 'dragend']) {
        const row = dragRows[type === 'dragstart' || type === 'dragend' ? 0 : 1];
        row.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer }));
      }
      for (let i = 0; i < 80 && playlistOrder() !== beforeOrder; i++) await wait(50);
      assert(playlistOrder() === beforeOrder, 'playlist drag and drop reorder');
      get('[data-page=settings]').click();
      const slider = get('#crossfade-setting');
      slider.value = '2.5';
      slider.dispatchEvent(new Event('input'));
      assert(get('#crossfade-label').textContent === '2,5 с', 'half-second transition settings');
      get('#set-mode-studio').click();
      await wait(150);
      assert(
        audio.paused &&
          !audio.getAttribute('src') &&
          get('.player-name-link')?.textContent !== track.title,
        'switching profile isolates playback',
      );
      await window.yoump3FlushPreferences();
      const saved = await (await originalFetch('/api/preferences')).json();
      const listener = JSON.parse(saved['playback-listener']);
      assert(listener.position > 0 && listener.tracks.length === 2, 'queue persisted on disk');
      get('#set-mode-listener').click();
      for (let i = 0; i < 80 && get('.player-name-link')?.textContent !== track.title; i++)
        await wait(50);
      assert(
        get('.player-name-link')?.textContent === track.title &&
          audio.paused &&
          !audio.getAttribute('src'),
        'return to listener without autoplay',
      );
      get('.player-extras [data-action=queue]').click();
      assert(pendingTitles() === 'Третий', 'queue edits restored after mode switch');
      get('#playback-queue [data-action=close-queue]').click();
      const sliderPosition = get('#ym-player-bar [data-seek]');
      const hotkey = (code, target = document.body, ctrlKey = false) =>
        target.dispatchEvent(
          new KeyboardEvent('keydown', {
            code,
            key: code,
            bubbles: true,
            cancelable: true,
            ctrlKey,
          }),
        );
      const oldPosition = sliderPosition.valueAsNumber;
      hotkey('ArrowRight');
      assert(
        Math.abs(sliderPosition.valueAsNumber - oldPosition - 5) < 0.15,
        'catalogue player seek hotkey',
      );
      const volume = get('#ym-player-bar [data-volume]');
      const initialVolume = volume.valueAsNumber;
      hotkey('KeyM');
      assert(volume.valueAsNumber === 0, 'catalogue mute');
      hotkey('KeyM');
      assert(volume.valueAsNumber === initialVolume, 'catalogue unmute');
      hotkey('KeyK', document.body, true);
      assert(
        get('.quick-search-modal')?.open && document.activeElement === get('#quick-search-input'),
        'global Ctrl+K opens floating quick search palette',
      );
      hotkey('KeyM', document.activeElement);
      assert(volume.valueAsNumber === initialVolume, 'typing in search leaves audio alone');
      get('.quick-search-modal').close();
      get('[data-page=discover]').click();
      await wait(80);
      const field = get('#catalog-search-input');
      field.value = 'Тест каталога';
      field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
      for (let i = 0; i < 60 && !get('#catalog-results-body [data-track-more="dz:999990001"]'); i++)
        await wait(50);
      get('#catalog-results-body [data-track-more="dz:999990001"]').click();
      get('#song-actions [data-action=switch-source]').click();
      await wait(100);
      const sourcePanel = get('.source-switcher-panel');
      assert(
        sourcePanel?.matches(':popover-open') &&
          !get('dialog[open]') &&
          sourcePanel.offsetWidth < 410,
        'compact source chooser',
      );
      const sourceTime = sliderPosition.valueAsNumber;
      sourcePanel.querySelector('[data-cand]').click();
      await wait(120);
      assert(
        !get('.source-switcher-panel') &&
          audio.paused &&
          Math.abs(get('#ym-player-bar [data-seek]').valueAsNumber - sourceTime) < 0.15,
        'switch source keeps pause and position',
      );
      const restoredSeek = get('#ym-player-bar [data-seek]');
      restoredSeek.value = '4.5';
      restoredSeek.dispatchEvent(new Event('change', { bubbles: true }));
      await window.yoump3FlushPreferences();
      window.fetch = originalFetch;
    });
    phase = 'cold-session';
    await w.loadURL('about:blank');
    const origin = 'http://127.0.0.1:' + port;
    await w.webContents.session.clearStorageData({ origin, storages: ['localstorage'] });
    await w.loadURL(origin);
    await run(async () => {
      const get = (selector) => document.querySelector(selector);
      for (let i = 0; i < 100 && !get('.player-name-link'); i++)
        await new Promise((resolve) => setTimeout(resolve, 50));
      if (
        get('.player-name-link')?.textContent !== 'Тест каталога' ||
        get('#ym-player-bar [data-seek]')?.valueAsNumber !== 4.5 ||
        !get('#audio').paused
      )
        throw Error(
          'cold session failed ' +
            get('.player-name-link')?.textContent +
            ' ' +
            get('#ym-player-bar [data-seek]')?.value,
        );
      get('.player-extras [data-action=queue]').click();
      if (get('#playback-queue .queue-panel-list strong')?.textContent !== 'Третий')
        throw Error('edited queue was lost on reload');
      get('#playback-queue [data-action=close-queue]').click();
      get('#set-mode-studio').click();
      await window.yoump3FlushPreferences();
    });
    phase = 'audio-transition';
    await run(async () => {
      const { MusicPlayer } = await import('/ym-player-engine.js');
      const tracks = (await (await fetch('/api/jobs')).json())
        .filter((j) => j.status === 'done')
        .slice(0, 2)
        .map((j) => ({ id: j.id, title: j.title, source: 'local', duration_sec: j.duration }));
      const engine = new MusicPlayer({ crossfade: 1.5, volume: 0 });
      const waitFor = async (condition, label) => {
        for (let i = 0; i < 130; i++) {
          if (condition()) return;
          await new Promise((resolve) => setTimeout(resolve, 50));
        }
        throw Error(label);
      };
      try {
        engine.play(tracks[0], tracks);
        await waitFor(
          () => engine.playing && engine.prepared?.audio.readyState >= 3,
          'next audio prepared',
        );
        engine.clearUpcoming();
        if (engine.prepared || !engine.playing) throw Error('stale prepared audio');
        engine.undoQueueEdit();
        await waitFor(() => engine.prepared?.audio.readyState >= 3, 'audio prepared after undo');
        const ready = engine.prepared.audio;
        engine.next();
        await waitFor(() => engine.playing && engine.audio === ready, 'manual skip reuses audio');
        engine.play(tracks[0], tracks);
        await waitFor(() => engine.playing, 'restart');
        engine.audio.currentTime = engine.audio.duration - 3.5;
        await waitFor(() => Boolean(engine.fade), 'overlap started');
        await waitFor(
          () => engine.current.id === tracks[1].id && engine.playing,
          'crossfade committed',
        );
        if (engine.time < 0.6) throw Error('incoming track restarted after overlap');
      } finally {
        engine.reset();
      }
    });
    phase = 'large-library';
    const performanceCheck = await run(async () => {
      const { createMusicPlatformController } = await import('/music-views.js');
      const engine = Object.assign(new EventTarget(), { playing: false, loading: false });
      const jobs = Array.from({ length: 2500 }, (_, i) => ({
        id: 'perf-' + i,
        status: 'done',
        title: 'Track ' + i,
        artist: 'Artist ' + i,
        duration: 135,
        favorite: i % 2 === 0,
      }));
      const root = document.createElement('section');
      root.hidden = true;
      root.innerHTML = '<div id="listener-library-body"></div>';
      document.body.append(root);
      let queueSize;
      const controller = createMusicPlatformController({
        engine,
        getLocalJobs: () => jobs,
        onPlayTrack: (_, queue) => {
          queueSize = queue.length;
        },
      });
      controller.state.mode = 'listener';
      const start = performance.now();
      controller.mountListenerLibrary(root);
      const renderMs = Math.round(performance.now() - start);
      if (
        root.querySelectorAll('.lib-fav-list .music-track-row').length !== 6 ||
        root.querySelectorAll('.lib-saved-list .music-track-row').length !== 12
      )
        throw Error('large library dashboard preview counts mismatch');
      root.querySelector('.lib-fav-list [data-play-track]').click();
      if (queueSize !== 1250) throw Error('favorites preview truncated the playback queue');
      root.querySelector('.lib-saved-list [data-play-track]').click();
      if (queueSize !== 2500) throw Error('saved preview truncated the playback queue');
      engine.current = { id: 'perf-1' };
      engine.playing = true;
      engine.dispatchEvent(new Event('change'));
      const original = document.querySelectorAll;
      let scans = 0;
      const before = performance.now();
      try {
        document.querySelectorAll = function (selector) {
          if (selector.includes('music-track-row')) scans++;
          return original.call(this, selector);
        };
        for (let i = 0; i < 100; i++) {
          engine.volume = i / 100;
          engine.dispatchEvent(new Event('change'));
        }
      } finally {
        document.querySelectorAll = original;
      }
      const volumeMs = performance.now() - before;
      if (scans !== 0) throw Error('redundant row scans ' + scans);
      engine.current = { id: 'perf-1' };
      engine.dispatchEvent(new Event('change'));
      if (
        root.querySelectorAll('.is-playing').length !== 1 ||
        root.querySelector('.is-playing').dataset.trackId !== 'perf-1'
      )
        throw Error('stale playback indicator');
      controller.state.libraryQuery = 'Track 2499';
      controller.renderListenerLibrary();
      if (!root.querySelector('[data-track-id="perf-2499"]'))
        throw Error('filter missed last track');
      root.remove();
      return { renderMs, volumeMs, scans, queueSize };
    });
    phase = 'desktop-backup';
    await run(async () => {
      localStorage.setItem('music-crossfade', '3.5');
      await window.yoump3FlushPreferences();
    });
    const backupRoot = await fs.mkdtemp(path.resolve('build/backup-qa-'));
    const copy = await backend.backupTo(backupRoot);
    const removedPlaylist = await run(async () => {
      const headers = { 'X-YouMP3-Mode': 'listener' };
      const library = await (await fetch('/api/music/library', { headers })).json();
      const pl = library.playlists.find(
        (p) => p.title === 'Тест подборки' && p.tracks.length === 2,
      );
      if (!pl) throw Error('missing test playlist');
      const response = await fetch('/api/music/playlists/' + pl.id, { method: 'DELETE', headers });
      if (!response.ok) throw Error('could not remove fixture');
      localStorage.setItem('music-crossfade', '0');
      await window.yoump3FlushPreferences();
      window.yoump3Restoring(true);
      return pl.id;
    });
    const restored = await backend.restoreFrom(copy);
    if (restored.collections !== 1)
      throw Error('unexpected changes during merge ' + restored.collections);
    await w.loadURL('about:blank');
    await w.loadURL(origin);
    const checkRestore = await run(async () => {
      const library = await (
        await fetch('/api/music/library', { headers: { 'X-YouMP3-Mode': 'listener' } })
      ).json();
      return {
        ids: library.playlists.filter((p) => p.tracks.length === 2).map((p) => p.id),
        fade: localStorage.getItem('music-crossfade'),
      };
    });
    if (!checkRestore.ids.includes(removedPlaylist) || checkRestore.fade !== '3.5')
      throw Error('restored preferences or playlist missing');
    if (logs.length) throw Error(logs.join('\n'));
    await fs.writeFile(
      path.resolve('build/designqa-result.json'),
      JSON.stringify(
        {
          ok: true,
          performanceCheck,
          checks: [
            'album queue progress, duplicate response, partial failure, targeted retry and stop',
            'offline Studio playlist addition without catalogue access',
            'playlist order saved by keyboard and drag events, query stays open',
            'history timestamps, mode-specific pause, cancel and confirm clearing history, source switch keeps playback position',
            'backupTo and restoreFrom, deleted playlist recovery, restored preferences survive reload',
            '2500 local songs, 100 volume changes without rescanning the track list',
            'unavailable cover fallback and keyboard playback controls',
            'offline device search, retry and profile isolation, cold start after clearing localStorage',
            'persistent playback sessions, mode isolation, no autoplay after restoring',
            'queue reorder, remove, clear and undo, playlist multi-add with preserved search',
            'two real audio elements, 1.5 s crossfade, manual skip reuses buffered track',
            'mode switching, playlist popover, credits, back navigation and fractional slider',
            'listener catalog playback, pause/resume, queue artwork, expanded player, artist/album and library',
            'library',
            'list/table',
            'long titles, full-width rows and column geometry at 1440/1360/1000/760',
            'neutral chrome and official Lucide icons',
            'local/SoundCloud volume wheel, bounds and unmute',
            'settings button spacing',
            'bulk selection',
            'visible actions',
            'real audio',
            'hotkeys',
            'dropdowns',
            'source detection',
            'drafts',
            'trim/fades',
            'SoundCloud volume and seeking (Widget API contract)',
            'update notice and explicit download',
            'trash/undo',
            'responsive 1440/1000/760',
          ],
          logs,
        },
        null,
        2,
      ),
    );
    w.destroy();
    backend.stopWorkers();
    backend.server.close();
    app.exit(0);
  } catch (e) {
    await fs.writeFile(
      path.resolve('build/designqa-result.json'),
      JSON.stringify({ ok: false, phase, error: String(e.stack), logs }, null, 2),
    );
    w?.destroy();
    backend?.stopWorkers();
    backend?.server.close();
    app.exit(1);
  }
});
