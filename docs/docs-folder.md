# The docs folder

Mako keeps the docs of your hosts in a folder that you pick. It holds plain Markdown, so you can read it with no Mako,
keep it in Git and take it with you. This page says what each file holds and what Mako promises about it.

The folder holds the addresses of your hosts and the versions of what runs on them. Think of that before you put it in a
public repository.

## The files

Each host has a folder with three files.

| File | Who writes it | What it holds |
| --- | --- | --- |
| `notes.md` | You alone | Your notes. Mako writes it only when you press "Save" |
| `facts.md` | Mako alone | The hardware, the software, the containers and the open ports |
| `log.md` | Both | The change log of Mako, with your entries and comments |

Beside those folders stands one file for the whole lab.

| File | Who writes it | What it holds |
| --- | --- | --- |
| `lab-log.md` | You alone | What concerns no single host, such as a new switch |

Mako writes a file only when something changed. No file says when Mako last looked, and none holds live stats. Mako
writes a file whole or not at all, keeps its mode, and follows a link in place of replacing it. It never runs Git.

Mako follows a link only to a place inside the docs folder. Someone else who can write to a shared folder could
otherwise turn a link to a file of yours. If a file or a host folder of your own is a link to somewhere else, name that
place in the settings file, and Mako writes there too:

```toml
docs_links = ["/srv/notes/media-box.md", "/srv/docs/nas"]
```

Each entry is the full path of a file or a folder, and not of the link. A folder counts with all in it.

Mako puts `.mako.lock` in the folder of a host while it writes there, and builds a new version of a file as
`.mako-*.tmp`. For `lab-log.md`, both stand at the top of the docs folder. They are gone a moment later. If Mako stopped
in the middle, the next start removes them. It follows no link to do so. When a file or a folder here is a link to
somewhere else, a `.mako-*.tmp` can stay there, and you may delete it while Mako is closed.

Keep other files in these folders if you like. Mako does not touch them.

## The name of a folder

The folder of a host has the name of the host, changed the same way on every system so that it works on all of them:

- Each of `/ \ : * ? " < > |` and each control character turns into `-`.
- A dot at the start, and each dot or space at the end, turns into `-`.
- A name that Windows keeps for itself, such as `CON` or `nul.txt`, gets a `-` after its first part: `CON-`, `nul-.txt`.
- A name longer than 200 bytes is cut there.
- `lab-log.md`, in upper or lower case, gets a number: `lab-log.md (2)`. Mako keeps that name for the file of the
  whole lab.

When another host has that folder already, the new one gets a number: `pi (2)`. Names that differ only in case count as
the same, since macOS and Windows see one folder.

| Host | Folder |
| --- | --- |
| `media-box` | `media-box` |
| `rack/1:a` | `rack-1-a` |
| `nas.` | `nas-` |
| `CON` | `CON-` |
| `Pi`, when `pi` is there | `Pi (2)` |
| `lab-log.md` | `lab-log.md (2)` |

Mako keeps host folders separate from the lab log. If an older Mako shares the folder, avoid the host name `lab-log.md`.
On some Windows systems, the older Mako can replace the lab log when it renames a host to `lab-log.md`. If an older
Mako made a folder of that name for a host, this one renames it once it needs the file. Every Mako finds the folder
again by its ID.

## Which host a folder belongs to

The name is not enough. Two computers can have one name, one computer can have a name in each of two Makos, and "This
machine" is another computer in each Mako. So each folder has a random ID, in the first comment of `facts.md`:

```text
<!-- mako facts 1 docs=5e0c41d29ab7 sum=e31097633f6f -->
```

Each Mako remembers the ID of the docs of each of its hosts, in its own database.

- **A new host.** When a folder with its name is there that this Mako did not make, Mako asks: "Use these docs" or "Keep
  new ones apart". It writes nothing for that host until you answer. So two hosts never end up in one log by accident.
- **A rename in Mako** renames the folder. If the new name is taken, the folder gets a number, and nothing is joined.
- **A rename by another Mako**, or by hand in the folder. Mako does not find the folder it knows, looks for the ID in
  the others, and goes on there. It does not rename it back.
