# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog], and this project adheres to [CalVer].

## [Unreleased]

### Added

- On Overview, you can now make a row of graphs taller or lower. Drag the space under a graph, or press Tab until the
  line under the row shows and use Up and Down. Mako keeps the height, and "Reset layout" in Options puts it back.
- The live panels of a host can be taller or lower in the same way, and each host keeps its own heights.
- You can also drag the space between two graphs on Overview, or two panels of a host, to make one wider and the other
  narrower.
- Turn off "Graph titles" in Options to keep only the icon of each graph, on Overview and on the page of a host. You
  drag a graph or a panel by its icon then.
- Turn off "Area overlay" in Options to take away the shaded area under the lines of every graph.
- A setup that you export now also holds "Graph titles", "Area overlay", the sizes of the graphs on Overview, and the
  layout and sizes of the panels of each host. A file from an older version still opens, and leaves those as they are
  here.
- Latency and Load now have panels of their own on the page of a host, each with a graph. Move, size and hide them like
  the others, with the keys 7 and 8. A layout that you saved gets both in a new row under Network.
- On the page of a host that reports a temperature for each core, each core now shows its own, in another color from
  85 °C. The top of the CPU panel names the hottest core.
- On Linux, the color of the orb now also shows in the dock, and stays there when Mako quits. GNOME takes about
  eight seconds to show it. An AppImage has no launcher of its own, so any color but Mako green adds Mako to the app
  menu, and Mako green takes it out again.
- On Windows, the color of the orb now also shows on Mako's shortcuts, and stays there when Mako quits. A button that
  you pinned to the taskbar changes the next time you sign in to Windows.

### Changed

- Mako has a new look, on every page and in your own themes. Boxes, buttons and fields are round, lines are thin, and
  the hard shadow under each panel is gone. Choices that belong together stand in one frame, the open page shows as a
  round name in the header, and what is off looks the same everywhere.
- Live graphs now slide to the left between two readings, where they jumped. They stand still when the redraw time is
  over 2 seconds or when your system asks for less motion. On Linux, Mako can read that setting on X11 only.
- Text and titles are now in Figtree, which is easier to read. The option "Pixel titles" is gone, and titles use the
  font you pick. A font of your own stays, and VT323 becomes Figtree.
- Mako Dark and Mako Light have new colors. The colors that you wrote in a theme file stay. Where a file leaves one out,
  Mako now fills it in from the new ones.
- The icons, arrows and marks are now thin lines with round ends. A round dot takes the place of the gem of a host, and
  the form of a host says "Color" in place of "Gem color". A shield shows how the approval of a host stands.
- Text fields grow with the text. The edge shows which one has the keyboard and which one has a mistake. A button that
  opens a list looks off when a variable outside Mako sets the choice.
- The lists of fonts, themes and orb colors now open over the page, so nothing below them moves. No list leaves the
  window, also with large text. Esc closes the list alone and puts the keyboard back on its button. Scroll bars are
  round.
- Notes, "What's New" and the notes of an update have smaller headings, thinner lines and round boxes. Diagrams in notes
  follow the theme in every part, such as notes and active bars, and their boxes grow with bold text.
- Help now also says what you can do with the mouse, such as pointing at a graph or dragging one onto another.
- Alerts now has tabs for open alerts, rules, destinations, hosts and the watcher. A tab shows "!" when something behind
  it needs a look, and a pen while a form there is not saved. A box above the tabs says how the watcher does. When Mako
  asks there before it removes or drops something, the keyboard starts on the button that changes nothing.
- When Mako asks before your notes, an entry or a comment in a change log get lost, the keyboard now starts on "Keep
  writing". In the form of an entry, each mistake stands under its own field.
- The tabs of graphs, panels and docs now answer the same keys as those of Alerts and Options: Left, Right, Home and End
  go to the others, and Tab stops once in each row. Home and End scroll the docs of a host after you click beside them.
- Overview now starts with a box for each graph. The line at the top of a box names the graph and the host with the
  highest readings, and you drag the graph by its name. Drop it in the middle of another box, or on the line at its top,
  and both share that box with tabs. Each graph shades the area under the line of that host. Small boxes also lift that
  line and leave out the times. A layout that you saved stays. Pick "Reset layout" in Options to get the new one.
