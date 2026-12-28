# mako-config

`mako-config` holds Mako's settings and list of hosts. It loads them, checks them and saves them.

## Why it exists

People edit the settings file by hand, and Mako writes to it too. This crate makes both safe: it saves only what
changed and leaves comments and the rest of the file as they were. It also keeps tokens and keys out of that file.

## What it holds

- **`File`** loads and saves `mako/config.toml` in the user's config folder. `--config` or `MAKO_CONFIG` names another
  file. A variable such as `MAKO_CLOCK` wins over the file, and Mako does not write that value back.
- **`Settings`** holds each setting. Its methods return a changed copy, and refuse one that is not valid.
- **`Host`** holds the name, address, source and looks of a host. `mako-model` has the rules for the address, as
  `Target`. One host with an agent can also be the watcher, the one that is to send the alerts. `Settings::watcher`
  names it.
- **`Layout`** holds the order of the graphs on Overview.
- **`Keyring`** is where the tokens go. `SystemKeyring` uses the keyring of the operating system. Tests use one in
  memory, since a build machine may have none.

## Who uses it

`mako` (the desktop app) and `mako-monitor`. The tests of `mako-agent` use it too.
