# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog], and this project adheres to [CalVer].

## [Unreleased]

### Added

- Help has "What's New", with the changes of the version that you run and a link to those of all versions.

### Changed

- Each page, list, table, code block and large text field that holds more than fits shows a scroll bar. Drag its block,
  or click beside the block to jump there. In the list of hosts or destinations of a rule, the wheel moves the page once
  the list is at its end.
- The panels in a row end at the same height, on Overview, on the page of a host and in its docs. The graph of a shorter
  panel grows to fill the room, and gets more grid lines when they would be far apart.
- The row of hosts above the graphs of Overview shows as many as the window has room for, and "+N more" holds the rest.
  It showed four. No value moves an entry, the keyboard reaches each host in the list, and Esc closes the list.
- A host name of more than 22 characters ends in dots there. The whole name shows when you point at it or reach it with
  the keyboard.
- Options calls the graph style "16-bit" by a new name, "Pixel". The graphs look the same, and your choice stays.
- When Mako connects to a TrueNAS host again within a minute, it no longer asks for a history that it then leaves out.
- The watcher no longer asks a TrueNAS host what each app and container uses, since no alert reads that.
- The watcher no longer asks an SSH host for its processes every two seconds, since no alert reads them.
- The watcher no longer reads the processes of this computer each second, for the same reason.
- An agent with no Mako connected starts its GPU reading about six times a minute, as often as it needs one. It did so
  30 times.
- Mako reads the history for a long range only while Overview shows it. It read it again and again on every other page
  too.
- The form of a TrueNAS host wipes the password and the API key from its memory once it sends them. After a save that
  failed, paste the key again.
- Only you can open the folder and the database of the history. Mako also closes one from before that others could open,
  and says so in its log.
- When the update of an agent fails, the agent sends Mako a short reason and keeps the whole error in its own log, which
  Mako now points to. The error could hold a path on that host, and anyone who can reach the agent can ask how the
  update went.
- Only you can open the list of what changed on a host. Its agent also closes one that others could open, such as after
  a restore, and says so in its log. It does not use a list that belongs to another user.
- An agent holds its history in memory once and not twice while it sends all of it to a Mako.
- A clock with a format of your own shows other text for some codes. `%c` gives `2026 M12 27, Sun 15:04:05`, `%x` gives
  `2026 M12 27`, `%r` drops the zero before the hour, `%f` and `%+` drop the zeros at the end of a fraction, `%Z` gives
  the name of the time zone, such as `CST`, and `%:::z` adds the minutes where the time zone has some.
- When the time zone of a computer changes, Mako shows times in the new one within five minutes. It took a second.
- Mako shows a time after the year 9999, which only a wrong clock gives, as the start of 1970.

### Fixed

- When somebody adds something to the address of a Discord webhook in the file of the watcher, the watcher sends Discord
  the thread alone, as it does for an address from Mako. It sent all of it.
- Mako no longer drops the history that a TrueNAS host kept when that host fails to say how much memory it has.
- In the history that Mako takes from a TrueNAS host, a moment with only a download or only an upload keeps that one
  and shows the other as unknown. Mako dropped a lone upload, and took a missing one as zero.
- When TrueNAS ends the live stats of its apps or containers and goes on with those of the host, Mako no longer shows
  the last ones as if they were live.
- Mako asks a TrueNAS 27 host for its containers again when the first answer did not come or made no sense. The page of
  the host showed none until Mako connected again.
- Mako sends the secret of a token from 26.12.1 only to the agent that the token names. When another machine took the
  address of that agent, it got the secret.
- The watcher does not run when another user of the computer can change its folder or its file, such as after a restore
  that loosened their rights. It used what it found there.
- When a service asked Mako twice to wait, "Send a test" names the later time. It could name the earlier one, when Mako
  still had to wait.
- When you correct the header of a webhook while a message is on its way with the old one, the watcher tries the new
  header at once. It waited an hour when the service refused the old one.
- When you remove the last rule of a host and add one later, the alerts wait for a new reading. They started at once
  from what the host said before, such as a login that you mended since.
