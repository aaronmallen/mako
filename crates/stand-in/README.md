# mako-stand-in

`mako-stand-in` holds two servers for tests. They run on the same computer as the test, so no test calls a real service.
One offers signed releases of Mako and its agent. The other answers as the test tells it.

## Why it exists

An update replaces the program that runs, so its errors must be tested too: a download that breaks, a wrong signature,
or a server that says nothing. The real release server cannot do that on request. The tests of three crates need this
server, so it has a crate of its own.

The watcher calls services such as Discord. It must also hold up when one of them answers late, badly or not at all,
which a real one does not do on request either.

This crate is only a dev-dependency, and no release holds it.

## What it holds

- **`Releases`** is the server. It makes a new key for each test, offers a version with `offer` or `offer_app`, and
  counts what a client asked for. `hold` makes downloads wait until `let_go`.
- **`Fault`** says what goes wrong with a release.
- **`Site`** is the server for all else, over `http` or `https`. It gives each request the next **`Reply`** that the
  test set, and the last one again after that. It keeps each request as a **`Received`**, and `wait_for` waits for them.
- **`Certificate`** says what is wrong with the certificate of a `Site`.

## Who uses it

The tests of `mako` (the desktop app), `mako-agent`, `mako-updater` and `mako-watcher`.

For a TrueNAS server or an agent in a test, use the `stand-in` feature of `mako-sources`.
