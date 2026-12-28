# mako-monitor

`mako-monitor` watches every host in the settings, keeps their history and holds what the window shows.

## Why it exists

A change to a host touches the settings file, the keyring, the history and the open connection. If one of them fails,
the others must go back to what they were. This crate makes such a change as one step. It needs no window, so tests can
prove those rules without one.

## What it holds

- **`Monitor`** starts a watch for each host, and adds, edits, moves and removes hosts. It stores the readings, and
  drops the ones that are older than the settings keep.
- **`HostState`** is what Mako knows about a host now: its status, its last snapshot and the last two minutes.
- **The looks** at what a host is run once an hour while Mako watches it. Mako compares them itself for each host with
  no agent, once there is a docs folder.
- **`Docs`** says how the docs folder does. A thread of its own writes there, so that a slow share holds nothing else
  up. `mako-docs` has the rules. `Monitor` also reads and saves the notes and the log there for the window.
- **`Agent` and `AgentUpdate`** follow an agent through an update, also while it restarts.
- **`Approval`** says how the approval of an agent stands: never given, approved, lost and why, or not heard yet on this
  connection. The settings hold the approval, and each connection says whether it holds. `HostState::protected` gives
  the way to use it only while the agent says so.
- **`Petition`** is a request for the approval of one host. It runs by itself, also while the window is hidden. When the
  agent says that somebody confirmed the code, Mako saves no approval until the user says that they compared the codes.
  A note in the settings meanwhile says that the host may list one.
- **Giving up an approval** tells the agent to take this Mako off its list. It counts as gone only when the agent says
  that its saved list is without it. When a host goes, the note that its approval may be left is in the settings before
  Mako tells the agent, so a crash cannot lose it.
- **`daemon`** is the watcher that sends alerts, as `mako --watcher` runs it without a window, also while Mako is
  closed. One runs for each user and settings file, with its own folder in the state folder. It takes the hosts of the
  settings file, the keys in the keyring and the trusted certificates in the history, and looks again after each
  change. It sends no host or key anywhere. Mako reaches it on a **`way`** that only this computer can use, where each
  side proves that it knows a secret in a file that only this user can read.
- **`Watcher`** is that watcher as the window sees it. `Monitor::follow_watcher` starts it when none runs, puts it in
  the place of an older one, starts it once more when its code failed, and keeps the last report that it gave.
- **`Change`** is one change on its way to the watcher. When the answer gets lost, Mako asks what became of it and
  never sends it again by itself. It keeps the ID and no secret while it waits.
- **The sign-in** adds or repairs a TrueNAS host with a username and a password. Mako makes a key of its own there. If
  it cannot save that key, it deletes it again, or names it so that the user can.

Most methods of `Monitor` read or write files, the database or the keyring. Call all but `hosts` and `settings` from a
background thread.

The `stand-in` feature adds a watcher that speaks the way between Mako and its watcher, and answers as a test tells it.

## Who uses it

`mako` (the desktop app). The tests of `mako-agent` use it too.
