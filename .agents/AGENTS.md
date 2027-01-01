# Mako

Mako is a desktop app that shows the CPU, GPU, memory, disk, network and load of every host in a home lab. A small agent
can run on a host and send its stats. The code is a Cargo workspace in `crates/`, and the website is in `site/`.

This repository is public. Put nothing private in its files, commits or issues: no secret, no private host name or
address, and no path on the owner's machines.

## Piko

Mako's issues, sessions and memory live on Piko, through the MCP server named `piko`. For work in this repository, this
replaces any global rule that names another place for them. Mako is project `11` there, with the prefix `MAKO`, and this
repository is `3`.

- **Start every run with `start_session`.** Give your `agent`, `brand`, `model`, a `title`, `project_id: 11` and
  `repository_id: 3`. Pass the `id` it answers as `session_id` on every write. Call `end_session` when the run is done.
- **Read memory before you act.** Call `search_facts` before you plan, commit, push, release or hand work to an agent.
- **Teach what you learn** with `teach_fact`. Write no local memory file.
- **Take every piece of work from an issue on Piko**, or from the owner. Before you start one, assign it to yourself and
  set it In progress. Keep its status true as you go.
- **File new issues on Piko**, never on Forgejo.

Read `.agents/context/piko.md` before your first call. It has the calls, the statuses, the tags and what to do when Piko
is down.

## Tooling

- [mise] manages the tools and tasks. Run `mise tasks` to list them. When a task covers what you need, use it and never
  the tool behind it: `mise run format`, never `cargo fmt`.
- `mise run format`, `mise run lint` and `mise run test` must all pass before every commit. `.agents/context/project.md`
  says more.
- Add no script under `scripts/` and no mise task without the owner's approval. Say what it would do and why no task
  covers it, then wait.
- To record work, use the `commit` skill. To release, follow `docs/process/release.md`.

## Code style

Read `.agents/context/code-style.md` before you write or change Rust. It sets the order of declarations and the shape of
tests, which no task checks.

Read `.agents/context/design-system.md` before you build or change a screen or a part of one. It names the colors,
sizes, corners and gaps to use.

## Agent files

`./.agents/` holds the source of these files. `mise run setup:agents` copies them into the folder of each agent tool,
such as `.claude/`, which Git ignores. Edit only the source, then run it again. The `AGENTS.md` at the root is a link to
the one in `./.agents/`, for the tools that read only that.

## Writing Rules

Review all prose you write, including documentation, issues and commit messages, against these rules before you deliver
it. Keep the exact words when you quote a source or follow a required format.

1. Never use a metaphor, simile or other figure of speech which you are used to seeing in print.
2. Never use a long word where a short one will do.
3. If it is possible to cut a word out, always cut it out.
4. Never use the passive where you can use the active.
5. Never use a foreign phrase, a scientific word or a jargon word if you can think of an everyday English equivalent.
6. Never use an em dash.
7. Break any of these rules sooner than say anything outright barbarous.

[mise]: https://mise.jdx.dev