- The form of a Sentry destination warns about `http://` for an address that only ends in `sentry.io`, such as one at
  `notsentry.io`. Mako sends the key there in the open.
- When another Mako changed a webhook while you change its secret header, Mako says that it cannot compare the two. It
  showed two sides that said nothing about the header.
- "Keep it" for the secret header of a webhook drops what you typed for a new one, so Save goes off again and Cancel
  asks nothing.
- On Windows, an agent removes only the old versions of itself that an update moved aside. It also removed files with a
  name that looks like one, such as `mako-agent2.old`.
- When an agent cannot write what changed on its host, it tries again after ten minutes. It could wait an hour, and Mako
  showed the old look and the error until then.
- When a part of an agent's change log is damaged, Mako shows the changes after it too. A long damaged part hid them
  all, and so did a few bytes that are no text.
- Mako shows a disk that is mounted at a place such as `/development` or `/runtime`. It hid each one whose name starts
  like a folder of the system, such as `/dev` or `/run`.
- When a disk of an SSH host goes away, its page still shows what the other disks read and write. One reading showed
  nothing.
- While dnf installs or updates packages, Docs keeps the last list of them. It showed an error in its place.
- When a host cannot list its Flatpaks, Docs keeps the last list. It showed a part of it or none, and the change log
  said that you removed them all. On Arch, a failed query no longer shows every package as one that you did not choose.
- Mako and the watcher take the list of apps from a TrueNAS host that needs more than ten seconds to give it. They
  dropped it and went on showing the old one.
- An SSH host that sends without end no longer fills the memory of Mako or the watcher. Mako ends that connection and
  connects again.
- Mako reaches an agent or a TrueNAS host over IPv4 when its name also has IPv6 addresses that do not answer. It waited
  for those until its time was up. The same holds when it asks for approval.
- The change log of a host calls a Debian package updated when only one of its two versions starts with the epoch `0:`.
  It said "Set back" for some.
- When you change two lines of the notes, a save leaves the ending of each line between them, as long as you add and
  remove no line. In a file with both kinds of line ending, Mako gave such a line another one.
- A large text pasted into a field for a secret no longer stalls Mako or fills its memory. The field takes 10,000
  characters, but Mako made room for all of the text.
- "Keep mine" ends the question about changed notes when the file has the same text by now. It wrote one more backup
  with each click and asked on.
- When you change the day of an entry in the change log while Mako saves it, the form stays open with the new day. It
  closed, and the file kept the earlier day.
- Cancel waits while Mako saves notes or an entry of the change log. You could discard the text and open another entry,
  and the end of the save then changed or closed that one.
- Mako refuses an address with a `#`, such as `box.lan#lab:2222`. It ignored all after the `#`, so it used the default
  port.
- A look that cannot read the ports of a host no longer counts as one that found none. The docs dropped a port after one
  good look without it, and left a new one out, when the look before had failed.
- On macOS, the watcher reads the keys of all hosts that it needs with one read of the keyring, and not with one for
  each host.
- A panel that `panel_order` names twice shows once on the page of a host.
- Mako no longer writes back a host or a setting of a host that someone removed from the settings file while Mako was
  open. When it has to change the list and a host is gone there, it changes nothing and says so.
- Mako refuses a settings file in which two hosts have the same ID, such as a copied entry, and names the one that needs
  another. The watcher skipped one of the two.
- On macOS, a key that you remove with its host stays removed, also when the watcher reads that key at the same moment.
- When a command of `mako-agent` and the running agent do not understand each other, the command calls one of them older
  only when it is. It said so of the agent when both had the same version.
- When `mako-agent approve` finds no agent on your folder, it says that it looked only there, how to find the user and
  the folder of an agent that runs as a service, and what to run then.
- Mako still knows when it last saw a host that has been offline for more than two days. After a restart it left "Last
  seen" out, and it asked a TrueNAS host for 90 days of history again.
- When Mako first reads the history of a TrueNAS host, it stores no more than the days you set. It stored up to 90 days
  and dropped the rest within the hour.
- When another computer takes the name of a host while the docs folder is away, its change log gets no entry of the old
  computer.
