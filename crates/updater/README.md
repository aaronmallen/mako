# mako-updater

`mako-updater` finds, checks and installs new versions of Mako and of its agent.

## Why it exists

The app and the agent both replace themselves, and an error there can leave a computer with no program that works. This
crate holds that code once, for both. It installs a file only when its signature matches the key that the build holds.

## What it holds

- **`Updater`** asks for the newest release. A build with no key, or one that a package manager installed, finds new
  versions but cannot install them.
- **`Release` and `Download`** fetch a release and check its signature. `install` updates the app, and `replace` swaps
  the agent.
- **`start` and `follow`** hand over from the old agent to the new one. Windows cannot turn one program into another,
  so the first version stays there and starts each later one.

Before it swaps the agent, it starts the new file once and asks for its version. If that fails, the old one stays. A
lock on the folder keeps two updates from running at once. An update goes on without one only on a file system that has
no locks.

Under the lock it asks the installed agent too, and leaves the same version or a newer one there. It replaces an agent
that is broken. If it cannot tell, such as when the agent does not answer in time, it changes nothing and gives an
error, and the caller can try again.

## Who uses it

`mako` (the desktop app) and `mako-agent`.

The releases come from the release workflow. [The release process][release] says how it makes and signs them.

[release]: ../../docs/process/release.md
