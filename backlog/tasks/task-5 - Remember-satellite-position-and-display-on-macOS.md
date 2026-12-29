---
id: TASK-5
title: Remember satellite position and display on macOS
status: In Progress
assignee: []
created_date: '2026-12-29T15:08:02Z'
updated_date: '2026-12-29T17:13:37Z'
field_updated_at:
  status: '2026-12-29T16:08:12.871Z'
  content: '2026-12-29T17:13:37.189Z'
labels:
  - macos
milestone: m-0
dependencies:
  - TASK-3
documentation:
  - doc-1
priority: high
type: feature
ordinal: 5000
workflow_history:
  - at: '2026-12-29T15:08:03Z'
    status: To Do
  - at: '2026-12-29T16:08:12Z'
    from: To Do
    status: In Progress
  - at: '2026-12-29T17:13:37Z'
    checked: {ac: [1]}
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
About 60 lines plus tests. It is required that a satellite reopens at its last position on its last display. Bounds and display are already saved, per window and per project. In `crates/workspace/src/hosting.rs`:

- A new satellite opens on the primary display. Use the editor's display (`open_satellite`).
- Only X11 fits restored bounds to the screen (`fit_to_displays`). On macOS coordinates are per display, so apply `fit_to_monitors` to the target display's visible bounds.
- Do not save bounds while the window has no screen, or the saved placement is overwritten (`record_bounds`).
- Check that moving the editor, which drags child windows with it, still saves the new position.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [x] #1 Position and display survive a restart
- [ ] #2 At least 100px stays visible after a resolution change
- [ ] #3 A disconnected display falls back to a connected one
<!-- AC:END -->

## Comments

<!-- COMMENTS:BEGIN -->
created: 2026-12-29T16:08:12Z

---

Written, not run on macOS. Still to check: that AppKit reports moves of a satellite dragged along by its editor, as saving relies on that, and that minimising or hiding does not save placeholder bounds. The display GPUI caches may lag behind the window losing its screen, which would get past the check in record_bounds.

---

created: 2026-12-29T17:13:37Z

---

Position and display survive a restart on macOS with the satellite and the editor on different displays, both checked by Ben and seen in the window server's Space assignment. Not tried on macOS: a resolution change and a disconnected display.

---
<!-- COMMENTS:END -->
