"""Local, pipe-only resolver for the YouMP3 desktop player."""
import json
import os
import sys
import threading
from concurrent.futures import ThreadPoolExecutor

from yt_dlp.extractor.soundcloud import SoundcloudBaseIE


class YouMP3AudioIE(SoundcloudBaseIE):
    IE_NAME = 'yoump3:audio'
    _VALID_URL = r'yoump3-audio:stdio$'

    def _extract_thumbnails(self, info):
        return []

    def _real_extract(self, url):
        if os.environ.get('YOUMP3_PLAYER_WORKER') != '1':
            raise ValueError('This extractor only runs as a player subprocess')
        lock = threading.Lock()
        choices = {}

        def emit(**message):
            with lock:
                sys.stdout.buffer.write((json.dumps(message, ensure_ascii=True) + '\n').encode())
                sys.stdout.buffer.flush()

        def resolve(key, query):
            try:
                result = self._call_api(self._API_V2_BASE + 'search/tracks', str(key),
                                        query={'q': query, 'limit': 8}, headers=self._HEADERS)
                items = []
                for item in result.get('collection') or []:
                    if not item.get('streamable') or item.get('policy') in ('BLOCK', 'SNIP'):
                        continue
                    audio = [t for t in (item.get('media') or {}).get('transcodings', [])
                             if (t.get('format') or {}).get('protocol') == 'hls'
                             and t.get('preset', '').startswith('aac_') and not t.get('snipped')]
                    if audio:
                        items.append(dict(item, downloadable=False, media={'transcodings': audio[:1]}))
                if not items:
                    raise ValueError('No full tracks')
                event = threading.Event()
                choices[key] = [event, -1]
                emit(id=key, matches=[dict(title=i.get('title'), artist=(i.get('publisher_metadata') or {}).get('artist')
                                           or (i.get('user') or {}).get('username'),
                                           duration_sec=(i.get('duration') or 0) / 1000) for i in items])
                if not event.wait(5):
                    raise TimeoutError()
                index = choices[key][1]
                if not 0 <= index < len(items):
                    return
                item = items[index]
                info = self._extract_info_dict(item)
                stream = next(f for f in info['formats'] if f.get('container') == 'm4a_dash'
                              and 'preview' not in f.get('format_id', ''))
                emit(id=key, stream_url=stream['url'], page_url=item['permalink_url'], video_id=str(item['id']))
            except Exception as error:
                emit(id=key, error=type(error).__name__)
            finally:
                choices.pop(key, None)

        with ThreadPoolExecutor(max_workers=4) as pool:
            emit(ready=True)
            for line in sys.stdin.buffer:
                message = json.loads(line)
                key = message['id']
                if 'query' in message:
                    pool.submit(resolve, key, message['query'])
                elif key in choices:
                    choice = choices.get(key)
                    if choice:
                        choice[1] = message['index']
                        choice[0].set()
        return self.playlist_result([], 'player')
