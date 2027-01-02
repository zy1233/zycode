import QtQuick
import Quickshell
import qs.Commons
import qs.Ui
import "Model.js" as Model

// One icon in the bar. It reads `<home>/daemon/companion.json`, which the zycode daemon writes with
// `status_file = true` in `[avatar]` of agent.toml, and it never answers an approval: a click opens
// zycode.
BarWidget {
  id: root
  moduleName: "zycode.companion"

  readonly property string home: String(setting("home", "")) || Quickshell.env("HOME") + "/.zycode"
  // Moves on so that the file of a daemon that was killed gets old while nothing changes it.
  property double now: Date.now()
  readonly property var view: Model.view(status.text, now)

  visible: view.online || !setting("hideWhenOffline", true)
  implicitWidth: visible ? button.implicitWidth : 0
  implicitHeight: visible ? button.implicitHeight : 0

  WatchedFile {
    id: status
    path: root.home + "/daemon/companion.json"
    onTextChanged: root.now = Date.now()
  }

  Timer {
    interval: 30000
    running: root.view.online
    repeat: true
    onTriggered: root.now = Date.now()
  }

  WidgetButton {
    id: button
    anchors.fill: parent
    bar: root.bar
    text: root.view.label
    active: root.view.urgent
    dimmed: root.view.quiet
    tooltipText: root.view.tooltip
    onPressed: function() {
      var command = String(root.setting("openCommand", "hyprctl dispatch focuswindow class:dev.zycode.app"))
      if (command) Quickshell.execDetached(["sh", "-c", command])
    }
  }
}
