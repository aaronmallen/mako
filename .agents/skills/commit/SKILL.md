---
name: commit
description: Read the changes, write the commit message in the project's format and record one focused commit.
---

# Commit

A commit records one change and says what changed and why.

**Never put unrelated changes in a commit. Never push unless you were told to.**

## 1. Read the changes

Read `.agents/context/vcs.md` for how to inspect and record changes. If it is missing, run `mise run setup:agents`.

Read the whole diff and the code around it. Write the message from the diff, never from what you remember doing:
other people edit the working copy too. A commit that only adds files says "add".

Run every check in the Checks section of `.agents/context/project.md` and read how each one ended. Do not commit
while one fails.

Decide with the `changelog` skill whether the change needs an entry in `CHANGELOG.md`. An entry goes in the same commit
as its change.

If the working copy holds unrelated work, split it off as the VCS file says. Never throw work away. If a change
does not explain itself, ask before you write.

## 2. Pick the scope

The scope names the part of the project the change touches. Read the Commit scopes section of
`.agents/context/project.md` for this project's scopes and use one of them.

Never use a catch-all such as `lib`, `app` or `spec`. Never use a commit type such as `feat` or `fix`, a `!` or a
`BREAKING CHANGE:` line.

## 3. Write the message

```text
<scope>: <subject>

<body>
```

Wrap every line at 72 characters. Check with `awk 'length($0) > 72'` on the message file.

- **Subject.** Name the code that changed, not what the user gets: ``monitor: add `Monitor::update_agent` ``, not
  `monitor: make updates work`. Put code names in backticks.
- **Body.** Write paragraphs, not a list. Say what the change does, then why, where the diff does not show it. Leave
  the body out only when the subject says it all.
- **Issues.** Name no issue in the message. Say in the issue on Piko which commit builds it.

Add no `Co-Authored-By` line, no session link and no other mark of the tool that wrote the change. Never write an
em dash.

## 4. Record it

Write the message to a file and record it as `.agents/context/vcs.md` says, without changing a character. Check
that the commit holds the changes you meant and the message you wrote.

One commit is one change. Split work that has two purposes into two commits, each with its own message. Do not
split work only to have more commits.

## 5. Report

Report the commit id and the subject, and anything you left out of the commit. Do not say the work was pushed or
merged unless it was.
