# Mako

A desktop app that shows the CPU, GPU, memory, disk, network and load of every host in your home lab.

> [!WARNING]
> Mako is in active development. Features and settings may change without notice, and you may meet bugs.

Mako reads each host in one of three ways:

| Source | Use it for | What you need |
| --- | --- | --- |
| TrueNAS API | TrueNAS 25.10 or later | An API key |
| Agent | Linux, macOS and Windows hosts where you can install a program | `mako-agent` and its token |
| SSH | Linux and macOS hosts where you cannot | A login that works with no password prompt |

An agent sends stats every second and keeps the last seven days, so Mako can fill the gap after you close it.
SSH hosts have a gap for the time Mako was closed.

## License

Mako is licensed under the [AGPLv3 License]. Copyright © 2026 [Aaron Allen].

The [Press Start 2P] and [VT323] fonts are under the SIL Open Font License. Their terms sit beside them in
`crates/desktop/assets/fonts`.

[Aaron Allen]: https://aaronmallen.me
[AGPLv3 License]: LICENSE
[Press Start 2P]: https://fonts.google.com/specimen/Press+Start+2P
[VT323]: https://fonts.google.com/specimen/VT323
