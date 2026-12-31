# Alerts to your own address

The watcher of Mako can send each alert to an address of yours, as one JSON message. This page says what is in the
message and what your program should answer. The [README](../README.md#alerts) says how alerts work.

## The request

The watcher sends a `POST` with the type `application/json` when an alert starts, when it ends, and when you press
"Send a test". The address can use `http` or `https`, also on your own network. The watcher does not check the
certificate, so a self-signed one works. It does not follow a redirect.

If you set a secret header, it goes along with each message, and to this address alone. Check it, so that nobody else
can send you alerts. A header with the name `Authorization` goes in place of a user name and password in the address.

## The message

When a disk is nearly full:

```json
{
  "format": 1,
  "id": "0f3c9a5be1d24c7f8a6b2d90e4c1f357",
  "state": "started",
  "kind": "disk",
  "time": "2026-12-27T23:04:10Z",
  "host": "nas-01",
  "rule": "Disks",
  "item": "tank",
  "value": 93.0,
  "limit": 90.0,
  "unit": "percent",
  "minutes": null,
  "reason": null,
  "current_version": null,
  "new_version": null,
  "sender": { "name": "Mako", "version": "27.1.0" }
}
```

When that alert ends:

```json
{
  "format": 1,
  "id": "0f3c9a5be1d24c7f8a6b2d90e4c1f357",
  "state": "ended",
  "kind": "disk",
  "time": "2026-12-27T23:54:10Z",
  "host": "nas-01",
  "rule": "Disks",
  "item": "tank",
  "value": 88.0,
  "limit": 90.0,
  "unit": "percent",
  "minutes": null,
  "reason": null,
  "current_version": null,
  "new_version": null,
  "sender": { "name": "Mako", "version": "27.1.0" }
}
```

A test:

```json
{
  "format": 1,
  "id": "6d1b8e02c47f4a9395ab70c3de58f214",
  "state": "test",
  "kind": null,
  "time": "2026-12-27T23:04:10Z",
  "host": null,
  "rule": null,
  "item": null,
  "value": null,
  "limit": null,
  "unit": null,
  "minutes": null,
  "reason": null,
  "current_version": null,
  "new_version": null,
  "sender": { "name": "Mako", "version": "27.1.0" }
}
```

## The fields

Every field is always there. It is `null` when it does not apply or when Mako does not know it. In a test, all but
`format`, `id`, `state`, `time` and `sender` are `null`.

| Field | Type | What it holds |
| --- | --- | --- |
| `format` | number | `1`. It changes only if a program that reads this form would break |
| `id` | text | 32 characters from `0` to `9` and `a` to `f`. The start and the end of an alert have the same one |
| `state` | text | `started`, `ended` or `test` |
| `kind` | text | What the alert is about, from the table below |
| `time` | text | When it started or ended, or when you asked for the test, in UTC by the clock of the computer that runs Mako |
| `host` | text | The name you gave the host, up to 100 characters |
| `rule` | text | The name of the rule, up to 100 characters |
| `item` | text | The name of the disk, pool or app, up to 200 characters |
| `value` | number | The value that started or ended the alert, with one decimal at most |
| `limit` | number | The limit in the rule |
| `unit` | text | What `value` and `limit` count: `percent`, `load`, `megabits_per_second`, `milliseconds` or `celsius` |
| `minutes` | number | How long the value has to stay over the limit before an alert starts |
| `reason` | text | Why a host is down: `no_answer`, `login_refused`, `certificate_changed`, `agent_too_old` or `cannot_read` |
| `current_version` | text | The version that has an update, up to 50 characters |
| `new_version` | text | The version that the update brings, up to 50 characters |
| `sender` | object | Who sent it |
| `sender.name` | text | `Mako` |
| `sender.version` | text | The version of Mako |

A host chooses the names of its disks and apps, and their versions. Mako takes out characters that nobody can see, and
nothing more. Treat these texts as you would any text from a stranger.

The kinds, and the fields that go with each:

| Kind | Fields |
| --- | --- |
| `host_down` | `reason` |
| `cpu`, `gpu`, `memory`, `load`, `download`, `upload`, `latency` | `value`, `limit`, `unit`, `minutes` |
| `cpu_temperature`, `gpu_temperature` | `value`, `limit`, `unit`, `minutes` |
| `disk` | `item`, `value`, `limit`, `unit` |
| `app_crashed`, `app_needs_action` | `item` |
| `app_update` | `item`, and `current_version` and `new_version` when TrueNAS names them |
| `agent_update` | `current_version`, `new_version` |

## Good to know

- The same message can come twice, when the watcher does not learn that the first one arrived. Two messages with the
  same `id` and the same `state` are one.
- An alert also ends when somebody changes or removes its rule, its host or the destination. So an end does not always
  mean that the trouble is gone, and it can come without a `value`.
- Later versions may add fields and kinds. Skip those that your program does not know.

## What to answer

Answer within 10 seconds. Mako looks at the number alone and shows it to you. It never shows what you wrote.

| Answer | What the watcher does |
| --- | --- |
| 200 to 299 | The message arrived |
| 400, 413, 415, 422 | It drops this message, since it would never work |
| 401, 403, 404, 410 | It takes the address or the header for wrong |
| Anything else, or none | It tries again later. With `Retry-After`, it waits at least that long |
