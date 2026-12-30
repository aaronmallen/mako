# Jujutsu

## Inspect and record

Inspect `jj status`, `jj diff` and `jj log`. Inspect the base and other revisions with `jj show`. Account for new
files and any changes jj has left untracked.

A jj working-copy change already has a revision. To record it, set its exact message with `jj describe --stdin`
and the prepared message file as input, then inspect the diff and the description. Run `jj new` after you record a
finished change, so the next edit starts a new one.

If unrelated work shares a change, split it only when you can tell whose each part is. Check `jj split --help`
first, keep both sides and inspect both diffs. Do not absorb or rewrite a revision you did not make.

Give every jj command that can open an editor (`describe`, `squash`, `split`, `resolve`) `-m`, or run it with
`JJ_EDITOR=true`. An editor opened with no terminal hangs forever.

Never send two jj commands at the same time. Two at once make divergent operations and a stale working copy.

## Several commits

Record one issue per commit, in a line on top of `main`, with `jj new` after each.

Fix a review finding inside the commit that owns it, with `jj edit <change>` or `jj squash --into <change>`. Never
add a fix commit on top. Never rewrite a commit that is on `main`.

## Workspaces

jj ignores `tmp/`, so a new workspace starts without the designs. Copy at least `tmp/design` from the main checkout
into each new workspace, and copy it again when the design changes. Start no work that depends on a design before
the finished design is there.

## Limits

Use jj for version control and the project's mise tasks for builds, tests and formatting. Look at existing work
before you change anything and keep what is not yours. Pass the commit message exactly as `/commit` wrote it, with
no trailer added. Never push, publish or delete work unless you were told to.
