# mako-model

`mako-model` holds the types that the other crates pass to each other, and the messages between Mako and its agents.

## Why it exists

The agent and the app are two programs, and people update them at different times. Both must read the same messages, so
those types live in one place. This crate depends on no other Mako crate, so each of them can use it.

## What it holds

- **`HostHealth`** is how a host is, as the watcher sees it, and what it `Reports`.
- **`Edit`** is one change to one part of a `Setup`, and **`EditRefusal`** says why the watcher did not do it.
- **`WatcherReport`** is what an approved Mako hears of the job of watcher. It can be too long for one message, so it
  comes in `Piece`s, and a `Joiner` puts them together. **`Instruction`** is a change that such a Mako asks for.
- **`Setup`** is all that the watcher keeps about what to do: hosts, rules, destinations and the outside address, which
  the watcher calls to say that it is alive. **`ShownSetup`** is what a Mako gets to see of it, and has no place for a
  secret. Mako and the watcher check both with the same code, and a **`CheckError`** names the field that is wrong.
- **`Snapshot`** is all that Mako knows about a host at one moment: its load, disks, interfaces, GPUs, and processes or
  apps.
- **`Inventory`** is what a host is and what runs on it. Each part says whether it was read, and why not if it was not.
- **`Baseline`** is what the looks at a host so far add up to. It compares a new look and gives each **`Entry`** for the
  log.
- **`Reading`** is the part of a snapshot that goes into the history. `Averager` turns many readings into fewer.
- **`Alert`** is one open alert, with no more than the facts that may be told about it. `Trouble` says what is wrong.
- **`Cause`** says why a host cannot be read, as one of a fixed list with no text.
- **`Metric`** names the six graphs. The order of its variants matters, since the app uses it as an index.
- **`Request` and `Response`** are the messages between Mako and an agent. None of them holds notes or any other text
  that a person wrote about a host.
- **`Target`** is a host to read: its name, address and source, and who owns its key. It holds the rules for an
  address, which Mako and the agent share.
- **`Protected`** is what an agent does only for a Mako that it approved. **`Outcome`** is its answer, and
  **`Standing`** says whether this Mako is approved.
- **`Temperature`** is the unit that temperatures show in. It also turns the limit of a rule into °C and back.
- **`Token`** is what an agent at 26.12.1 asks for. Later ones ask for none.
- **`Key` and `PublicKey`** are the two halves of the key that proves which Mako this is. **`Purpose`** keeps a proof
  for one use from passing for another.
- **`Introduction`** is what a Mako says about itself when it asks an agent for approval. It gives the **`Code`** that a
  person compares on both sides.
- **`ApprovalId`** names one approval. **`Bytes`** is a random number, a hash or a proof in a message.
- **`Secret`** holds a key or an address that can hold one. It overwrites its memory, and no log can print it.
- **`clean` and `clean_name`** make text from a stranger safe to show.

## Why the order of the messages matters

Mako takes any certificate from an agent that has not approved it. So a program in between can have one connection to
Mako and another to the agent, and see every message on both. The code depends on the certificate, so the two codes
differ, unless that program finds numbers that make them match. The order takes away the chance to look for some:

1. Mako sends the hash of its `Introduction`, which holds its key, its name and a random number.
2. The agent answers with a random number of its own.
3. Only then does Mako send the introduction, and the agent checks it against the hash.

Each side has fixed its number before it learns the other. That leaves one blind guess for each request, and a code has
40 bits.

The caller gives a proof the bytes that belong to one connection. They come from TLS 1.3, as RFC 9266 describes them. A
proof that somebody passes on to another connection is wrong there.

## How to add a protected request

A protected request is one that an agent does only for a Mako that a person approved on its host.

- Add a variant to `Protected`, before `Unknown`, and one to `Outcome` if the agent has more to say than `Done`.
- Give it its code in `Visitor::carry_out` in `mako-agent`. The compiler asks for it. Nothing else reads a `Protected`,
  and `Visitor::check` looks at the list of approvals before each one gets there.
- Send it from Mako only to an agent that said "approved" on the same connection. An agent that is too old for it
  answers `Refused::UnknownRequest`.

Do not add a protected order to `Request` itself, since nothing would check it there.

## Before you change a message

An older agent must still understand a newer Mako, and the other way round. Give a new field a default, and send a new
kind of message only to a side that said it knows it. The tests of `mako-agent` check this against the messages of
26.12.1 and 26.12.2.
