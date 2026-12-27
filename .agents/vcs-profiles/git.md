# Git

## Inspect and record

Inspect unstaged and staged work with `git status --short`, `git diff` and `git diff --cached`. Untracked files do
not show in a diff, so look at them apart. Use `git log` and `git show` for the history and the base.

Stage only the paths or hunks you mean to, with `git add -- <paths>` or `git add -p`. Inspect the whole staged
diff before you record it. If work somebody else staged is in the way, find out whose it is before you change the
index. Record with `git commit -F <message-file>`, then inspect `git show --stat` and the recorded message.

## Several commits

Record one issue per commit, on a branch from `main`.

Fix a review finding inside the commit that owns it, with `git commit --fixup` and `git rebase --autosquash`, on
your own branch only. Never rewrite a commit that is on `main`.

## Limits

Use git for version control and the project's mise tasks for builds, tests and formatting. Look at existing work
before you change anything and keep what is not yours. Pass the commit message exactly as `/commit` wrote it, with
no trailer added. Never push, publish or delete work unless you were told to.
