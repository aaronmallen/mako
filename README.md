# Mako

[![Build][build-badge]][build-workflow]
[![Version][release-badge]][releases]
[![GitHub Sponsors][sponsor-badge]][sponsor-link]
[![Discord][discord-badge]][discord-link]

A desktop app that shows the CPU, GPU, memory, disk, network and load of every host in your home lab. Download it from
[mako.aaronmallen.dev].

> [!WARNING]
> Mako is in active development. Features and settings may change without notice, and you may meet bugs.

Mako reads each host in one of three ways:

| Source | Use it for | What you need |
| --- | --- | --- |
| TrueNAS API | TrueNAS 25.10 or later | A username and password, or an API key |
| Agent | Linux, macOS and Windows hosts where you can install a program | `mako-agent` |
| SSH | Linux and macOS hosts where you cannot | A login that works with no password prompt |

An agent sends stats every second and keeps the last seven days, so Mako can fill the gap after you close it.
SSH hosts have a gap for the time Mako was closed.

To add an agent host, install the agent on it and type its address in Mako. On Linux and macOS, this installs it and
runs it as a service of your user, with no root:

```sh
curl -fsSL https://mako.aaronmallen.dev/install | sh
```

End it with `| sh -s -- --uninstall` to remove the agent. On Windows, download the agent from the [releases] and start
it yourself.

There is no token, and any number of computers can watch one host. An app at 26.12.1 has to update first.

## What an agent shares

**Anyone who can reach port 7332 can read this about the host**, with no password:

- its stats, with the names of its processes and the users who run them
- its hardware, system and addresses
- its installed software, with the version of each program
- its containers and open ports
- every change to these since the agent first looked

A list of versions tells an attacker which holes to try. Anyone who can reach the port can also make the agent install
the newest signed release and restart, and nothing else.

Keep the port on a network you trust, and never open it to the internet. To limit it, use your firewall, or listen on
one address: put `MAKO_AGENT_LISTEN=192.0.2.10:7332` before `sh` in the command above.

To share the stats and nothing else, put `MAKO_AGENT_NO_INVENTORY=true` before `sh`. This works for a new host and for
one that has the agent already:

```sh
curl -fsSL https://mako.aaronmallen.dev/install | MAKO_AGENT_NO_INVENTORY=true sh
```

Later runs of the install command keep that setting. To share it all again, run it with `MAKO_AGENT_NO_INVENTORY=false`.
If you start the agent yourself, add `--no-inventory`.

## Approve a Mako

An agent can learn which Mako is yours. You approve that Mako once, on the host itself, and the agent then knows it by
its key.

- **It protects** what later features send to an agent: orders that change the host, and keys that it has to keep.
- **It does not protect** the stats, the rest of what an agent shares, or the order to update. Anyone who can reach port
  7332 still has those.
- **It turns nothing on.** Nothing in Mako needs it yet.

Both Mako and the agent have to be newer than 26.12.2.

### Give it

1. In Mako, open Servers. Press "Not approved" of the host, then "Ask for approval". Mako shows a code.
2. On the host, run `mako-agent approve` in a terminal.
3. Compare the two codes, both groups of each. If they match, type `y`.
4. Mako asks whether you did that yourself. Tick the box and press "Yes, save the approval".

**If the codes differ, say no on both sides.** Another computer may then sit between Mako and the host. Do not ask again
over the same network until you know why.

If a shell does not find `mako-agent`, type its whole path. The install command puts it in `~/.local/bin`, and prints
the command that works on that host. On Windows, open a terminal in the folder where you keep the program:

```powershell
.\mako-agent.exe approve
```

Run these commands as the user that the agent runs as. If the agent has a folder of its own, pass that too:

```sh
mako-agent approve --state /srv/mako-agent
```

### Take it back

If you lose a computer that has an approved Mako, take its approval back on each host. List the approvals, then take one
back by its ID:

```sh
mako-agent approvals
mako-agent revoke 3fa9c21e
```

Both also work while the agent is stopped. A Mako that is connected loses its approval at once, and still sees the
stats. To give one up from Mako, press "Approved" of the host on Servers, then "Give up approval".

### When you need a new one

- You installed the agent again with an empty folder.
- Mako lost its key, which is in the keyring of your computer. Every host then needs a new approval.

A restart, an update, or another name or address of the host needs none.

### The folder of the agent

