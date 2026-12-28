CREATE TABLE docs (
  id INTEGER PRIMARY KEY,
  host TEXT NOT NULL UNIQUE,
  looked TEXT NOT NULL
);

CREATE TABLE changes (
  id INTEGER PRIMARY KEY,
  docs INTEGER NOT NULL REFERENCES docs (id),
  entry TEXT NOT NULL
);

CREATE INDEX changes_of_docs ON changes (docs);
