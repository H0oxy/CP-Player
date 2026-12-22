# Automatic microphone ducking

The feature is off by default. Enable it in the dock to monitor the Windows
default input or one selected input. When the signal crosses the threshold,
Luma lowers the music on the stream. With a separate device or Luma Bridge,
headphone volume stays unchanged unless monitor ducking is enabled. With one
output, both listeners hear the same mix.

The microphone is a level detector. Background noise and loud keyboard
sounds can trigger it. Choose a threshold above the room noise and below
your normal speaking level. OBS microphone mute does not mute this separate
input. Disable ducking when you do not want Luma listening to the device.
Input samples are never stored, played back, logged or sent over the network.

## Audio path

- One CPAL input stream only while enabled. The callback computes mean
  square power over consecutive 10 ms windows using the native rate and
  channel count. Two hot windows trigger a hold. For the next 250 ms,
  syllables up to 6 dB below the threshold can also renew the hold.
  Only fresh above-threshold speech renews that 250 ms window. Persistent
  lower room noise therefore cannot lock the music at low volume.
- The primary output applies a stereo gain ramp to the combined track mix.
  Attack takes up to 30 ms. A linear amplitude ramp used to raise the
  perceived level abruptly just after a pause. Release now follows a
  smoothstep curve in decibels with a flat slope at each end. Interpolate
  the gain in spans of up to 128 frames. Retain the remaining time on
  both outputs across callbacks and track changes. Speech during the
  ramp lowers the music from its current gain and resets the release.
  The hardware mirror
  receives the attenuated stream mix once. Bridge uses the same stream mix.
  Existing user volume controls stay independent. The visualizer samples
  the music before this attenuation.
- A change of input retires the previous capture. Device or permission
  failure restores normal gain and retries every five seconds. A missing
  named input never falls back to another microphone. Closing Luma releases
  the input.

## Settings and checks

| Setting | Default | Range |
| --- | --- | --- |
| `ducking` | false | Enable the input detector |
| `ducking_device` | empty | Default input or an exact input name |
| `ducking_threshold` | −36 | −60 through −10 dBFS |
| `ducking_reduction` | 12 | 3 through 30 dB |
| `ducking_hold_ms` | 1200 | 200 through 4000 ms of silence before recovery |
| `ducking_release_ms` | 900 | 100 through 3000 ms from ducked to normal |
| `ducking_monitor` | false | Apply to a separate monitor too |

The private settings endpoint lists input names. Only the private dock
receives `ducking_status` (off, connecting, listening, speaking, unavailable).
Unit tests use synthetic samples and callbacks for transient rejection,
handoff, channel routing, timing, missing input and malformed configuration.
The settings test checks validation, persistence and widget isolation.

The old 300 ms hold allowed the volume to rise in ordinary short speech
pauses. Synthetic tests now renew the deadline across a one-second pause,
check the midpoint and end of a 1.4 second release, interrupt a second
release with renewed speech and verify that
sub-threshold audio alone can neither trigger nor sustain the detector.
