import { interfaceMotion } from './ym-springs.js';
import { iconMarkup } from './icons.js';
import { artworkSize } from './ym-player-engine.js';

const STORAGE_KEY = 'sidebar-collapsed';

function esc(value) {
  return String(value ?? '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

export function mountFloatingSidebar({
  sidebar,
  shell,
  onOpenPlaylist,
  onCreatePlaylist,
  onDropTrackToPlaylist,
}) {
  if (!sidebar || !shell) return { renderPlaylists: () => {}, setCollapsed: () => {} };

  const toggleBtn = sidebar.querySelector('.sidebar-toggle');
  let animations = [];
  const compact = matchMedia('(max-width: 1030px)');
  let narrowCollapsed = true;
  let collapsed = false;
  try {
    collapsed = localStorage.getItem(STORAGE_KEY) === 'true';
  } catch {}

  const isCollapsed = () => (compact.matches ? narrowCollapsed : collapsed);
  function applyState() {
    const collapsed = isCollapsed();
    shell.classList.toggle('sidebar-collapsed', collapsed);
    if (toggleBtn) {
      const label = collapsed ? 'Развернуть меню' : 'Свернуть меню';
      toggleBtn.setAttribute('aria-expanded', String(!collapsed));
      toggleBtn.setAttribute('aria-label', label);
      toggleBtn.title = label;
    }
  }
  applyState();
  compact.addEventListener('change', applyState);

  function toggle() {
    const workspace = shell.querySelector('#workspace');
    const before = workspace?.getBoundingClientRect().left;
    animations.forEach((a) => a.cancel());
    animations = [];
    if (compact.matches) narrowCollapsed = !narrowCollapsed;
    else collapsed = !collapsed;
    applyState();
    try {
      localStorage.setItem(STORAGE_KEY, String(collapsed));
    } catch {}

    if (!interfaceMotion()) return;
    // Commit the new layout once. Animating inherited width reflowed the entire catalogue on every frame.
    const delta = before - workspace?.getBoundingClientRect().left;
    const timing = { duration: 185, easing: 'cubic-bezier(.2,.8,.25,1)' };
    if (delta)
      animations.push(
        workspace.animate(
          [{ transform: 'translateX(' + delta + 'px)' }, { transform: 'none' }],
          timing,
        ),
      );
    if (!isCollapsed())
      animations.push(
        sidebar.animate(
          [
            { clipPath: 'inset(0 138px 0 0 round 24px)' },
            { clipPath: 'inset(0 0 0 0 round 24px)' },
          ],
          timing,
        ),
      );
  }

  toggleBtn?.addEventListener('click', toggle);

  const playlistsList = sidebar.querySelector('#sidebar-playlists-list');
  const createBtn = sidebar.querySelector('#sidebar-create-playlist');
  createBtn?.addEventListener('click', (event) => onCreatePlaylist?.(event.currentTarget));

  function renderPlaylists(playlists = [], activePlaylistId = '') {
    if (!playlistsList) return;
    if (!playlists.length) {
      playlistsList.innerHTML = `<button type="button" class="sidebar-playlist-empty" data-action="create-first-playlist">${iconMarkup('plus')}<span class="sidebar-label">Создать плейлист</span></button>`;
      playlistsList
        .querySelector('[data-action="create-first-playlist"]')
        ?.addEventListener('click', (event) => onCreatePlaylist?.(event.currentTarget));
      return;
    }
    playlistsList.innerHTML = playlists
      .map((pl) => {
        const cover = pl.cover_url || pl.tracks?.[0]?.cover_url || '';
        const active = pl.id === activePlaylistId;
        const count = pl.tracks?.length || 0;
        return `<button type="button" class="sidebar-playlist-item${active ? ' active' : ''}" data-playlist-id="${esc(pl.id)}" title="${esc(pl.title)} (${count})">
          <span class="sidebar-playlist-thumb">${cover ? `<img src="${esc(artworkSize(cover, 56))}" alt="" loading="lazy" referrerpolicy="no-referrer" />` : iconMarkup('list-music')}</span>
          <span class="sidebar-label sidebar-playlist-meta"><strong>${esc(pl.title)}</strong><small>${count}</small></span>
        </button>`;
      })
      .join('');

    for (const btn of playlistsList.querySelectorAll('.sidebar-playlist-item')) {
      const id = btn.dataset.playlistId;
      btn.addEventListener('click', () => onOpenPlaylist?.(id));
      btn.addEventListener('dragover', (event) => {
        if (event.dataTransfer?.types?.includes('application/x-yoump3-track')) {
          event.preventDefault();
          btn.classList.add('drop-target');
        }
      });
      btn.addEventListener('dragleave', () => btn.classList.remove('drop-target'));
      btn.addEventListener('drop', (event) => {
        event.preventDefault();
        btn.classList.remove('drop-target');
        const raw = event.dataTransfer?.getData('application/x-yoump3-track');
        if (!raw) return;
        try {
          const track = JSON.parse(raw);
          onDropTrackToPlaylist?.(id, track);
        } catch {}
      });
    }
  }

  return {
    renderPlaylists,
    setCollapsed(next) {
      if (Boolean(next) !== isCollapsed()) toggle();
    },
    isCollapsed,
  };
}
