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

**Anyone who can reach port 7332 can see that host's stats**, with the names of its processes and the users who run
them. They can also read its hardware, its software with the version of each program, its containers and open ports, and
every change to these. Put `MAKO_AGENT_NO_INVENTORY=true` before `sh` to keep all of that on the host, or `false` to
share it again. If you start the agent yourself, add `--no-inventory`. And they can make the agent install the newest
signed release and restart, and nothing else. Keep the port on a network you trust, and never open it to the internet.
To limit it, use your firewall, or listen on one address: put `MAKO_AGENT_LISTEN=192.0.2.10:7332` before `sh` in the
command above.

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
