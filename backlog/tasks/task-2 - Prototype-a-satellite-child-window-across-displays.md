---
id: TASK-2
title: Prototype a satellite child window across displays
status: To Do
assignee: []
created_date: '2026-12-29T15:08:02Z'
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
- [ ] #2 A go or no-go on child windows is stated
<!-- AC:END -->
