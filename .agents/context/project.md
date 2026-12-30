# Project

What the skills need to know about Mako.

## Commit scopes

The scope is the crate that the change touches, by its folder name under `crates/`: `agent`, `collector`, `config`,
`desktop`, `files`, `model`, `monitor`, `sources`, `stand-in`, `store`, `updater` or `watcher`. A change that crosses
crates takes the one it is about.

A change outside `crates/` takes `agents` (the files in `./.agents/`), `ci`, `docs`, `release`, `scripts` or `site`.

The commit that sets a new version has no scope. Its subject is `Release <version>`.

## Checks

Run all three before every commit, docs alone included, and read how each one ended:

| Check  | Task              | Covers                                               |
| ------ | ----------------- | ---------------------------------------------------- |
| Format | `mise run format` | Rust, Markdown, shell, TOML and YAML                 |
| Lint   | `mise run lint`   | The same, plus Clippy and editorconfig               |
| Test   | `mise run test`   | The Rust tests. `-f <filter>` runs those that match  |

CI runs lint on Linux, and the tests on Linux, macOS and Windows, on each push to `main`.

`mise run audit` checks `Cargo.lock` against the security notices of RustSec. CI runs it each night, not on a push, and
mails the owner when it fails. Run it yourself when you change that file.

No check covers the order of declarations. Read `.agents/context/code-style.md` and check that yourself.

Before each commit, decide with the `changelog` skill whether the change needs an entry in `CHANGELOG.md`.
