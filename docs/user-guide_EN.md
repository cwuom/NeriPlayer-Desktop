[English](./user-guide_EN.md) | [中文](./user-guide.md)

# User Guide

Details, limits, and troubleshooting for every feature. If you are new here, start with the [README](../README_EN.md).

- [Installation and updates](#installation-and-updates)
- [Features in detail](#features-in-detail) · [Default shortcuts](#default-shortcuts)
- [What each source can do](#what-each-source-can-do) · [Connecting a music server](#connecting-a-music-server)
- [Mods](#mods) · [What differs from the phone](#what-differs-from-the-phone)
- [Playback, data, and backups](#playback-data-and-backups)
- [Listen Together server](#listen-together-server)
- [GitHub sync](#github-sync) · [WebDAV sync](#webdav-sync)
- [Known issues and limits](#known-issues-and-limits) · [Windows startup and graphics compatibility](#windows-startup-and-graphics-compatibility) · [Linux startup and graphics compatibility](#linux-startup-and-graphics-compatibility)
- [Reporting a problem](#reporting-a-problem)
- [Privacy and data](#privacy-and-data)

## Installation and updates

### Which file

| Your computer | Download the file with this in its name | Requirements |
| :--- | :--- | :--- |
| Windows | `x64-setup.exe` | 64-bit Windows 10 or later; the installer adds the WebView2 runtime if it is missing |
| Mac with an M-series chip | `aarch64-adhoc.dmg` | macOS 11 or later |
| Mac with an Intel chip | `x64-adhoc.dmg` | macOS 10.15 or later |
| Debian, Ubuntu, and relatives | `.deb` | glibc ≥ 2.35 (Debian 12, Ubuntu 22.04, or newer) |
| Fedora, openSUSE, and relatives | `.rpm` | glibc ≥ 2.35 (Fedora 36 or newer) |
| Other Linux distributions | `.AppImage.tar.gz` | glibc ≥ 2.35 and a graphical environment |

Linux builds are x64 only. The minimums come from the build configuration; not every version and desktop environment has been verified.
Every release includes `SHA256SUMS.txt`, macOS installation notes, and the source and build scripts of the bundled FFmpeg.

### Windows

The installer is not code-signed, so SmartScreen may stop it once: choose More info → Run anyway.
If no window appears, or it stays blank or black, see [Windows startup and graphics compatibility](#windows-startup-and-graphics-compatibility).

### macOS

The app has a free ad-hoc signature and is not notarized by Apple, so the first launch needs your approval:

1. Open the DMG and drag NeriPlayer into Applications
2. Open it once; macOS blocks it
3. In System Settings → Privacy & Security, choose Open Anyway next to NeriPlayer (System Preferences → Security & Privacy on older systems)

See also [Apple's instructions](https://support.apple.com/en-us/102445). Open the app from Applications rather than from inside the DMG:
there macOS runs it from a temporary place, and in-app updates and launch at login do not work.

The interface is rendered by the system's own WebKit, which is updated together with macOS. Systems before macOS 13.3
lack some newer styling features, so the interface uses approximate colors and simpler layouts there, and on macOS 10.15 some
controls sit closer together. Features are unaffected.

### Linux

Install deb and rpm packages with your package manager, which adds WebKitGTK 4.1, GTK 3, ALSA, and the other dependencies.
Extract the AppImage archive and make the file executable:

```bash
tar xzf NeriPlayer_*.AppImage.tar.gz && chmod +x NeriPlayer_*.AppImage
```

Packages are built in an Ubuntu 22.04 container. An optional Flatpak bundle (pinned GNOME runtime and WebKitGTK) is provided as a
Release workflow artifact and is still experimental. If the interface does not open, see
[Linux startup and graphics compatibility](#linux-startup-and-graphics-compatibility).

> [!CAUTION]
> **Photosensitive epilepsy notice (every Linux build)**: on this environment the player's dynamic background (a WebGL shader) **flickers** when the background or page changes, and no setting can remove it, so it is turned off on the first run together with a notice.
> If you or someone near you has photosensitive epilepsy, or is sensitive to flashing, do **not** enable it by hand (**Settings → Now Playing → Dynamic Background**; enabling it shows a severe warning again). The cover-blur background is an alternative.
> Other platform builds are not affected.

### Updates

Check for updates in Settings → About. The app prefers small incremental packages, falls back to the full files when it cannot get those, and verifies files before installing them;
Automatic update checks are off by default. The Windows installer version, macOS, and the AppImage update inside the app.
For deb and rpm, download the new package; for Flatpak, run `flatpak update`.
If an update is cut short by a power loss or a killed process, the next start first restores a working version.
Keep a backup of important playlists and settings before updating.

Some networks cannot reach GitHub. When that happens while checking for or downloading an update, the app asks whether
to turn on the GitHub proxy. You can also turn it on yourself in Settings → About. It is off by default, and no proxy is contacted while it is off.

- The proxies are run by third parties, not by NeriPlayer. They can see your IP address and the files you download.
  The app uses `gh-proxy.com`, then `gh-proxy.org`, or your own https address instead.
- Proxies are only used for app updates, and every check tries GitHub first. Sign-in, music, and sync never go through them.
- Updates from a proxy have to pass the same signature and file checks, so anything that was changed is not installed.
  A proxy could still hand out old update information. When it reports nothing new, the app also asks the other routes you allowed;
  if all of them are out of date, you see the new version later.
- Turning the proxy off or changing its address during an update stops any check or download that uses it.
  Files that already finished are kept and are not downloaded again.

### Trying new features early

Open the [Artifacts workflow](https://github.com/cwuom/NeriPlayer-Desktop/actions/workflows/artifacts.yml),
choose a successful run, download the artifact for your platform, and extract its installer.
Downloading generally requires a GitHub login, and artifacts are kept only for a few days.

CI and Release builds may use different commits. When reporting issues, include the build version copied from
Settings → About, rather than only `1.0.0` or the package filename.

## Features in detail

- **Home and Explore**: Private Radio and the daily mix sit on top, Continue listening keeps the playlists you
  opened last on any platform, and songs and playlists gain columns
  as the window widens, with hover actions, context menus, and arrow keys. Home sections can be dragged
  into any order or hidden (from the top right of Home, or Settings → Home & content). NetEase/Bilibili/YouTube
  Music search, and search history that can be cleared or turned off.
  International mode supports YouTube Music home shelves for signed-in accounts.
- **Sidebar**: all your local playlists stay one click away, and the group stays folded if you fold it.
  Drag the right edge to resize it, double-click to reset, or collapse it to icons.
- **NetEase recommendations and Private Radio**: with a NetEase login the home page lists the daily
  recommendations; "More" shows the reasons and past days. The Private Radio card on Home keeps playing the
  strategy, scene, mood, genre, or language you pick and refills the queue before it runs out; it can also be switched or stopped
  from the now playing menu. Personal Radar, charts, and playlist sections open their full lists from "More".
- **Library and artists**: local playlists, favorite playlists and artists, downloads,
  NetEase playlists/albums, Bilibili favorites, and YouTube Music playlists;
  category search, load-more lists, multi-selection, drag-and-drop, and context menus.
- **Sorting inside a playlist**: the sort button on a playlist page orders songs by default order, title, artist,
  album, duration, date added, play count, listening time, or last played, in either direction, and playback follows
  that order. With the last four, each song shows its date added, plays, listening time, or last play; hover a date for
  the exact time. Listening numbers match the statistics page and are read once when you open the playlist or change
  the sorting, so the list does not jump while you listen. Each playlist remembers its own choice
  on this computer. The playlist's own order stays the same and nothing is synced; switch back to the default order to
  drag songs. Date added is hidden when the platform does not provide it, as with YouTube Music.
- **Queue and resume**: shuffle, repeat, reordering, saved playback progress, and long-form resume.
  Shuffle shows the actual playback order; switch to the original order to drag tracks into place.
- **Heartbeat mode**: with a NetEase login the shuffle button gains a heartbeat step that queues NetEase's
  official recommendations after the current song, refills before they run out, and restores the original
  queue when turned off. Songs and artists can be marked as disliked, and the list is shared with
  the Android app through cloud sync; unavailable in Listen Together rooms.
- **Disliked songs**: Private Radio leaves out songs on the list, playlists and the queue skip them when their turn comes,
  and Play all and Shuffle do not start with one. A song you pick still plays, marking the current song does not cut it off,
  a queue made up only of disliked songs plays as usual, and nothing is skipped in Listen Together or LAN rooms.
  Turn off "Skip Disliked Songs When Playing" in the Playback settings to hear them; heartbeat mode always follows the list.
- **Native audio and effects**: output devices, channel balance, 0.1x–4x speed, 0.25x–2x independent pitch,
  vinyl mode, loudness normalization, graphic/parametric EQ, AutoEQ, tone and spatial processing,
  user presets, and per-device memory.
- **Karaoke**: opened from the Now Playing toolbar or the More menu, with 0–150% levels for vocals and accompaniment and
  presets such as accompaniment only. Two models (Ultra by default, or Standard) and four performance modes; when the
  computer cannot keep up, a lighter model or the original sound takes over. Models download on demand and audio never
  leaves this computer; see the [inference notes](../src-tauri/crates/neri-neural/README.md) for builds and model sources.
- **Automatic word timing**: works for Chinese, English, Japanese, and other lyrics, runs in the background while the song
  plays, and keeps results on this computer. Songs that are not cached yet are heard from a separate low-quality copy,
  except on metered or Low Data Mode connections (when the system cannot tell, the connection counts as unmetered).
  Lyrics that already have word timing can be recalibrated or restored.
- **Lyrics display and matching**: line/word sync, translations, romanization, fonts and sizes, lyric blur,
  local/embedded lyrics, and per-source/per-track offsets.
  Manually match lyrics from NetEase, QQ Music, Kugou, LRCLIB, and AMLL TTML.
  Applying lyrics from a different source in Now Playing restores that source's configured default offset.
- **Lyric copying and share poster**: right-click a lyric line, choose "Select lyrics" and tick any number of lines, then
  copy the original, translation and/or romanization, or render a poster drawn locally: blurred cover background, brand mark, lyric block and
  an info bar with the cover thumbnail. The poster counts wrapped visual lines (up to 24); the canvas is 1080
  wide and grows between 1080 and 2400. Lyric text and the rendered image stay on this machine, and export
  is a PNG file or a clipboard image.
- **LRC export**: for word-timed lyrics, the download button at the top right of "Select lyrics" saves the original lyrics of
  the whole song as `.lrc`, whichever lines are ticked. Translation and romanization are not written. The times already include the lyric
  offset, so other players can use the file as it is; the desktop app and Android undo the offset when reading it back and keep the word
  times. If saving fails, an existing file with that name stays as it was.
- **Bilibili CC subtitles**: signed-in accounts can display video captions in Now Playing and desktop lyrics,
  with language/track selection, AI fallback, bilingual interval matching, and a separate default offset.
  Changes from Settings or Now Playing apply immediately. Saved lyrics, local sidecars, and the preferred
  lyric source take priority; unavailable captions fall back to the existing music lyric sources.
- **Independent desktop lyrics**: one/two/three lines, word or whole-line display, translations/romanization,
  fonts, gradients, outlines, shadows, opacity, backgrounds, saved position and size, locking, and click-through.
  On Windows, WebView2 disconnect error `0x80010108` during window creation triggers one retry
  with a dedicated browser data directory; the recovery result is logged.
- **Lyrics for other apps**: turn it on in Settings → Desktop Lyrics to let taskbar or desktop lyrics software on this computer
  read the current song, position, and lyrics. Compatible with the SPW Lyrics Local Lyrics API v1 and off by default.
  See [Local lyrics API](local-lyrics-api_EN.md).
- **Local files**: multiple library folders, incremental scans, scan previews and cancellation,
  search and multi-selection, local artist grouping, direct playback, playlist import,
  and editing of title, artist, and album tags.
  Sort ascending or descending by default order, file modification time, title, artist, album, or duration.
  Sorting preferences are saved, and Play all and Play selected follow the displayed order.
- **Library interactions**: single-click playback by default, with double-click playback available
  in Settings → Playback → Double-click to play tracks.
  The current track keeps its full-row highlight and outline while paused.
  Selected songs can be played next in their listed order, queued, saved as favorites in one go (with undo
  in the message), added to a playlist, or downloaded; they stay selected if that fails or is cancelled.
  Saving a selection writes only to the local favorites and does not press the NetEase heart.
  Selecting every song of a NetEase playlist and adding them to a local playlist or the favorites keeps the
  time each song was added on NetEase, so they are sorted in with the songs already there; when only some are
  selected they count as just added and go on top.
  Drag or use the arrows in Settings → Home & content → Library Tab Order to reorder the tabs at the top
  of the library. After launch the library opens on the first tab; a tab you switch to stays
  selected until you restart.
- **Download management**: individual and batch downloads, 1–8 concurrent tasks (default 6),
  separate quality settings, directories and filename templates, cancellation, retry, redownload,
  file location, and startup recovery. The old file stays playable during a redownload and is replaced
  only when the new one is ready; a failed or cancelled redownload leaves it unchanged.
- **Download metadata**: optional completion and read-back verification of tags, artwork, lyrics,
  translations, and romanization. Standardized lyric embedding has its own setting.
  Lyrics go in `Lyrics/`, artwork in `Covers/`, and source references in `.npmeta.json` beside the audio.
  Existing files with the same name are never overwritten.
- **Comments**: NetEase and Bilibili comment browsing, reply threads, copying, and signed-in posting,
  replies, and likes. An uncertain request result keeps the draft without automatic resubmission.
- **Bilibili parts and skip ranges**: choose a starting part to queue the entire video. From Now Playing,
  save the entire video or just the current part to favorites or a playlist. Choose and preview Song - Artist or
  Artist - Song for each video, with the choice saved on this device when playback starts. Edit, preview,
  or sync multiple skip ranges identified by `bvid + cid`. Automatic skipping pauses during Listen Together.
- **Backups and stats**: playlist JSON import/export, full configuration import/export, recent-play management,
  play counts and listening time (More in Now Playing shows those of the current song), and GitHub/WebDAV metadata sync.
- **Music mood** combines NetEase labels, on-device audio analysis and available lyrics in Chinese, English, Japanese and Korean.
  When lyrics are missing, the title without bracketed notes provides a weak clue.
  Listening stats show the mood distribution, genre tags, and the most played songs of each mood.
  You can switch to on-device analysis only or turn it off; turning it off stops a running analysis at once.
  On-device analysis handles one song at a time and yields the processor to other programs. With cloud sync on, results travel with the listening stats,
  so other devices do not have to recognize the same songs again.
- **Listen Together**: create/join rooms, invitations, playback and queue sync, member controls,
  reconnection, repeat/shuffle modes, custom servers, and configurable session playback URL sharing.
  LAN Listen Together works without a server: it interoperates with Android (protocol v9),
  discovers nearby rooms, relays audio from the host, starts everyone at the same clock-aligned
  moment once all members are ready, and shares the queue, cover art, and volume.
- **Appearance and languages**: Simplified Chinese, Traditional Chinese, English, and Japanese;
  light/dark themes, cover colors, custom/fluid backgrounds, interface/lyric fonts,
  interface scaling, nine selectable app icons, and settings search.
- **Mods**: install a `.zip` or `.js` from a file or a link. Mods made for the phone work unchanged, see [Mods](#mods).
- **Desktop integration and diagnostics**: tray, close to tray, single instance, system media sessions,
  media keys, in-app/global shortcuts, macOS menu bar lyrics, recent logs, and diagnostic reports.

Under **Settings → General → Startup & window**, enable **Minimize to Tray on Close** to use
**Lightweight Mode**. It is on for new installs; if your previous version already had this switch, an update leaves it as it was. Closing to the tray then unloads
the main WebView while music continues playing. Shortly before a song ends, and when you
use the tray controls, the interface loads briefly in the background, so the next song starts without an extra pause. Reopening the window restores the previous page and
playback position. Desktop lyrics, Listen Together, sleep timers, and downloads keep the interface
loaded while they need it. On Linux the hidden page is kept while music plays and released after
60 seconds of pause or stop.
[View the Lightweight Mode settings (Chinese)](lightweight-mode.png)

### Default shortcuts

`Mod` means `Ctrl` on Windows/Linux and `Cmd` on macOS.
Record, clear, or restore bindings in Settings → Shortcuts; conflicts and registration failures are shown there.

| In-app shortcut | Action |
| --- | --- |
| `Space` | Play/pause |
| `Mod + →` / `Mod + ←` | Next/previous track |
| `→` / `←` | Seek forward/backward |
| `Shift + →` / `Shift + ←` | Seek forward/backward by a larger step |
| `↑` / `↓` | Volume up/down |
| `M` / `S` / `R` | Mute/shuffle/repeat mode |
| `L` / `D` | Like/unlike; toggle desktop lyrics |
| `Mod + P` / `Mod + F` | Expand Now Playing; search |
| `Esc` | Close dialogs, panels, or Now Playing in order |

When `Tab` has moved to a row such as a song, playlist or setting, `Enter` or `Space` acts like a click on it; `Space` does not control playback then.

Global shortcuts are disabled by default. Once enabled, `Mod + Alt + P` controls playback,
`Mod + Alt + ←/→` changes tracks, `Mod + Alt + ↑/↓` changes volume,
`Mod + Alt + L` toggles like, `Mod + Alt + D` toggles desktop lyrics,
and `Mod + Alt + N` shows/hides the window.

Text fields and active controls take priority over the relevant keys.
`Esc` and `Tab` are reserved for closing and focus navigation and cannot be rebound.

## What each source can do

| Source | Current capabilities | Limits |
| --- | --- | --- |
| NetEase Cloud Music | Login, search, recommendations, playlists/albums, artists, likes, multiple playback qualities, downloads, YRC/translated/romanized lyrics, comments | Membership, regional, and account permissions still apply; alternative sources are an optional playback policy |
| Bilibili | Login, search, discovery, favorites, creators, DASH audio with MP4 fallback, video parts, downloads, skip ranges, CC subtitles, comments | Primarily audio playback from videos; content/account permissions affect streams. CC subtitles require login and available video tracks; music lyrics can also be matched externally |
| YouTube Music | Login, home, search, playlists and artists, multiple stream clients, downloads, lyrics | Depends on connectivity, region, sessions, and client availability; compatibility logic does not bypass platform restrictions |
| QQ Music | Backend search, streaming within guest API availability, downloads, lyrics/metadata matching | Depends on guest API and content availability |
| Music servers (Navidrome and others) | Browse and search albums, songs, and artists; view server playlists and favorites; explore several servers at once; original-file playback and downloads; server lyrics; optional play reporting | Needs your own server. Server playlists are read-only, and cloud Listen Together rooms do not support server songs |
| Sources from mods | Up to each mod: search, playlists, albums, artists, sign-in, likes, and quality levels of its own. Custom source scripts for LX Music work too | The app ships and recommends no sources. After a mod is uninstalled its songs stay in your playlists but cannot play. Cloud Listen Together rooms do not support them |
| Local audio | Multi-folder scans, direct playback, playlist and artist management, tags and lyrics | Paths must exist on the current device; formats depend on available decoders |

### Connecting a music server

Works with Navidrome and other servers that implement the Subsonic 1.16.1 / OpenSubsonic API.

1. In Settings → Accounts → Music servers, choose Add music server and enter the address, username, and password.
   The server is saved only after the connection check passes. Use the base address, such as
   `https://music.example.com:4533/navidrome/`; ports and subpaths are fine, but leave out `/app/` and `/rest/`.
2. Open Library → Music servers to browse or search albums, songs, artists, playlists, and favorites. Opening an artist
   shows their albums. Playlists include your own and those shared with you; Favorites are the songs starred on the server.
3. Explore → Music servers searches several servers at once, lists recently added, recently played, and frequently played
   albums, or plays a random batch of songs.
4. Server songs behave like any other: favorite them, queue them, add them to your own playlists, or download them.
   Downloads keep the original file and still play offline or after you remove the server.

**Good to know**

- **Catalog cache**: the first visit reads the full catalog, and searches then run on this computer. Albums, songs, and artists
  are reused for 24 hours; playlists and favorites are read again after 1 minute. You can also refresh by hand, and a failed
  refresh keeps what is already there. Clear the cache from storage management in Settings.
- **Lyrics**: the server's lyrics come first, then an online match by title, artist, and duration. Matches are never written back.
  If you picked a default lyric source in Settings, that source is tried before the server.
  Downloaded songs read the lyrics saved with the file first, so they stay available while the server is unreachable.
- **When the server is unreachable**: playback stops on the current song and says why instead of skipping through the queue.
  Press play once the server is back to continue.
- **Play reporting**: off by default. Turn it on in Settings → Accounts to count your listening on the server.
- **Editing**: only the name and password can change. For a different address or username, add another server; songs already in
  your playlists are not moved.
- **Cloud sync**: playlists sync the IDs and details of server songs, but not the server configuration, username, or password.
  Each device creates its own ID when you add a server, so these songs show up on another device but cannot play there directly.
  Covers sync as server addresses: they contain the server's domain or IP and an account fingerprint, but no username, password,
  or signature. Another device shows them once you add the same address and username there.
- **Security**: passwords are stored on this computer like other platform credentials. Playlists, logs, and sync data never
  contain passwords or signed addresses. `http://` connections are not encrypted; use HTTPS outside your own network.
- **Listen Together**: cloud rooms do not support server songs. In LAN rooms the host fetches the song and passes it on, so they work.

## Mods

A mod is one `.zip` or `.js` file. It can add a music source, change backgrounds and icons, add visual effects, rewrite lyrics or app texts,
bring a page of its own, or even replace the whole home page. Find them under Settings → Mods.
The interface is the same as on the phone, so mods made for the phone install on a computer unchanged.

**Bundled mods**

They come with the app. LX Music sources and Festivals are on by default, the others are off:

- **LX Music sources**: open its page to import custom source scripts for LX Music from a file or a link. The app ships no source scripts and recommends none
- **Festivals**: icons and the greeting change on festivals. Ordinary days look as usual. To keep the look of one festival all year, choose it under Always show
- **Snowfall, Aurora**, and others: an effect or a different background for the player page, with amount, color, and so on to adjust

**Installing a mod someone else wrote**

1. Choose From a file or From a link, or drag the file onto Settings → Mods. Links must start with `https://`.
2. The dialog lists every permission it asks for, every website it can reach and, for a ZIP, the files inside. Go through them and turn off what you do not want to give.
3. Click Install. You can change permissions, disable, or uninstall the mod on its page at any time. Uninstalling also deletes its saved data, settings, and sign-in.
   Songs from it stay in your playlists but can no longer play.

If an update asks for more permissions, it waits for your answer first.
While you use a mod and it needs a permission that is off, the app asks whether to allow it. After refusing twice you can also choose "Don't ask again";
to be asked again, open the mod's page and click "Ask again".

**How to judge a mod**

- A mod that only changes the look does not need network access. If it asks for it, find out why
- "Can reach any website" means it can send whatever it receives anywhere. LX scripts all need this by design, so import only those you trust
- Mods never see your sign-in details for NetEase Cloud Music, Bilibili, and other platforms, and cannot read files on your computer. Their code runs in a separate process
  that can neither open files nor use the network; everything they need goes through checks in the app.
  See the [security notes](https://github.com/cwuom/NeriPlayer/blob/master/docs/mod/security_EN.md) for details
- When you sign in to an account inside a mod, what you type into its form is given to it. Do this only for authors you trust

A mod that stops answering, uses up its memory, or crashes the process it runs in three times within ten minutes is turned off, and the app tells you why. Ordinary script errors are only logged. Its settings and data are kept, and you can turn it on again on its page.

### What differs from the phone

- **Abilities a computer lacks**: vibration, gestures, audio processing, scripts that listen to the sound as it plays, and opening ports. `neri.has()` reports them as missing, and a well-written mod skips that part
- **No m3u8 playback**: when a source returns such an address, the app says it cannot play it. Other formats work as usual
- **Effects on the player page**: they are not drawn while the dynamic background is turned off in Settings, or on Linux with an NVIDIA card. Effects that follow the spectrum use an estimate from loudness and beat, which is coarser than on the phone
- **Where things are**: buttons that need a swipe or a long press on the phone are in the right-click menu. When a mod shares a text, it goes to the clipboard
- **Platform playlists**: a mod can add songs to NetEase playlists and like songs there. It cannot create platform playlists, remove songs from ordinary ones, or change anything on Bilibili or YouTube; it is told so when it tries
- **Listen Together**: songs from mods cannot be shared in cloud rooms, and LAN rooms skip them
- **No editor and no activity list**: write mods in the editor you like and install the same file again after saving. Data, settings, and permission choices are kept. The output of `console.log` is in the logs on the mod's page
- **Each device on its own**: installed mods, their settings, and their sign-ins do not travel with cloud sync. Mod songs in your playlists do, and play on every device that has the same mod

To write your own, see the [developer docs](https://github.com/cwuom/NeriPlayer/blob/master/docs/mod/README_EN.md) in the Android repository. They apply to both.

## Playback, data, and backups

For code layout and quality gates, see the [implementation overview](implementation_EN.md); for the development environment and
validation commands, see the [contribution guide](../CONTRIBUTING_EN.md).

### Playback, cache, and service

- `neri-playback` handles playback, seeking, buffering, decoding, output, and media sessions.
  Online playback supports HTTP Range streaming and segmented seeking; this is separate from download file resume.
- Symphonia is the built-in decoding backend. FFmpeg shared libraries load in a runtime search order,
  with fallback attempted if libraries are missing or incompatible. Some formats may remain unavailable without them.
- DSP covers equalization, tone, spatial, and dynamics processing.
  Multichannel decoding and downmixing do not imply Atmos or spatial audio output.
- Cache cleanup and download deletion are separate. Normal cache cleanup preserves audio intentionally downloaded by the user.

### Search and data sources

Explore has NetEase, Bilibili, and YouTube Music categories, plus Music servers once you add one.
Rust platform APIs and the lyrics manager retrieve playback URLs, quality details, artwork, and lyrics.
QQ Music, Kugou, LRCLIB, and AMLL TTML also participate in lyric matching.
External matches depend on the recording version, artist, and duration;
check live performances, covers, and edited versions manually.

### Local data and security

- `neri_user_data.db` stores playlists, favorites, history, the queue, stats, music moods, download records,
  sync metadata, and detail/lyric caches.
- Library folders and the file index are stored separately in `local-library.json`;
  settings and credentials also have separate storage.
- Legacy JSON and localStorage migrate by data domain; old JSON backups go in `legacy-json-backup/`.
- Release builds use application-encrypted credential files; Debug builds use plaintext files at randomized paths.
  This is not system hardware-backed key protection and does not promise protection from other processes running as the same user on the same machine.
- Full configuration exports support optional password encryption, disabled by default. Login state is also excluded by default; only enabling it shows a sensitive-data warning and adds platform cookies and sync credentials. Do not share these backups publicly.

### Downloads, local import, and backups

- Play local files directly or import them into playlists. Scanning does not automatically create a default playlist.
- Downloads resolve the source, transfer audio, process metadata, and verify it by reading it back.
  When metadata completion is enabled, artwork or tag processing failures mark the task as failed and allow retry.
- Metadata completion is enabled by default; standardized lyric embedding is disabled by default.
  Information absent from the source is not invented.
- Songs downloaded from NetEase get their track number, disc number, and album artist written into the file, so other
  players keep duets in the same album and in its original order. If the lookup fails, these tags are left out.
  Files downloaded earlier are not changed; download them again if you need the tags.
- Automatic retries within one task continue from the bytes already received when the server confirms
  the file is unchanged. After a cancel, a manual retry, or an app restart the download starts over.
- A redownload prepares the audio, tags, lyrics, and artwork in `.tmp` inside the download folder, then replaces
  the old download in one step, so the disk needs room for both copies. If the old file is playing, playback pauses
  briefly and continues from the same position. If another program holds the old file and it cannot be replaced,
  the task fails and the old download is kept. If the app is interrupted during the replacement, the old download is
  restored at the next launch. Deleting a track that is being redownloaded cancels the redownload first.
- A file already in `Lyrics/` or `Covers/` that no download wrote is kept; the downloaded lyrics still go into the
  metadata and tags. Deleting or redownloading only touches lyrics and artwork known to come from that download.
  Lyrics you edited, and `Title.lrc` or `Title.jpg` that older versions left beside the audio, stay in place;
  delete them yourself if you no longer need them.
- Playlist JSON migrates playlists; full configuration exports migrate settings and authorization.
  Neither includes complete audio files or a full database backup.
- Configuration import accepts Android plaintext and password-encrypted backups. Android imports warn that some settings may not transfer before applying supported settings and any included login state. Android-only features and device paths may not transfer.
- Backup encryption uses the same PBKDF2-HMAC-SHA256 / AES-256-GCM envelope as Android. Passwords are not stored with the file and cannot be recovered. Desktop versions that only support plaintext must be updated before opening encrypted backups.
- Imported cookies remain subject to platform expiry, network access, and risk controls. YouTube cookie import checks local format and does not guarantee valid account authorization. Android backups containing only an Authorization header without cookies require signing in again.

## Listen Together server

NeriPlayer Desktop includes a Listen Together client with the default server address
`https://neriplayer.hancat.work`. You can change it to a compatible self-hosted server.
The server is based on **Cloudflare Workers + Durable Objects** and synchronizes room state over WebSocket.

Server source and deployment entry points:

- [np-submodule/NeriPlayer-LTW](https://github.com/cwuom/NeriPlayer/tree/master/np-submodule/NeriPlayer-LTW)
  in the Android repository
- Public deployment template:
  [TheSmallHanCat/NeriPlayer-LTW](https://github.com/TheSmallHanCat/NeriPlayer-LTW)

The desktop repository does not include the server source.
Refer to the server repository for deployment and protocol requirements.

### Deploy to Cloudflare Workers

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/TheSmallHanCat/NeriPlayer-LTW)

After deployment, enter and test the server address in Settings → Listen Together,
then create or join a room from the Listen Together panel.

- Play a shareable online track before creating a room; current room queues exclude local files and QQ Music tracks
- Rooms synchronize play, pause, position, the queue, and repeat/shuffle modes, with member controls, pause on membership changes, and reconnection
- The first join requires a valid invitation; preserve all invitation details rather than sending only the room ID
- Temporary session playback URL sharing is enabled by default (`shareAudioLinks`); this provides the URLs to the server and room members, and can be disabled in Settings
- Cross-platform rooms require compatible Android, desktop, and server protocols; each member still needs access to the relevant content

## GitHub sync

Sync local metadata to **your own GitHub repository**.
Repositories created in the app default to private; existing repositories are also supported.

Current sync targets:

- Local playlists, track metadata, custom information, matched lyrics, and per-track lyric offsets
- Favorite playlists and artists stored as favorite records
- Playlist last-opened times, open counts, and deletion records
- Recent plays, deletion records, and long-form resume information
- Play counts, listening time, daily stat buckets, and clearing markers, plus the mood, tags, and tempo of each song
- Bilibili skip ranges identified by `bvid + cid`, including clearing markers

### Technical details

- **V5 archives**: writes use a ProtoBuf manifest and Zstd chunks.
  The filename remains `neriplayer-sync-v3.manifest`; it does not indicate the protocol version.
  Each lyric text is stored once per archive, and later syncs upload only changed records and new lyrics.
- **Merge policy**: three-way merging, causal membership records, and deletion markers handle conflicts
  rather than replacing the whole library with the last write. When playlists were dragged on several devices,
  the last drag normally decides their order.
  A playlist's name and song order follow the device that really changed them, so dragging playlists elsewhere
  later does not undo the change. When two devices gave the same playlist different names, the cloud keeps
  the one synced first and each device keeps showing its own; a manual sync points this out, and renaming
  the playlist on either side settles it. Custom song titles, artists, covers and lyric offsets also follow the device
  that really changed them.
- **Conditional publication**: reads use a fixed commit, and publication checks the branch head.
  Branch conflicts are reported or trigger a new merge rather than force-overwriting another device's commit.
  The GitHub service must support the relevant GraphQL publication endpoints.
- **Legacy formats**: reads support legacy JSON, GZIP, historical Base64, and V3 and V4 archives.
  Corrupt current manifests or unknown versions fail explicitly rather than silently loading an old snapshot.
- **Cross-device upgrades**: older clients cannot read V5. While the remote is still in an older format,
  a dialog asks you to confirm that every device has been updated. Sync continues only after that
  and rewrites the whole remote as V5; nothing is merged or uploaded before you confirm.
  Update every client and keep backups before migration.
- **Mood sync**: once an archive contains song moods, older desktop versions without support for them report an error and stop syncing.
  Their local data is not affected, and syncing resumes after an update.
- **Security boundary**: remote archives are not end-to-end encrypted.
  Audio, downloaded files, platform cookies, and playback tokens are not uploaded.
  Statistics, lyric edits, and removal records of local songs stay on this device, so no file path is uploaded.
  Paths that older versions wrote into the archive are dropped the next time a change is uploaded.
  Local paths, output devices, and similar configuration must be prepared separately on another device.
- **Protocol interoperability**: the repository provides frozen Android vectors and a
  [Kotlin interoperability script](../scripts/test-sync-android-interop.ps1).
  These help verify archive compatibility across clients.

### How to use

1. Open Settings → Backup & Sync
2. Follow the in-app instructions to create and validate a GitHub Personal Access Token.
   The current classic-token flow uses `repo` permission; see [GitHub's documentation](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) for token types and permissions
3. Create the default private repository or choose an existing sync repository
4. Connect devices to the same target. If a format-upgrade prompt appears, update the other clients and back up first, then confirm migration
5. Run a manual sync, then enable automatic sync as needed. Background sync is eventually consistent, not real-time push

## WebDAV sync

WebDAV uses the same sync targets, V5 archives, and merge rules as GitHub.

1. Select WebDAV in Settings → Backup & Sync and enter the remote URL, username, and password
2. Test read/write access; HTTPS is recommended
3. Review backup and format-upgrade prompts before the first sync, and use the same target across devices

WebDAV stores the manifest and content objects at the target location, protecting publication with
leases, ETag conditional writes, and read-back verification.
A compatibility path can allow synchronization without a lock when the server refuses the initial lock request.
Without a usable ETag, content fingerprints and read-back checks can detect conflicts but cannot guarantee atomic concurrent writes.
Automatic cleanup of old chunks still requires a finite lease and a strong ETag.

WebDAV remote files are not end-to-end encrypted backups.
Protect usernames, passwords, and configuration exports yourself.
Sync does not transfer audio files or automatically repair local paths on another device.

## Known issues and limits

### Network

- Search, login, playback, and lyrics may be affected by connectivity, proxies, region, account permissions, or API changes.
  Check whether the content is available on the source platform, then check the app's login state and proxy settings.
- Proxy settings include a “Bypass Proxy” option. Choose according to your network rather than always enabling or disabling it.
- Debug connectivity probes only show that the transport received a response; they do not prove successful API requests, account authorization, or playback.

### Limitations

- **Decoding and audio devices**: format support depends on built-in and loaded FFmpeg decoders;
  output and media-key behavior also depend on the OS and device.
- **Download recovery**: automatic retries within one task can continue where they stopped.
  After a cancel, a manual retry, or an app restart the download starts over.
  Metadata processing failures can also leave an already-transferred task marked as failed.
- **Lyric matching**: translations and phonetics depend on source data, and so does line timing in most cases.
  Automatic word timing only adds timing to lyrics you already have; it does not transcribe them.
- **Clipboard images**: copying the poster relies on the system bitmap clipboard, available on Windows and
  macOS. Wayland sessions have no standard bitmap clipboard protocol, so the copy may fail there; save the
  PNG file instead.
- **System integration**: tray behavior, click-through, global shortcuts, and media sessions depend on the OS and desktop environment.
  Shortcuts may conflict with other applications. Wayland sessions do not let apps read the pointer over other windows; when desktop lyrics are locked, move the pointer to the top right corner of the lyrics to reveal the unlock button. On Linux desktops without a tray (GNOME without an extension, tiling
  compositors without a bar), closing the window quits the app.
- **Linux rendering**: the interface is rendered by the system's WebKitGTK, so smoothness depends on its version and the graphics driver and is usually below Windows / macOS; proprietary NVIDIA drivers additionally enable compatibility handling and reduced full-page transitions.
  WebKitGTK caps the interface at 60 fps; on high refresh rate displays, Settings → Performance & diagnostics → High refresh rate tries to lift the cap (experimental and dependent on the driver and WebKitGTK version, applied on restart; GPU usage and power draw rise with the refresh rate).
  Since WebKitGTK 2.54 replaced its compositor, the dynamic background and page switches flicker intermittently (upstream WebKit bug 327524, unfixed in 2.54.x).
  On 2.54.x the app falls back to the previous compositor by default (`WEBKIT_USE_SKIA_FOR_COMPOSITION=0`), but the first run still disables the background and says why.
  If flickering remains, follow the [contribution guide](../CONTRIBUTING_EN.md).
- **Sync boundary**: remote sync transfers metadata only. Prepare local audio, downloads, device paths, and account authorization separately.
  Back up and confirm client compatibility before upgrading to V5 or concurrent multi-device use.

### Windows startup and graphics compatibility

The interface runs in Microsoft Edge WebView2, which renders through the graphics driver. Some drivers (old ones, the
fallback "Microsoft Basic Display Adapter", or incomplete drivers on LTSC and stripped-down systems) keep WebView2's GPU
process from starting. NeriPlayer then shows no window after a double-click, or the window stays blank or black.
When the same installer works on another computer, this is the most likely cause.

- **Automatic handling**: by default WebView2 decides whether to use hardware acceleration for the GPU and driver, and falls back
  to software rendering on its own for blocklisted drivers. If WebView2 reports during startup that its browser process exited or
  its GPU process keeps crashing, the app turns hardware acceleration off, switches to compatibility rendering, and restarts.
  If the process crashes or is ended before it can react, two starts in a row without an interface also switch it on the next start.
  A notice explains the switch.
- **WebView2 cannot be created** (the startup error mentions `failed to create webview`, often `0x8000FFFF` "Catastrophic failure"):
  this usually means the WebView2 data folder has broken permissions or contents. The app first recreates the view once. If that
  fails, it renames `%LOCALAPPDATA%\moe.ouom.neriplayer.desktop\EBWebView` to `EBWebView.broken-<time>` in the same place so
  WebView2 builds a fresh one, then restarts once with compatibility rendering, and only explains the problem when all of that fails.
  Settings, playlists, play history, and sign-ins are stored elsewhere and are not affected; the little data the interface keeps
  there, such as the unfinished download queue, stays in the renamed folder and has to be added again. The folder is moved at most
  once per run of failures, and old folders are never deleted automatically; remove them by hand once everything works.
- **Turning it on by hand**:
  - Hold Shift while NeriPlayer starts, until the window appears: compatibility rendering is saved and used on later starts;
  - Add `--safe-mode` (same as `--disable-gpu`) to the shortcut target: applies to that start only;
  - Set the environment variable `NERI_GRAPHICS_MODE=compatibility` (`auto` restores automatic): applies to starts that carry it;
  - If the interface opens, use Settings → Performance & diagnostics → Compatibility rendering. It takes effect after a restart.
- **Costs and conflicts**: compatibility rendering draws the interface on the CPU, so animations are slower than with hardware
  acceleration; Low performance mode helps. Only the interface is affected, not audio decoding or playback.
  Launch options and the environment variable take priority over the setting, and a launch option wins over the variable.
  After updating the driver from the vendor's website (AMD, Intel, NVIDIA), you can turn compatibility rendering off and try again;
  the generic drivers delivered by Windows Update are sometimes too old.
- **Other common causes**:
  - WebView2 removed by "remove Edge" or system-slimming tools: at startup NeriPlayer offers to download and install it from Microsoft
    (for the current user only, no administrator rights needed, and only after checking Microsoft's signature), and running the
    installer again also reinstalls it; on offline computers, download the WebView2 Evergreen Standalone Installer from Microsoft.
  - Software that injects DLLs into other processes (some security suites, recording or game overlays, network accelerators) can crash
    WebView2 or leave it blank. Add `NeriPlayer.exe` and `msedgewebview2.exe` as exceptions, or use compatibility rendering.
  - Remote Desktop and virtual machines without GPU passthrough always render WebView2 in software; a slower interface is expected there.
- **Reporting**: logs and crash reports are in `%APPDATA%\NeriPlayer\logs`. The `crashes\` folder holds panic, native crash
  (access violations and similar), and startup failure reports with the OS version (including an LTSC marker), CPU, GPU and
  driver version, WebView2 version, and the faulting module. The start record is `%APPDATA%\moe.ouom.neriplayer.desktop\startup-guard.json`.

### Linux startup and graphics compatibility

The interface runs in WebKitGTK. When the graphics driver does not match the system's Mesa / GLVND, the WebKitGTK web process
crashes during startup, often with `Could not create default EGL display` in the terminal. There is no window, or it stays blank.

- **Automatic handling**: when the web process keeps crashing before the interface appears, the app switches to compatibility
  rendering (Mesa software rendering, bypassing the graphics driver) and restarts. If the app itself crashes, two starts in a row
  without an interface also switch it on the next start. A notice explains the switch, and a dialog explains the failure if
  compatibility rendering does not start either.
- **Turning it on by hand**: run `neri-player-desktop --safe-mode` in a terminal (that start only), set the environment variable
  `NERI_GRAPHICS_MODE=compatibility`, or use Settings → Performance & diagnostics → Compatibility rendering, which takes effect after a restart.
- **Variables it sets**: `LIBGL_ALWAYS_SOFTWARE`, `__GLX_VENDOR_LIBRARY_NAME`, `__EGL_VENDOR_LIBRARY_FILENAMES`,
  `WEBKIT_DISABLE_DMABUF_RENDERER`, and `WEBKIT_SKIA_ENABLE_CPU_RENDERING`. Values you set yourself are kept.
- **Reporting**: logs and crash reports are in `~/.local/share/NeriPlayer/logs`. Reports include the distribution, session type,
  desktop, graphics driver, and package kind.

## Reporting a problem

1. Copy the build version from Settings → About, and record your OS, architecture, and reproduction steps
2. Click the **version number seven times** in Settings to enable developer mode, then open Debug for recent logs, crash reports, or diagnostic report export
3. For persistent logs, enable file logging in Settings and restart the app before reproducing the issue. The file logging switch takes effect after restart; log-level changes apply immediately
4. Open [Issues](https://github.com/cwuom/NeriPlayer-Desktop/issues) and use the appropriate template
5. If the app will not open on Windows, Settings is out of reach: attach the crash reports in `%APPDATA%\NeriPlayer\logs\crashes`
   and `%APPDATA%\moe.ouom.neriplayer.desktop\startup-guard.json` (see [Windows startup and graphics compatibility](#windows-startup-and-graphics-compatibility))

For playback or lyric issues, include the platform, recording version, and actions taken.
For interoperability issues, include desktop, Android, and server versions.
Check logs for personal paths, temporary playback URLs, and credentials before sharing;
do not attach full configuration exports or databases.

## Privacy and data

- The project does not provide its own public cloud media distribution service or include advertising SDKs, third-party analytics, or third-party crash-analysis SDKs.
- Playlists, favorites, history, the queue, playback stats, settings, caches, and authorization data are stored on your device by default.
  This local-storage boundary does not prevent network requests or session sharing when you use online features.
- When you enable GitHub/WebDAV sync, metadata is written to your configured remote target.
  Audio, downloaded files, platform cookies, and playback tokens are not uploaded to the maintainers.
- Music server configurations, usernames, and passwords stay on this computer; cloud sync and configuration exports leave them out.
  With cloud sync on, cover addresses of server songs are written to your remote target. They contain the server's domain or IP,
  but no password or signature.
- Playback history and stats are not written back to third-party platforms by default. Only after you turn on
  listening history sync in Settings → Accounts are song / video IDs, listening time and playback progress sent to
  NetEase Cloud Music or Bilibili under your account, or song IDs and listening times to your own music server.
  Login, search, playback, comments, and other requests are still processed by the respective platforms.
- You decide which websites a mod can reach and what it can see, when installing it and later on its page. A mod with network access can send away what it sees.
  Mod data, settings, and the mod's own sign-in stay on this computer; cloud sync and configuration exports leave them out. Platform credentials are never given to mods.
- Music mood recognition is on by default. With NetEase Cloud Music as the source, song IDs are sent to NetEase
  to look up labels; on-device analysis makes no online lookup.
- Listen Together exchanges session information with the configured server and room members.
  The default server is `https://neriplayer.hancat.work`, and temporary playback URL sharing is enabled by default.
  You can change the server and disable URL sharing in Settings.
- LAN Listen Together connects directly within the local network: the host listens on one WebSocket
  port and one media port and announces the room over mDNS. Audio is served only to members that
  completed the handshake, using a per-session token that stops working when they leave.
- Letting other apps read lyrics is off by default. When on, it listens on one `127.0.0.1` port that other devices can't reach,
  and programs on this computer with the access token can read only the current song, position, and lyrics.
  The token stays out of cloud sync and configuration exports and can be replaced at any time.
- Release builds use application-encrypted files for platform authorization and sync credentials.
  Debug builds use plaintext credential files; the two have different security boundaries.
- Full configuration exports support password encryption. Including login state may add cookies, tokens, and sync passwords.
  Store them securely and avoid sharing them publicly.
  Local databases, logs, and crash reports may also contain personal library details and paths.
- Third-party platforms and sync services control their own access logs, retention policies, and risk-control rules.
