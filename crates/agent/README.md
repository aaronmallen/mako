# mako-agent

`mako-agent` is a small server that runs on a host and sends its CPU, GPU, memory, disk, network and load to Mako. It
is a program of its own, and people install it on each host they want to watch.

## Why it exists

SSH shows a host only while Mako is open. The agent runs all the time. It keeps the last seven days in a file, so Mako
can fill the gap for the time it was closed. It also works on Windows, which Mako cannot read over SSH.

## What it does

- **Reads the host** through `mako-collector`: every second while a Mako is connected, and every ten seconds while none
  is.
- **Keeps seven days of readings** in `history.jsonl`, one for each ten seconds.
- **Serves them** over a WebSocket with TLS on port 7332. It asks for no token, so anyone who can reach the port can see
  the stats. The [main README] says how to limit that.
- **Installs a signed release when told to**, by Mako or by `mako-agent update`. `--no-update` refuses the order from
  Mako.

## Where things are

| File             | Holds                                                      |
| ---------------- | ---------------------------------------------------------- |
| `main.rs`        | The command line                                           |
| `identity.rs`    | The certificate, and the secret that Mako 26.12.1 asks for |
| `sampler.rs`     | The thread that reads the host                             |
| `ring_buffer.rs` | The last seven days                                        |
| `server.rs`      | The connections                                            |
| `update.rs`      | The order to update                                        |

`tests/install.rs` tests the script in `site/install` that people install the agent with.

[main README]: ../../README.md