- The watcher uses the new key of a TrueNAS host also when it could not read the settings right after the change. It
  went on with the old key, so alerts for that host stopped until you changed the settings again.
- With background updates off, Mako no longer holds up its window when you hide it while it writes to the history.
- When the code of the watcher failed, Mako starts it once more. It asked the old one to stop where that one did not
  listen, waited without end and showed nothing of it.
- When you rename a host whose agent still uses a token, Mako moves its token to the new name before it drops the
  old one, and stops when the keyring gives an error. It could lose the token and say nothing.
- On a Mac where you are not logged in on the screen, the install command stops before it changes anything. It put the
  new agent in place first, and left the old one running.
- On Windows, an agent that restarted after an update can take the next one too. It said that the new version printed no
  version, and stayed old until you restarted it.
- An agent that cannot read its saved history at the start leaves the file as it is, and takes those readings back when
  a later try works. It wrote a new history over them, and up to seven days were gone.
- An agent keeps its certificate, its history and its change log, and can update, on a share on macOS that refuses a
  full flush. Each of these failed there.
- When the system cannot confirm that an approval you took back is off the disk, the agent says so and tries again with
  the next change. A power cut could bring that approval back with no warning.
- At its start the watcher deletes only the temporary files that it left behind itself. It also deleted your own files
  beside its state when their names started the same, such as `.watcher.json.bak`.
- On Windows, an agent that cannot take the right of others to write from its state folder leaves the rights of that
  folder as they were. It cut the folder off from the rights of the one above, and then refused it.
- A slow update of an agent no longer replaces a newer version that another update has just installed. When the
  installed agent does not answer in time, or nothing can keep other updates out of its folder, the update changes
  nothing and says that you can try again.
- While Mako does not know the size of an update, it shows "Downloading" with no figure. It showed 100% from the first
  byte on.
- Docs lists no containers of a Docker or Podman that runs on another computer. It showed them as those of the host
  when Podman, or Docker on Windows, was set to use another computer.
- When you pick another docs folder, Mako asks before it uses a folder there with the name of a host and no ID of its
  docs. It took that folder for the one of the host and wrote in it.
- A Mako that slept while it saved notes, or whose share did not answer for a while, no longer writes over what another
  Mako saved meanwhile. It says that the save failed.
- Mako refuses to save notes over 1 MB and keeps your text in the editor. It saved them, and could not open them again.
- A Mako that you started with `--config` uses the same settings file when it restarts for an update, on Linux and
  macOS. It came back with the usual one. On Windows the installer starts Mako and cannot pass the file on, so start
  Mako there yourself after an update.
- Lookup says why Mako stopped talking to a host, such as a missing key or an address that starts with `http://`. It
  said that you had stopped it.
- "Undo" for an entry or a comment that you deleted from a change log stays with its host. When you opened another host
  before the delete was done, it showed there and wrote the words into the log of that host.
- "Go to" in a change log lands on an entry that shows when you search the log or pick a kind. It could pick a hidden
  one, and then nothing moved.
- The button for new entries in a change log counts only those that fit the search and the kind, and lands on the newest
  of them. The others join the log with no button.
- When somebody moved an entry of your own in a change log while you changed it, Mako says so and asks which day and
  text to keep. It moved the entry again and said nothing.
- When two entries that somebody typed into `log.md` have the same words, Mako changes the one that you opened, or says
  that it cannot tell them apart. It could change the other one.
- Saving your notes no longer shows the old text for a moment, with a line that the file changed outside Mako.
- `facts.md` shows the new version of a program when only its dots moved, as from 1.2.34 to 1.23.4. It kept the old one.
- Mako adds no entry to `log.md` twice when you joined two copies of the file by hand and the number at its top is lower
  than that of its newest entry.
- The copy that Mako keeps of the text you did not pick in a conflict has the rights of its file. Others on the computer
  could read the copy of a file that was yours alone.
- Mako can save the docs of two hosts at the same time when links lead both to one folder. It could delete the new
  version of one while it wrote the other.
- When another computer takes the name of a host while its agent sends what changed there, the log of the new computer
  gets none of it. An entry of the old one could end up there.
