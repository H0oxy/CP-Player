# Automatic processing at a track change

The player uses measurements of the two recordings. There are no rules
for a specific artist, title, download source, screenshot or playlist.
The [menu inventory](mydata/spotify_transition_options.txt) describes
user-supplied visual references. It does not specify another player's
internal algorithm. [Harmonic ordering](harmonic.md) chooses neighbours.
The final decision uses their actual decoded stereo audio.

## Playlist marks

**Symptom.** The panel showed an intro of 5.5 seconds and an outro of
8.6 seconds. An automatic change could still play the incoming silence
from zero or wait until the entire outgoing file had drained.

**Cause.** The saved ending enlarged the outgoing buffer. The plan did
not receive the two marks. A standby that lost the race against EOF
could also resume as a normal start with all its leading PCM.

**Fix.** For natural transitions between eligible personal recordings,
pass both marks to the planner. Check the playing row when the playlist
finishes analysis during playback. A new measured intro invalidates a
pending plan. An alternate recording, viewer request or explicit play
cannot inherit these offsets. Read far enough past the proposed start
to check it. Respect the remaining duration of a short recording.

- Validate marks between 0.15 and 24 seconds against stereo RMS in 10 ms
  steps. Require sustained music after a quiet section and a boundary
  within 400 ms of the hint. Preserve isolated attacks, music that
  returns after a break and stereo that cancelled in the mono profile.
- Leave 40 ms before a confirmed entrance and 160 ms after a release.
  Digital silence has its own conservative detector. The displayed
  estimates can differ from the actual cuts in the transition report.
- When EOF wins, briefly check the same incoming PCM. Only a natural
  successor can discard verified padding. Retain the untrimmed samples
  in the profile capture. Move the playback clock by the discarded
  frame count exactly once. Manual Next, seek, resume, repeat and
  interruptions do not use that fallback.

**Verification.** PCM tests check both modes, stale hints, late standby,
an entirely quiet head and opposite-phase stereo. The Windows loopback
test `crossfade_honors_confirmed_marks` uses known 5.5 and 8.6 second
edges and checks the incoming position and outgoing timing.

## A musical entrance near a quiet intro mark

The mark estimates a level change. A repeated instrumental opening can
start at frame zero and fail the silence check even when a later attack
is a better entrance. Smart playback can now compare two complete plans
when the first has no beat match, vocal cue or substantial intro cut.
`analysis/entrance.rs` checks a steady grid, a quieter opening and
repeated level and treble contours close to a mark between 2.5 and 18 s.
It leaves 40 ms before the attack and recalculates the available overlap.
It rejects a second substantial cut or an earlier end to the first song.

The second plan must improve the rendered level cost by more than 0.4,
or gain a beat match with less than 0.3 extra cost. The preview reports
`musical_entry` and the actual offset. In the local Perfume to Crystal
Skies check, a 10.2 s mark gave a 10.07 s entry and 6.19 s of overlap.
The estimated edge tempos were 108 and 179 BPM, so the preview correctly
reported no tempo lock. Tests also cover a strong opening, a short
buffer, tied plans and ordinary playback.

## Successor with no known duration

**Symptom.** The player could wait through a silent ending even though
the next decoder already had the intro and several bars of music.

**Cause.** The overlap budget used one third of the shorter duration.
When the next source lacked metadata, calculating that budget waited
for an entire independent cache download. A single stall could consume
the time available for the transition.

**Fix.** Race the verified copy against a read on the existing standby
decoder. If the read wins, use the number of decoded frames as a lower
bound for this calculation only. Check both marks and budget the
overlap after any confirmed lead-in. Preserve all bytes if a manual
selection takes the decoder. Do not copy the temporary bound to the
entry, cache, profile or EOF checks. The outgoing source still requires
independent confirmation before authorizing a cut.

**Verification.** In
`crossfade_can_use_a_decoded_intro_before_the_incoming_duration_is_known`
the server withholds the last two seconds of a 24 s successor. Before
the fix, the previous recording kept playing through its runout. Both
ordinary and smart modes now start the overlap at 10.57 s, retain 4.99 s
of overlap and advance the incoming clock to 5.46 s. The test verifies
that the cache is incomplete and the reported duration remains unknown.

## Quiet final phrases

**Symptom.** A song can drop in level, continue for several bars, then
fade away. On two of the supplied recordings the cut lost 14.25 and
9 seconds of this quieter passage.

**Cause.** Comparing the outer third of the entire quiet passage with
its inner third made a separate ending look like one long fade.

**Fix.** On a long outgoing section, look for a sustained return first.
Also check for six consecutive seconds of stable music above the noise
floor. Measure the release against that level. This applies to smart
mixing and ordinary automatic crossfades.

**Verification.** `a_long_quiet_final_phrase_survives_its_own_release`
covers an audible second ending. The two real recordings retained their
quiet phrases, with cuts of 4.58 and 5.61 seconds at the very end.

