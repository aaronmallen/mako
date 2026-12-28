# mako-docs

`mako-docs` keeps the docs of every host as plain Markdown in a folder that the user picks.

## Why it exists

The docs are for the day on which the lab is down, so a person must be able to read them with no Mako. People also write
in that folder, keep it in Git and share it between computers. This crate holds the rules that keep their text safe:
which folder belongs to which host, who writes which file, and what Mako leaves alone. It needs no window and no
database, so its tests can play two Makos in one folder.

[The docs folder](../../docs/docs-folder.md) says what each file holds. A test compares that page with what this crate
writes.

## What it holds

- **`Folder`** is the folder that the user picked. It finds the docs of a host, renames them with the host, and writes
  `facts.md`. It adds entries to `log.md` and leaves all else in there as it is. It never makes the folder itself.
- **`Id`** is the name of an entry in the log: a series and a number.
- **`Page`** is the log as a person reads it, and `Change` puts words of a person in it.
- **`Notes`** are the notes of a person. A save writes them only when the file is as they last saw it.
- **`Record`** is what one Mako remembers about the docs of one host. The caller keeps it.
- **`Spot`** is where the docs of a host are, or the question to ask first when another Mako put docs there.
- **`Problem`** is why Mako does not read or write some docs. It then leaves the files as they are.

A file is written whole or not at all, and only while this Mako holds the lock in the folder of that host.

## Who uses it

`mako-monitor`.