- **A rename by hand in the settings file** looks to Mako like one host that went and another that came. The old docs
  stay. To go on with them, rename the folder too. Mako then asks, and you pick "Use these docs".
- **Another address or source.** Mako asks if it is the same computer. For a new one, the old folder turns into `pi
  (until 27 Dec 2026)` and new docs start.
- **A removed host** leaves its folder as it is.

When `facts.md` is gone from the folder that Mako knows, Mako writes it again with the same ID.

When you pick another docs folder, only the ID counts there. Mako asks before it uses a folder that has the name of a
host but no ID that it can read.

## Dates, times and sizes

Every date is written as `2026-12-27` and every time as `22:00`, always in UTC. Memory and disks are in GiB and TiB.
None of this follows the settings or the time zone of a computer, so two Makos write the same bytes. On its screens,
Mako shows the times in your time zone and as Options says.

## `facts.md`

It has four parts, "Facts", "Software", "Containers" and "Ports". Mako writes a part only after its own look differs
from its look before, or when the part is missing. So a Mako that was closed for a week does not put old facts over
newer ones. A part that could not be read keeps its text, or says "Mako could not read this yet." when it has none. A
port comes into the list and goes out of it once two looks in a row agree, as in the log.

`sum` in the first comment is a checksum of the letters and digits of the file. A Markdown formatter does not change
those. When the sum is wrong, a person changed the file, and Mako leaves it alone and says so. Rename or delete it, and
Mako writes a new one.

## `log.md`

The newest day comes first. Each day is a heading, `## 2026-12-27`. Under it come your own entries, then those of Mako,
the newest first.

An entry of Mako holds what one look found. It has a heading, a comment that names it, and one line for each change:

```text
### In the hour before 22:00

<!-- mako a5e0c41d29ab7-12 2026-12-27T21:00:04Z 2026-12-27T22:00:04Z -->

- `~` Updated docker-ce 27.3.1 → 27.4.0 (apt)

And 2 other packages:

- `~` Updated libssl3 3.0.14 → 3.0.15 (apt)
- `~` Updated tzdata 2026a → 2026b (apt)
```

The mark says what happened: `+` came, `−` went and `~` changed. Software that a person chose comes first. The lines
after "And 2 other packages:" are the ones that Mako folds on its screen. The file always lists all of them. When a
person chose none of the changed packages, that line reads "2 packages that nobody chose:".

### What marks an entry as one that Mako has

The comment under the heading holds the name of the entry and the two looks between which it happened. The name is the
name of a series and a number. An agent has one series, which starts with `a`, and a Mako has one for each host that it
compares itself, which starts with `m`. Two Makos that read one agent get the same names, so neither adds an entry
twice. A comment is plain text to a Markdown formatter, which leaves it as it is.

Two Makos that both watch one host over SSH look at different times and give their entries different names. Mako leaves
out a change when the log has the same line from another series and the two times overlap. The same rule holds when a
host goes from SSH to an agent, and only the first series in a log says "The log starts here". Two looks that do not
overlap give two entries, since Mako cannot tell one change from two.

### An entry that you delete

Delete the heading and all below it up to the next heading. It does not come back. At the top of the file, Mako notes
for each series how far it has written:

```text
<!-- mako has a5e0c41d29ab7 12 -->
```

An entry up to that number that is not in the file was deleted, and no Mako writes it again, also not one that never saw
it. If you delete that comment too, or an entry in the file has a higher number, Mako takes the highest number it finds
among the entries. When another Mako found the same change on an SSH host and has not written it yet, it cannot know
that you deleted it, and it may still add it.

### An entry with a false number

