# Dock gallery and settings in 0.8.10

## Theme selection and playback

The dock and the widget preferences open the same gallery. Its choices come from the existing settings selector. The five alternate designs use the viewer templates in preview mode. The island uses a lightweight cover layout. Tiles reuse the current artwork and the dock spectrum. They open no media player and never issue playback commands. The active design is independent of the cover, mini, clip and hidden modes.

**Symptom** In a narrow dock a tile could enlarge immediately after opening the gallery, before the pointer moved. Rapidly switching panels could leave focus on a disappearing control.

**Cause** Scrolling the gallery under a stationary mouse can emit pointer entry events. The old panel can remain visible during a transition.

**Fix** Start inspection on pointer movement, keep the grid cells stationary, and tilt the visual layer relative to the pointer. Render the face at double resolution to keep text sharp when enlarged. Make the outgoing view inert, cancel previous transitions and return focus to the trigger. Escape closes without saving. Honor reduced motion.

**Verification** Edge exercised both entry points at widths from 300 to 1920 px, rapid toggling, pointer tracking, reduced motion, an empty player, long labels and a hidden widget. A second Edge test used the unpacked portable build, a muted local recording, an actual cover and the viewer page. All six themes appeared without changing the playback session. Restarting that copy preserved the final theme, prefetch depth and glow preference.

## Autosave from the dock

**Symptom** The dock needs to apply a theme before the settings form has ever loaded. A failed write must not leave the wrong theme marked as active.

**Cause** Form edits require a fresh settings instance, which may be absent on the Now Playing page.

**Fix** Submit only the theme and current player instance through the existing serialized autosave queue. Keep settings form validation and retry behavior. Restore the active choice on failure. Clear pending interaction on an instance change. Show validation errors next to number, site and proxy inputs.

**Verification** Node fixtures exercise theme selection before loading preferences, hovering without writing, preserving the hidden mode, retrying a failed write and restarting with the gallery open. The settings regression checks cover masked Twitch client IDs, delayed writes and numeric validation.