## Lead entrances

**Symptom.** An outgoing instrumental could cover a first word. Ending it
at the word left an audible cut, especially if the new backing fell away
immediately before the singer entered.

**Cause.** A nearly constant instrumental can have a lower average level
than the voice. A fixed overlap or a gain correction measured across
both sections cannot distinguish the two.

**Fix.** Compare centre and side energy in the 240–3600 Hz band. Check
the strength, persistence and periodicity of an entrance across multiple
blocks in the following second. A steady tone, brief hit or burst of
noise is insufficient. A centred instrument can still resemble a singer.
This is a local signal heuristic, with no stems or trained voice model.

- For an early entrance, keep the original opening and adjust the
  outgoing start. For a late one, require repeated dynamics on both
  sides, compatible steady pulses and room for the previous phrase
  before choosing an interior cue.
- Open the incoming low-pass filter before the lead. Move the bass and
  high-pass the outgoing source. Compare the last 350 ms of backing
  with the incoming phrase and the old passage. A falling backing lets
  the first song sustain longer without increasing its level at the word.
- Reach the incoming source's own gain at the attack. Keep a filtered
  remnant of the first song under the lead, then taper it smoothly to
  zero. Choose the residual from measured levels and the duration from
  tempo and level, normally 350–950 ms. For an interior cue with
  repeated accompaniment, allow one extra beat (up to 600 ms) within
  the phrase. A short available buffer can shorten this tail. Protect
  the entrance from other gain adjustments, effects, loops and
  alternative timing passes.
- On the first play the running normalizer can amplify a quiet backing
  before a stronger word. With a confirmed lead, defer positive gain
  until two seconds after the overlap. Continue to measure loudness,
  attenuate loud input and protect peaks. When there is time, run
  copies of both live meters over the buffered PCM. Use their levels
  to refine the release only if the cue and lead time still agree.
  Leave the real meters untouched until the transfer succeeds.

**Verification.** Tests cover short and long instrumental openings,
uneven vocal-like energy, false positives, a late transfer, monotone
release and an exact dry suffix. On the supplied Every Time → Магдалина
files, Luma found the incoming cue at 8.97 s, the likely lead at 12.77 s
and a 5.11 s overlap. The quiet release lasts 1.31 s. These numbers
describe this edition only and do not enter playback decisions.

In an earlier first-play check without either loudness measurement,
guarding the live normalizer reduced the maximum adjacent 1 s K-weighted
difference from 8.51 to 3.16 dB. The other 14 pairs were unchanged.
With different combinations of known levels, the previous release
spanned 0.73–0.87 s.

## Processing decisions

The overlap planner keeps all selection and allocation off the audio
callback. Compare 50 ms stereo measurements including low, middle, high
and centre energy. Rhythm and phrase analysis supply the timing.

- Compare nine volume shapes including the original measured blend.
  Penalize jumps, deep holes and overlapping prominent centre parts.
  Keep the original curve when another choice offers little improvement.
- Apply independent low-end gains. A bass transfer can move to the
  beginning, centre or end. Other choices include a fast or gentle cut,
  opening or fading bass, a three-band fade, and no bass processing.
- Select an entrance or exit sweep, both, or neither. High-pass and
  low-pass sweeps can also run in opposite directions. A very bright,
  dying instrumental can retain only the air from the recording. It
  does not add a noise generator. Skip a second sweep on three-band EQ.
- Reserve reverb, delay and echo for measured spaces away from a
  prominent lead. Compare replies at half, three-quarter and full beats
  with both recordings. Taper the wet signal before the handoff.
- A loop requires an internal gap with a return, a reliable outgoing
  pulse, two similar previous instrumental patterns and no time stretch.
  Copy only existing material for 1, 2, 4, 8 or 16 beats with short
  fades. Keep the original number of frames. A gap at EOF is ineligible.
  Never combine a loop with a delayed effect.

## Checking the complete blend

A plan with at least two seconds of overlap and half a second of spare
outgoing audio can pass through a private copy of the output mixer.
Include the actual filters, bass, effect, gain return and copies of both
live normalizers. Measure differences between adjacent 400 ms and 1 s
windows at 50 ms intervals. Combine K-weighted and full-band energy.

For broad dips and peaks, try a shared gain contour within ±3 dB.
Respect measured peak headroom, smooth the gain across blocks and leave
both ends at unity. Keep a change only if it reduces the measured cost.
A joint trim preserves the ratio between the two recordings. It is
independent of the [incoming level adjustment](crossfade-levels.md).

If an audible step remains, compare a bounded set of alternative
durations. Protect the current cuts and charge a higher penalty for
losing beat alignment. Only try the full available window if the
shorter attempts leave a large difference. The comparison skips
protected lead entrances. A stalled timed transition falls back to a
plain curve without delayed effects, gain return or false sync claims.