When the log has a higher number than the newest entry of an agent that approved this Mako, that number is false. Mako
then asks the agent for its whole log, at most once an hour, and adds what comes after the newest entry that both have.
The false entry stays, with your comment on it, until you delete it. The name of its series gets `false` at its end,
such as `a5e0c41d29ab7false-1000000`, and its number no longer counts. The same happens to an entry that has the number
of another entry of the agent. If the agent does send an entry that has such a name, the entry gets its own name back.
If you deleted the newest entries of the agent before Mako found the false number, they can come back, since the false
number took the place of the one that Mako had noted.

### Your entries and comments

Write them in Mako or by hand:

```text
### You wrote

<!-- mako you-8c1f03 -->

Moved the backups to the new disk.

> Comment: Needed for the new tunnel.
```

An entry of yours sits under its day and has no time. A comment is a quote under an entry of Mako, and starts with
`Comment:`. In Mako, a comment gets a comment line of its own with the name of its entry, so that it is not lost when
you delete the entry. In a text that you write in Mako, a line that looks like a heading, a quote or a mark of this file
gets a `\` in front. Mako takes it off again when it shows the text.

Anything else that you type into the file stays as it is. Mako shows it as "Typed into the file, not by Mako", under its
day, or under "No date" when it has none.

## `lab-log.md`

On "Changes", press `w` and pick "The whole lab" under "About". Mako makes `lab-log.md` when you save the first
entry for the lab. It has the form of `log.md`, with the title "Change log of the lab". It has no host ID, even if
you have a host named `lab`. What you type into it by hand stays, as in `log.md`.

Entries for a host and comments on its changes go in that host's `log.md`. You see the same words on "Changes" and
in the host's own log.

If Mako cannot read `lab-log.md`, it leaves the file alone and tells you why in Options. You can still read the
logs of your hosts.

## Second copies

Sync tools such as Syncthing or Dropbox keep a second copy when two computers changed a file, such as `log (conflicted
copy).md`. Mako names such a copy of `notes.md`, `log.md` or `lab-log.md` on its screens. It joins nothing and deletes
nothing. Copy over what you want to keep, then delete the copy.

When you pick one of two versions in Mako, it saves the other one as `notes (not kept, 27 Dec 22-43).md`, in the same
folder. Mako does not name that one as a second copy.

## Two Linux computers on one SMB share

On Linux, two computers that write to one SMB share at the same time can hang: a program that opens a file there waits
and never goes on. This happens to other programs too. Mako then goes on with your hosts, but not with its docs, and the
"Saving" of a note does not end.

Let only one Linux computer write to a docs folder on an SMB share. Give each other Mako a docs folder of its own. If it
hangs, copy any text that is not saved, then restart the computer that hangs.

## When Mako cannot read or write

Mako leaves a file alone and says so when it is not UTF-8 text, when its first comment is missing or broken, or when the
sum of `facts.md` is wrong. It also leaves notes over 1 MiB and any other file over 64 MiB. The other files go on.

When the folder is gone, Mako does not make it again. When it is gone, full or read-only, what Mako has to write waits
in its database until it can.

## The version of the format

The number after `mako facts` and `mako log` is the version of the format. This page is about version 1. A Mako that
finds a higher number shows what it can read, writes nothing to the docs of that host, or to `lab-log.md` when the
number is there, and says to update Mako. A newer Mako reads every older version.

## A full sample

### `media-box/facts.md`

```markdown
# media-box

<!-- mako facts 1 docs=5e0c41d29ab7 sum=e31097633f6f -->

Mako writes this file. Put your own words in `notes.md`.

## Facts

- System: Debian GNU/Linux 13 (trixie)
- Kernel: 6.12.6-amd64
- Computer: Intel NUC11TNHi5
- CPU: Intel Core i5-1135G7, 8 threads
- Memory: 16 GiB
- Disk: Samsung SSD 980, 931.5 GiB
- Address: 192.0.2.31

## Software

Chosen by a person:

- docker-ce 27.4.0 (apt)
- tailscale 1.78.1 (apt)

The others:

- libssl3 3.0.15 (apt)
- tzdata 2026b (apt)

## Containers

- jellyfin: jellyfin/jellyfin:10.10.3, ports 7359/udp, 8096/tcp
- watchtower: containrrr/watchtower, sha256:b07e2c5f19aa, no ports

