# zycode companion for the Omarchy bar

One icon in the bar of [Omarchy](https://omarchy.org) 4 that shows what all zycode sessions do: the progress of a swarm (`2/7`), and how many approvals and questions wait for you. It reads a small file, so it works without the desktop app, also for `zypi` and VS Code.

**Status: not run in Omarchy yet.** The tests cover the part that reads the file (`Model.js`). The widget ran once in Qt 6.4 with stand-ins for the parts of the shell.

## Install

1. In `agent.toml` of the zycode home (`~/.zycode`), turn on the file:

   ```toml
   [avatar]
   status_file = true
   ```

   The daemon reads the change within 5 seconds.
2. Copy this folder into the plugin folder of Omarchy, and enable it:

   ```bash
   cp -r zycode.companion ~/.config/omarchy/plugins/
   omarchy-shell shell rescanPlugins
   omarchy plugin enable zycode.companion
   ```

A plugin of Omarchy is code without a sandbox: read `Widget.qml` and `Model.js` before you enable it.

## Use

- The icon has the alert color while something waits for you or after an error. A turn that ended shows for one minute.
- A click runs `openCommand` of the settings of the widget. The default brings the window of the desktop app to the front. When you close that window to the tray, set `openCommand` to the command that starts zycode on your computer: a second start shows the window again.
- The widget never answers an approval.

## The file

The daemon writes `daemon/companion.json` in the zycode home. Only your user can read it. It has the state, the name of a tool, counts, and the name of the folder, and never the text of a prompt, a command or an error. The daemon writes it when the state changes, and at least every 30 seconds. It removes the file when it ends.

To keep the companion of the desktop app above the other windows, use a rule of Hyprland for the window with the title `zycode companion`. NSH cannot ask for that on Linux.
