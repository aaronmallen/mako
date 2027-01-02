# mako-agent

`mako-agent` is a small server that runs on a host and sends its CPU, GPU, memory, disk, network and load to Mako. It is
a program of its own, and people install it on each host they want to watch.

## Why it exists

SSH shows a host only while Mako is open. The agent runs all the time. It keeps the last seven days in a file, so Mako
can fill the gap for the time it was closed. It also works on Windows, which Mako cannot read over SSH.

## What it does

- **Reads the host** through `mako-collector` every ten seconds with no client or just a watcher at that pace. Mako
  normally asks for a reading every second. While the host shows, an approved Mako can ask for readings as often as
  every 100 ms, in steps of 100 ms. CPU, memory, network and disk speeds then come each time, and processes,
  temperatures, disk space and GPUs as fast as the host gives them.
- **Keeps seven days of readings** in `history.jsonl`, one for each ten seconds.
- **Looks at what the host is** each hour: its hardware, software, containers and open ports. It keeps every change for
  good, and sends both to an approved Mako that asks. `--no-inventory` turns that off: the agent does not look, sends
  nothing and forgets the last look. The changes from before stay in the folder. Once it is on again, the log says for
  which time it was off and starts anew.
- **Serves them** over a WebSocket with TLS on port 7332. It asks for no token, so anyone who can reach the port can see
  the basics. The [main README] says how to limit that.
- **Knows which Makos a person approved** on this host, and keeps all but the basics for those.
- **Installs a signed release when told to**, by an approved Mako or by `mako-agent update`. `--no-update` refuses the
  order from Mako.

## The state folder

The folder decides who the agent is and which Makos it trusts, so the agent offers approval only from a safe one. The
default is `mako-agent` in the user's folder for state, and `--state` or `MAKO_AGENT_STATE` names another.

| File             | Holds                                                        |
| ---------------- | ------------------------------------------------------------ |
| `agent.lock`     | Nothing. The agent that runs has it locked                   |
| `approvals.json` | The approved Makos: the ID, key, name and time of each       |
| `changes.jsonl`  | Every change on this host since the first look               |
| `changes.lock`   | Nothing. The agent that writes the change log has it locked  |
| `control.json`   | The port and the secret for commands on this host            |
| `history.jsonl`  | The last seven days of readings                              |
| `identity.json`  | The certificate and its key, and the secret for Mako 26.12.1 |
| `inventory.json` | The last look at this host, to compare the next one with     |

`changes.jsonl` only grows, with one entry a line, and only its owner can read it. When others can open an old one, the
agent takes that right from them and says so in its log. It uses no log that belongs to another user. Each entry has a
name that stays the same: one for the folder, which starts with `a`, and a number. The agent writes `inventory.json`
first, with the new entries in it, so a stop in between loses none. A look that finds nothing new changes no file but
the time of `inventory.json`.

The agent offers approval only when all of this is true. In every other case it sends every Mako only the basics, and
its log says once why it offers no approval.

- **It holds the folder alone.** It locks `agent.lock` for as long as it runs. A second agent on the folder waits 10
  seconds for the lock and then goes on without it. So does one on a file system with no locks.
- **Its user owns the folder and `identity.json`,** and nobody else can write to either. The agent takes that right to
  write from an older folder by itself.
- **Nobody else can read `identity.json`.** The agent does not repair this, since somebody may know the key by then. To
  start with a new one, stop the agent, delete the file and start the agent again.
- **`approvals.json` is sound.** With a wrong or repeated ID or key, or when others can write to it, nobody counts as
  approved, and the agent leaves the file as it is. The same goes for a file that it cannot read.

On Windows, the system and its administrators may have access, as root has on Unix. On macOS, the agent looks at the
mode of a file and at its access list, which `chmod +a` adds and `chmod -N` takes away.

## What an approved Mako can do that others cannot

A Mako proves its key once for each connection, over TLS 1.3 alone. A proof holds for that connection and no other, so
a program in between cannot pass it on. The agent then looks at its list again for each protected request, and tells
the Mako when its approval ends. So far there is one protected request: a Mako gives up its own approval.

