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
  An agent that approved this Mako sits with its host as a `KnownAgent`: the certificate, the ID and the key.
- **`LeftApproval`** is an approval that stays on an agent while Mako does not watch the host any more. `Settings` has a
  list of them, so that a notice about one outlasts quitting.
- **`Matches`** says which hosts on the watcher are hosts of this Mako. A host is linked once this Mako sent it or the
  user said so. One that only has the same name or address is a question for the user.
- **`Layout`** holds the order of the graphs on Overview.
- **`Keyring`** is where the tokens go. `SystemKeyring` uses the keyring of the operating system. Tests use one in
  memory, since a build machine may have none. The entry of a host is its name and address.
- **The key of this Mako** proves to an agent which Mako this is. It sits in the same keyring under the service
  `dev.aaronmallen.mako` and the user `approval-key`, which no host can have. `make_key` makes it when there is none,
  and only `replace_key` writes over a damaged one. The file `mako/key.lock` in the state folder of the user lets one
  Mako at a time do so.

## Who uses it

`mako` (the desktop app) and `mako-monitor`. The tests of `mako-agent` use it too.
