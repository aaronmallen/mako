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
- **`newest`** learns once a day which release of the agent is the newest, while a rule needs that. It downloads and
  installs nothing.

## Who uses it

Nothing yet. `mako-agent` will.
