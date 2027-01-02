# mako-sources

`mako-sources` connects to a host and reads it, in one of four ways.

| Source  | How it reads the host                                                     |
| ------- | ------------------------------------------------------------------------- |
| Agent   | Through `mako-agent`, over a WebSocket with TLS                           |
| Local   | Directly, for the computer that Mako runs on                              |
| SSH     | With a script that it runs through the `ssh` program, for Linux and macOS |
| TrueNAS | Through the TrueNAS API, with a key                                       |

## Why it exists

Each way has its own login, messages and errors, and the rest of Mako should not have to know them. This crate turns all
four into the same `Event`s. It also holds the code that handles keys and certificates, so that there is one place to
check it.

It needs nothing of Mako's own: no settings file and no keyring. So an agent can use it too.

## What it holds

- **`Source`** reads one host, given as a `Target`, and sends each `Event` to a channel. It connects again after an
  error, and waits longer each time, up to 30 seconds.
- **`Event::Look`** is what a host is and what runs on it. With `Looks::after`, Mako looks when the last look is an hour
  old or there is none, next to the live stats. Over SSH that takes a second connection, which ends after the look.
- **`Source::for_watcher`** reads a host for a watcher. It asks for no history, sends no key to learn who owns it,
  trusts no new certificate, and logs no more than an ID and a `Cause`.
- **`Stop`** says why another try would fail the same way, such as a refused key. `Source` then stops.
- **`SignIn` and `Session`** sign in to TrueNAS once with a password, to make a key for Mako.

Mako remembers the certificate that a TrueNAS host showed first. If another one comes that this computer does not trust,
Mako stops and sends no key.

Mako takes any certificate from an agent, since it sends no secret to one that it does not know. When an agent approved
this Mako, `Source::with_approval` has the certificate of that one. Mako compares it on each connection, also when this
computer trusts the other one. Only a match gets the key's proof and what needs approval. With another certificate Mako
still takes the stats, but no docs, and `Event::Approval` says so.

A token of 26.12.1 names the certificate of its agent, and only that certificate gets the secret of the token. Any other
agent gets an empty one, which each agent since 26.12.2 takes.

`ApprovalRequest` asks one agent for approval over a connection of its own, and gives the code for a person to compare.
It works the code out from the certificate that this connection showed. An agent can say that somebody confirmed it, and
so can a program in between, so the caller has to ask the person too.

`ProtectedRequests` is the one way to ask an agent for something that needs approval. It sends nothing until the agent
has said on that connection that it approved this Mako.

## Test servers

The `stand-in` feature adds a TrueNAS server, an agent and an `ssh` program that do what a test tells them to. The tests
of `mako` and `mako-monitor` turn it on. No release build does.
