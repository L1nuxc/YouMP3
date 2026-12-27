# Схема синхронизации YouMP3 (Firebase Firestore)

Единая схема для **Windows (Electron)** и будущего **Android-приложения (`mobile/`)**.
Аудиофайлы и кеш **не** загружаются в облако — синхронизируются только лёгкие метаданные, списки и предпочтения.

## Принципы

- **Local-First:** SQLite остаётся основной локальной базой. Приложение полностью работает без сети.
- **Google-only Auth:** `Firebase Authentication` (провайдер Google).
- **Изоляция по пользователю:** все данные хранятся строго под `users/{uid}/...`.
- **Last-Write-Wins (LWW):** каждая сущность хранит `updatedAt` (epoch ms). При конфликте побеждает более свежая запись.
- **Tombstones (мягкие удаления):** при удалении элемента пишется `deletedAt` (epoch ms), чтобы удалённый лайк или плейлист не воскресал на других устройствах.
- **Слияние при первом входе:** объединяются записи из локальной БД и облака без потери данных.

## Коллекции

### `users/{uid}/profile/meta`

| Поле | Тип | Описание |
|---|---|---|
| `schemaVersion` | `int` (`1`) | Версия схемы |
| `displayName` | `string` | Имя из Google-аккаунта |
| `email` | `string` | Email |
| `photoURL` | `string` | URL аватара |
| `updatedAt` | `int` | Timestamp ms |
| `lastDevice` | `string` | Например, `desktop-win` / `android` |

### `users/{uid}/favorites/{docId}`

`docId` = `encodeSafeId(trackId)` (замена `:` и `/` на `_`).

- `trackId`, `title`, `artist`, `artistId`, `album`, `albumId`, `durationSec`, `coverUrl`, `source`, `sourceUrl`
- `isFavorite: bool`
- `addedAt: int`, `updatedAt: int`, `deletedAt: int | null`

### `users/{uid}/playlists/{playlistId}`

- `id`, `title`, `description`, `coverUrl`
- `trackIds: string[]` (упорядоченный список ID)
- `tracks: object[]` (лёгкие метаданные каждого трека для отображения на другом устройстве)
- `createdAt: int`, `updatedAt: int`, `deletedAt: int | null`

### `users/{uid}/savedAlbums/{albumId}`

- `albumId: int`, `title`, `artist`, `artistId`, `coverUrl`, `releaseDate`
- `tracks: object[]` (`{ id, title, artist, album, albumId, durationSec, coverUrl, discNumber, trackPosition }`)
- `savedAt: int`, `updatedAt: int`, `deletedAt: int | null`

### `users/{uid}/followedArtists/{artistId}`

- `artistId: int`, `name`, `pictureUrl`
- `followedAt: int`, `updatedAt: int`, `deletedAt: int | null`

### `users/{uid}/dislikes/{docId}`

- `itemKey`, `kind` (`'track' | 'artist'`), `trackId`, `artistId`, `title`, `artist`
- `createdAt: int`, `updatedAt: int`, `deletedAt: int | null`

### `users/{uid}/history/{entryId}`

Скользящее окно последних прослушиваний (до 50 последних записей):
- `trackId`, `title`, `artist`, `artistId`, `album`, `albumId`, `coverUrl`, `durationSec`, `playedAt`, `outcome`

### `users/{uid}/lyricsOffsets/{docId}`

Персональный сдвиг синхронизации текста по каждому треку (LWW по `updatedAt`):
- `trackId: string`
- `offsetMs: int` (`-60000..60000`)
- `updatedAt: int` (epoch ms)
