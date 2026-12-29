---
id: TASK-5
title: Remember satellite position and display on macOS
status: To Do
assignee: []
created_date: '2026-12-29T15:08:02Z'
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
- [ ] #1 Position and display survive a restart
- [ ] #2 At least 100px stays visible after a resolution change
- [ ] #3 A disconnected display falls back to a connected one
<!-- AC:END -->
