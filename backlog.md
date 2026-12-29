# Backlog

Tickets for this fork. Each should be usable without any other context.

## Satellite windows on macOS

Panels can be popped out into "satellite windows" that stay with their editor window (see `FEATURES.md`). This works on Linux. These tickets make it work on macOS.

### Before starting

- The feature arrives with the `satellite-windows` branch ([PR #1](https://github.com/bcheidemann/zed/pull/1)). That must be merged into `ben/main` first.
- Zed code: `crates/workspace/src/hosting.rs` is the hosting layer. Panels opt in through its `Hostable` trait.
- GPUI comes from [bcheidemann/gpui](https://github.com/bcheidemann/gpui), pinned by revision in the root `Cargo.toml`. GPUI changes go in a PR to that fork's `ben/main`, followed by a revision bump here.
- **Do not upgrade to a newer upstream GPUI as part of this work.** It needs changes in hundreds of files that upstream Zed will make anyway. Keep the GPUI base at the revision upstream Zed uses.
- Keep the diff against upstream small. If a task grows well beyond its estimate, stop and ask.
- You need Xcode with the Metal toolchain, `cmake` and `rustup`. Use `cargo run`, and `./script/clippy` for linting. Testing Finder and Dock opening needs a bundled app from `script/bundle-mac`.
- The findings below come from reading code. Nothing has been built or run on a Mac, and line counts are rough estimates.

### MAC-1: Build the fork on macOS

The GPUI additions have never been compiled for macOS.

Done when: Zed builds and starts on a Mac, `cargo test -p workspace -p agent_ui` passes, and any compile errors are fixed.

### MAC-2: Prototype a child window across displays

Decides whether MAC-3's approach holds. Throwaway code.

Try `addChildWindow:ordered:NSWindowAbove` with the child on a second display, with "Displays have separate Spaces" both on and off, and with the editor full screen. Also try attaching to a minimised editor.

Done when: the results are written here. If a child window disappears or misbehaves, the fallback is to reorder windows manually when the editor becomes main, which means handling moving, hiding and Spaces ourselves. Ask before taking that route. A floating window level is not acceptable because it covers other apps.

### MAC-3: Keep satellites with their editor window

Depends on MAC-2. About 135 lines, in GPUI's `gpui_platform_macos/src/window.rs`. macOS currently ignores `WindowOptions::owner`.

- Attach an owned window as a child of its owner. Set its position before attaching, and make it key only if `focus` is set. Handle windows created hidden.
- Detach safely on close and drop, so closing the editor does not close or strand children unexpectedly.
- Owned windows: allowed beside a full-screen editor, no separate minimise, no full screen of their own, no native tabs, never the main window.

Done when: the satellite stays above its editor and comes forward with it without floating over other apps, follows it through minimise, hide and Spaces, and Settings opened from it appears on top.

### MAC-4: Keep menu items enabled while a satellite has focus

About 55 lines plus tests. Menu validation asks only the focused window (`gpui/src/app/actions.rs`), so actions that a satellite forwards to the editor will probably show as disabled. Add an availability hook in GPUI core next to `Window::on_unhandled_action`, and answer it from the editor window using the same exclusions as `forward_to_editor`.

Done when: Save, dock toggles and Command Palette are enabled and work with a satellite focused.

### MAC-5: Remember position and display

About 60 lines plus tests. **Required:** a satellite must reopen at its last position on its last display.

Bounds and display are already saved, both per window and per project. In `hosting.rs`:

- A new satellite opens on the primary display. Use the editor's display (`open_satellite`).
- Only X11 fits restored bounds to the screen (`fit_to_displays`). On macOS, coordinates are per display, so apply `fit_to_monitors` to the target display's visible bounds. At least 100px must stay visible.
- A disconnected display must fall back to a connected one.
- Do not save bounds while the window has no screen, or the saved placement is overwritten (`record_bounds`).
- Check that moving the editor, which drags child windows with it, still saves the satellite's new position.

Done when: position and display survive restart, unplugging a display and changing resolution.

### MAC-6: Zed behaviour fixes

About 60 lines plus tests.

- Opening a satellite clears its tabbing identifier, which turns off native window tabbing for the whole app. Fix this in the GPUI macOS window code, and keep satellites out of the retagging in `platform_title_bar/src/system_window_tabs.rs`.
- Finder, Dock, CLI opens and notifications can treat a focused satellite as if it were not part of an editor window. Map it to its owner with `editor_window_for` (see `zed/src/zed/open_listener.rs` and the notification code in `crates/workspace`).
- Try Cmd-W in a satellite. On Linux, Ctrl-W only reaches an editor tab on the third press, which was accepted as fine. Ask before changing it.
- Optionally add View menu entries for moving panels out and back.

### MAC-7: Verify on a real Mac

- Click, raise and focus, including opening while Zed is in the background.
- Minimise, hide app, Mission Control, Spaces and full screen with a satellite open.
- Two displays: move, unplug, change resolution, restart.
- Settings, menus, shortcuts, traffic lights, title bar dragging and native tabs.
- Closing and quitting in either order.
- A live agent thread and terminal in a satellite, including keep and reject on edits.

Done when: all of the above pass, and `FEATURES.md` no longer says macOS is unsupported.
