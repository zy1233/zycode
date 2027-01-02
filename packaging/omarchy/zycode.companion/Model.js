// What the widget shows for the text of `companion.json`. No QML here, so that a test can run it
// (`packages/pi-agent-cli/tests/test_omarchy_companion.py`).

var ROBOT = "\u{f06a9}"

var OFFLINE = { online: false, name: "zycode", icon: ROBOT, label: ROBOT, urgent: false, quiet: true, tooltip: "zycode does not run" }

var ACTIVITY = {
  idle: "ready",
  connecting: "connects",
  thinking: "thinks",
  responding: "writes the answer",
  done: "finished the last turn",
  error: "the last turn had an error"
}

function plural(count, one, many) {
  return count + " " + (count === 1 ? one : many)
}

function describe(status) {
  var state = status.state || {}
  switch (state.activity) {
    case "approval":
    case "question":
      return plural(status.waiting || 0, "request waits for you", "requests wait for you")
    case "swarm":
      return "swarm: " + (state.swarm_done || 0) + " of " + (state.swarm_total || 0) + " tasks done"
    case "tool":
      return "runs " + String(state.tool_name || "a tool")
    default:
      return ACTIVITY[state.activity] || "works"
  }
}

// `text`: the file, or "" without one. `now`: milliseconds. A daemon that was killed leaves its
// file, so an old one counts as offline.
function view(text, now) {
  var status
  try {
    status = JSON.parse(text)
  } catch (error) {
    return OFFLINE
  }
  if (!status || status.version !== 1 || !status.state) return OFFLINE
  if (now - status.updated_at_ms > status.stale_after_ms) return OFFLINE

  var state = status.state
  var waiting = state.mood === "waiting_approval"
  var count = ""
  if (waiting) count = String(status.waiting || "")
  else if (state.activity === "swarm") count = (state.swarm_done || 0) + "/" + (state.swarm_total || 0)

  var name = String(status.name || "zycode")
  var lines = [name + ": " + describe(status)]
  if (status.label) lines.push(String(status.label))
  if (status.busy > 1) lines.push(status.busy + " sessions work")
  return {
    online: true,
    name: name,
    icon: ROBOT,
    label: count ? ROBOT + " " + count : ROBOT,
    urgent: waiting || state.mood === "error",
    quiet: state.activity === "idle",
    tooltip: lines.join("\n")
  }
}