The folder holds the certificate of the agent and its list of approved Makos. Whoever has a copy of it, or can write to
it, can pass as that agent. So keep it out of shared places and treat a backup of it as a secret. The agent offers no
approval while other users can write to its folder. It still sends stats, and its log says why.

## Docs for each host

The page of a host has "Docs" beside its live stats: what the host is, its software, and a log of what changed. "Lookup"
lists the containers and open ports of all hosts in one place.

| Host | What Mako reads | When it looks for changes |
| --- | --- | --- |
| Agent | Hardware, software, containers and open ports | Each hour, also while Mako is closed |
| SSH and this computer | The same | Each hour while Mako is open |
| TrueNAS | Version, hardware, apps with their ports, and containers | Each hour while Mako is open |

For a host with no agent, Mako compares once you pick a folder. It finds what changed while it was closed at its next
look, and says between which two looks that was.

Mako reads the software from apt, dnf, pacman, apk, Flatpak and Snap on Linux, from Homebrew and the apps on macOS, and
from the list of installed programs on Windows. It does not see programs that you copied in by hand, nor packages inside
a container. A program that runs as another user can own a port that Mako cannot name.

### The folder

Pick a folder in Options, under "Docs", to write notes and to keep the change log.

> [!WARNING]
> The folder holds the addresses of your hosts and the versions of what runs on them. Keep it out of public places.

It holds plain Markdown that you can read with no Mako. You can keep it in a private Git repository or in a synced
folder, and two computers can share it. Mako never runs Git. [The docs folder](docs/docs-folder.md) says what each file
holds.

Your notes, entries and comments are in that folder and nowhere else, so back it up. An agent can give its own changes
back to an empty folder, but not your words.

### Docker access

An agent shows containers only when its user may use Docker. **Whoever may use Docker is close to root on that host**: a
container can read and change every file there. So Mako does not set this up for you.

Without it, Mako says so and shows the open ports, but not which container has them. To allow it on Linux, add the user
of the agent to the group `docker`, then restart the host:

```sh
sudo usermod -aG docker "$USER"
```

Over SSH, the same holds for the user that Mako signs in with.

## Update an agent

An agent updates only when someone tells it to. Any of these does it:

- Press "Update" in Mako, on Servers or on the page of the host. Mako marks each agent that is behind.
- Run `mako-agent update` on the host, then restart the agent.
- Run the install command again.

To make a host refuse the order from Mako, put `MAKO_AGENT_NO_UPDATE=true` before `sh`. This works for a new host and
for one that has the agent already:

```sh
curl -fsSL https://mako.aaronmallen.dev/install | MAKO_AGENT_NO_UPDATE=true sh
```

Later runs of the install command keep that setting. To allow the order again, run it with `MAKO_AGENT_NO_UPDATE=false`.
If you start the agent yourself, add `--no-update` to refuse the order, and take it out to allow it. The other two ways
to update work on every host.

An agent at 26.12.1 updates itself one last time, within a day, and then waits as above. One that has `--no-update`, or
that you built with no update key, does not. Update it with one of the last two ways.

## License

Mako is licensed under the [AGPLv3 License]. Copyright © 2026 [Aaron Allen].

The [Press Start 2P] and [VT323] fonts are under the SIL Open Font License. Their terms sit beside them in
`crates/desktop/assets/fonts`.

[Aaron Allen]: https://aaronmallen.me
[AGPLv3 License]: LICENSE
[build-badge]: https://aaronmallen.dev/aaron/mako/actions/workflows/build.yml/badge.svg?branch=main&style=for-the-badge
[build-workflow]: https://aaronmallen.dev/aaron/mako/actions?workflow=build.yml
[discord-badge]:
https://img.shields.io/discord/1441938388780585062?style=for-the-badge&logo=discord&logoColor=white&label=Discord&labelColor=%235865F2
[discord-link]: https://discord.gg/PqQdhf9VMF
[mako.aaronmallen.dev]: https://mako.aaronmallen.dev
[Press Start 2P]: https://fonts.google.com/specimen/Press+Start+2P
[release-badge]: https://aaronmallen.dev/aaron/mako/badges/release.svg?style=for-the-badge
[releases]: https://aaronmallen.dev/aaron/mako/releases
[sponsor-badge]: https://img.shields.io/github/sponsors/aaronmallen?style=for-the-badge
[sponsor-link]: https://github.com/sponsors/aaronmallen
[VT323]: https://fonts.google.com/specimen/VT323
