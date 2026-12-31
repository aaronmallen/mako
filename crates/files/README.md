# mako-files

`mako-files` writes files that only one user of a computer can open, and says who can open a file that is there.

## Why it exists

An agent runs as a service and has no keyring to ask, so its key, its approvals and the secrets of the watcher lie in
files. Linux and macOS have a mode for who may open one, Windows has an access list, and macOS can have
one beside the mode. This crate holds that code once,
for `mako-agent`, `mako-monitor` and `mako-watcher`.

## What it holds

- **`rights`** makes a file or a folder for this user alone, reads what others may do with one, refuses one that others
  can change, takes their right to write, and reads a file that must be for this user alone.
- **`save`** puts new contents in the place of a file in one step, so that a stop leaves the old file or the new one.
  It says when a power cut could still bring the old one back.
- **`sweep`** deletes what a stop in the middle of that left behind.

The feature `stand-in` adds `rights::share`, with which a test opens a file to others.

## Who uses it

`mako-agent`, `mako-watcher` and `mako-updater`. `mako-config`, `mako-docs` and `mako-monitor` use a part of it.
