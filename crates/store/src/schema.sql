CREATE TABLE readings (
  host TEXT NOT NULL,
  at INTEGER NOT NULL,
  cpu REAL,
  disk REAL,
  download REAL,
  gpu REAL,
  load REAL,
  memory REAL,
  upload REAL,
  PRIMARY KEY (host, at)
) WITHOUT ROWID;

CREATE TABLE rollups (
  host TEXT NOT NULL,
  at INTEGER NOT NULL,
  cpu REAL,
  disk REAL,
  download REAL,
  gpu REAL,
  load REAL,
  memory REAL,
  upload REAL,
  PRIMARY KEY (host, at)
) WITHOUT ROWID;

CREATE TABLE certificates (
  host TEXT PRIMARY KEY,
  sha256 TEXT NOT NULL
) WITHOUT ROWID;