- Point at a host above the graphs or in the table of Overview, or press Tab until you reach it, and its line stands out
  in every graph while the others fade. A graph that has nothing for it says "n/a".
- While you point at a graph on Overview, the host at the top right of each box is the highest one at that time.
- The GPU graph no longer lists the hosts that report no GPU.
- Each graph now runs from one edge of its box to the other, and its scale stands on the graph. The lines of the grid
  and the line at the pointer are no longer dashed.
- The live graphs of a host are twice as tall. Disks and Network have their rates beside their names, and the cores of a
  CPU stand in narrower columns. Heights and widths that you set stay.
- "Graph smoothing" in Options takes the place of "Graph style" and its pixel steps. It evens out small jumps in the
  lines, and the numbers stay exact. Pick Off to draw each reading as it is.
- Options now has the tabs General, Appearance, Units and graphs, Docs and setup, and Updates. A "!" shows when an
  update waits, the docs folder has a problem or an import left something for you to do. A dashed mark names the
  variable that sets an option outside Mako.
- "Confirm: forget it" and "Confirm: give it up" on Servers are now filled, like the button that removes a host.
- The name of a host on Changes is now a link in place of a button.
- The sample beside a theme that you edit now shows the same panels, tables, notices and lists as the pages of Mako.
- The CPU temperature of a Linux or TrueNAS host, and the alerts on it, now go by the hottest core when the host reports
  one for each. For TrueNAS it was the average. Update the agents on your hosts for it.
- Mako has a new icon: the orb now has smooth edges and fewer parts at small sizes. The header shows it too, and "Color
  of the orb" still changes its liquid.

### Fixed

- The rows of a list keep their order while the pointer or the keyboard is on one of them, at every redraw time. At `1s`
  and above they moved.
- On Windows, Mako no longer fails to start with "Access is denied" when the watcher or another Mako closed the history
  a moment before.
- Tab now reaches the buttons for the font and the themes in Options, and the "Copy" button of each theme.
- Overview shows "0K" and not "-0K" as the traffic of a host that reports no network interface.
- The panels of a host no longer move down when "Reset layout" appears after you first drag or resize one.
- Mako's window no longer stops while a slow or stuck share holds up your answer to "Keep mine" or "Take the file's" in
  the notes and the change logs.
- The live readings of a TrueNAS host no longer wait for its apps and containers. When TrueNAS was slow to answer about
  those, the readings could start a minute late.
- Mako no longer hangs when a pipe takes the place of its settings file, and it refuses settings larger than 32 MB.
- On macOS, a key that you deleted no longer comes back when Mako cannot lock its file for the keys. Mako then changes
  no key and says so.
- When another program changes where the link of a theme leads while you save the theme, Mako no longer writes over the
  file that the link led to.
- Damage to the list of what an import still needs no longer lets Mako use an old key of a host. Mako keeps the parts of
  the list that it can read, and asks for the key of each TrueNAS host when it cannot tell which ones are old.
- When two Makos repair a damaged key at once, the second one now keeps the key that the first one made, so agents need
  not approve Mako again.
- Mako now exports a setup that it can import again when the settings file names a panel twice.
- On Linux, the launcher of Mako now names its window, so that a dock shows Mako's icon and one button for both.
- After you save a theme, its old colors no longer come back for a moment.
- The change log of a host no longer leaves out a change because you copied the same line below an entry.
- When you save a theme, Mako no longer spoils a color that has a nonbreaking space before it in the file.
- Mako and the watcher no longer delete a copy that you made beside a theme or `watcher.json` with a name such as
  `.watcher.json.backup`.
- After you pick a docs folder, Changes and a host's log show the first entries at once. They could say "0 entries" and
  wait behind "Show them".
- When an agent stands still for a while, such as in a paused container, it no longer drops your request for approval or
  a stream faster than once a second. Update the agents on your hosts for it.
- When Mako cannot read all of the docs folder for a while, such as on a slow share, it now says so and tries again. It
  could forget to rename the docs of a host and leave them under the old name.
- When `nvidia-smi` fails once, the GPUs of a host no longer go away for a minute.
- When `mako-agent` cannot read its list of approvals, it now says why. It called the list damaged and told you to
  delete it, although it could be sound.
