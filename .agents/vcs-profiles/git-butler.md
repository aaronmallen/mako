# GitButler

## Inspect and record

Use the GitButler integration or its installed CLI to inspect the workspace, its stacks, the files and hunks
assigned to each, and the diffs. Find the commands in its help. Do not guess a command. Plain git may help you
read, but it does not tell you which stack owns a change.

Assign only the changes you mean to the right stack, record the exact message through GitButler, and inspect the
commit and the stack. Do not run git index, checkout, reset, commit or rebase commands behind GitButler.

## Several commits

Record one issue per commit, in one stack. Fix a review finding inside the commit that owns it. Never rewrite a
commit that is on `main`.

## Limits

Use GitButler for version control and the project's mise tasks for builds, tests and formatting. Look at existing
work before you change anything and keep what is not yours. Pass the commit message exactly as `/commit` wrote it,
with no trailer added. Never push, publish or delete work unless you were told to.
