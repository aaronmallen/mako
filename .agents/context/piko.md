# Piko

Piko holds the issues, sessions and memory for Mako. Agents reach it through the MCP server named `piko`.

| What       | Value                     |
| ---------- | ------------------------- |
| Project    | Mako, ID `11`             |
| Prefix     | `MAKO`                    |
| Repository | `aaron/mako`, ID `3`      |
| Cycles     | Off                       |

## Start and end every run

- Call `start_session` with `agent` (the harness, such as `claude-code`), `brand` (such as `Claude`), `model` (name and
  version, such as `Opus 5.6`), a `title`, `project_id: 11` and `repository_id: 3`. Keep the `id` it answers and pass it
  as `session_id` on each write. Piko refuses a write without it.
- When the run is done, call `end_session` with that `id` and a one-line `summary`.

## Issues

An issue is a task of the project. The project is public, so put nothing private in one.

- **Its name is its label**, `MAKO-<n>`. A call takes the task's `id`, another number, which `find_task` answers.
- **Its type** is Spec, Enhancement, Bug, Chore, Spike or Task. A type's required field needs a value when you create
  the issue. Put the first section of the text there and the rest in `note`.
- **Its tags** name the areas it changes: `agent`, `config`, `design`, `desktop`, `docs`, `model`, `monitor`, `site`,
  `sources`, `store` and `updater`. `search_tags` with `project_id: 11` gives their IDs.
- **Its spec is its parent.** Read the spec before you build one of its issues.
- **What it waits on is a `blocked_by` relation.** Do not start while one of those is open.

| To                      | Call                                                                              |
| ----------------------- | --------------------------------------------------------------------------------- |
| Find one by its label   | `find_task` with `label: "MAKO-<n>"`                                              |
| Read one                | `read_task` with its `id`, and `list_task_comments`                               |
| Find some by words      | `search_records` with `q`                                                         |
| List them all           | `list_project_tasks` with `id: 11`                                                |
| File one                | `create_task` with `project_id: 11`, a title, a type, its values, a note and tags |
| Put it under its spec   | `set_task_parent` with `parent_id`                                                |
| Say what it waits on    | `add_task_relation` with `kind: "blocked_by"` and `other_id`                      |
| Assign it to yourself   | `add_task_assignee` with `kind: "agent"` and your `session_id`                    |
| Set its status          | `set_task_status` with `status_id`                                                |
| Say something about it  | `add_task_comment`                                                                |

Search before you file, so that nothing is filed twice.

### Status

| Status      | ID   | When                                                                   |
| ----------- | ---- | ---------------------------------------------------------------------- |
| Triage      | `60` | New. The owner has not looked at it yet, so do not build it            |
| Ready       | `55` | Free to build                                                          |
| In progress | `56` | You started it. Set this before the first change                       |
| In review   | `61` | Its commit is made, and its checks pass here                           |
| Done        | `57` | Its commit is on `main`                                                |
| Canceled    | `58` | Only on the owner's word                                               |

`update_task` takes no status and gives no error when you send one. Use `set_task_status`, then read the task back.

When you could not check one of its acceptance criteria, say so in a comment before you set it Done.

## Memory

- **Search** with `search_facts`: `q` for the topic, `scope: "global,11"` and your `session_id`.
- **Teach** with `teach_fact`: a `category` (`preference`, `convention`, `gotcha` or `context`), the `text`,
  `project_id: 11` and `repository_id: 3`. Leave both IDs out only for a fact that holds in every project.
- **Vote** with `vote_fact` on each fact that helped or misled you, with the query that found it. Piko can forget a fact
  that nobody votes for.
- **Keep it true.** Fix a wrong fact with `edit_fact`, and drop a dead one with `forget_fact`.
- Teach no secret, no token and no private address.

A rule that the owner states for good belongs in these files too. Put it where it fits and say so.

## When Piko is down

- Do not guess what an issue says, and file nothing anywhere else.
- Finish the work you have already read. Keep what you would have filed or taught, and send it when Piko is back.
- Tell the owner that Piko is down and that you read no memory.
