# mako-store

`mako-store` keeps the history of every host in a SQLite database on this computer. It also keeps the certificate that
Mako trusts for a host, and what the last look at it found.

## Why it exists

Mako shows up to 90 days for each host, and a graph has to load at once. This crate holds the two things that make that
work: how long each kind of reading stays, and which one a graph reads. No other crate has SQL outside its tests.

## How it keeps readings

| Table      | Holds                           | For how long                                  |
| ---------- | ------------------------------- | --------------------------------------------- |
| `readings` | Each reading as it came         | 48 hours                                      |
| `rollups`  | The average of each ten minutes | As long as the settings say: 7, 30 or 90 days |
| `docs`     | The last look at each host      | Until the next look                           |
| `changes`  | What changed between two looks  | Until it is in the docs folder                |

`history` reads `readings` for a span of up to 24 hours, and `rollups` for a longer one.

## What it holds

- **`Store`** opens the database, and reads and writes the history.
- **`Change`** groups changes to a host, such as a new name. They all happen on `commit`, or none do.
- **`Looked`** is what the looks at a host so far left: the last one, and what to compare the next with.

A database from a newer Mako does not open, so that an older one cannot harm it.

## Who uses it

`mako-monitor`.
