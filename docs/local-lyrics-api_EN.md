[English](./local-lyrics-api_EN.md) | [中文](./local-lyrics-api.md)

# Local lyrics API

Desktop lyrics, taskbar lyrics, live wallpapers, and similar software can use this read-only interface to read NeriPlayer's current song, playback position, and lyrics on the same computer.

It is compatible with the [SPW Lyrics Local Lyrics API v1](https://github.com/GaBoron/SPW-Lyrics/blob/main/docs/local-lyrics-api.md). Software that already supports that protocol only needs NeriPlayer's port and token. That document defines the fields, position extrapolation, and reconnection rules; this page covers setup and what is specific to NeriPlayer.

## Turning it on

1. Turn on **Settings → Desktop Lyrics → Let other apps read lyrics**. It is off by default.
2. Copy the address and access token from the options that appear, and enter them in the app that should read lyrics.
3. The port defaults to `47832` (SPW Lyrics uses `47831`, so both can run) and can be changed to `1024`–`65535`.

Treat the token like a password: keep it out of bug reports, screenshots, and source code. **Replace token** immediately disconnects software that still uses the old one.

## Reading

| Request | Response |
| --- | --- |
| `GET /v1/current` | One complete snapshot (JSON) |
| `GET /v1/events` | SSE: a complete snapshot first, then changes only |

```bash
curl -N -H "Authorization: Bearer YOUR_TOKEN" http://127.0.0.1:47832/v1/events
```

A `snapshot` event has the same content as `/v1/current` and is sent when the song, lyrics, or offset changes. A `playback` event carries no lyrics and is sent on play, pause, seek, speed changes, or when the position is off by 250 ms or more. The position is not streamed, so clients extrapolate it from `positionMs`, `sampledAtMs`, and `playbackRate`:

```text
position = positionMs + (playing ? (now - sampledAtMs) * playbackRate : 0)
lyric time = position - lyrics.offsetMs
```

Example snapshot:

```json
{
  "protocolVersion": 1,
  "sessionId": "5d29c8a4-4f2d-4d6e-9b7a-0b2f0e9c2c10",
  "revision": 12,
  "trackRevision": 3,
  "active": true,
  "identity": { "sessionId": "5d29c8a4-…", "trackRevision": 3, "trackKey": "c8f1…" },
  "track": {
    "title": "Example", "artist": "Artist A / Artist B", "artists": ["Artist A", "Artist B"],
    "album": "Example album", "durationMs": 215000
  },
  "playback": {
    "state": "playing", "playing": true, "positionMs": 54320, "playbackRate": 1.0,
    "sampledAtMs": 1766566104000
  },
  "lyrics": {
    "available": true, "status": "ready", "updating": false,
    "origin": "host", "source": "netease", "sourceName": "NetEase Cloud Music",
    "format": "lrc", "ttml": "",
    "spl": "[00:01.000]<00:01.000>第<00:01.500>一句[00:03.000]\n[00:01.000]First line",
    "offsetMs": -1000, "trackOffsetMs": 0, "sourceOffsetMs": -1000
  },
  "emittedAtMs": 1766566104000
}
```

## Values in NeriPlayer

- `track` comes from the same data as the system media session (Windows media controls, macOS Now Playing, Linux MPRIS), so the two can be matched by title, artist, and duration. When you change tracks, the media controls show the new one at once. The API keeps reporting the previous track until the new one has loaded.
- `lyrics.spl` is plain LRC, with `<time>` marks for word timing. When there is a pause between two words, an extra mark gives the end of the first one. A line without word timing is written as a single word when a pause follows it or it is the last line, so that its end is known. A translation follows its line with the same line time. Angle brackets in the text are replaced with full-width ones so they can't be mistaken for marks.
- Romanization is not provided, and `lyrics.ttml` is always empty.
- A positive `lyrics.offsetMs` delays the lyrics, the opposite of the offset shown in NeriPlayer. It is not applied to `spl`; apply it once.
- `lyrics.status` is only `ready`, `loading`, or `unavailable`, and lyrics larger than 1 MiB are reported as `unavailable`; `playback.state` is only `playing`, `paused`, or `stopped`.
- `lyrics.source` is one of `netease`, `qq`, `kugou`, `lrclib`, `amll_ttml`, `bilibili_cc`, `youtube`, `subsonic`, `local`, `localedit`, or `mod`, and empty when unknown.

## Security

- It listens on `127.0.0.1` only, so other devices on the network can't connect. `Host` must be `127.0.0.1:<port>`; `localhost` returns `403`.
- Every request needs `Authorization: Bearer <token>`. The token can't go in the URL: any query parameter returns `400`.
- Read-only: it can't control playback and exposes no file paths, accounts, or stream addresses. It sends no CORS headers, so web page scripts can't read it.
- The token is stored encrypted like sign-in data, and never written to the settings file, logs, or exported configurations.
- At most 8 SSE subscriptions and 32 connections at once; a client that can't take data for 10 seconds is disconnected.

## Troubleshooting

| Symptom | Check first |
| --- | --- |
| Connection refused | Settings shows the address; if the port is in use, pick another |
| `401` | Copy the token again; after replacing it, update the other apps too |
| `403` | Use `127.0.0.1`, not `localhost` |
| `429` | All 8 subscriptions are in use; close software you don't need |
| Title but no lyrics | Look at `lyrics.status`, and check that NeriPlayer itself shows lyrics for the song |
