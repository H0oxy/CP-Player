# Viewer widget fixes in 0.8.5

## Missing track transitions in small and video layouts

- **Symptom** The gallery changed titles abruptly in every small and video layout. Only the expanded covers animated.
- **Cause** The transition still targeted two elements removed during the redesign. Counting animations on the whole page also counted hidden covers and transport controls.
- **Fix** Run each transition on the active theme and layer. Keep a temporary still frame when an outgoing card includes video. Move the existing muted video element on theme changes.
- **Verification** In Edge, inspect animations on visible descendants of each of the fifteen cards. Switch themes during a local clip and check that its clock advances with no extra media load. Rapid skips must remove temporary layers.

## Late confirmation during dismissal

- **Symptom** An order could finish fading out while the result was being shown.
- **Cause** The pending and final states share one card. Animating its children does not cancel the parent exit.
- **Fix** Cancel the exit before revealing the accepted or rejected state. The original widget queue still owns order IDs, grouping and deadlines.
- **Verification** Deliver acceptance 1.69 seconds into the pending card's 1.8-second hold. Verify the card remains visible, then send twelve more orders and update a member of the group.

## Long labels in the dock preview

- **Symptom** Clock updates could interrupt the marquee.
- **Cause** Each snapshot supplied a new track object even when the displayed text was identical.
- **Fix** Preserve the text nodes until the entry ID, metadata or attribution changes. Measure overflowing text after layout.
- **Verification** Compare the same title element across consecutive dock updates. Verify that a long title scrolls after automatic collapse.