- `mako-agent approvals` no longer counts an approval that you took back while the agent could not save that.
- When SSH to a host fails, Mako shows why also if the host greets you in an encoding other than UTF-8. It showed only
  "connection closed".
- When a program such as `diskutil` or `flatpak` hangs, the docs of a host lose only the part that needs it, and Mako or
  its agent ends that program. All of the look failed before, and the program could stay behind.
- Mako no longer drops an agent that answers while its host is slow to read. The host stays connected, and Mako says
  that it is slow to read and hides its old numbers. Alerts no longer call such a host down.
- Disks that share their space no longer come and go in the list of disks, such as `/` and `/home` on one btrfs, or `/`
  and `/System/Volumes/Data` on a Mac. Only the one with the shortest name shows, and an alert that is open on another
  ends by itself. On Linux and macOS, two drives with the same numbers now both show. Update the agents on your hosts
  for it.
- When a host approves your Mako again, the notice on Servers about its old approval goes away. Dismiss a notice from an
  older version yourself.

### Security

- Approve your Mako on each host that runs an agent: press "Not approved" of the host on Servers, then "Ask for
  approval", and run `mako-agent approve` on the host. Once you update an agent, it shows a Mako that is not approved
  only the basics: CPU, GPU, memory, disk, network, load and temperatures. Processes, containers, docs, the change log,
  readings faster than once a second and the order to update need approval. Before, anyone who could reach port 7332 had
  all of it. An approval from before counts, and `mako-agent update` on the host works as before. The page of a host,
  Changes, Lookup and Servers say what a host keeps back and lead to "Ask for approval", and Servers names each older
  agent that still shows everything to anyone on its network.
- When another computer answers at the address of a host that approved your Mako, it can no longer change or delete the
  docs and the change log of that host. Mako takes them only from the agent that you approved, until you approve the new
  one. An entry with a false number that came before no longer keeps later entries out of the change log.
- A false or broken clock on a host can no longer keep gaps in its history open. Mako takes no reading from the future,
  and connects again when somebody sets the clock of a host or of your computer. Gaps that stayed open fill again, as
  far back as the host keeps its history.
- Only you can read the log that Mako writes about itself. Other users of the computer could read the names of hosts
  and errors in it. Mako also closes the logs that it already has.
- When you give a host a new address and say "A new computer", Mako forgets the approval of the old one and tells you
  how to take it back there. Then approve your Mako on the new one. Before, Mako took no docs from it.
- The version and the error texts that an agent sends now show as one line of limited length. Any computer that answered
  at the address of a host could put lines of its own on Servers, or push the page out of sight. Text that is no version
  no longer counts as one, so Mako offers no update for it. The same holds for the names of disks, GPUs, processes,
  containers, packages and all else that a host sends. A name that Mako had to change ends in "…" and eight digits or
  letters.
- On macOS, Mako and the agent now also look at the access list of a file, which `chmod +a` adds. Others could read a
  key or change where alerts go through one, although the file looked private. If the agent now refuses its folder, run
  `chmod -RN` on it.
- Look for old files such as `.watcher.json.Ab3dEf` in the folder of the watcher, and delete them. A watcher that
  stopped during a save could leave one there, with keys in it. Mako now leaves such names alone, and removes only the
  files that it names `.mako-save-` itself.
- If a link in your docs folder leads outside it, add the path it leads to to `docs_links` in the settings file.
  Until then, Mako reads through the link but writes nothing there. Someone who shares the folder could use a link to
  make Mako write to your other files.
- When you give a TrueNAS host a new address, Mako sends the saved key there only if that address shows the same
  certificate. If Mako has not seen the certificate yet, it asks you to sign in or paste the key again. Before, any
  computer at the new address could get the key.
- A new version of a private file in the docs folder starts private. Before, other users of the computer could open it
  for a moment and read it.
- Mako no longer talks to its watcher when another user of the computer could have read or changed the file that says
  where to find it. A webhook address or key could have gone to that user.
- Mako does not open a history that other users of the computer can open when it cannot stop that. It went on, and only
  its log said so. The error names the folder or file to close.
