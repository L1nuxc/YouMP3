// Customizable Hotkeys Manager for YouMP3 (persisted in localStorage['custom-hotkeys']).

export const HOTKEY_STORAGE_KEY = 'custom-hotkeys';

export const HOTKEY_ACTIONS = [
  { id: 'playPause', label: 'Воспроизведение / пауза', defaultBinding: 'Space' },
  { id: 'seekForward', label: 'Перемотка вперёд', defaultBinding: 'ArrowRight' },
  { id: 'seekBack', label: 'Перемотка назад', defaultBinding: 'ArrowLeft' },
  { id: 'nextTrack', label: 'Следующий трек', defaultBinding: 'KeyN' },
  { id: 'prevTrack', label: 'Предыдущий трек', defaultBinding: 'KeyP' },
  { id: 'volumeUp', label: 'Громкость +5%', defaultBinding: 'ArrowUp' },
  { id: 'volumeDown', label: 'Громкость −5%', defaultBinding: 'ArrowDown' },
  { id: 'mute', label: 'Включить / выключить звук', defaultBinding: 'KeyM' },
  { id: 'quickSearch', label: 'Быстрый поиск', defaultBinding: 'Ctrl+KeyK' },
  { id: 'toggleFullscreen', label: 'Полноэкранный плеер', defaultBinding: 'KeyF' },
];

export const DEFAULT_HOTKEYS = Object.freeze(
  Object.fromEntries(HOTKEY_ACTIONS.map((a) => [a.id, a.defaultBinding])),
);

const MODIFIER_CODES = new Set([
  'ControlLeft',
  'ControlRight',
  'ShiftLeft',
  'ShiftRight',
  'AltLeft',
  'AltRight',
  'MetaLeft',
  'MetaRight',
]);

const RESERVED_BINDINGS = new Set([
  'Escape',
  'Tab',
  'Enter',
  'Alt+ArrowLeft',
  'Alt+ArrowRight',
  'Ctrl+Equal',
  'Ctrl+Minus',
  'Ctrl+Digit0',
]);

export function normalizeBinding(raw) {
  if (!raw || typeof raw !== 'string') return '';
  const parts = raw
    .split('+')
    .map((p) => p.trim())
    .filter(Boolean);
  if (!parts.length) return '';
  let ctrl = false;
  let alt = false;
  let shift = false;
  let code = '';
  for (const part of parts) {
    const low = part.toLowerCase();
    if (low === 'ctrl' || low === 'control' || low === 'meta' || low === 'cmd') ctrl = true;
    else if (low === 'alt') alt = true;
    else if (low === 'shift') shift = true;
    else code = part;
  }
  if (!code || MODIFIER_CODES.has(code)) return '';
  const out = [];
  if (ctrl) out.push('Ctrl');
  if (alt) out.push('Alt');
  if (shift) out.push('Shift');
  out.push(code);
  return out.join('+');
}

export function eventToBinding(event) {
  if (!event || !event.code || MODIFIER_CODES.has(event.code)) return '';
  const out = [];
  if (event.ctrlKey || event.metaKey) out.push('Ctrl');
  if (event.altKey) out.push('Alt');
  if (event.shiftKey) out.push('Shift');
  out.push(event.code);
  return out.join('+');
}

export function formatBinding(binding) {
  const norm = normalizeBinding(binding);
  if (!norm) return 'Не назначено';
  const mapCode = (c) => {
    if (c === 'Space') return 'Пробел';
    if (c === 'ArrowRight') return '→';
    if (c === 'ArrowLeft') return '←';
    if (c === 'ArrowUp') return '↑';
    if (c === 'ArrowDown') return '↓';
    if (c === 'Backquote') return '~';
    if (c === 'BracketLeft') return '[';
    if (c === 'BracketRight') return ']';
    if (c === 'Minus') return '-';
    if (c === 'Equal') return '=';
    if (c === 'Period') return '.';
    if (c === 'Comma') return ',';
    if (c === 'Slash') return '/';
    if (c.startsWith('Key') && c.length === 4) return c.slice(3);
    if (c.startsWith('Digit') && c.length === 6) return c.slice(5);
    return c;
  };
  return norm
    .split('+')
    .map((p) => (p === 'Ctrl' || p === 'Alt' || p === 'Shift' ? p : mapCode(p)))
    .join(' + ');
}

export function isReservedBinding(binding) {
  return RESERVED_BINDINGS.has(normalizeBinding(binding));
}

export function loadHotkeys(storage = typeof localStorage !== 'undefined' ? localStorage : null) {
  const result = { ...DEFAULT_HOTKEYS };
  if (!storage) return result;
  try {
    const raw = JSON.parse(storage.getItem(HOTKEY_STORAGE_KEY) || 'null');
    if (raw && typeof raw === 'object') {
      for (const action of HOTKEY_ACTIONS) {
        if (typeof raw[action.id] === 'string') {
          const norm = normalizeBinding(raw[action.id]);
          if (norm && !isReservedBinding(norm)) {
            result[action.id] = norm;
          }
        }
      }
    }
  } catch {}
  return result;
}

export function saveHotkeys(
  map,
  storage = typeof localStorage !== 'undefined' ? localStorage : null,
) {
  const clean = {};
  for (const action of HOTKEY_ACTIONS) {
    const norm = normalizeBinding(map?.[action.id] || action.defaultBinding);
    clean[action.id] = norm || action.defaultBinding;
  }
  if (storage) {
    try {
      storage.setItem(HOTKEY_STORAGE_KEY, JSON.stringify(clean));
    } catch {}
  }
  return clean;
}

export function findHotkeyConflict(map, actionId, binding) {
  const norm = normalizeBinding(binding);
  if (!norm) return null;
  for (const action of HOTKEY_ACTIONS) {
    if (action.id === actionId) continue;
    if (normalizeBinding(map?.[action.id]) === norm) {
      return action;
    }
  }
  return null;
}

export function matchHotkeyAction(event, map) {
  const binding = eventToBinding(event);
  if (!binding) return null;
  for (const action of HOTKEY_ACTIONS) {
    if (normalizeBinding(map?.[action.id]) === binding) {
      return action.id;
    }
  }
  return null;
}
