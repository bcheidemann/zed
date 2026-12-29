---
id: TASK-3
title: Keep satellites with their editor window on macOS
status: In Progress
assignee: []
created_date: '2026-12-29T15:08:02Z'
updated_date: '2026-12-29T17:13:35Z'
field_updated_at:
  status: '2026-12-29T16:08:11.759Z'
  content: '2026-12-29T17:13:35.956Z'
labels:
  - macos
milestone: m-0
dependencies:
  - TASK-2
documentation:
  - doc-1
priority: high
type: feature
ordinal: 3000
workflow_history:
  - at: '2026-12-29T15:08:02Z'
    status: To Do
  - at: '2026-12-29T16:08:11Z'
    from: To Do
    status: In Progress
  - at: '2026-12-29T17:13:35Z'
    checked: {ac: [2, 4]}
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
About 135 lines, in GPUI `gpui_platform_macos/src/window.rs`. macOS currently ignores `WindowOptions::owner`.

- Attach an owned window as a child of its owner. Set its position before attaching, and make it key only if `focus` is set. Handle windows created hidden.
- Detach safely on close and drop, so closing the editor does not close or strand children unexpectedly.
- Owned windows: allowed beside a full-screen editor, no separate minimise, no full screen of their own, no native tabs, never the main window.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 The satellite stays above its editor and comes forward with it
- [x] #2 It does not float over other apps
- [ ] #3 It follows its editor through minimise, hide and Spaces
- [x] #4 Settings opened from a satellite appears on top
<!-- AC:END -->

## Comments

<!-- COMMENTS:BEGIN -->
created: 2026-12-29T16:08:11Z

---

Written, not run on macOS. Owned windows are attached with addChildWindow in GPUI. A hidden one is attached when activated. Closing either window detaches first, because AppKit hides children along with a closing parent. canBecomeMainWindow reads an ivar rather than the window state, which AppKit can query while it is locked. Minimize and full screen in a satellite go to the editor window on macOS, since satellites cannot do either. Actions forwarded from a satellite are dispatched after the queued editor activation, or the editor would cover a newly opened settings window. Still to check: popping out while the editor is minimised, and activating a satellite whose editor is minimised.

---

created: 2026-12-29T17:00:16Z

---

Superseded by the TASK-2 no-go. Ben decided that satellites are ordinary separate windows on every platform, so criteria 1 and 3 no longer apply as written: a satellite can be behind its editor and does not follow it through moves, minimise or Spaces. The child window code is removed, and so are set_parent on Wayland and WM_TRANSIENT_FOR on X11. WindowOptions::owner stays, because it stops a satellite from taking shared entities away from the editor window and keeps native tabs on for the rest of the app. The X11 position hint stays too, so that a satellite reopens where it was. Satellites can be minimised and made full screen on their own again.

---

created: 2026-12-29T17:13:35Z

---

Tried by Ben on macOS 15.6.1 with two displays and separate Spaces on: dragging a satellite between displays, clicking the editor behind it, minimise and full screen on the satellite, and Settings opening in front. All work.

Forwarded actions run immediately on macOS as well. Running them after the editor's activation made the panel's focus shortcut return to the satellite, and it was not needed: GPUI opens windows from a queued task, so they come after the activation.

---
<!-- COMMENTS:END -->