- A host can no longer fill the memory of Mako with a false list of its ports or packages, or with a clock that stands
  still.
- A huge or endless file in the docs folder can no longer fill the memory of Mako. It opens notes up to 1 MiB and any
  other file up to 64 MiB, and says when one is too large.
- A Sentry destination at Sentry itself now always uses `https://`, also when a dot ends the host in the DSN, as in
  `http://key@sentry.io./0`. Its key went over the network in the open.
- The error for an address that Mako cannot use no longer repeats the address, which can hold a password or a key.
- When an agent cannot open or save its change log, it no longer tells other computers the path of that file, which can
  hold your user name. Update the agents on your hosts for it.
- When others could read the key of an agent, `mako-agent approvals` and the other commands now tell you to delete it,
  so that the agent makes a new one. They only told you to close the folder, and the agent kept a key that others may
  know.
- On Linux, this version has the fixes for two new security notices about the library that Mako uses to talk to the
  desktop and its keyring. Another program of yours could make that part of Mako stop answering or use up memory.

## [26.12.4] - 2026-12-31

### Added

- Host notes now show Mermaid flowcharts and sequence, state, class and ER diagrams. Wide diagrams shrink to fit.
  When Mako cannot draw one, it shows the source and says why.
- Click a diagram in your notes, or press Enter on it, to see it at full size. Escape closes it.
- Compare round trips to your hosts in the Latency tab on Overview. Each host’s Network panel shows its own graph.
  Gaps show when Mako had no measurement.
- Set a latency alert in milliseconds. The watcher measures the round trip from its own computer.
  Older watchers cannot read the file while it holds a latency rule, an open latency alert or a waiting latency message.
- Export your hosts, options, layouts, chosen themes and alert rules in Options. Keep the file private. It holds host
  addresses, but no keys, passwords, docs or history.
- Import a setup in Options. Mako saves a copy, restarts and replaces the setup on this computer. The copy cannot
  restore lost keys, approvals or history. Close every other Mako first.
- After an import, Mako ignores any old key for a new TrueNAS host until you sign in or paste a key.
  This holds even if you change the host’s name, address or source.
- Drag a panel by its title to move it on one host, or drop it on another panel to make tabs. Mako remembers each
  host’s layout. Press a panel’s number to bring it to the front, then again to hide it.
  Choose "Reset layout" beside Live and Docs to put that host’s panels back in their first order.
- Pick a btop theme for dark mode and one for light mode in Options. "Open folder" shows where to put the files.
  Mako follows edits to the files. If you cannot read a theme, rename its file to get Mako's colors back.
- Copy a theme in Options, including Mako's own two. Remove deletes a theme file after you confirm.
- Pick a font and text size in Options. Turn off pixel titles to use the same font for titles.
- Pick the orb color in Options. It also appears in the macOS Dock while Mako runs, on X11 taskbars that show window
  icons and on the title bar on Windows. A pinned Windows button may keep the installed icon.
- Edit a theme in Options. Pick each color or type its hex value. A sample shows your changes as you make them.
  Mako warns when colors are hard to tell apart and asks before you leave with unsaved changes.
  If another program changes the colors too, Mako shows what differs and asks which to keep.
- Set the redraw interval in Options or `redraw` in the settings file from `100ms` to `10s` in steps of `100ms`.
  Press `+` or `-` to change it by `100ms`. Hold the key to go faster.
  An older Mako can only open the file with `1s`, `2s`, `5s` or `10s`.
- Help has "What's New", with the changes of the version that you run and a link to those of all versions. After an
  update, "See what's new" takes you there.
- An agent can send readings as often as every 100 ms, and Mako asks for them when it draws a host that often. Update
  the agents on your hosts for it.
- Press `t` to open Changes. It shows the change logs of all hosts and the whole lab together, newest first.
  Search every log, narrow by host or kind, or press `g` to go to a day. New entries wait until you ask to see them.
  Press `w` to add an entry for a host or the whole lab. You can edit it, delete it and undo the deletion.
  Pick a host’s name to open the same entry in its log. Use ← Changes to return to your place.
  Press `c` to comment on a change Mako found. The comment also shows in the host’s log.
  Options warns you about problems and second copies of `lab-log.md` in the docs folder.
  Without a docs folder, Changes shows the logs that connected agents keep.
  Changes names each log it cannot read or that may lack recent changes, and tells you why.