- The watcher starts again with two hosts whose names differ only in case, such as `Pi` and `pi`, and with more than 200
  hosts. It took its file for damaged, so nothing watched and no alert went out.
- When a newer Mako started the watcher and this one cannot read the first thing that it says, Alerts says that this
  Mako is too old. It said that the watcher does not answer.
- When an agent cannot read its change log, or stops part way, the log of the host says that entries may be missing, and
  why. Mako asks again every five minutes, and the words go once that works. It said nothing before. The agent needs
  this version too.
- When another program saves the log, the notes or the facts of a host while Mako writes the same file, Mako starts
  again from what that program saved. It wrote over it before. When the file changes at each try, Mako says so and
  changes nothing.
- The change log of a host shows an edit from outside within a minute when it leaves the size and the time of the file
  as they were. It showed the old text until the next change.
- The change log of a TrueNAS host has a line for an app update that raises only the revision, such as "App plex:
  revision 1.0.14 → 1.0.15". It had none.

## [26.12.3] - 2026-12-28

### Added

- Alerts, a new page in the header. Press a to open it. Mako tells you when a host goes down, a disk fills up, a host
  runs hot or busy, an app has trouble or an update waits. A watcher that Mako starts on this computer reads your hosts
  and sends each alert to PagerDuty, Discord, Sentry or a webhook of your own. It keeps watching while Mako is closed,
  but not while the computer sleeps or is off. To turn alerts on, open Alerts, add a destination, then add the starter
  rules or write your own. "Send a test" shows that a destination works. "Alerts !" in the header means that something
  there needs a look.
- `mako-agent approve` shows the Makos that ask an agent for approval, each with a code to compare, and approves the one
  you confirm. No other way approves one.
- The install command says how to approve a Mako, with the folder and the program of your agent.
- `mako-agent approvals` lists the Makos that an agent approved, and `mako-agent revoke <ID>` takes one back at once.
  Both also work while no agent runs.
- Servers shows whether each agent approved this Mako. When an approval is lost, Servers and the page of the host say
  why, and "Forget it" clears it.
- Press "Not approved" of a host on Servers, then "Ask for approval", to approve this Mako there. Mako shows a code, and
  you compare it with the one that `mako-agent approve` shows on the host. Approval turns nothing on yet.
- "Give up approval" on Servers takes this Mako off the list of an agent. When you remove an approved host, Mako asks
  whether to give up its approval too, and says when that is not possible. A notice names each approval that stays, with
  the command that takes it back.
- Options has "Graph style". Smooth draws each line as it is, and 16-bit draws it in hard pixel steps.
- The page of a host has "Docs", with what the host is: its system, hardware, disks and addresses, and when Mako last
  looked. It also shows while the host is offline. Press d to switch.
- Options has "Docs", where you pick a folder for the docs of your hosts. Mako keeps the facts, the software and a log
  of what changed on each host there, as plain files that you can keep in Git or in a synced folder. The files hold
  addresses and software versions, so keep the folder out of public places. `MAKO_DOCS` sets the folder too.
- The docs of a host hold your notes too: what the host is for and how to fix it. Write them in Markdown on its page or
  in any other program. Press e to edit.
- The docs of a host have a change log, newest first: what was installed, updated or removed, which containers and ports
  came and went, and when. Search it, narrow it to one kind, or go to a day. Press 3 to open it.
- Write in the change log too: an entry of your own for what Mako cannot see, and a comment on what it found. Press w to
  add an entry and c to comment.
- Lookup lists the containers, apps and open ports of every host. Search it by name, image, program, port or host to see
  which host an app is on. Press u to open it.
- "Docs" also lists the software of a host, first what a person chose and then the rest, with a search by name.
- An agent looks at its host each hour and keeps what changed: its hardware, software, containers and open ports. It
  shares that with any Mako that connects, so anyone who can reach port 7332 can read it, with the version of each
  program. `--no-inventory` or `MAKO_AGENT_NO_INVENTORY=true` turns all of it off.
