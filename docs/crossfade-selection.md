# Comparing automatic transitions

The player can make a choice for a new pair without ratings or a reference
mix. It uses decoded stereo audio and the existing [playlist hints](crossfade-auto.md).
These are bounded signal-processing decisions. No training data, per-track
rules, new cache or external service are involved.

## Choosing a shorter synchronized phrase

[Boxsmix](https://github.com/mrboxs/boxsmix-ext/blob/master/src/spotify/transitions.ts)
and [Mix Tools](https://github.com/jeroentvb/spicetify-mix-tools/blob/main/src/services/automix.ts)
rank candidates supplied by the Spotify client. Luma computes candidates
and measures their rendered output locally. An [imported pair](spotify.md#optional-desktop-mix-export)
can also supply a timing candidate. When an aligned transition still
has a large level error, try half the phrase on the outgoing beat grid
after tempo correction. Require an even number of bars, at least four,
within one eighth of a beat. The
alternative must retain the alignment and both cuts, have at least three
seconds available and reduce the measured cost including a shortening
penalty. Keep protected vocal attacks and verified drum handoffs intact.

## Matching the tone across a beat-aligned handoff

A verified phrase can still introduce the second recording's treble too
early. The previous locked-phrase path kept the same incoming high-pass
filter for a very bright entrance and skipped the separate-stem trial.
The timing stays locked. The mixer now checks whether a different sweep
would reduce an audible step in the high band.

For overlaps of at least four seconds, compare high/mid power near both
ends of the rendered overlap. Bass transfer alone cannot trigger the
test. Require at least 4.5 dB of contrast, sufficient midrange energy,
a deviation from a smooth ramp and a step within 400 ms. The candidate
low-passes the brighter part, keeps some dry attack and opens or closes
gradually. Repeat the loudness correction and measure both parts through
the output path again. Require improvements in the average timbre error
and largest step against the original endpoints. Apply the same limits
on peaks, foreground collisions, balance and loudness as other trials.
Leave protected vocals, short transitions, loops, dedicated three-band
processing, effects and late standby alone. The result carries
`tone_match` only when the alternative wins.

When endpoints are similar, also compare each side separately in 50 ms
blocks. Require at least 650 ms in total with a high-to-mid contrast
above 3.5 dB and at least 7% of the middle band on each side. Check a
gentler sweep when the regular one is too deep. Require at least a 10%
reduction in weighted contrast and check the rendered peaks, level
steps and bias again. Keep the existing effect, lead and late-start guards.

On the 190 to 192 BPM example in the 30-track demo, both versions overlapped
for 7.335 s. The largest adjacent K-weighted one-second step fell from
1.75 to 0.99 dB and the 400 ms step from 1.68 to 1.16 dB. Of 29 marked
joins and 870 ordered pairs with no hints, 25 accepted the alternative.
The test with a gentler synthetic attack checks rejection when a smoother
high band would worsen the one-second step.

## Choosing neighbors for the same handoff

The [playlist scorer](harmonic.md) compares stored spectra and edge
shapes. A large brightness jump combined with a bass change costs more
than either alone. Two reliable direct beat grids reduce that cost within
the existing tempo correction range. At 16 beats, a dip on one side,
support from the other and similar levels on both sides of the dip are
stronger evidence than two simultaneous drops. A half-time match or
track-wide tempo alone cannot earn that reduction. Uncertain local tempo,
distant keys and large differences in speed or level still carry costs.
Saved order version 5 also tests up to nine power and bass envelopes
on compact edge measurements. See [playlist analysis](harmonic.md) for
the compatibility path and the one-time refresh of active mixes.

In 160 resampled lists from the same 30 recordings, 2,961 joins were
looked up in the 870 rendered ordered pairs without hints. The fraction
marked beat-aligned for at least four seconds rose from 21.8% to 25.8%.
These repeated combinations are a regression check on this collection.
Individual playlists can lose good pairs. Keep the original demo order
available when comparing it with a new run.

## Ending before a recorded fade

A quiet-edge detector could leave several bars of declining percussion in
the overlap. A continuous level curve could then mask the loss of rhythm.
For a smart transition, `analysis/release.rs` checks the outgoing pulse
against the full decay, including the part the quiet-edge detector would
discard. It compares two bars before each attack and three bars after it.
At least five attacks in the preceding eight beats must support the pulse.
A sudden drop, a plateau or a later rise can veto the cut. Slide two-beat
windows by a quarter beat and check the final window flush with EOF. A
return straddling adjacent blocks can otherwise go unnoticed.

The extra cut must be one to eight seconds before the original endpoint.
Replan on the shortened source and restore the absolute frame count
before comparing the renders. Preserve the incoming start and any existing
beat lock. Start at least half a second earlier, retain at least three
quarters of the original overlap and leave a second of preparation time.
Reject large new level changes. The report marks an accepted cut with
`rhythmic_exit`. The output still fades to zero under the incoming audio.

For a small tempo difference outside the ordinary drift tolerance and
within 5%, the player can count back 16, 12 or 8 beats from the new end.
Keep the pickup and test the projected accents in each third as described
in [drum alignment](crossfade-drums.md). Only stretch the outgoing audio.
A grid in one recording alone cannot establish synchronization.

## An opening without a playlist mark

The smart planner may consider 8 or 16 beats of quiet music if the
entire pattern repeats more loudly in both level and treble contours.
The second part must stay stronger, with a measured attack at its start.
Keep 40 ms of pickup. This alternative needs a known incoming budget,
an improvement of more than 0.9 in the level score and no increase in
either measured K-weighted step. Keep an existing match or lead cue.
The correlation checks are estimates and cannot identify lyrics.

## Moving an already aligned opening

When the first alignment starts near zero, check whether a repeating
pickup leads to a stronger section. Require repetition at 4, 8 or 16
beats in at least two of level, bass and treble. Compare an 8- or 16-beat
overlap centred on a measured attack with matching accents on both sides.
Limit the additional skip to 2–16 s and the outgoing cut to 8 s. Reject
a detected early lead, a stronger earlier section or a late standby.
This can skip a sampled intro. The detector cannot distinguish all
voices from instruments.

Render the alternative with its own bass swap and filters. Compare peak
level, foreground competition, and K-weighted steps at 400 ms and 1 s.
A shorter shared foreground can justify a stronger drum transient within
the short-window limit. Record the chosen alternative as `musical_entry`.

## Section changes and timing candidates

The reference export had 840 rows and 837 usable adjacent transitions.
Two rows lacked transition data. Of 200 synchronized pairs, 166 skipped
at least two seconds at the start. Of 637 unsynchronized pairs, 594
started at zero. The latter group used one preset ID, with 279 overlaps
at 5 s and 177 at 2.51 s. The IDs do not specify the actual filter curves.
This sample motivates separate candidate searches, with no external
service, private training set or song IDs needed by the player.

For incompatible tempos, preserve measured cuts and compare a 5 s
exchange and, only for substantial simultaneous foreground, a 2.5 s
one. Prefer the longer exchange when it already resolves the clash.
Keep the existing spoken-foreground check ahead of these alternatives.

For a compatible or locally recoverable pulse, check three cases.
An irregular opening can give way to a sustained return of the bass
after a break. Without a verified shared grid, use the outgoing beat
for the duration and leave the pair unmarked. A sparse instrumental
bridge requires a later return of measured accents. A repeating hook
requires multiple correlated bands before skipping a bar. A unique
detected lead blocks this search. These are signal heuristics. They
can miss a voice or treat a vocal sample as part of a repeating hook.

Compare 8, 16 and 32 beats within the 12 s budget. Compare attacks
on and between beats across three bands, then render up to three
candidates. Outgoing time stretching stays within the 8% tempo budget.
A section with an abrupt level step can receive a shared ramp of at
most 3 dB, tapering to zero at both ends. Test the actual filtered
mix again. Report the chosen section and ramp as `entry_section` and
`section_db`. Late fallback drops both along with the processing.

## Listening to each side of the mix

A change of the dominant song can be abrupt even when the sum has nearly
constant power. After choosing the source ranges, the planner runs
`strategy/preflight/audition.rs` on a private copy of the playback mixer.
Measure each stereo part after EQ, filter and effects, before the common
peak guard. The live audio path uses the same code with an empty observer.

- Accumulate bass, middle and treble energy every 50 ms. Smooth the
  listening-band power over up to nine blocks. Score the largest change
  in the incoming fraction over 400 ms, backwards motion, simultaneous
  prominent centre parts and the existing level cost of the sum.
  A centred lead is only a collision warning, not a vocal stem.
- Compare independent gain curves, a power-conserving variant when peaks
  allow it, the mix without sweep and ambience when present, and up to
  two complementary sweeps. Use the existing ambience selection to limit
  delays and reverb to gaps. Avoid stacking sweeps on three-band EQ.
- Keep both gain endpoints, low-end ratios and playback clocks. Bound
  each additional adjustment to -5 through +2 dB and report its maximum
  absolute value as `balance_db`. Limit the ramps before smoothing.
  A new trial must improve the score by more than 0.18. Neither 400 ms
  nor 1 s peak K-weighted step may rise by more than 0.1 dB in this pass.
  These tolerances compare the same timing, separate from the exit test.
- Skip this pass for a late standby, short overlap, protected vocal,
  verified drum or phrase blend, loop or sustained quiet intro handoff.
  Drop the individual correction if playback falls back to a plain curve.

## Competing midrange

Estimate the time for which both parts have prominent midrange at
comparable strength. For a sustained clash on an unaligned overlap over
five seconds, compare a 3.5–5 s version with the same cuts. For a longer
blend, also try passing the foreground through the bass swap by adjusting
the two gains in opposite directions and preserving measured combined
power. Keep this adjustment only if it reduces the weighted conflict by
at least 20% without exceeding the loudness, peak and handoff limits.
The extra gain is reported as `separation_db`. A short shared note does
not justify undoing a smooth gain change.

## Centered bass exchange

The same stereo planner runs on ordinary YouTube recordings and on
[imported Mix pairs](spotify.md#optional-desktop-mix-export). A matched
plan retains the incoming attack nearest the middle of the trimmed
overlap, within 42–58 percent. Keep the existing timing and skip the
extra trial when the musical break is elsewhere. The low-band transfer
finishes at the attack and spans about a third of a beat. The filter
passes through dry there. The two main arrangements are

- Overlapping levels with a low-pass entrance and exit.
- A quicker high-pass entrance with a sustained first half and a fading
  second half. Require at least four seconds and eight beats.

Keep the endpoint levels and recovery. If a centered overlap crowds the
midrange, compare a power-conserving adjustment and the original faders
with just the new EQ and sweep. Check the same peak, adjacent listening
levels, foreground collision and contribution changes as the other
trials. Prefer a gradual centered swap within 0.15 score units. Penalize
the fast entrance by 0.12. The comparison can run on a locked phrase
of at least 2.5 seconds, including short two-bar overlaps. Protected
vocals, loops, an active effect and a late standby stay excluded.

The preview shows channel levels in blue, the fraction of bass remaining
after EQ in yellow and the signed filter amount in purple. Anchor the
beat grid at the selected attack for centered swaps. These are control
curves. A song's own dynamics remain audible inside them.

## Verification

On the 18 supplied recordings, the new planner changed seven of
27 renders including two filter changes. For the ten exported pairs
with local editions, mean absolute incoming timing error fell from
3.251 to 0.203 s and duration error from 1.864 to 1.723 s without
feeding the export to playback. These examples guided development
and measure timing on that sample. Reordering the same 18
recordings changed three neighbors and increased the count of verified
beat matches from eight to nine across the 17 joins.

The previous check used normalized excerpts from the same recordings.
Across ten adjacent pairs with exported timing, the mean absolute
difference in incoming cue fell from 4.49 to 3.25 s without using
the export as input. For overlap length it fell from 2.48 to 1.86 s.
The late pickup accounted for most of the cue improvement. Two of
the ten pairs also accepted an imported timing candidate when provided.
These differences measure timing alone on a single sample.
A second set used 17 neighbors chosen by Luma. Across both sets,
12 of 27 rendered transitions changed. No recordings are distributed.

Run the audio and panel tests in [development](development.md).
Synthetic fixtures exercise a flat-power but sudden exchange between
channels, individual peak headroom, bass ratios, a repeated intro,
a returning phrase, a plateau and a locally supported tempo correction.
The [offline render procedure](crossfade-auto.md#local-verification)
uses the same planner, buffer transfer and device callback as playback.

On the local set of 30 recordings, 29 transitions with playlist hints
and 870 directed pairs without hints gave 42 earlier exits, 11 of them
with a verified beat match. None met the new unmarked opening test.
The benchmark used normalized stereo PCM. The live player can see
different buffer lengths and running gain estimates.

In the updated demo, transitions 4 and 5 started 2.62 and 3.58 seconds
earlier. Both remained over eight seconds long. Transition 5 gained
alignment at 114 to 110 BPM. The maximum adjacent one-second K-weighted
change fell from 1.91 to 1.53 dB there, while the 400 ms change rose from
3.23 to 3.45 dB. The two cuts measured 10.27 and 14.23 seconds in both
the demo and the muted portable player with 43-second excerpts. The live
overlaps were 10.80 and 8.78 seconds. On 64-second excerpts, transition 9
received a 2 dB separate correction. Transition 18 kept the initial
balance in the player but received a 4 dB correction in the offline mix.

A separate comparison used 15 pairs of local recordings, normalized
to a target of −14 LUFS and capped at −1 dB true peak before decoding
46-second edges. Eight pairs selected a centered bass exchange, two
with new faders and six with the original level envelope. All 15 kept
the same input and output positions and overlap duration. Across the
eight changes, the largest adjacent 400 ms full-band RMS step either
held or decreased per pair. The largest one-second RMS step increased
by up to 0.28 dB on some pairs. These measurements differ from the
K-weighted acceptance test and do not establish listener preference.
