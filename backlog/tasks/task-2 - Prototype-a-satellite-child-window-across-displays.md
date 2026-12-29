---
id: TASK-2
title: Prototype a satellite child window across displays
status: In Progress
assignee: []
created_date: '2026-12-29T15:08:02Z'
updated_date: '2026-12-29T17:00:16Z'
field_updated_at:
  content: '2026-12-29T17:00:16.164Z'
  status: '2026-12-29T17:00:16.164Z'
labels:
  - macos
milestone: m-0
dependencies:
  - TASK-1
documentation:
  - doc-1
priority: high
type: spike
ordinal: 2000
workflow_history:
  - at: '2026-12-29T15:08:02Z'
    status: To Do
  - at: '2026-12-29T17:00:16Z'
    from: To Do
    status: In Progress
    checked: {ac: [2]}
---

## Description

<!-- SECTION:DESCRIPTION:BEGIN -->
Throwaway code that decides whether the child window approach holds.

Try `addChildWindow:ordered:NSWindowAbove` with the child on a second display, with "Displays have separate Spaces" both on and off, and with the editor full screen. Also try attaching to a minimised editor.

If a child window disappears or misbehaves, the fallback is to reorder windows manually when the editor becomes main, which means handling moving, hiding and Spaces ourselves. Ask before taking that route. A floating window level is not acceptable because it covers other apps.
<!-- SECTION:DESCRIPTION:END -->

## Acceptance Criteria
<!-- AC:BEGIN -->
- [ ] #1 Results for each combination are recorded in this task
- [x] #2 A go or no-go on child windows is stated
<!-- AC:END -->

## Comments

<!-- COMMENTS:BEGIN -->
created: 2026-12-29T16:08:11Z

---

Not run yet. TASK-3 to TASK-6 were written on the assumption that the answer is go. If it is no-go, the window code from TASK-3 has to be revisited.

---

created: 2026-12-29T17:00:16Z

---

No-go. macOS 15.6.1, two displays, "Displays have separate Spaces" on: a child window moved to another display keeps its owner's Space, so it is not drawn on either display. Seen in Zed (the satellite's position was on the built-in display, its Space was the editor's) and reproduced with plain AppKit windows. An ordinary window follows its display. None of the seven collection behaviours tried helps (default, fullScreenAuxiliary, managed with it, moveToActiveSpace, canJoinAllSpaces, transient, stationary). Attaching a window that is already on another display pulls it to the owner's display.

Not tried, because the decision below makes them moot: separate Spaces off, a full-screen editor, attaching to a minimised editor.

Alternatives: attach only while both windows are on the same display (worked in simulated drags with plain windows), or reorder windows manually. Ben chose neither: satellites are always separate windows, on every platform.

---
<!-- COMMENTS:END -->