- Point at a graph on Overview to see the time and the value of each host there, highest first.
- Point at a graph on the page of a host to see the time and its values there.

### Fixed

- On macOS, Mako keeps the keys of all hosts in one keychain entry, so a new version asks for the keychain once and not
  once for each host. Each key moves there the first time Mako reads it, and the old entry stays for older versions.
- One computer that opens many connections to an agent no longer keeps Makos on other computers out, and no longer fills
  the agent's log.

## [26.12.2] - 2026-12-27

### Added

- When a host goes, or gets another key, Mako names the key it made that is still in TrueNAS.
- Add a TrueNAS host with your TrueNAS username and password, and a two-factor code if the account asks for one. Mako
  makes its own API key and never saves the password. You can still paste a key.
- Install the agent on Linux or macOS with one command, which also keeps it running:
  `curl -fsSL https://mako.aaronmallen.dev/install | sh`.
- An agent takes the order to update from any Mako that connects, and tells each of them how it goes. The order names no
  version, and the agent installs only a newer release with the right signature. `--no-update` turns this off.
- Servers marks each agent that is behind, and "Update" installs the new version from there. The row shows how it goes,
  why it failed, and what to do when an agent cannot update from Mako.
- Overview marks each host whose agent is behind, and the page of a host has the same words and button as Servers. A
  host whose agent restarts counts as up.
- Overview shows how many apps of each TrueNAS host have an update and how many need action.

### Changed

- Each host view opens with the panels you last left open on that host, also after a restart.
- An agent sends its stats to any Mako that connects. Anyone who can reach port 7332 can now see that host's stats, with
  the names of its processes and the users who run them, so keep the port on a network you trust.
- An agent no longer updates itself. It waits until you press "Update" in Mako or run `mako-agent update` on its host.
  One at 26.12.1 still updates itself this one time, unless it has `--no-update`.
- `--no-update` and `MAKO_AGENT_NO_UPDATE` now mean that an agent refuses the order from Mako. A host that has one keeps
  refusing until you take it out.
- `mako-agent token` is only for Mako 26.12.1, and `--renew` is gone.
- An agent host needs only a name and an address. There is no token to copy, and an agent that was installed again
  connects with no question.
- Mako proves to TrueNAS 27 that it has the key and no longer sends it, once it knows who owns the key.
- Mako sends a saved key to TrueNAS 27 one last time to learn who owns it. If TrueNAS does not say, the host stops and
  asks for the name of that account.
- A host that Mako stopped talking to says "Stopped" and why, with a "Fix it" button that opens its form.

### Removed

- Panel presets are gone: the "+ Preset" button, the `p` and `P` keys and the "Panel preset" option.

### Fixed

- An agent on Windows can update more than once without a restart, and leaves no old files behind.
- Two updates of an agent at once never leave the older version in place.
- An update that hangs or ends with an error when it starts no longer replaces a working agent.
- A change to a host that fails no longer loses its history, its trusted certificate or its saved token.
- "Trust the new one" trusts only the certificate that was on screen, even if the host shows another one meanwhile.
- Mako moves to the TrueNAS 25.10 API only when a server has no 27 API, and not when it is only busy.
- Mako sends no TrueNAS key to an `http://` address, since TrueNAS cancels a key that arrives that way.
- A TrueNAS host shows "read-only login" only when TrueNAS agreed to it.
- Mako remembers a TrueNAS certificate that this computer trusts, and refuses a self-signed one after that.
- A host keeps its name, history and certificate together when the history database fails, and is always watched.
- On macOS the Dock shows the orb alone while Mako runs, and Finder shows the icon with no gray tile behind it.

## [26.12.1] - 2026-12-26

- Initial release

[Unreleased]: https://aaronmallen.dev/aaron/mako/compare/26.12.3...HEAD
[26.12.3]: https://aaronmallen.dev/aaron/mako/compare/26.12.2...26.12.3
[26.12.2]: https://aaronmallen.dev/aaron/mako/compare/26.12.1...26.12.2
[26.12.1]: https://aaronmallen.dev/aaron/mako/releases/tag/26.12.1

[CalVer]: https://calver.org/
[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
