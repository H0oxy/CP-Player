# <img src="web/icon.png" width="40" height="40" align="absmiddle" alt=""> CP Player

A Windows music player for Twitch streamers. Viewers request songs with Channel Points, your playlists fill the gaps, and an animated OBS widget shows what's playing.

[**Download Portable ZIP**](https://github.com/H0oxy/CP-Player/releases/download/v0.7.1/CP_Player_Portable_0.7.1.zip) · [Windows installer](https://github.com/H0oxy/CP-Player/releases/download/v0.7.1/CP_Player_Setup_0.7.1.exe) · [All releases](https://github.com/H0oxy/CP-Player/releases) · [Russian setup guide](guide/Гайд.html)

![The OBS widget displays track details, folds into a compact bar, fades out and opens again](docs/images/widget.gif)

The widget opens with the first sound of a track, then shrinks to a compact bar. Pick the delay, switch between cover art and muted video, or hide the widget. Five bars follow the music. The moonlit backgrounds are part of these demos. The OBS source is transparent.

## Start listening

1. **Portable** — extract the entire ZIP into a writable folder and run `CP_Player\CP_Player.exe`. Keep the `tools` folder next to it. Open `Гайд.html` for the offline guide. **Installer** — run the setup EXE for a per-user installation with Start menu integration and an optional desktop shortcut.
2. Click the tray icon to open the [local panel](http://127.0.0.1:8735/panel). The interface is in Russian. On first launch the Twitch tab opens automatically.
3. Open Playlists to search by title, paste a link or import a playlist. You can play music without signing in to Twitch. Drag tracks to reorder them.

| Playback and viewer queue | Playlists |
| :---: | :---: |
| ![Now playing with separate headphone and stream volume controls](docs/images/now-playing.png) | ![Playlist editor showing the active playlist and the next song](docs/images/playlists.png) |

**Updating** — quit the player from the tray first. Keep your settings, playlists, history and Twitch credentials next to the executable. Never share `player_token.json` or redistribute a folder you've used to sign in.

## Take requests on Twitch

![A new viewer request temporarily replaces the compact track bar and then fades back to the current song](docs/images/request.gif)

1. Register a public application in the [Twitch developer console](https://dev.twitch.tv/console/apps) with `http://localhost` as its redirect URL.
2. Paste the Client ID into the Twitch tab, sign in with the device code and create the music rewards in the panel. CP Player manages only the rewards it creates.
3. Set duration limits, allowed domains, minimum views and likes, or block words, patterns and links. Viewer requests normally wait for the playing track to finish. Immediate requests interrupt background music and resume it afterwards.

Skipping a request before 30 seconds of rendered audio asks Twitch for a refund. Removed, rejected and unfinished requests are canceled. Pending decisions stay in history until Twitch confirms them.

## Connect OBS Studio

Start CP Player first. Add these URLs to OBS using the default local port.

| OBS item | URL | Size |
| --- | --- | --- |
| Browser Source | `http://127.0.0.1:8735/widget` | 500 × 170 for artwork or 500 × 440 for video |
| Custom Browser Dock | `http://127.0.0.1:8735/panel` | Resizable controls |

The widget is silent. For independent headphone and stream mixes, install [VB-CABLE](https://vb-audio.com/Cable/) separately.

1. In CP Player, select your headphones for personal listening and **CABLE Input** as the stream device.
2. In OBS, add an **Audio Input Capture** source and select **CABLE Output**.
3. Play a song and check the OBS mixer. Keep monitoring off for that source if you already hear the player in your headphones. Avoid capturing the cable twice or mixing in a second copy through Desktop Audio.

## If playback stops

- **Interrupted track** — the player retries twice from the position reached by the output device. If neither attempt succeeds after playback has started, it pauses and keeps the queue in place. Press Play to retry or Skip to advance.
- **Missing stream device** — restore the device in Windows or select another stream output, then press Play. A viewer request requires the configured stream device to accept audio.
- **Playlist save error** — leave the player open, fix the storage or permissions problem and retry saving from the panel.

## Build and test

CP Player is written in Rust and embeds the panel and widget. See [development and testing](docs/development.md) for the Windows x64 toolchain, build scripts and tests. [Playback and integration notes](docs/bugs.md) document fixes and remaining edge cases.

Both 0.7.1 downloads include [yt-dlp 2026.10.26](https://github.com/yt-dlp/yt-dlp/tree/2026.10.26), [Deno 2.9.8](https://github.com/denoland/deno/tree/v2.9.8) and the [Gyan Windows build](https://www.gyan.dev/ffmpeg/builds/) of [FFmpeg 9.0.2](https://github.com/FFmpeg/FFmpeg/tree/n9.0.2). See each upstream project for source code and license terms. No separate Python, Rust or JavaScript runtime is required to run the player.
