# ![The Mako orb](crates/desktop/assets/icons/32x32.png) Mako

[![Build][build-badge]][build-workflow]
[![Version][release-badge]][releases]
[![GitHub Sponsors][sponsor-badge]][sponsor-link]
[![Discord][discord-badge]][discord-link]

A desktop app that shows the CPU, GPU, memory, disk, network, latency and load of every host in your home lab.
Download it from [mako.aaronmallen.dev].

> [!WARNING]
> Mako is in active development. Features and settings may change without notice, and you may meet bugs.

Mako reads each host in one of four ways:

| Source | Use it for | What you need |
| --- | --- | --- |
| This machine | The computer running Mako | Nothing else |
| TrueNAS API | TrueNAS 25.10 or later | A username and password, or an API key |
| Agent | Linux, macOS and Windows hosts where you can install a program | `mako-agent` |
| SSH | Linux and macOS hosts where you cannot | A login that works with no password prompt |

An agent keeps the last seven days of stats, so Mako can fill the gap after you close it.
SSH hosts have a gap for the time Mako was closed. Mako can also send [alerts](#alerts) about your hosts, from your own
computer.

To add an agent host, install the agent on it and type its address in Mako. On Linux and macOS, this installs it and
runs it as a service of your user, with no root:

```sh
curl -fsSL https://mako.aaronmallen.dev/install | sh
```

End it with `| sh -s -- --uninstall` to remove the agent. On Windows, download the agent from the [releases] and start
it yourself.

Mako now shows the basics of the host, such as CPU, memory and disks. To see its processes, software and containers too,
[approve your Mako](#approve-a-mako) on the host. Anyone else on your network can read the basics, so read
[what an agent shares](#what-an-agent-shares) first.

There is no token, and any number of computers can watch one host. An app at 26.12.1 has to update first.

## How often Mako reads a host

In Options, set **Redraw interval** for all pages. Press `+` or `=` to make the interval 100 ms longer, or `-` to make
it 100 ms shorter. Hold the key to go faster. In a text field, these keys just type.

In the settings file, use `redraw = "300ms"`, for example. Pick any multiple of 100 ms from `100ms` to `10s`.
Write milliseconds as a whole number or seconds with at most one decimal place: `500ms` and `0.5s` mean the same
thing. `MAKO_REDRAW` takes the same values and overrides the file.

| Source | Fastest reading | At the default redraw interval of `1s` |
| --- | --- | --- |
| This machine | 100 ms | Every second |
| Agent that approved this Mako, or one at 26.12.4 | 100 ms | Every second |
| Agent that did not, or one at 26.12.3 or older | 1 second | Every second |
| SSH to Linux | 100 ms | Every second while the host shows |
| SSH to a Mac | 100 ms if the Mac can supply CPU counters | Mako reads CPU usage with `top`, then rests 2 seconds between readings |
| TrueNAS API | 2 seconds | Every 2 seconds |

Below a second, Mako asks for faster readings only for the hosts on Overview or the host whose live panels you
have open. Pausing, hiding the window or opening another page stops those fast requests. If a host cannot keep up,
it sends what it can. Mako keeps the last value for each number until the next one arrives.

Shorter intervals use more CPU on this computer and the hosts you see, and send more data over the network.
Above a second, only the drawing slows down. The interval does not change how often Mako saves history or checks
alerts.

## Arrange and size the graphs

On Overview, each graph starts in a box of its own. Drag its name to another place to move it, or to the middle or the
name of another graph to make both tabs of one box. Drag a tab to move it out again. Drag the space under a graph to
make its row taller or lower. Double-click there to get the normal height back. With the keyboard, press Tab until the
line under the row shows. Up and Down change the height by 10 pixels, and by 50 with Shift. Home gives the least height,
End the greatest and Enter the normal one. Esc puts back the height from before.

Drag the space between two graphs to give one of them room from the other. Double-click there to make the two equally
wide. With the keyboard, press Left or Right on the line under the row to reach the lines between its graphs, then Left
and Right to move one. Up or Down goes back. Graphs that stand under each other in a narrow window take all of its
width, and get their own widths back when the window is wide again.

The live panels of a host do the same, for that host only. A hidden panel leaves its room to the others in its row, and
gets its width back when it shows again. Processes and Apps are as long as their list when they stand
alone, so they have no line then. "Reset layout" beside the host's name puts its panels back in their first order and
size.

Under Units and graphs in Options, turn off "Graph titles" to keep only the icon of each graph. Drag a graph by its icon
then. The setting is `graph_titles = true` by default, and `MAKO_GRAPH_TITLES` overrides it.

"Graph smoothing" evens out small jumps in the lines. The setting is `graph_smoothing = "medium"` by default. It can
also be `off`, `low` or `high`, and `MAKO_GRAPH_SMOOTHING` overrides it.

Turn off "Area overlay" to take away the shaded area under the lines. The setting is `area_overlay = true` by default,
and `MAKO_AREA_OVERLAY` overrides it.

In Options, under Units and graphs, "Reset layout" puts every graph back in its first place and size. The settings file
keeps the places as `graphs` and the sizes as `graph_sizes`. With `MAKO_GRAPHS` or `MAKO_OVERVIEW` set, a new size lasts
until you quit Mako.

## Fonts and text size

In Options, pick an installed font or set the text size. Mako reads fonts at startup. If your font is missing, Mako uses
Figtree, its own font, and tries again the next time it starts.

The settings are `font = "Figtree"` and `text_size = "100%"` by default. Choose `85%`, `100%`, `115%`, `130%` or `150%`.
`MAKO_FONT` and `MAKO_TEXT_SIZE` override these settings.

## Themes

In Options, press "Open folder" beside the themes. Copy a btop `.theme` file there and pick it for dark or light mode.
If the colors make Mako hard to read, rename the file or move it out of the folder. See [Themes](docs/themes.md) for
the folder and the colors.

## What an agent shares

An agent shows the basics to anyone who can reach port 7332, with no password. It shows the rest only to a Mako that you
[approved](#approve-a-mako) on its host.

| Any Mako | Only an approved Mako |
| --- | --- |
| CPU, GPU, memory, disk, network and load, now and for the last seven days | Processes, and the users who run them |
| Temperatures, the space of each disk and how long the host has been up | Hardware, system, addresses, software, containers and open ports |
| The names of disks, network interfaces and GPUs | The log of what changed on the host |
| The version of the agent, and whether an update runs or failed | The order to update, and why an update failed |
| One reading a second at most | Readings as often as every 100 ms |

Any Mako can also ask for approval. Asking alone opens nothing.

An agent from 26.12.2 to 26.12.4 keeps nothing back. Anyone who can reach it sees all that it has, and can tell it to
update unless you turned that off. So update each agent, as [After the update](#after-the-update) says.

**Keep the port on a network you trust**, and never open it to the internet, since anyone there reads the basics. To
limit it, use your firewall, or listen on one address: put `MAKO_AGENT_LISTEN=192.0.2.10:7332` before `sh` in the
install command.

To keep the hardware, system, addresses, software, containers, open ports and the log from approved Makos too, put
`MAKO_AGENT_NO_INVENTORY=true` before `sh`. They still see the processes. This works for a new host and for one that
has the agent already:

```sh
curl -fsSL https://mako.aaronmallen.dev/install | MAKO_AGENT_NO_INVENTORY=true sh
```

Later runs of the install command keep that setting. To share it again with approved Makos, run it with
`MAKO_AGENT_NO_INVENTORY=false`. If you start the agent yourself, add `--no-inventory`.

## Alerts

Mako can tell PagerDuty, Discord, Sentry or a program of your own when something goes wrong on a host. A program with no
window, the watcher, does the work. Mako starts it on your computer when it opens, and the watcher goes on after you
close Mako. It stops while the computer sleeps or is off, and after a restart it runs again once you open Mako. Mako
says so on the Alerts page, and the [outside address](#when-the-watcher-stops) lets you hear of it.

The watcher sends nothing until you add a rule and a destination on Alerts. It reads only the hosts that a rule covers,
with the settings and keys of Mako, so it needs nothing on the hosts and no [approval](#approve-a-mako). An SSH host
uses the login of your user on this computer, as Mako does. It watches this computer too, but "Host down" cannot alert
for it, since the watcher stops with it. Latency measures the round trip from the watcher to another host, so this
computer has no latency. Use "Host down" to hear when a host stops answering.

A rule watches for one of these:

| Condition | An alert starts when |
| --- | --- |
| Host down | The watcher has not reached the host for a set time, or a refused login or a changed certificate stopped it |
| Metric over a limit | CPU, GPU, memory, load, network or latency in milliseconds stays over a limit for a set time |
| Disk nearly full | One disk or pool passes a limit. Each is looked at by itself |
| Temperature over a limit | CPU or GPU temperature stays over a limit |
| TrueNAS app trouble | An app crashed or needs action. "Needs action" exists from TrueNAS 27 |
| Update available | An agent or a TrueNAS app has an update |

Each alert goes to its destinations once when it starts and once when it ends:

- **PagerDuty** opens an incident and closes it at the end.
- **Discord** gets a message in a channel at the start and at the end.
- **Sentry** gets an event in a project. Mako cannot close the issue, so it stays open until you close it.
- **A webhook** gets JSON at any address of yours, as [Alerts to your own address](docs/alerts.md) says.

Each has "Send a test". To stop alerts, remove the rules or the destinations. To stop the watcher until Mako opens
again, end the process `mako --watcher`.

### What it sends

Nothing outside this table leaves your network. The watcher takes the characters that nobody can see out of each text,
and cuts it to its limit. In Discord a text cannot mention anyone or format the message.

| Field | From | Limit |
| --- | --- | --- |
| Host name | The name you gave it | 100 characters |
| Rule name | You | 100 characters |
| Kind of condition | Mako's own fixed list | Fixed |
| State | Started, ended or test | Fixed |
| Reason a host is down | A fixed list, such as "no answer". Never the text of the error, which can hold an address | Fixed |
| Metric, value, limit and time over it | The reading and the rule | Numbers only |
| Disk, pool or app name | The host | 200 characters |
| Current and new version | The agent or TrueNAS | 50 characters each |
| Time | The clock of this computer | Fixed |
| Alert ID, and for Sentry an ID for each event | Random. It holds no name | 64 characters |
| Mako's name and version | The build | Fixed |

The secret of a destination goes to that destination alone. No address, process name, user name, key or path ever
leaves, but for one case: on an agent or SSH host, the name of a disk is the place where it is mounted, such as `/srv`,
and an alert about that disk names it.

### Addresses you give

A webhook, a Sentry that you run yourself and the outside address can have any `http` or `https` address, also one on
your own network, with a user name and password, or with a certificate that nobody signed. Mako refuses none of them
and does not check their certificate. **Their safety is up to you.** Others on the network can read all that goes to an
`http` address, the secret header and the key of a Sentry included.

PagerDuty, Discord and Sentry's own service have fixed addresses, and there Mako checks the certificate.

### Where it keeps secrets

The watcher keeps its setup, the keys and addresses of the destinations included, and its open alerts in `watcher.json`.
The file is in a folder `mako/watcher-` and a number, in:

- Linux: `~/.local/state`, or `$XDG_STATE_HOME`
- macOS: `~/Library/Application Support`, or `$XDG_STATE_HOME`
- Windows: `%LOCALAPPDATA%`

Only your user can read the file, and on Windows the administrators too. It is not encrypted. The keys of your TrueNAS
hosts stay in the keyring, and the file holds the names and addresses of the hosts without them.

To remove all of it, end the process `mako --watcher`, then delete the folder. Alerts that were open stay open at their
services. When you open Mako, the watcher starts again with nothing set up. To remove older setup copies too, delete
the `setups` folder listed under [Move a setup](#move-a-setup).

### When something goes wrong

- **The watcher cannot read its file.** Alerts says why, and nothing is watched. For a damaged file, put it aside and
  open Mako again: the watcher starts with an empty setup. The log beside the folder names the file.
- **Another user of the computer can change the file or its folder.** The watcher does not run, since somebody could
  have changed where your alerts go. The log says which of the two it is. Look at your destinations, take the right to
  write from the others, and open Mako again.
- **The watcher cannot write its file.** It goes on watching and sending, but saves no change. Free some space, or fix
  the rights of the folder.
- **A destination fails.** The watcher tries again until the message arrives, and Alerts shows the failure. A message
  that the service refuses for good, it does not send again. When more than 10,000 wait for one destination, it drops
  the oldest starts, and Alerts says how many never arrived.

"Alerts !" in the header means that one of these needs a look.

Also good to know:

- After a crash, the same message can come twice.
- An alert can stay open at a service. The watcher tries for 10 minutes to end it at a destination that you removed or
  gave a new key or address. Alerts says when that happens.
- The watcher remembers open alerts over a restart, so it neither repeats one nor leaves one open.

### When the watcher stops

The watcher cannot tell you that it stopped. So you can give it an outside address to call every minute, such as a
check at a service that raises the alarm when the calls stop. The call holds no data. Mako also shows when it cannot
reach the watcher.

## Approve a Mako

An agent shows the details of its host only to a Mako that you approved. You do that once, on the host itself, and the
agent then knows that Mako by its key.

- **It opens** the processes, hardware, software, containers, open ports and change log of the host, readings faster
  than once a second, and the update of the agent from Mako.
- **It does not hide** the basics. Anyone who can reach port 7332 reads those, as
  [What an agent shares](#what-an-agent-shares) says.
- **Alerts need none.** Their rules for an agent host use only the basics.

Both Mako and the agent have to be newer than 26.12.2.

### Give it

1. In Mako, open Servers. Press "Not approved" of the host, then "Ask for approval". Mako shows a code.
2. On the host, run `mako-agent approve` in a terminal.
3. Compare the two codes, both groups of each. If they match, type `y`.
4. Mako asks whether you did that yourself. Tick the box and press "Yes, save the approval".

The rest of the host then shows by itself.

**If the codes differ, say no on both sides.** Another computer may then sit between Mako and the host. Do not ask again
over the same network until you know why.

If a shell does not find `mako-agent`, type its whole path. The install command puts it in `~/.local/bin`, and prints
the command that works on that host. On Windows, open a terminal in the folder where you keep the program:

```powershell
.\mako-agent.exe approve
```

Run these commands as the user that the agent runs as. If the agent has a folder of its own, pass that too:

```sh
sudo -u <user> -- mako-agent --state /srv/mako-agent approve
```

### After the update

Agents newer than 26.12.4 keep the details back from their first start. For each host with an agent:

1. On Servers, look whether the host says "Approved". An approval from before counts, so that host needs none.
2. If it does not, approve your Mako as above. An agent at 26.12.3 or 26.12.4 can do that before you update it, and then
    nothing goes missing. Update an older one first.
3. [Update the agent](#update-an-agent). Until then it shows everything to anyone who can reach it.

What Mako saved before stays, and so do your notes. The docs and the log go on once the host approves your Mako.

**For many hosts**, press "Ask for approval" on several of them, one after the other. Each has a code of its own and
waits 10 minutes. You can give each code to its host over SSH:

```sh
ssh <host> .local/bin/mako-agent approve <code>
```

With a code, the command asks nothing and approves only the request with that code. Take the code from the window of
your Mako and from nowhere else.

**An older Mako** beside a new agent still shows the basics and stays connected, but it cannot say what the agent keeps
back. The list of processes is empty, a host with no docs yet waits for its first look, and "Update" gets no answer.
Approve a Mako at 26.12.3 or 26.12.4 to get the rest. An older one cannot be approved, so update it.

### Take it back

If you lose a computer that has an approved Mako, take its approval back on each host. List the approvals, then take one
back by its ID:

```sh
mako-agent approvals
mako-agent revoke 3fa9c21e
```

Both also work while the agent is stopped. A Mako that is connected loses its approval at once, and from then on gets
only the basics. It keeps what it saved before. To give one up from Mako, press "Approved" of the host on Servers, then
"Give up approval".

### When you need a new one

- You installed the agent again with an empty folder.
- Mako lost its key, which is in the keyring of your computer. Every host then needs a new approval.
- Another computer took the place of the host. With a docs folder, Mako asks which computer it is when you change the
  address. Say "A new computer", and Mako forgets the approval of the old one and tells you how to take it back there.

A restart, an update, another name, or a new address of the same computer needs none.

### The folder of the agent

The folder holds the certificate of the agent and its list of approved Makos. Whoever has a copy of it, or can write to
it, can pass as that agent. So keep it out of shared places and treat a backup of it as a secret. While other users can
write to its folder, the agent offers no approval and shows every Mako only the basics. Its log says why.

## Move a setup

In Options, under "Move this setup", press "Export" and pick a place for the JSON file.

> [!WARNING]
> The file holds the addresses of your hosts and the names and descriptions you typed. Keep it out of public places.

On the other computer, close every other Mako first. Mako cannot tell if an older version is open. In Options, press
"Import" and pick the file. If a newer Mako wrote it, update this one first. Read what will go before you press
"Replace it". An empty setup asks you to "Remove all of it".

**An import replaces the setup on this computer.** Mako saves a copy first, then closes and opens again. Alerts pause
for a few seconds. Open alerts end and can start again. If the import stops partway through, open this version once
before you open an older one.

| Part | In the file | Left out |
| --- | --- | --- |
| Options | Updates, clock, units, temperature, graphs, graph titles, area overlay, scales, redraw, history limit, mode, log level, Vim keys, and the layout and sizes of Overview | Docs folder, approval notices and readings |
| Themes | Names for dark and light, and colors Mako can read from each chosen theme | Other themes, comments and the colors of missing or broken themes |
| Hosts | Name, source, color, description, panels with their layout and sizes, Docs view and tab, and whether the agent gave approval | IDs, keys, key names and owners, approvals and trusted certificates |
| Remote hosts | Address, network interface and CPU name | These three fields for "This machine" |
| Rules | Name, condition, starter and names of hosts and destinations | Open alerts, deliveries and changes |
| Destinations | Name, kind, PagerDuty region and webhook header name | Addresses, keys, DSNs and header values |
| Outside address | Whether you set one | The address itself |

Mako keeps the key and history of a host with the same name, address and source. "This machine" keeps its history
even if its name changes. A shorter "Keep history for" drops older readings. A destination with the same name, kind,
region and header name keeps its secrets.

Options lists what you still need. On Servers, sign in to TrueNAS or paste a key and ask agents for approval again
where needed. SSH uses your login on the new computer. On Alerts, give any missing keys and addresses to the
destinations and set the outside address again if you use one.

To go back, press "Open the folder of the copy" in Options and import that copy. It cannot bring back keys, approvals,
certificates, alerts or readings that went away. Mako keeps the copies in:

- Linux: `~/.local/share/mako/setups`
- macOS: `~/Library/Application Support/mako/setups`
- Windows: `%APPDATA%\mako\setups`

If you set `XDG_DATA_HOME`, look for `mako/setups` under it instead.

## Docs for each host

The page of a host has "Docs" beside its live stats: what the host is, its software, and a log of what changed. "Lookup"
lists the containers and open ports of all hosts in one place.

Press `t` for "Changes". It shows the logs of all your hosts and the whole lab together, newest first. Search every
log or narrow the list by host or kind of change. With a docs folder, pick a host's name to see the entry in its log.
Press `c` to comment on a change Mako found, or `w` to add an entry for a host or the whole lab.

Without a docs folder, "Changes" shows only what connected agents keep. Agents check for changes even while Mako is
closed.

| Host | What Mako reads | When it looks for changes |
| --- | --- | --- |
| Agent | Hardware, software, containers and open ports | Each hour, also while Mako is closed |
| SSH and this computer | The same | Each hour while Mako is open |
| TrueNAS | Version, hardware, apps with their ports, and containers | Each hour while Mako is open |

An agent gives all of this only to a Mako that you [approved](#approve-a-mako) on its host.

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

Back up the folder. It holds the only copy of your notes, entries and comments. Entries for the whole lab live only
in `lab-log.md`, beside the host folders. An agent can give its own changes back to an empty folder, but not your words.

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

- Press "Update" in Mako, on Servers or on the page of the host. Mako marks each agent that is behind. An agent newer
  than 26.12.4 takes this order only from a Mako that you [approved](#approve-a-mako) on its host.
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

The [Figtree] font is under the SIL Open Font License. Its terms sit beside it in `crates/desktop/assets/fonts`.

[Aaron Allen]: https://aaronmallen.me
[AGPLv3 License]: LICENSE
[build-badge]: https://aaronmallen.dev/aaron/mako/actions/workflows/build.yml/badge.svg?branch=main&style=for-the-badge
[build-workflow]: https://aaronmallen.dev/aaron/mako/actions?workflow=build.yml
[discord-badge]:
https://img.shields.io/discord/1441938388780585062?style=for-the-badge&logo=discord&logoColor=white&label=Discord&labelColor=%235865F2
[discord-link]: https://discord.gg/PqQdhf9VMF
[Figtree]: https://github.com/erikdkennedy/figtree
[mako.aaronmallen.dev]: https://mako.aaronmallen.dev
[release-badge]: https://aaronmallen.dev/aaron/mako/badges/release.svg?style=for-the-badge
[releases]: https://aaronmallen.dev/aaron/mako/releases
[sponsor-badge]: https://img.shields.io/github/sponsors/aaronmallen?style=for-the-badge
[sponsor-link]: https://github.com/sponsors/aaronmallen