| Any Mako | Only an approved Mako |
| --- | --- |
| CPU, GPU, memory, disk, network and load, now and for the last seven days | Processes and their users, and containers |
| Temperatures, the space of each disk, the uptime, and the names of disks, network interfaces and GPUs | What the host is, and the change log |
| The name and version of the agent, whether an update runs or failed, and how many tries there were | The order to update, and why an update failed |
| One reading a second at most | Readings as often as every 100 ms |

`Line::send` is the only way out for a message. It asks `Visitor` at the moment when the message goes out, and sends
what `Response::basics` and `Snapshot::basics` leave when the Mako is not approved. Those name every kind of message and
every field of a snapshot, so a new one does not build before somebody has sorted it. A snapshot without its processes
says so in `tasks_withheld`.

What a Mako asked for before its approval starts with the approval, on the same connection, and stops when that ends. If
it ends while a message waits for a slow reader, the agent ends the connection and drops what is left of that message.

**What the agent has handed to the system can still arrive after the approval ended.** The system keeps it until the
other side reads it, and the agent cannot tell how much is left. That can be a few hundred kilobytes, such as a whole
look at a small host. It is from before the end, and nothing newer follows.

## How a Mako asks for approval

Anyone who can reach the port can ask, and asking approves nobody. `Asker` takes one request for each connection:

- The Mako sends a hash that fixes its number, key and name. The agent answers with a number of its own and an ID.
- The Mako then says what it fixed, with a proof of its key for this connection. Both sides work out the code from this
  and the certificate that they see. A program in between has another certificate, so the two codes differ.
- The request waits ten minutes for a person at the host, or until its connection ends.

`Requests::confirm`, which `mako-agent approve` calls, takes an ID and never a code, and saves the approval before the
Mako hears of it.

## Who gets a connection

The agent takes 32 connections. When a new one finds no place, `Room` ends one of the address that has the most, and
drops the new one when that is its own address. Of one address it ends the connection that said the least, and of those
the newest. So a stranger with one address cannot keep a Mako with another one out, and whoever was there first stays.
IPv6 addresses with the same first 64 bits count as one.

This does not help a new Mako at the address that a stranger keeps full, such as behind one router, nor against a
stranger with more than 32 addresses.

A stranger who comes and goes all day cannot fill the log either. It gets ten lines about connections in a minute, and
one that counts the rest.

## How a command reaches the agent

A command on the host talks to the agent through a port that only this computer can reach. The agent takes a free one at
each start, and writes it to `control.json` with a new secret. Only the user of the agent can read that file, so whoever
knows the secret is that user.

Each side proves that it knows the secret, and the agent goes first. So another program that got the port of an agent
that is gone learns nothing and cannot answer. A command looks at the lock on `agent.lock` before it looks at the port,
since a killed agent leaves its files there.

If the agent cannot open that port, it sends only the basics and offers no approval.

`mako-agent approve` shows what waits and asks. It sends the ID of the request that was on the screen, so another one
that came meanwhile is never meant. It is the only way that an approval comes into being.

`mako-agent approvals` and `mako-agent revoke <ID>` ask the agent that holds the folder. When none does, they work on
the file, and `revoke` holds the folder meanwhile. A command never works for another user than the owner of the folder,
since the agent could then not read its own file.

## Where things are

| File             | Holds                                                      |
| ---------------- | ---------------------------------------------------------- |
| `approvals.rs`   | The list of approved Makos                                 |
| `change_log.rs`  | The last look and every change, in their two files         |
| `commands.rs`    | What the commands for approval do and say                  |
| `control.rs`     | The way from a command on this host to the agent           |
| `folder.rs`      | The lock on the state folder, and who else may use it      |
| `identity.rs`    | The certificate, and the secret that Mako 26.12.1 asks for |
| `line.rs`        | The way out to a Mako, and what it may hear                |
| `looks.rs`       | The thread that looks at the host each hour                |
| `main.rs`        | The command line                                           |
| `sampler.rs`     | The thread that reads the host                             |
| `requests.rs`    | The Makos that ask for approval and wait for an answer     |
| `ring_buffer.rs` | The last seven days                                        |
| `room.rs`        | Which connections stay when there are too many             |
| `server.rs`      | The connections                                            |
| `update.rs`      | The order to update                                        |
| `visitor.rs`     | Which Mako is connected, and what it may ask for           |

`tests/approval.rs` runs the built agent. `tests/install.rs` tests the script in `site/install` that people install the
agent with.

[main README]: ../../README.md