### Changed

- When you hold `+` or `-`, Mako keeps drawing and saves the redraw time once you stop.
- The color picker on Servers now turns dark with the rest of the window.
- With a redraw time below `1s`, Mako reads a Mac over SSH more often if the Mac can give CPU counts.
- Below `1s`, lists update their numbers at each redraw but sort at most once a second. Point at a row or move the
  keyboard focus to it to hold the order.
- Mako reads a Linux host over SSH every second while it shows, even if you change nothing in Options.
- In a small window the page names move below the window buttons so you can reach them all.
- The notes of an update scroll in a box of their own, and show bold words and links. Long ones pushed the page out of
  the window.
- When a save of a TrueNAS host fails, paste the key again. The form now wipes the password and the key from its memory
  once it sends them.
- Each page, list, table, code block and large text field that holds more than fits shows a scroll bar. Drag its block,
  or click beside the block to jump there.
- The panels in a row end at the same height on Overview, on the page of a host and in its docs.
- The row of hosts above the graphs of Overview shows as many as the window has room for, and "+N more" holds the rest.
  A name of more than 22 characters ends in dots, and shows whole when you point at it or reach it with the keyboard.
- Options calls the graph style "16-bit" by a new name, "Pixel". The graphs look the same, and your choice stays.
- A clock with a format of your own shows other text for `%c`, `%x`, `%r`, `%f`, `%+`, `%Z` and `%:::z`.
- When the time zone of a computer changes, Mako shows times in the new one within five minutes. It took a second.
- Only you can open the folder and the database of the history. Mako also closes one from before that others could open.
- Only you can open the list of what changed on a host that its agent keeps. The agent also closes one that others could
  open, and does not use one that belongs to another user.
- When the update of an agent fails, Mako gets a short reason and the whole error stays in the agent's own log. The
  error could hold a path on that host, and anyone who can reach the agent can ask how the update went.

### Fixed

- Alert rules keep a TrueNAS host while it waits for a trusted certificate or a key.
- Give each host in the settings file an ID of its own. Mako refuses a file in which two hosts have the same one, such
  as a copied entry, and names the one that needs another.
- Mako refuses an address with a `#`, such as `box.lan#lab:2222`. It ignored all after the `#`, so it used the default
  port.
- Mako no longer writes back a host that someone removed from the settings file while Mako was open.
- Mako reaches an agent or a TrueNAS host over IPv4 when its name also has IPv6 addresses that do not answer.
- Mako takes the list of apps from a TrueNAS host that needs more than ten seconds to give it, and asks a TrueNAS 27
  host again when its list of containers did not come. It showed old apps, or no containers.
- Mako still knows when it last saw a host that has been offline for more than two days. After a restart it left "Last
  seen" out.
- Mako shows a disk that is mounted at a place such as `/development` or `/runtime`. It hid each one whose name starts
  like a folder of the system, such as `/dev` or `/run`.
- On Windows, start a Mako with `--config` yourself after an update, since the installer cannot pass the file on. On
  Linux and macOS it now restarts with the same settings file, and not with the usual one.
- Lookup says why Mako stopped talking to a host, such as a missing key or an address that starts with `http://`. It
  said that you had stopped it.
- The watcher starts again with two hosts whose names differ only in case, such as `Pi` and `pi`, and with more than 200
  hosts. Nothing watched, and no alert went out.
- When the program that reads the GPUs of a computer hangs, Mako and the agent end it after 30 seconds and ask again.
  The GPUs went away and did not come back until a restart.
- When `mako-agent approve` finds no agent on your folder, it says how to find the user and the folder of an agent that
  runs as a service, and what to run then.
- On a Mac where you are not logged in on the screen, the install command stops before it changes anything. It put the
  new agent in place and left the old one running.
- On Windows, an agent that restarted after an update can take the next one too. It stayed old until you restarted it.
- When Mako cannot read the packages, Flatpaks or ports of a host, its docs keep the last list. Some went missing, and
  the change log could say that you removed them.
