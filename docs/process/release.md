# Release process

A tag starts a release. A release candidate proves a commit, then the real tag goes on that same commit. A tag never
moves and is never deleted.

| Tag | What it does |
| --- | --- |
| `26.12.1-rc.1` | Lints, tests, packages and signs on every system, and keeps the files on the run's page |
| `26.12.1` | Does the same, then publishes the release |

Versions follow [CalVer]: the year, the month and a count that starts at 1 each month, with no zeros in front. The
second release of January 2027 is `27.1.2`.

## Steps

1. Set `version` in `Cargo.toml` and run `cargo check`, so that `Cargo.lock` follows.
2. Read the entries under `[Unreleased]` in `CHANGELOG.md` again and move them to a heading for the version, as the
    release part of the [changelog skill] says. They become the release notes, and Mako shows them under "What's new" in
    the update banner and under "What's New" in Help.
3. Commit the version and its entry together, tag the commit `26.12.1-rc.1`, and push both.
4. When a job fails because of the code, fix it in a new commit and tag that one `26.12.1-rc.2`. When a job fails for
    another reason, such as a lost connection, run it again.
5. When a candidate passes, tag the same commit `26.12.1` and push the tag.

`mise run release:notes 26.12.1-rc.1` checks the tag against the version and the changelog before you push.

## What a release holds

| System | App | Agent |
| --- | --- | --- |
| Linux x86-64 | `.AppImage`, `.deb`, `.pkg.tar.zst` | `.tar.gz` |
| Linux ARM64 | None | `.tar.gz` |
| macOS, both chips | `.dmg`, and an `.app.tar.gz` for the updater | `.tar.gz` |
| Windows x86-64 | `-setup.exe` | `.tar.gz` |

It also holds `SHA256SUMS` and `latest.json`. The app reads `latest.json` from the newest release once a day to find
updates for itself and to mark agents that are behind. An agent reads it only when told to update.

The agent takes that order only from a Mako that somebody approved on its host. It then checks the signature, makes sure
that the new version starts, swaps the file and starts it. The history is in a file, so any restart keeps it. It needs
leave to write to the folder it sits in. `mako-agent run --no-update` refuses the order. `mako-agent update` on the host
installs the new version too, and the agent runs it after a restart.

The Linux files need glibc 2.39, which Debian 13 and Ubuntu 24.04 have.

## The website

`site/` holds <https://mako.aaronmallen.dev>. `mise run site:build` fills in the version and the links to the files of
the newest release. The Site workflow publishes it after each release. To publish a change sooner,
run that workflow by hand.

## Keys

The app and the agent install an update only when its signature matches the public key they were built with. Make the
pair once:

```sh
cargo packager signer generate --path mako-update.key
```

Then set these under Settings, Actions in the repository:

| Kind | Name | Value |
| --- | --- | --- |
| Secret | `MAKO_UPDATE_PRIVATE_KEY` | The text of `mako-update.key` |
| Secret | `MAKO_UPDATE_PRIVATE_KEY_PASSWORD` | Its password |
| Variable | `MAKO_UPDATE_PUBLIC_KEY` | The text of `mako-update.key.pub` |

Keep a copy of the private key somewhere safe. Without it, no Mako that people already have can take another update.

The macOS app has no Apple certificate, so macOS asks people to allow it under System Settings, Privacy & Security the
first time they open it.

[CalVer]: https://calver.org/
[changelog skill]: ../../.agents/skills/changelog/SKILL.md