**Late entrance.** A quiet introduction can outlast the first proposal.
If the level at handoff falls at least 4 dB below the outgoing passage,
project the gain return beyond the overlap. Look for a sustained rise
0.5–3.5 seconds later. Require support in both halves of the next second.
When both cut points can stay fixed, compare a longer blend over the
same section of the incoming recording. Never replace a protected lead.
For a beat match, consider an extension only if the overlap is at most
four seconds and the quiet opening received at least 1.5 dB of gain.
Try two bars after the rise, then up to one more bar for a boosted
opening within a four second cap. To break an existing beat match,
require the original combined cost to be at least 6 dB,
the new cost to be below 5 dB and the improvement to exceed 2.5 dB.

For a strong rise, the final attempt can carry the first recording
under the quiet opening. It holds the outgoing gain closer to unity
and reduces the incoming one by up to 3 dB at the rise. The calculation
preserves each side's bass ratio and both endpoints. Skip this shape
if the alternative already has an incoming level correction. Keep it
only after testing the result through the mixer.

On one supplied pair this extended a 3.5 s blend to 8.78 s. Across the
same opening the largest 1 s K-weighted difference fell from 7.36 to
2.84 dB. A separate trial that ended the gain return earlier gave
6.76 dB. With the outgoing normalizer still measuring the same pair,
a short synchronized proposal boosted the opening by 3.36 dB. Extending
the blend from 2.80 to 9.85 s instead reduced the largest 1 s change
from 7.22 to 3.02 dB over the first 9.85 s of incoming music. Another
outgoing track with the same opening improved from 7.11 to 2.99 dB.
The tests also cover an isolated peak, a mild gain correction and an
alternative that would discard extra music. A pause within the successor
can still be audible after the transition. It does not qualify as file padding.

The private report shows the chosen processing, maximum shared trim,
signed entrance adjustment, quiet tail, cut times and alignment. The
preview is a record of what played. It makes no new selection.

## Local verification

Set `LUMA_PAIR_DIR` to a fresh folder with two authorized, normalized
44.1 kHz stereo s16le files, `outgoing.s16` and `incoming.s16`. Optional
`cues.json` supplies playlist estimates such as `{"outro":8.6,"intro":5.5}`.
For excerpts, set `dur_a` and `dur_b` to full durations in seconds to
reproduce the playback lookahead and length limits. Optional `from` and
`to` playlist rows carry imported timing. Luma checks cues against PCM.

```text
cargo test --locked --jobs 1 --bin luma render_local_pair -- --ignored --nocapture --test-threads=1
```

This optional test uses the real planner, device transfer and callback.
It creates `mix.s16` and `mix.json`, refuses to overwrite an existing
render and checks that the incoming source becomes sample-exact after
the gain return. Keep recordings, previews and private paths outside
the repository. For the other ignored audio tests, see the
[Windows instructions](crossfade.md#verification).

## Comparison on different recordings

A local run used the 30 recordings from 15 supplied pairs. For each
source, try the 28 tracks outside its own pair. This yields 840 ordered
joins with normalized stereo audio, 29-second tails, 21-second heads
and up to 12 seconds of overlap. Compare with the automatic planner
before the processing and tempo changes. Run the Rust mixer and take
each join's largest absolute difference between adjacent windows,
advancing in 50 ms steps through the overlap.

| Measure | Previous median | Current median | Previous p95 | Current p95 |
| --- | ---: | ---: | ---: | ---: |
| 1 s K-weighted difference | 2.92 dB | 1.99 dB | 6.99 dB | 3.44 dB |
| 400 ms K-weighted difference | 3.96 dB | 2.87 dB | 9.45 dB | 5.09 dB |
| 1 s full-band RMS difference | 3.67 dB | 2.60 dB | 7.91 dB | 5.37 dB |

The 1 s K-weighted maximum decreased by at least 1 dB in 393 joins
and increased by at least 1 dB in 14. The count above 6 dB fell from
82 to zero. At 400 ms, 10 joins still exceeded 6 dB. The rhythm matcher
reported alignment in 86 joins, up from 37. The extra decision pass
cost CPU time. In the optimized local harness, median plan preparation
rose from about 7 to 31 ms and p95 from 9 to 110 ms.

A separate check rendered all 15 supplied pairs with the original
decodes, three transcodes (AAC, MP3 and Opus), 218 ms of leading and
235 ms of trailing padding, a 3 dB drop on either side and an 8 dB drop
on both. All 29 measurable edge tempos stayed within 1.5% of the
original estimate allowing half or double time. One ending lacked
reliable support. Some durations and cues changed with encoding and
relative gain. These re-encodes do not simulate every alternative
master, edit or live recording.

These comparisons reuse the development recordings and can include a
different part of the music when cue selection changes. Several larger
differences occurred when the new detector preserved an audible intro
that the earlier build skipped. The numbers describe level continuity.
They cannot establish the correctness of every beat or listener preference.