- Docs lists no containers of a Docker or Podman that runs on another computer. It showed them as those of the host.
- The change log of a host no longer says "Set back" for some Debian packages that were updated, and `facts.md` shows a
  new version when only its dots moved, as from 1.2.34 to 1.23.4.
- The change log of a TrueNAS host has a line for an app update that raises only the revision, such as "App plex:
  revision 1.0.14 → 1.0.15". It had none.
- When an agent cannot read all of its change log, Mako shows the changes after a damaged part, and says that entries
  may be missing and why. The agent needs this version too.
- While you search a change log or pick a kind, "Go to" lands on an entry that shows, and the button for new entries
  counts only those that fit.
- "Undo" in a change log no longer writes into the log of another host, and a change to one of two entries with the same
  words no longer reaches the other. When somebody moved your entry meanwhile, Mako asks which day and text to keep.
- Mako no longer writes over what another program or another Mako saved in the notes, the facts or the change log of a
  host meanwhile. It starts again from what they saved, or says that the save failed.
- Mako refuses to save notes over 1 MB and keeps your text in the editor. It saved them, and could not open them again.
- Saving your notes no longer shows the old text for a moment.
- When you pick another docs folder, Mako asks before it uses a folder there with the name of a host and no ID of its
  docs. It took that folder for the one of the host and wrote in it.
- When you rename a host, its docs folder no longer moves onto a file with the new name. It gets a number, as it does
  when a folder has that name.
- The watcher, and an agent on Windows, delete only old files of their own. They could delete yours when the names
  looked alike, such as `.watcher.json.bak` or `mako-agent2.old`.

### Security

- Anyone who can reach the agent on port 7332 can ask it to read the host ten times a second, without approval.
  Keep the port on a network you trust.
- The watcher does not run when another user of the computer can change its folder or its file. It used what it found
  there.
- Mako sends the secret of a token from 26.12.1 only to the agent that the token names. When another machine took the
  address of that agent, it got the secret.
- The form of a Sentry destination warns about `http://` for an address that only ends in `sentry.io`, such as one at
  `notsentry.io`. Mako sends the key there in the open.
- The copy that Mako keeps of the text you did not pick in a conflict has the rights of its file. Others on the computer
  could read the copy of a file that was yours alone.
- When the system cannot confirm that an approval you took back is off the disk, the agent says so and tries again with
  the next change. A power cut could bring that approval back with no warning.
- On Windows, an agent that cannot take the right of others to write from its state folder leaves the rights of that
  folder as they were. It cut the folder off from the rights of the one above, and then refused it.
- On macOS, a key that you remove with its host stays removed, also when the watcher reads that key at the same moment.
- An SSH host that sends without end no longer fills the memory of Mako or the watcher. Mako ends that connection and
  connects again.

## [26.12.3] - 2026-12-28

### Added

- Alerts, a new page in the header, tells you when a host goes down, a disk fills up, a host runs hot or busy, an app
  has trouble or an update waits. Press a to open it.
- To turn alerts on, open Alerts, add a destination, then add the starter rules or write your own. "Send a test" shows
  that a destination works.
- A watcher on this computer sends the alerts to PagerDuty, Discord, Sentry or a webhook of your own. It keeps watching
  while Mako is closed, but not while the computer sleeps or is off.
- To approve this Mako on an agent, press "Not approved" of its host on Servers, then "Ask for approval". Then run
  `mako-agent approve` on the host, compare the codes and confirm.
- Only `mako-agent approve` approves a Mako. Approval turns nothing on yet.
- `mako-agent approvals` lists the Makos that an agent approved, and `mako-agent revoke <ID>` takes one back at once.
  Both also work while no agent runs.
- Servers shows whether each agent approved this Mako, and "Give up approval" takes this Mako off the list of an agent.
  When you remove an approved host, Mako asks about its approval too, and names each one that stays with the command
  that takes it back.
- The page of a host has "Docs", with its system, hardware, disks, addresses and software, and when Mako last looked,
  also while the host is offline. Press d to switch.
- Pick a folder under "Docs" in Options or with `MAKO_DOCS`, and Mako keeps the docs of your hosts there as plain files.
  They hold addresses and software versions, so keep the folder out of public places.
- The docs of a host hold your notes too, such as what the host is for and how to fix it. Press e to write them in
  Markdown.
