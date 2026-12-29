# Fork features

What this fork adds on top of [Zed](https://github.com/zed-industries/zed). Everything else works as it does in Zed.

## Panels in their own windows

The Agent panel and the Outline panel can each be moved out of the main window into a separate window, for example to put it on a second monitor.

### Moving panels out and back

- Right-click the panel's icon in the status bar and choose **Move to New Window** or **Move Back to Dock**.
- The Agent panel has a button for this in its toolbar. A panel window also offers a way back to the dock.
- From the command palette, use **workspace: move panel to window** or **workspace: move panel to dock**. The latter brings all separate panels back.

Your Agent conversation and unsent draft carry over when the panel moves.

### Working across windows

- The panel keeps following your work: the Outline panel tracks the editor in the main window.
- Files and other content opened from the panel appear in the main window, which comes to the front.
- Many keyboard shortcuts for the main window also work from a panel window.
- Menus, dialogs and notifications can appear in the panel window you are using.
- Closing a panel window hides the panel. Open the panel again as usual to get the window back.

### Windows that stay where you put them

- A panel window is a separate window: it can be behind the main window, and moving or minimizing one does not affect the other. It closes with its main window.
- When you switch projects within a main window, the panel window shows that project's panel.
- Which panels are in separate windows, and their size, are remembered after a restart. Position and monitor are too, where your desktop allows it.
- Each project remembers this too, so closing it and opening it again later brings its panel windows back. A panel you moved back to the dock stays docked.
- If the main window already has panel windows of its own, or you have docked one there, it keeps its own arrangement when you open another project in it.
- If a monitor is no longer connected, the window is brought back onto one that is.

## Menu descriptions in narrow windows

The description shown next to a highlighted menu or list item is placed wherever there is room, so it stays readable in narrow windows.

## Limitations

- Tried on Linux, and only briefly on macOS. Windows is not supported.
- On macOS, panel windows cannot be added to native window tabs.
- On Wayland, the desktop chooses where panel windows open and on which monitor.
- Only the Agent and Outline panels can be moved into their own windows.
