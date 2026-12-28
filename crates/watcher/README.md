# mako-watcher

`mako-watcher` is the job of an agent that watches other hosts and sends alerts, also while Mako is closed. Mako sets it
up over the network.

## Why it exists

Closing the window quits Mako, so an alert that Mako sent would stop with it. An agent runs all the time. The code for
this job is a crate of its own, since most agents never turn it on, and so that its rules can be tested without a
network. It may not use `mako-monitor`, `mako-config` or `mako-store`: those hold what Mako's window needs, and would
make each agent twice as large.

## What it holds

- **`Alerts`** decides which alerts start and end. It takes in the setup, a `Report` from each host and the time, and
  answers with each `Change`. It sends nothing, reads no file and never asks for the time, so its tests need no waiting.
- **`call`** is the one way to call a service on the network. It ends in time, follows no redirect, and gives a
  **`Failure`** from a fixed list, so no secret of a call can get into an error. A program that sets up a log must keep
  the lines of other crates out of it: `reqwest` logs the host and port that it calls.
- **`Deliveries`** decides which message goes to which destination, and when. Each destination has a line of its own,
  and a message stays in it until it arrived or never can. Like `Alerts`, it sends nothing and never asks for the time.
- **`destination`** sends a `Message` to a service, and says in an `Outcome` what to do next. Each service has a module.
- **`edit`** changes one part of the setup, or says why not: a wrong field, or another Mako that was first. A saved
  secret stays, but never goes to a new place. The hosts are no part of that: **`with_hosts`** puts those of Mako in
  the place of the old ones, and takes a host that is gone out of each rule.
- **`Hosts`** reads each host of the setup in a task of its own, and gives a `Report` for each thing that an alert
  needs. A host that stops starts again after a while. One that needs a key waits until Mako gives it.
- **`message`** holds the facts that a destination may get about an alert, each text cleaned and cut. An **`Outcome`**
  says what came of sending them, without a word from the service.
- **`newest`** learns once a day which release of the agent is the newest, while a rule needs that. It downloads and
  installs nothing.
- **`outside`** calls the outside address every minute, and stops when `Alerts` takes no more steps, so that a service
  there can tell that the watcher is gone.
- **`Running`** is the watcher as it runs, on a thread of its own. It reads the hosts, sends the messages and tells
  through its **`Handle`** how it does. When its code fails, all of it stops, also the calls to the outside address,
  and the agent goes on.
- **`Watcher`** keeps the setup, the open alerts and the unsent messages together in one file, `watcher.json`, in the
  state folder of the agent. A change to the setup counts only once it is saved, together with what follows from it. A
  message is in the file before it goes out, so after a restart its end still follows. A file that it cannot use stays
  as it is, and the watcher does not run. The file keeps no key of a host, since Mako gives the hosts at each start.

  It also keeps the IDs and results of the last 200 changes, and counts all of them. A Mako whose answer got lost can
  ask what became of a change, or send it again: the watcher does each change once.

  While it cannot write the file, as on a full disk, alerts go out all the same and no change to the setup counts. If
  the process stops before a save works again, messages can go out twice, and an alert that started in that time can
  stay open at a service. After a save that worked, neither happens.

## Who uses it

`mako-agent`, when somebody turned the job on.