## Ports

- 22/tcp: sshd, any address
- 5432/tcp: program not known, this host only
```

### `media-box/log.md`

```markdown
# Change log of media-box

<!-- mako log 1 -->
<!-- mako has a5e0c41d29ab7 6 -->
<!-- mako has m7b20f6c8d1e4 1 -->

All times are in UTC.

## 2026-12-27

### You wrote

<!-- mako you-8c1f03 -->

Moved the backups to the new disk.

### In the hour before 22:00

<!-- mako a5e0c41d29ab7-6 2026-12-27T21:00:04Z 2026-12-27T22:00:04Z -->

- `+` Installed tailscale 1.78.1 (apt)
- `−` Removed htop 3.3.0 (apt)
- `~` Updated docker-ce 27.3.1 → 27.4.0 (apt)
- `~` Set back nginx 1.27.3 → 1.26.2 (apt)
- `+` Container came: uptime-kuma, image louislam/uptime-kuma:1.23.16
- `−` Container went: portainer, image portainer/portainer-ce:2.21.4
- `~` Container jellyfin runs another image: jellyfin/jellyfin:10.10.2 → jellyfin/jellyfin:10.10.3
- `+` Port opened: 41641/udp, by tailscaled
- `+` Port opened: 3001/tcp, program not known
- `−` Port closed: 9443/tcp, was portainer
- `~` Port 8080/tcp now belongs to caddy, was nginx
- `~` Kernel: 6.12.5-amd64 → 6.12.6-amd64
- `+` Disk came: Samsung SSD 980

And 2 other packages:

- `~` Updated libssl3 3.0.14 → 3.0.15 (apt)
- `~` Updated tzdata 2026a → 2026b (apt)

> Comment: Needed for the new tunnel.
>
> <!-- mako on a5e0c41d29ab7-6 2026-12-27T21:00:04Z 2026-12-27T22:00:04Z -->

### Between 2026-12-18 21:40 and 2026-12-27 09:12

<!-- mako a5e0c41d29ab7-5 2026-12-18T21:40:00Z 2026-12-27T09:12:31Z -->

The agent was off, so the time is not known closer.

- `~` Address: 192.0.2.30 → 192.0.2.31

## 2026-12-20

### Containers are known from here

<!-- mako a5e0c41d29ab7-4 2026-12-20T10:00:00Z 2026-12-20T10:00:00Z -->

Containers are known from 2026-12-20 at 10:00. Those that were there then are not listed as new.

## 2026-12-01

### Docs were turned off

<!-- mako a5e0c41d29ab7-3 2026-11-24T08:30:00Z 2026-12-01T09:00:00Z -->

Docs were turned off on this host from 2026-11-24 to 2026-12-01. The log starts anew on 2026-12-01 at 09:00. What changed
meanwhile is not listed.

### Between 07:40 and 07:52

<!-- mako m7b20f6c8d1e4-1 2026-12-01T07:40:00Z 2026-12-01T07:52:10Z -->

- `+` App came: immich 1.123.0
- `−` App went: nextcloud 30.0.2
- `~` App plex: 1.41.2 → 1.41.3
- `~` App vault: revision 1.0.14 → 1.0.15

## 2024-02-02

### The log starts here

<!-- mako a5e0c41d29ab7-1 2024-02-02T14:02:00Z 2024-02-02T14:02:00Z -->

The log starts here, on 2024-02-02 at 14:02. Nothing before it is known.
```

### `lab-log.md`

```markdown
# Change log of the lab

<!-- mako log 1 -->

All times are in UTC.

## 2026-12-27

### You wrote

<!-- mako you-41b7e2 -->

New switch in the rack. All hosts were off from 14:00 to 14:20.

## 2026-12-20

### You wrote

<!-- mako you-0d93fa -->

The provider gave the lab another address.
```

`notes.md` holds whatever you write. Mako starts it with four headings: What this host is for, Where its config lives,
Backups and How to rebuild it.
