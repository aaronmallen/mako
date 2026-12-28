# mako-stand-in

`mako-stand-in` is a release server for tests. It runs on the same computer as the test, and offers signed releases of
Mako and its agent.

## Why it exists

An update replaces the program that runs, so its errors must be tested too: a download that breaks, a wrong signature,
or a server that says nothing. The real release server cannot do that on request. The tests of three crates need this
server, so it has a crate of its own. It is only a dev-dependency, and no release holds it.

## What it holds

- **`Releases`** is the server. It makes a new key for each test, offers a version with `offer` or `offer_app`, and
  counts what a client asked for. `hold` makes downloads wait until `let_go`.
- **`Fault`** says what goes wrong with a release.

## Who uses it

The tests of `mako` (the desktop app), `mako-agent` and `mako-updater`.

For a TrueNAS server or an agent in a test, use the `stand-in` feature of `mako-sources`.
