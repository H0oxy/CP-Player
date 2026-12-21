<p align="center">
  <img src="web/icon.png" width="72" alt="">
</p>
<h1 align="center">Luma</h1>
<p align="center">
  <strong>A music player for your OBS stream.</strong><br>
  Give viewers a turn at the queue, then pick up your playlist where it left off.
</p>

<p align="center">
  <a href="https://github.com/H0oxy/Luma/releases/download/v0.8.1/Luma_Setup_0.8.1.exe"><strong>Download for Windows</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/H0oxy/Luma/releases/download/v0.8.1/Luma_Portable_0.8.1.zip"><strong>Portable ZIP</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/H0oxy/Luma/releases/download/v0.8.1/Luma_Guide.html">Setup guide (EN / RU)</a>
</p>

![Island, Windows XP and Poster respond to new requests and track changes on a sunset backdrop](docs/media/luma-widgets.gif)

## Your side of the stream

Play music from **YouTube** and **SoundCloud**. Drag songs into order and adjust your headphones and stream independently, right inside OBS.

![Luma's wide dock with a donation request, a Twitch request, the next songs and separate volume controls](docs/media/luma-dock.png)

**Let chat pick the next song.** Take requests through Twitch Channel Points, DonationAlerts, DonateX or Donatty. Set your own limits and let paid requests go next without cutting off the current viewer's song.

## What your viewers see

<table>
<tr>
<td width="31%" valign="middle">
  <img src="docs/media/luma-dock.gif" width="300" alt="Opening the gallery, previewing Windows XP and choosing Poster">
</td>
<td width="69%" valign="middle">
  <h3>Nine ways to show what’s playing</h3>
  <p>Click the preview in the dock to switch designs. Each one has its own animations for incoming requests and track changes.</p>
  <img src="docs/media/luma-styles.png" alt="Panorama, Ticket, Mist, Orbit and Cassette over a mountain sunset">
  <p>Keep it small, show the cover or play a synced clip. <strong>Auto</strong> looks for motion and folds still artwork back into a compact player.</p>
  <p>For <strong>Liquid Glass</strong> and a dedicated music source, install the optional Luma Bridge from Settings and restart OBS Studio 33.</p>
</td>
</tr>
</table>

<details>
<summary><strong>Get started on Windows x64</strong></summary>

1. Run the installer or unpack the entire Portable ZIP and launch `CP_Player.exe`. Luma keeps the original filename for upgrades.
2. In OBS, add `http://127.0.0.1:8735/panel` as a custom browser dock. Start a playlist or paste a song link.
3. Add `http://127.0.0.1:8735/widget` as a **500 × 440** browser source. Click the preview in Luma to choose a design.

Luma follows the Windows display language. Switch between English and Russian in **Settings → Language**. You can listen without a Twitch account.

</details>

<p align="center">
  <a href="https://github.com/H0oxy/Luma/releases/tag/v0.8.1">What’s new in 0.8.1</a>
  &nbsp; · &nbsp;
  <a href="docs/donations.md">Donation setup</a>
  &nbsp; · &nbsp;
  <a href="docs/bugs-bridge.md">OBS Bridge</a>
  &nbsp; · &nbsp;
  <a href="docs/development.md">Build from source</a>
</p>
