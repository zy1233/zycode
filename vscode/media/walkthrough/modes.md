# Choose how much zycode asks

The mode menu is in the header of the chat. A new chat starts in the mode of the setting `zycode.permissionMode`: **Ask** (the default), **Auto** or **Always approve**.

- **Ask**: zycode asks before each action that is not read-only.
- **Auto**: zycode runs the actions that are clearly in scope, and asks about the rest. Auto is not a sandbox. Auto can send your messages and some `bash` commands to a model.
- **Always approve**: zycode asks about nothing, `bash` included. From the menu, a warning shows before you turn it on, and it stays on for the open chat only. From the setting, every new chat starts in it, and the chat says so. It is never used in a folder that you did not trust.

The setting `zycode.permissionMode` sets the mode of a start (Ask, Auto or Always approve). Only your user settings can set it, not a folder.
