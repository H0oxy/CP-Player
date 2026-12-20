# <img src="web/icon.png" width="40" height="40" align="absmiddle" alt=""> CP Player

[**На русском ↓**](#ru)

A Windows music player for Twitch streamers. Viewers request songs with Channel Points, your playlists fill the gaps, and an animated OBS widget shows what's playing.

[**Download Portable ZIP**](https://github.com/H0oxy/CP-Player/releases/download/v0.7.2/CP_Player_Portable_0.7.2.zip) · [Windows installer](https://github.com/H0oxy/CP-Player/releases/download/v0.7.2/CP_Player_Setup_0.7.2.exe) · [All releases](https://github.com/H0oxy/CP-Player/releases) · [Russian setup guide](https://github.com/H0oxy/CP-Player/releases/download/v0.7.2/CP_Player_Guide_RU.html)

![The OBS widget displays track details, folds into a compact bar, fades out and opens again](docs/images/widget.gif)

The widget opens with the first sound of a track, then shrinks to a compact bar. Pick the delay, switch between cover art and muted video, or hide the widget. Six bars follow the music in both sizes. The moonlit backgrounds are part of these demos. The OBS source is transparent.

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

## How the next track is chosen

CP Player prepares up to two tracks ahead. Viewer requests take priority, and the active playlist fills any remaining slots. Moving a request or switching playlists updates the selection while the current song plays.

If a YouTube track cannot start, the player looks for a matching recording on SoundCloud. It checks the artist, title and available duration data. Remove `soundcloud.com` from the allowed sites to disable this search. Once playback starts, recovery stays on the same recording.

## If playback stops

- **Interrupted track** — the player retries twice from the position reached by the output device. If neither attempt succeeds after playback has started, it pauses and keeps the queue in place. Press Play to retry or Skip to advance.
- **Missing stream device** — restore the device in Windows or select another stream output, then press Play. A viewer request requires the configured stream device to accept audio.
- **Playlist save error** — leave the player open, fix the storage or permissions problem and retry saving from the panel.

## Build and test

CP Player is written in Rust and embeds the panel and widget. See [development and testing](docs/development.md) for the Windows x64 toolchain, build scripts and tests. [Playback and integration notes](docs/bugs.md) document fixes and remaining edge cases.

See the [post-review fixes report](docs/review-fixes.md) for the verified changes, regression coverage and remaining limitations in 0.7.1.

Both 0.7.2 downloads include [yt-dlp 2026.10.26](https://github.com/yt-dlp/yt-dlp/tree/2026.10.26), [Deno 2.9.8](https://github.com/denoland/deno/tree/v2.9.8) and the [Gyan Windows build](https://www.gyan.dev/ffmpeg/builds/) of [FFmpeg 9.0.2](https://github.com/FFmpeg/FFmpeg/tree/n9.0.2). See each upstream project for source code and license terms. No separate Python, Rust or JavaScript runtime is required to run the player.

---

<a name="ru"></a>

## На русском

**CP Плеер** — музыкальный плеер для стримов на Twitch под Windows x64. Зрители заказывают треки за баллы канала. Когда очередь заканчивается, плеер возвращается к вашему плейлисту. Громкость в наушниках и на трансляции регулируется отдельно.

С первым звуком трека [виджет в OBS](docs/images/widget.gif) раскрывается и показывает обложку, название, исполнителя и ник зрителя. Через несколько секунд он сворачивается в капсулу. Когда приходит [новый заказ](docs/images/request.gif), виджет ненадолго показывает его и возвращается к текущему треку. Лунный пейзаж виден только в демонстрациях, в OBS фон прозрачный.

### Скачать и запустить

- **[Portable ZIP](https://github.com/H0oxy/CP-Player/releases/download/v0.7.2/CP_Player_Portable_0.7.2.zip)** — распакуйте архив целиком в папку, где можно сохранять файлы. Запустите `CP_Player.exe`. Оставьте папку `tools` рядом с программой.
- **[Установщик EXE](https://github.com/H0oxy/CP-Player/releases/download/v0.7.2/CP_Player_Setup_0.7.2.exe)** — установите плеер для текущего пользователя. Ярлык появится в меню «Пуск». При желании можно добавить его и на рабочий стол.
- **[Гайд на русском](https://github.com/H0oxy/CP-Player/releases/download/v0.7.2/CP_Player_Guide_RU.html)** — скачайте HTML-файл и откройте его в браузере. Внутри пошаговые инструкции по настройке плеера, Twitch, OBS и VB-CABLE. В Portable он уже есть под именем `Гайд.html`.

Нажмите на значок плеера в трее, чтобы открыть [панель управления](http://127.0.0.1:8735/panel). Во вкладке «Плейлисты» найдите трек по названию, вставьте ссылку или импортируйте целый плейлист. Для этого вход в Twitch не нужен.

Перед обновлением закройте плеер через трей. Сохраните настройки, плейлисты и историю рядом с программой. Никому не передавайте файл `player_token.json` или папку, из которой вы входили в Twitch.

### Заказы за баллы Twitch

1. В [консоли разработчика Twitch](https://dev.twitch.tv/console/apps) зарегистрируйте приложение с типом клиента `Public`. В поле OAuth Redirect URL укажите `http://localhost`.
2. Во вкладке «Twitch» вставьте Client ID, нажмите «Сохранить», затем «Войти через Twitch». Подтвердите вход от имени владельца канала и создайте награду за заказ музыки в плеере.
3. Настройте ограничения по длительности и сайтам, добавьте нежелательные слова или ссылки в стоп-лист. По умолчанию заказ ждёт окончания трека. Если включить «Заказ играет сразу», плеер прервёт фоновую музыку и продолжит её после заказа.

Если вы пропустите заказ до того, как прозвучат 30 секунд музыки, плеер запросит возврат баллов. Статус можно проверить во вкладке «История».

### Подключение к OBS и VB-CABLE

Запустите плеер и добавьте в OBS нужные элементы. Адреса ниже работают с портом по умолчанию.

| Что добавить в OBS | Адрес | Размер |
| --- | --- | --- |
| Источник «Браузер» для зрителей | `http://127.0.0.1:8735/widget` | 500 × 170 для обложки или 500 × 440 для клипа |
| Пользовательская док-панель браузера для управления | `http://127.0.0.1:8735/panel` | На ваше усмотрение |

Виджет показывает графику и клипы без звука. Чтобы управлять громкостью для себя и зрителей отдельно, установите [VB-CABLE](https://vb-audio.com/Cable/).

1. В настройках плеера выберите свои наушники в поле «Себе» и **CABLE Input** в поле «На стрим».
2. В OBS добавьте источник «Захват входного аудиопотока» и выберите **CABLE Output**. Если уже слышите плеер в наушниках, оставьте мониторинг этого источника выключенным.
3. Включите музыку и убавьте «Себе» до нуля. В наушниках станет тихо, а индикатор в микшере OBS должен продолжать двигаться. Верните громкость. Если в записи слышно эхо, проверьте, не попадает ли музыка в эфир ещё и через «Звук рабочего стола».

### Как плеер выбирает следующий трек

Плеер заранее готовит до двух треков. Сначала он берёт заказы зрителей, затем дополняет очередь треками из активного плейлиста. Если переставить заказ или сменить плейлист, плеер сразу обновит выбор.

Если трек с YouTube не запускается, плеер ищет на SoundCloud запись с тем же исполнителем и названием. Если известна длительность, он сверяет и её. Чтобы отключить поиск, уберите `soundcloud.com` из разрешённых сайтов. Если музыка уже заиграла, плеер восстанавливает ту же запись.

### Если трек оборвался

Плеер дважды пытается продолжить трек с места остановки. Если обе попытки не удались, он ставит воспроизведение на паузу и сохраняет очередь. Если пропал выход «На стрим», подключите устройство заново или выберите другое. Нажмите ▶, чтобы продолжить, или переключитесь на следующий трек вручную.
