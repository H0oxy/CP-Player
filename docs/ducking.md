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
  channel count. Two hot windows trigger a 300 ms hold. Only activity time
  and detector settings cross between callbacks.
- The primary output applies a stereo gain ramp to the combined track mix.
  Attack takes up to 30 ms and release up to 500 ms. The hardware mirror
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
| `ducking_monitor` | false | Apply to a separate monitor too |

The private settings endpoint lists input names. Only the private dock
receives `ducking_status` (off, connecting, listening, speaking, unavailable).
Unit tests use synthetic samples and callbacks for transient rejection,
handoff, channel routing, timing, missing input and malformed configuration.
The settings test checks validation, persistence and widget isolation.
