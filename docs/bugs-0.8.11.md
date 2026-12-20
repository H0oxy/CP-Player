# Compact island backdrop in 0.8.11

- **Symptom** The mini island looked almost black on dark covers, particularly with music glow disabled.
- **Cause** Lowering compact artwork opacity from 0.38 to 0.16 compounded the existing brightness filter. The dock mockups used solid backgrounds. The preview also inherited the sidebar width as its left opacity before the first stereo update, invalidating its background.
- **Fix** Use 0.48 times the existing artwork brightness adjustment and a subtle gradient from the interpolated cover color behind the blur. Keep it independent of the optional stereo lights. Reuse the current cover in both dock previews and initialize left opacity to zero locally.
- **Verification** Compared ten local covers in Edge with music glow off. White against sampled background pixels above and below the title had at least 7.9 to 1 contrast. Checked the packaged mini viewer, dock preview and all six theme changes during local playback.
