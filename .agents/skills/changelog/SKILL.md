---
name: changelog
description: Decide whether a change needs an entry in CHANGELOG.md and write it for the people who use Mako. Use it for each change before you commit, and when you prepare a release.
---

# Changelog

`CHANGELOG.md` is for the people who use Mako, not for those who build it. Its entries show on the release page, in the
update banner and in Help. An entry says what a person would notice or has to do. The commit message says the rest.

## 1. Decide whether it goes in

**These go in:**

- A new thing that a person can see or use.
- A change in how something looks or acts.
- A fix for a problem that a person could really have run into.

**These always go in, however rare:**

- Anything about security: who can read, open or reach something, where a key or password goes, what Mako trusts.
- Anything that a person has to act on: a flag or setting with a new meaning, something that is gone, a file that Mako
  now refuses, a step to take after the update.

**These stay out, and go in the commit message:**

- Rare cases, such as one that needs two failures at the same moment.
- Inner workings, such as fewer reads, less memory or other timing that nobody sees.
- A fix for something that no release ever had. It belongs to the entry of the new thing, if it changes that entry.

When you are not sure, ask: would a person who reads this know the moment it speaks of? If not, leave it out.

## 2. Write the entry

- Add it under `## [Unreleased]`, below the right heading. The headings, in this order, are Added, Changed, Deprecated,
  Removed, Fixed and Security. Only those with entries appear.
- Read what stands under Unreleased first. When your change alters something there, change that entry and add none. When
  it is one more fix of the same kind, join the two.
- Write one or two short sentences, in the words that the screen uses. Say what a person sees, not how the code does it.
- When a person has to act, start with what to do.
- Say only what the code does. Keep to the writing rules in `.agents/AGENTS.md`.

An entry may hold text, `code` and links written inline, such as `[docs](https://example.com)`. It may hold no code
block, table, picture, nested list or link by name, such as `[docs][name]`. `mise run release:notes` drops the lines
that say where a named link goes, so the link would break, and the update banner shows the same text.

## 3. Examples

**These stay:**

- "Point at a graph on Overview to see the time and the value of each host there, highest first." It is new, and a
  person sees it.
- "Panel presets are gone: the "+ Preset" button, the `p` and `P` keys and the "Panel preset" option." A person who used
  them would look for them.

**These go:**

- "An agent holds its history in memory once and not twice while it sends all of it to a Mako." Nobody sees it.
- "A panel that `panel_order` names twice shows once on the page of a host." Only a slip in a file edited by hand does
  that.

**These join.** Three fixes, each with its own entry:

- "While dnf installs or updates packages, Docs keeps the last list of them. It showed an error in its place."
- "When a host cannot list its Flatpaks, Docs keeps the last list. It showed a part of it or none, and the change log
  said that you removed them all."
- "A look that cannot read the ports of a host no longer counts as one that found none."

become one: "When Mako cannot read the packages, Flatpaks or ports of a host, its docs keep the last list. Some went
missing, and the change log could say that you removed them."

**This is rare and stays, since it is about security:** "The form of a Sentry destination warns about `http://` for an
address that only ends in `sentry.io`, such as one at `notsentry.io`. Mako sends the key there in the open."

## 4. Prepare a release

1. Read all of Unreleased again by the rules above. Leave out what does not belong, and join what belongs together.
2. Move the entries under a new heading, `## [<version>] - <date>`, such as `## [26.12.1] - 2026-12-26`. Leave an empty
    `## [Unreleased]` above it.
3. At the bottom of the file, make the `[Unreleased]` link start at the new version, and add a link for the new version
    that starts at the one before it. `mise run release:notes` checks none of the links, so check them yourself.
4. Go on with `docs/process/release.md`. The version and its entry go in one commit.

Do not change the notes of a release that is already published on its release page.