- The docs of a host have a change log of what was installed, updated or removed, and which containers and ports came
  and went. Press 3 to open it, w to add an entry of your own and c to comment.
- Lookup lists the containers, apps and open ports of every host, with a search by name, image, program, port or host.
  Press u to open it.
- An agent looks at its host each hour, and anyone who can reach port 7332 can read its hardware, software with
  versions, containers and open ports. `--no-inventory` or `MAKO_AGENT_NO_INVENTORY=true` turns all of it off.
- Options has "Graph style". Smooth draws each line as it is, and 16-bit draws it in hard pixel steps.
- Point at a graph on Overview to see the time and the value of each host there, highest first. The graphs on the page
  of a host show their values too.

### Fixed

- On macOS, Mako keeps the keys of all hosts in one keychain entry, so a new version asks for the keychain once and not
  once for each host.
- One computer that opens many connections to an agent no longer keeps Makos on other computers out, and no longer fills
  the agent's log.

## [26.12.2] - 2026-12-27

### Added

- Install the agent on Linux or macOS with one command, which also keeps it running:
  `curl -fsSL https://mako.aaronmallen.dev/install | sh`.
- Add a TrueNAS host with your TrueNAS username and password, and a two-factor code if the account asks for one. Mako
  makes its own API key and never saves the password, and you can still paste a key.
- When a host goes, or gets another key, Mako names the key it made that is still in TrueNAS.
- Servers and the page of a host mark each agent that is behind, and "Update" there installs the new version. Overview
  marks it too.
- An agent takes the order to update from any Mako that connects, but installs only a newer release with the right
  signature. `--no-update` turns this off.
- Overview shows how many apps of each TrueNAS host have an update and how many need action.

### Changed

- An agent sends its stats to any Mako that connects. Anyone who can reach port 7332 can now see that host's stats, with
  the names of its processes and the users who run them, so keep the port on a network you trust.
- An agent no longer updates itself: press "Update" in Mako or run `mako-agent update` on its host. One at 26.12.1 still
  updates itself this one time, unless it has `--no-update`.
- `--no-update` and `MAKO_AGENT_NO_UPDATE` now mean that an agent refuses the order from Mako. A host that has one keeps
  refusing until you take it out.
- An agent host needs only a name and an address, with no token to copy. `mako-agent token` is only for Mako 26.12.1,
  and `--renew` is gone.
- Mako proves to TrueNAS 27 that it has the key and no longer sends it, once it knows who owns the key. It sends a saved
  key one last time to learn that, and the host stops and asks for the name of the account if TrueNAS does not say.
- A host that Mako stopped talking to says "Stopped" and why, with a "Fix it" button that opens its form.
- Each host view opens with the panels you last left open on that host, also after a restart.

### Removed

- Panel presets are gone: the "+ Preset" button, the `p` and `P` keys and the "Panel preset" option.

### Fixed

- An update of an agent that hangs or ends with an error when it starts no longer replaces a working agent. An agent on
  Windows can update more than once without a restart.
- A change to a host that fails no longer loses its history, its trusted certificate or its saved token.
- On macOS the Dock shows the orb alone while Mako runs, and Finder shows the icon with no gray tile behind it.

### Security

- "Trust the new one" trusts only the certificate that was on screen, even if the host shows another one meanwhile.
- Mako remembers a TrueNAS certificate that this computer trusts, and refuses a self-signed one after that.
- Mako sends no TrueNAS key to an `http://` address, since TrueNAS cancels a key that arrives that way.
- A TrueNAS host shows "read-only login" only when TrueNAS agreed to it.

## [26.12.1] - 2026-12-26

- Initial release

[Unreleased]: https://aaronmallen.dev/aaron/mako/compare/26.12.4...HEAD
[26.12.4]: https://aaronmallen.dev/aaron/mako/compare/26.12.3...26.12.4
[26.12.3]: https://aaronmallen.dev/aaron/mako/compare/26.12.2...26.12.3
[26.12.2]: https://aaronmallen.dev/aaron/mako/compare/26.12.1...26.12.2
[26.12.1]: https://aaronmallen.dev/aaron/mako/releases/tag/26.12.1

[CalVer]: https://calver.org/
[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
