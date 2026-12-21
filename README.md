# <img src="web/icon.png" width="40" height="40" align="absmiddle" alt=""> Luma

**[На русском](#ru)** · [Portable ZIP][zip] · [Windows installer][exe] · [Гайд на русском][guide] · [Release notes][release]

Play your music between viewer requests, control the queue from OBS and show the current song on stream. Luma runs on **Windows x64**. The dock, widgets and tray support English and Russian. Choose **Settings → Language** to follow the Windows display language or override it. You can listen without a Twitch account.

![The playback panel with two viewer requests, a playlist, independent volume controls and the OBS preview](docs/images/now-playing.png)

**Release status** — The download links still point to the earlier CP Player release. The Luma name and [language options](docs/localization.md) are available in the source tree.

## Start listening

1. **Portable** — [download the ZIP][zip] and extract the entire folder to a writable location. Run `CP_Player\CP_Player.exe`. **Installer** — [run the EXE][exe] for a per-user installation with a Start menu shortcut.
2. Open the [control panel](http://127.0.0.1:8735/panel) from the tray icon. In **Playlists**, paste a link, search by title or import a playlist. Drag tracks into order.
3. In **Settings → Audio**, choose your output devices. Use **Playback** to choose how many tracks to prepare. The player prepares three to five tracks in parallel, prioritizing viewer requests. If the next song needs more time, the dock shows which song is loading while the current one keeps playing.

**Updating from 0.7.2?** Quit from the tray and back up your settings, playlists and history first. Replace the whole program including `tools\_internal`. Keep your local data and never share `player_token.json`. Choose **Auto** to have the cover fold away on a timer. **Cover** now stays open.

## Put the player in OBS

Start Luma, then add these items in OBS. The addresses below use the default port.

| OBS item | Local URL | Purpose |
| --- | --- | --- |
| Custom Browser Dock | `http://127.0.0.1:8735/panel` | Control playback, playlists and settings |
| Browser Source | `http://127.0.0.1:8735/widget` | Show the viewer widget at **500 × 440** |

<p align="center"><img src="docs/images/widget.gif" width="522" alt="The Island widget changes tracks and displays a viewer request"></p>

In **Now → OBS widget**, use the four-square button to preview nine designs. Mist adds a translucent background and soft light without a plugin. Liquid Glass uses Bridge for refraction. Panorama adds a live waveform, and Windows XP shows the track in a small desktop window. Hover to enlarge a tile and click to apply it. The same source URL works for every design. The backgrounds in the animations are for demonstration. The widget is transparent in OBS. [Poster](docs/images/poster.gif) shows the next two covers behind the playing track and flips a new card forward for each request.

| Playback dock | Theme gallery | Settings |
| :---: | :---: | :---: |
| [![Playback and viewer requests](docs/images/dock.png)](docs/images/dock.png) | ![Previewing the six widget designs in the gallery](docs/images/gallery.gif) | ![Sound settings and optional effects](docs/images/settings.png) |

| Mode | On stream |
| --- | --- |
| Auto | Start with artwork. Show the muted clip when movement is detected, or fold into Mini on the timer. |
| Cover | Keep the large artwork and progress bar visible. |
| Mini | Keep the compact player visible between notifications. |
| Clip | Show any available video, even a still image. Fall back to the cover if unavailable. |
| Off | Hide the player and request notifications. Playback continues. |

Auto checks small samples of the same video stream. It stops loading a still video after about eight seconds without motion. A looping cover may look like a clip, and a long still opening may hide a real clip. Choose a fixed mode to override the decision.

<details>
<summary><strong>Send separate mixes to headphones and OBS</strong></summary>

The widget is silent. In **Settings → Audio**, select your headphones under **Monitor**. Choose **Set up** to install Luma Bridge for OBS Studio 33 on Windows x64. After the broadcast, restart OBS, open the target scene and confirm setup in the player to add **Luma · Music**. The stream output changes on the next song. Check that Desktop Audio does not capture the same music twice. You can also choose another Windows device under **Stream**.

</details>

## Take music requests from donations

Open **Settings → Viewer requests → Donation requests**. Choose a command, link or message rule and optional maximum for each currency. Check an example without spending money or showing an alert. Connect DonationAlerts, DonateX, Donatty or a local bot, then enable reception. Playback keeps the current viewer request and gives new validated donations priority by default.

[Setup, delivery and limitations](docs/donations.md) covers the local bot API, moderation, duplicate handling and the difference between paid requests and Twitch refunds.

## Take requests on Twitch

<p align="center"><img src="docs/images/request.gif" width="616" alt="Two viewer requests roll into view in sequence before the player returns to the current track"></p>

1. Register a **Public** application in the [Twitch developer console](https://dev.twitch.tv/console/apps) with `http://localhost` as its redirect URL.
2. Enter the Client ID under **Settings → Viewer requests → Twitch rewards** and sign in with the channel owner's account. Create a Channel Points reward in the player. Luma manages the rewards it creates.
3. Choose YouTube and SoundCloud under **Music sources**. Set duration, views, likes and the stop list under **Viewer requests**. **Play requests immediately** is on by default. Turn it off to let the current playlist track finish before a request starts. New requests wait for earlier requests.

If the channel has no points, use **Test request**. It plays a real track and shows an OBS notification without spending points or sending chat messages. For live rewards, the player requests refunds for rejected or removed orders and for manual skips before 30 seconds of rendered audio.

<details>
<summary><strong>Playback recovery and troubleshooting</strong></summary>

- A YouTube recording that cannot start may be matched on SoundCloud by artist, title and available duration. Switch off SoundCloud under **Music sources** to disable this search.
- During an interruption, the player attempts to continue the same recording. A prepared copy may take over. If a stream device disappears, reconnect it or choose another output.
- Settings save automatically. If a write fails, keep the player open, correct the problem and retry. Open **User guide** from the tray for instructions in the selected language. The bilingual guide also works offline.

</details>

<a name="ru"></a>

## На русском

**Luma для Windows x64** управляет музыкой прямо в OBS. Зрители заказывают треки за баллы Twitch. Когда очередь заканчивается, плеер возвращается к вашему плейлисту. Для обычного прослушивания вход в Twitch не нужен.

**[Скачать Portable][zip]** · [Установщик][exe] · [Гайд с иллюстрациями][guide] · [Что изменилось и замеры скорости][release]

Язык дока, виджетов и меню в трее можно изменить в **Настройки → Язык**. По умолчанию Luma ориентируется на язык Windows. По ссылкам пока доступен предыдущий выпуск CP Player. Переименование и выбор языка уже есть в исходном коде.

### Как запустить

1. Распакуйте ZIP целиком и запустите `CP_Player\CP_Player.exe` или установите программу через EXE.
2. Нажмите значок в трее, чтобы открыть [панель управления](http://127.0.0.1:8735/panel). В разделе «Плейлисты» найдите трек по названию, вставьте ссылку или импортируйте плейлист. Меняйте порядок перетаскиванием.
3. В «Настройки → Звук» выберите устройства. В «Воспроизведение» задайте глубину предзагрузки от трёх до пяти треков. При необходимости включите выравнивание громкости. Настройки сохраняются автоматически.

**При обновлении с 0.7.2** закройте плеер через трей и сохраните копию настроек, плейлистов и истории. Обновите программу вместе с папкой `tools`, включая `_internal`. Не передавайте никому `player_token.json`.

### Как добавить в OBS

| Что добавить | Адрес | Что увидите |
| --- | --- | --- |
| Пользовательская док-панель браузера | `http://127.0.0.1:8735/panel` | [Очередь и громкость](docs/images/dock.png), [плейлисты](docs/images/playlists.png) и [настройки](docs/images/settings.png) |
| Источник «Браузер», 500 × 440 | `http://127.0.0.1:8735/widget` | [Виджет на прозрачном фоне](docs/images/widget.gif) и [уведомления о заказах](docs/images/request.gif) |

В блоке «Виджет OBS» нажмите кнопку с четырьмя квадратами. В [галерее](docs/images/gallery.gif) доступны «Островок», «Панорама», «Постер», «Орбита», «Билет», «Кассета», «Жидкое стекло», «Дымка» и Windows XP. Полупрозрачная «Дымка» работает без плагина. Для преломления фона в «Жидком стекле» нужен Bridge. Наведите мышь на плитку, чтобы рассмотреть оформление. Нажмите, чтобы применить его без смены адреса в OBS. У [«Постера»](docs/images/poster.gif) за текущей карточкой видны обложки двух следующих треков. При заказе вперёд перелистывается карточка с названием песни и ником зрителя.

**«Авто»** сначала показывает обложку. Если в видео есть движение, включается клип без звука. Иначе карточка сворачивается по таймеру «До „Мини“». После восьми секунд неподвижного изображения плеер закрывает видеопоток. Анимированная обложка иногда выглядит как клип. Для длинной статичной заставки можно включить «Клип» вручную.

**«Обложка»** теперь остаётся раскрытой весь трек. **«Мини»** оставляет компактную карточку. **«Скрыт»** убирает виджет и уведомления. Музыка продолжает играть.

<details>
<summary><strong>Раздельная громкость и заказы Twitch</strong></summary>

Виджет работает без звука. В «Настройки → Звук» выберите наушники для себя и нажмите **«Настроить»**. После установки Luma Bridge перезапустите OBS, откройте нужную сцену и подтвердите добавление источника **«Luma · Музыка»** в плеере. Отдельная громкость заработает со следующей песни. Убедитесь, что музыка не дублируется через звук рабочего стола. В строке **«На стрим»** можно выбрать и другое устройство Windows.

В «Настройки → Заказы зрителей → Заказы за донаты» выберите правила сообщения, суммы и валюты. Проверьте пример, подключите DonationAlerts, DonateX, Donatty или своего бота и включите приём. Автоматического возврата денег нет.

Для заказов за баллы зарегистрируйте публичное приложение в [консоли Twitch](https://dev.twitch.tv/console/apps) с адресом перенаправления `http://localhost`. Вставьте Client ID в «Настройки → Заказы зрителей → Награды Twitch», войдите от имени владельца канала и создайте награду. Если баллы недоступны, попробуйте «Тестовый заказ». Трек и уведомление попадут в эфир, баллы не спишутся.

«Заказ играет сразу» включён по умолчанию. Выключите его, если хотите дослушивать текущую песню из плейлиста. Следующий заказ дождётся предыдущего. За отклонённый или удалённый заказ плеер запросит возврат баллов. При ручном пропуске возврат действует, пока прозвучало меньше 30 секунд.

</details>

## Development

[Build and test on Windows](docs/development.md) · [Release benchmarks](docs/release-0.8.0.md) · [Playback and integration notes](docs/bugs.md) · [All releases](https://github.com/H0oxy/CP-Player/releases)

Both downloads include [yt-dlp 2026.12.12](https://github.com/yt-dlp/yt-dlp/releases/tag/2026.12.12), [Deno 2.9.8](https://github.com/denoland/deno/tree/v2.9.8) and the [Gyan build](https://www.gyan.dev/ffmpeg/builds/) of [FFmpeg 9.0.2](https://github.com/FFmpeg/FFmpeg/tree/n9.0.2). See each project for source code and license terms.

[zip]: https://github.com/H0oxy/CP-Player/releases/download/v0.8.0/CP_Player_Portable_0.8.0.zip
[exe]: https://github.com/H0oxy/CP-Player/releases/download/v0.8.0/CP_Player_Setup_0.8.0.exe
[guide]: https://github.com/H0oxy/CP-Player/releases/download/v0.8.0/CP_Player_Guide_RU.html
[release]: https://github.com/H0oxy/CP-Player/releases/tag/v0.8.0
