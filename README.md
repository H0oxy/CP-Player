<p align="center">
  <img src="web/icon.png" width="72" alt="">
</p>
<h1 align="center">Luma</h1>
<p align="center">
  <strong>A music player for your OBS stream.</strong><br>
  Give viewers a turn at the queue, then pick up your playlist where it left off.
</p>

<p align="center">
  <a href="https://github.com/H0oxy/Luma/releases/download/v0.8.4/Luma_Setup_0.8.4.exe"><strong>Download for Windows</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/H0oxy/Luma/releases/download/v0.8.4/Luma_Portable_0.8.4.zip"><strong>Portable ZIP</strong></a>
  &nbsp; · &nbsp;
  <a href="https://github.com/H0oxy/Luma/releases/download/v0.8.4/Luma_Guide.html">Setup guide (EN / RU)</a>
</p>

<p align="center">
  <img src="docs/media/luma-island-mini.gif" width="100%" alt="Island expands for two requests in a row, then returns to Mini as Midnight City and Space Song play">
  <br>
  <strong>Island in Mini mode</strong> opens for two back-to-back requests, then folds into a single line.
</p>

## Your side of the stream

Play music from **YouTube** and **SoundCloud**. Drag songs into order and adjust your headphones and stream independently, right inside OBS.

Click the current cover to open the track. **Jam** finds up to 50 similar songs. Add individual tracks or the whole mix to a playlist or to **My queue** for this session. Viewer requests take priority and can be cleared separately.

![Luma's wide dock with a donation request, a Twitch request, the next songs and separate volume controls](docs/media/luma-dock.png)

**Let chat pick the next song.** Take requests through Twitch Channel Points, DonationAlerts, DonateX, Donatty, DonatePay or Donatello. Set your own limits and let paid requests go next without cutting off the current viewer's song.

**In the development build**, create a [mix by tempo and key](docs/harmonic.md), enable [adaptive crossfades](docs/crossfade.md) or keep your personal queue going with [Endless Jam](docs/interactions.md). You can also [lower the music while speaking](docs/ducking.md), configure Twitch commands and roulette, and [save an OBS stream as a playlist or Luma Wrapped card](docs/airtime.md).

## What your viewers see

Pick from **nine widget designs**. Watch how a request lands and the next track takes over.

<table>
  <tr>
    <td width="50%" align="center">
      <strong>Poster</strong><br>
      <img src="docs/media/luma-poster.gif" width="100%" alt="A request for See You Again slides to the front of a stack of album covers">
    </td>
    <td width="50%" align="center">
      <strong>Orbit</strong><br>
      <img src="docs/media/luma-orbit.gif" width="100%" alt="A ring pulses around the cover and changes color as 360 gives way to Wait">
    </td>
  </tr>
  <tr>
    <td align="center">
      <strong>Cassette</strong><br>
      <img src="docs/media/luma-cassette.gif" width="100%" alt="The reels spin as a viewer's request for Blinding Lights appears on the cassette label">
    </td>
    <td align="center">
      <strong>Windows XP</strong><br>
      <img src="docs/media/luma-windows-xp.gif" width="100%" alt="A blue desktop window confirms a request for Instant Crush and brings back the green equalizer">
    </td>
  </tr>
  <tr>
    <td align="center">
      <strong>Panorama</strong><br>
      <img src="docs/media/luma-panorama.gif" width="100%" alt="The waveform follows the music as a new cover sweeps across the player">
    </td>
    <td align="center">
      <strong>Ticket</strong><br>
      <img src="docs/media/luma-ticket.gif" width="100%" alt="A concert ticket confirms a request for Space Song with an orange check mark">
    </td>
  </tr>
</table>

### Try a different look

<table>
  <tr>
    <td width="31%" valign="middle">
      <img src="docs/media/luma-dock.gif" width="300" alt="Opening the gallery, previewing Windows XP and choosing Poster">
    </td>
    <td width="69%" valign="middle">
      <p>Click the widget preview in the dock to open the gallery. Choose a design, then try <strong>Mini</strong>, <strong>Cover</strong> or a synced <strong>Clip</strong>.</p>
      <img src="docs/media/luma-mist-auto.gif" width="100%" alt="Mist expands over a mountain sunset to show the new song and folds back into a translucent strip">
      <p><strong>Mist in Auto mode</strong> opens up for each new track. If the video is a still cover, the widget shrinks back down after a few seconds.</p>
    </td>
  </tr>
</table>

For **Liquid Glass** and a dedicated music source, install the optional Luma Bridge from Settings and restart OBS Studio 33.

<details>
<summary><strong>Get started on Windows x64</strong></summary>

1. Run the installer or unpack the entire Portable ZIP and launch `luma.exe` from the `Luma` folder.
2. In OBS, add `http://127.0.0.1:8735/panel` as a custom browser dock. Start a playlist or paste a song link.
3. Add `http://127.0.0.1:8735/widget` as a **500 × 440** browser source. Click the preview in Luma to choose a design.

Luma follows the Windows display language. Switch between English and Russian in **Settings → Language**. You can listen without a Twitch account.

</details>

<p align="center">
  <a href="https://github.com/H0oxy/Luma/releases/tag/v0.8.4">What’s new in 0.8.4</a>
  &nbsp; · &nbsp;
  <a href="docs/donations.md">Donation setup</a>
  &nbsp; · &nbsp;
  <a href="docs/bugs-bridge.md">OBS Bridge</a>
  &nbsp; · &nbsp;
  <a href="docs/development.md">Build from source</a>
</p>
