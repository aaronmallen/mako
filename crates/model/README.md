# mako-model

`mako-model` holds the types that the other crates pass to each other, and the messages between Mako and its agents.

## Why it exists

The agent and the app are two programs, and people update them at different times. Both must read the same messages, so
those types live in one place. This crate depends on no other Mako crate, so each of them can use it.

## What it holds

- **`Snapshot`** is all that Mako knows about a host at one moment: its load, disks, interfaces, GPUs, and processes or
  apps.
- **`Reading`** is the part of a snapshot that goes into the history. `Averager` turns many readings into fewer.
- **`Metric`** names the six graphs. The order of its variants matters, since the app uses it as an index.
- **`Request` and `Response`** are the messages between Mako and an agent.
- **`Token`** is what an agent at 26.12.1 asks for. Later ones ask for none.

## Before you change a message

An older agent must still understand a newer Mako, and the other way round. Give a new field a default, and send a new
kind of message only to a side that said it knows it. The tests of `mako-agent` check this against the messages of
26.12.1.
