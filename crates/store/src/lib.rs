use std::{
  io::ErrorKind,
  path::{Path, PathBuf},
  sync::{Mutex, MutexGuard},
  time::{Duration, Instant},
};

use getset::{CopyGetters, Getters, WithSetters};
use mako_files::rights;
use mako_model::{Baseline, Entry, Inventory, Look, Port, Reading};
use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, named_params, params};
use serde::{Deserialize, Serialize};

/// The averages of all columns, in the order that `read` and the tables have.
const AVERAGES: &str =
  "avg(cpu), avg(disk), avg(download), avg(gpu), avg(latency), avg(load), avg(memory), avg(upload)";
const DETAIL_MS: i64 = 48 * 60 * 60 * 1000;
/// How long a file that nobody can look at may stay so before that is an error.
const PATIENCE: Duration = Duration::from_secs(2);
/// A host can replace our other values, but only this reader knows its latency.
const REPLACE: &str = "ON CONFLICT(host, at) DO UPDATE SET
  cpu = excluded.cpu, disk = excluded.disk, download = excluded.download, gpu = excluded.gpu,
  latency = coalesce(excluded.latency, latency), load = excluded.load, memory = excluded.memory, upload = excluded.upload";
const ROLLUP_MS: i64 = 10 * 60 * 1000;
/// The version of the history. It goes up only for a change that an older Mako cannot live with. A part that only adds
/// tables keeps it, since an older Mako leaves those alone and refuses any version above its own. The next one is 3.
const VERSION: u32 = 1;

/// Changes to what is kept for hosts that happen together. Dropping it before `commit` undoes them all.
pub struct Change<'store> {
  connection: MutexGuard<'store, Connection>,
  restore: Option<(i32, bool)>,
}

impl Change<'_> {
  pub fn commit(self) -> Result<(), Error> {
    Ok(self.connection.execute_batch("COMMIT")?)
  }

  /// Forgets the certificate of a host that moved, so that Mako trusts the next one it shows.
  pub fn distrust(&self, host: &str) -> Result<(), Error> {
    self
      .connection
      .execute("DELETE FROM certificates WHERE host = ?1", [host])?;
    Ok(())
  }

  /// What Mako remembers about the files of a host, or an empty text.
  pub fn files(&self, host: &str) -> Result<String, Error> {
    files(&self.connection, host)
  }

  pub fn forget(&self, host: &str) -> Result<(), Error> {
    for table in ["certificates", "readings", "rollups"] {
      self
        .connection
        .execute(&format!("DELETE FROM {table} WHERE host = ?1"), [host])?;
    }
    self.forget_docs(host)
  }

  /// Forgets what a host is and the changes that wait for its docs, for one that is another computer now.
  pub fn forget_docs(&self, host: &str) -> Result<(), Error> {
    self.connection.execute(
      "DELETE FROM changes WHERE docs IN (SELECT id FROM docs WHERE host = ?1)",
      [host],
    )?;
    self.connection.execute("DELETE FROM docs WHERE host = ?1", [host])?;
    Ok(())
  }

  /// Keeps what Mako remembers about the files of a host.
  pub fn keep_files(&self, host: &str, files: &str) -> Result<(), Error> {
    self.connection.execute(
      "INSERT INTO docs (host, files) VALUES (?1, ?2) ON CONFLICT (host) DO UPDATE SET files = excluded.files",
      [host, files],
    )?;
    Ok(())
  }

  /// Keeps what the last look at a host left, with what it found.
  pub fn keep_look(&self, host: &str, looked: &Looked, found: &[Entry]) -> Result<(), Error> {
    let docs: i64 = self.connection.query_row(
      "INSERT INTO docs (host, looked) VALUES (?1, ?2)
       ON CONFLICT (host) DO UPDATE SET looked = excluded.looked
       RETURNING id",
      [host, &serde_json::to_string(looked)?],
      |row| row.get(0),
    )?;
    let mut insert = self
      .connection
      .prepare_cached("INSERT INTO changes (docs, entry) VALUES (?1, ?2)")?;
    for entry in found {
      insert.execute(params![docs, serde_json::to_string(entry)?])?;
    }
    Ok(())
  }

  /// What the looks at a host left, or nothing before the first one.
  pub fn looked(&self, host: &str) -> Result<Looked, Error> {
    looked(&self.connection, host)
  }

  /// Moves everything kept for one host to another name, over whatever that name held.
  pub fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
    if from == to {
      return Ok(());
    }
    self.forget(to)?;
    for table in ["certificates", "docs", "readings", "rollups"] {
      self
        .connection
        .execute(&format!("UPDATE {table} SET host = ?2 WHERE host = ?1"), [from, to])?;
    }
    Ok(())
  }

  pub fn trust(&self, host: &str, certificate: &str) -> Result<(), Error> {
    trust(&self.connection, host, certificate)
  }

  /// Undoes what has no commit and puts the settings back. It gives each step that failed.
  fn clean_up(&self) -> Vec<(&'static str, rusqlite::Error)> {
    let connection = &self.connection;
    let mut steps = vec![("roll back", roll_back(connection))];
    if let Some((sync, full)) = self.restore {
      steps.push((
        "restore `synchronous` in",
        connection.pragma_update(None, "synchronous", sync),
      ));
      steps.push((
        "restore `fullfsync` in",
        connection.pragma_update(None, "fullfsync", full),
      ));
    }
    steps
      .into_iter()
      .filter_map(|(step, result)| Some((step, result.err()?)))
      .collect()
  }
}

impl Drop for Change<'_> {
  fn drop(&mut self) {
    for (step, error) in self.clean_up() {
      log::error!("cannot {step} the history after a change: {error}");
    }
  }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("cannot create the history: {0}")]
  Io(#[from] std::io::Error),
  #[error("the docs in the history database: {0}")]
  Json(#[from] serde_json::Error),
  #[error("this history was written by a newer Mako (version {0})")]
  Newer(u32),
  #[error(
    "others may be able to open {}, and Mako cannot change that. Make sure that it belongs to you and that nobody else \
     can use it, then open Mako again", .0.display()
  )]
  Open(PathBuf),
  #[error("history database: {0}")]
  Sqlite(#[from] rusqlite::Error),
}

/// What the looks at a host so far left.
#[derive(Clone, CopyGetters, Debug, Default, Deserialize, Eq, Getters, PartialEq, Serialize, WithSetters)]
#[getset(set_with = "pub")]
#[serde(default)]
pub struct Looked {
  /// What to compare the next look with. An agent compares its own, and with no docs folder there is no log.
  #[getset(get = "pub")]
  baseline: Option<Baseline>,
  /// The last look that worked.
  #[getset(get = "pub")]
  look: Option<Look>,
  /// The number of the newest change that Mako found itself.
  #[getset(get_copy = "pub")]
  number: u32,
  /// Where Mako read the host. At another place it is another computer.
  #[getset(get = "pub")]
  origin: String,
  /// The ports of the last look that could read them. It is absent in a row that Mako 26.12.3 or before wrote.
  #[getset(get = "pub")]
  ports: Option<Vec<Port>>,
  /// What the names of those changes start with.
  #[getset(get = "pub")]
  series: String,
  /// What the docs say about the host.
  #[getset(get = "pub")]
  shown: Option<Inventory>,
}

pub struct Store {
  connection: Mutex<Connection>,
}

impl Store {
  /// Checks an import after a stop. Never create a history or its tables to answer this, and never repair its rights. A
  /// history that others can change is no proof of anything.
  pub fn has_import(path: &Path, id: &str) -> Result<bool, Error> {
    check_private(folder(path))?;
    each_file(path, check_private)?;
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    // A writer may still commit the ID. Wait for it before deciding which files to keep.
    connection.execute_batch("BEGIN IMMEDIATE")?;
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > 2 {
      return Err(Error::Newer(version));
    }
    Ok(
      connection.query_row("SELECT EXISTS(SELECT 1 FROM imports WHERE id = ?1)", [id], |row| {
        row.get(0)
      })?,
    )
  }

  /// Opens the history, and makes it when there is none. Its folder is for Mako alone, so nobody else may open it. It
  /// takes the rights of others away, and fails when it cannot.
  pub fn open(path: &Path) -> Result<Self, Error> {
    rights::create_folder(folder(path))?;
    close(folder(path))?;
    if let Err(error) = rights::create_file(path)
      && error.kind() != ErrorKind::AlreadyExists
    {
      return Err(error.into());
    }
    // SQLite gives the two files that it adds the rights of the database, so only old ones can be open.
    each_file(path, close)?;
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    match transaction.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? {
      0 => transaction.execute_batch(include_str!("schema.sql"))?,
      // Builds before the release wrote 2 when they added the docs. The docs only add tables, so it goes back to 1.
      VERSION | 2 => {}
      newer => return Err(Error::Newer(newer)),
    }
    for table in ["readings", "rollups"] {
      let present: bool = transaction.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = 'latency')",
        [table],
        |row| row.get(0),
      )?;
      if !present {
        transaction.execute(&format!("ALTER TABLE {table} ADD COLUMN latency REAL"), [])?;
      }
    }
    transaction.execute_batch(include_str!("docs.sql"))?;
    transaction.execute_batch("CREATE TABLE IF NOT EXISTS imports (id TEXT PRIMARY KEY NOT NULL)")?;
    transaction.pragma_update(None, "user_version", VERSION)?;
    transaction.commit()?;
    Ok(Self {
      connection: Mutex::new(connection),
    })
  }

  /// Waits for its turn to write, so a database that is locked fails here, before anything changed.
  pub fn begin(&self) -> Result<Change<'_>, Error> {
    let connection = self.lock()?;
    connection.execute_batch("BEGIN IMMEDIATE")?;
    Ok(Change {
      connection,
      restore: None,
    })
  }

  /// Commits the ID and the history together, with a sync of the write-ahead log before returning.
  pub fn begin_import(&self, id: &str) -> Result<Change<'_>, Error> {
    let connection = self.lock()?;
    let sync = connection.pragma_query_value(None, "synchronous", |row| row.get(0))?;
    let full = connection.pragma_query_value(None, "fullfsync", |row| row.get(0))?;
    let change = Change {
      connection,
      restore: Some((sync, full)),
    };
    change.connection.pragma_update(None, "synchronous", "FULL")?;
    #[cfg(target_os = "macos")]
    change.connection.pragma_update(None, "fullfsync", true)?;
    change.connection.execute_batch("BEGIN IMMEDIATE")?;
    change
      .connection
      .execute("INSERT INTO imports (id) VALUES (?1)", [id])?;
    Ok(change)
  }

  pub fn certificate(&self, host: &str) -> Result<Option<String>, Error> {
    Ok(
      self
        .lock()?
        .query_row("SELECT sha256 FROM certificates WHERE host = ?1", [host], |row| {
          row.get(0)
        })
        .optional()?,
    )
  }

  /// The changes of a host that wait for its docs, the oldest first, each with a number to drop it by.
  pub fn changes(&self, host: &str) -> Result<Vec<(i64, Entry)>, Error> {
    let connection = self.lock()?;
    let mut statement = connection.prepare_cached(
      "SELECT changes.id, entry FROM changes JOIN docs ON docs.id = changes.docs WHERE host = ?1 ORDER BY changes.id",
    )?;
    let entries = statement.query_map([host], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))?;
    entries
      .map(|row| {
        let (id, entry) = row?;
        Ok((id, serde_json::from_str(&entry)?))
      })
      .collect()
  }

  /// Drops changes that are in the docs.
  pub fn drop_changes(&self, changes: &[i64]) -> Result<(), Error> {
    let mut connection = self.lock()?;
    let transaction = connection.transaction()?;
    {
      let mut delete = transaction.prepare_cached("DELETE FROM changes WHERE id = ?1")?;
      for change in changes {
        delete.execute([change])?;
      }
    }
    Ok(transaction.commit()?)
  }

  /// What Mako remembers about the files of a host, or an empty text.
  pub fn files(&self, host: &str) -> Result<String, Error> {
    files(&*self.lock()?, host)
  }

  /// The averages from `from` up to but not at `to`, in at most so many points.
  pub fn history(&self, host: &str, from: i64, to: i64, points: i64) -> Result<Vec<Reading>, Error> {
    let points = points.max(1);
    let bucket = ((to - from + points - 1) / points).max(1);
    let table = if to - from > DETAIL_MS / 2 {
      "rollups"
    } else {
      "readings"
    };
    let connection = self.lock()?;
    let mut statement = connection.prepare_cached(&format!(
      "SELECT (at - :from) / :bucket * :bucket + :from AS bucket_at, {AVERAGES}
         FROM {table}
        WHERE host = :host AND at >= :from AND at < :to
        GROUP BY bucket_at
        ORDER BY bucket_at"
    ))?;
    let rows = statement.query_map(
      named_params! {":bucket": bucket, ":from": from, ":host": host, ":to": to},
      read,
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
  }

  /// Records readings from before now, of any age. It keeps only what `prune` would leave of them.
  pub fn import(&self, host: &str, readings: &[Reading], now: i64, keep: Duration) -> Result<(), Error> {
    let oldest = now - keep.as_millis() as i64;
    let kept = readings
      .iter()
      .filter(|reading| reading.at() / ROLLUP_MS * ROLLUP_MS >= oldest);
    let mut connection = self.lock()?;
    let transaction = connection.transaction()?;
    record(&transaction, host, kept)?;
    transaction.execute(
      "DELETE FROM readings WHERE host = ?1 AND at < ?2",
      params![host, oldest_detail(now)],
    )?;
    Ok(transaction.commit()?)
  }

  /// Keeps what Mako remembers about the files of a host, unless that is no longer what it was. It returns whether it
  /// did.
  pub fn keep_files(&self, host: &str, before: &str, files: &str) -> Result<bool, Error> {
    let connection = self.lock()?;
    if before.is_empty() {
      connection.execute("INSERT OR IGNORE INTO docs (host) VALUES (?1)", [host])?;
    }
    let kept = connection.execute(
      "UPDATE docs SET files = ?3 WHERE host = ?1 AND files = ?2",
      [host, before, files],
    )?;
    Ok(kept > 0)
  }

  /// The time of the newest reading. When only averages are left, it is the start of the newest one, so up to ten
  /// minutes early. It passes over readings from the future, which an older Mako or a wrong clock can have left, so that
  /// the gap before them still fills. They stay, since it can be the clock of this computer that is wrong now.
  pub fn latest(&self, host: &str) -> Result<Option<i64>, Error> {
    Ok(self.lock()?.query_row(
      "SELECT coalesce(
         (SELECT max(at) FROM readings WHERE host = ?1 AND at <= ?2),
         (SELECT max(at) FROM rollups WHERE host = ?1 AND at <= ?2))",
      params![host, mako_model::now() + mako_model::FARTHEST_AHEAD],
      |row| row.get(0),
    )?)
  }

  /// What the looks at a host left, or nothing before the first one.
  pub fn looked(&self, host: &str) -> Result<Looked, Error> {
    looked(&*self.lock()?, host)
  }

  pub fn prune(&self, now: i64, keep: Duration) -> Result<(), Error> {
    let connection = self.lock()?;
    connection.execute("DELETE FROM readings WHERE at < ?1", [oldest_detail(now)])?;
    connection.execute("DELETE FROM rollups WHERE at < ?1", [now - keep.as_millis() as i64])?;
    Ok(())
  }

  pub fn record(&self, host: &str, readings: &[Reading]) -> Result<(), Error> {
    let mut connection = self.lock()?;
    let transaction = connection.transaction()?;
    record(&transaction, host, readings)?;
    Ok(transaction.commit()?)
  }

  pub fn trust(&self, host: &str, certificate: &str) -> Result<(), Error> {
    trust(&*self.lock()?, host, certificate)
  }

  /// Waits for the connection. When a change before could not undo itself, this tries again and gives none until it can.
  fn lock(&self) -> Result<MutexGuard<'_, Connection>, Error> {
    let connection = self.connection.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    roll_back(&connection)?;
    Ok(connection)
  }
}

/// Fails unless a folder or a file of the history is for this user alone.
fn check_private(path: &Path) -> Result<(), Error> {
  let rights = rights::read(path)?;
  if rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others {
    Ok(())
  } else {
    Err(Error::Open(path.into()))
  }
}

/// Takes the rights of others from a folder or a file of the history, and logs that they had some.
fn close(path: &Path) -> Result<(), Error> {
  match check_private(path) {
    Err(Error::Open(_)) => {}
    result => return result,
  }
  if rights::read(path)?.is_own {
    // What it could not take shows in the next check.
    let _ = rights::make_private(path);
  }
  check_private(path)?;
  log::warn!("others could open {}, and now they cannot", path.display());
  Ok(())
}

/// Calls this with the database, and with those of the two files that SQLite adds which are there.
fn each_file(path: &Path, check: fn(&Path) -> Result<(), Error>) -> Result<(), Error> {
  check(path)?;
  for ending in ["-wal", "-shm"] {
    let mut file = path.as_os_str().to_owned();
    file.push(ending);
    match settled(|| check(Path::new(&file))) {
      Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound => {}
      result => result?,
    }
  }
  Ok(())
}

fn files(connection: &Connection, host: &str) -> Result<String, Error> {
  let files = connection.query_row("SELECT files FROM docs WHERE host = ?1", [host], |row| row.get(0));
  Ok(files.optional()?.unwrap_or_default())
}

fn folder(path: &Path) -> &Path {
  let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty());
  folder.unwrap_or(Path::new("."))
}

fn looked(connection: &Connection, host: &str) -> Result<Looked, Error> {
  let looked = connection.query_row("SELECT looked FROM docs WHERE host = ?1", [host], |row| {
    row.get::<_, String>(0)
  });
  looked
    .optional()?
    .map_or_else(|| Ok(Looked::default()), |looked| Ok(serde_json::from_str(&looked)?))
}

/// When the detail starts that `prune` leaves, which is at the start of an average.
const fn oldest_detail(now: i64) -> i64 {
  (now - DETAIL_MS) / ROLLUP_MS * ROLLUP_MS
}

fn read(row: &Row<'_>) -> rusqlite::Result<Reading> {
  Ok(
    Reading::default()
      .with_at(row.get(0)?)
      .with_cpu(row.get(1)?)
      .with_disk(row.get(2)?)
      .with_download(row.get(3)?)
      .with_gpu(row.get(4)?)
      .with_latency(row.get(5)?)
      .with_load(row.get(6)?)
      .with_memory(row.get(7)?)
      .with_upload(row.get(8)?),
  )
}

/// Writes readings, and works out the averages that they change.
fn record<'a>(
  connection: &Connection,
  host: &str,
  readings: impl IntoIterator<Item = &'a Reading>,
) -> Result<(), Error> {
  let (mut first, mut last) = (i64::MAX, i64::MIN);
  {
    let mut insert = connection.prepare_cached(&format!(
      "INSERT INTO readings (host, at, cpu, disk, download, gpu, latency, load, memory, upload)
       VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) {REPLACE}"
    ))?;
    for reading in readings {
      first = first.min(reading.at());
      last = last.max(reading.at());
      insert.execute(params![
        host,
        reading.at(),
        reading.cpu(),
        reading.disk(),
        reading.download(),
        reading.gpu(),
        reading.latency(),
        reading.load(),
        reading.memory(),
        reading.upload(),
      ])?;
    }
  }
  if first > last {
    return Ok(());
  }
  let mut average = connection.prepare_cached(&format!(
    "INSERT INTO rollups (host, at, cpu, disk, download, gpu, latency, load, memory, upload)
     SELECT host, at / :size * :size, {AVERAGES}
       FROM readings
      WHERE host = :host AND at >= :first / :size * :size AND at < (:last / :size + 1) * :size
      GROUP BY at / :size {REPLACE}"
  ))?;
  average.execute(named_params! {":first": first, ":host": host, ":last": last, ":size": ROLLUP_MS})?;
  Ok(())
}

/// Ends a transaction that has no commit. After a commit there is none.
fn roll_back(connection: &Connection) -> rusqlite::Result<()> {
  if connection.is_autocommit() {
    return Ok(());
  }
  connection.execute_batch("ROLLBACK")
}

/// Gives the result of a check of a file that SQLite removes when a connection closes. On Windows nobody can look at
/// such a file from then until the last program lets go of it, so this waits for that. A file that stays so is an error.
fn settled(check: impl Fn() -> Result<(), Error>) -> Result<(), Error> {
  let end = Instant::now() + PATIENCE;
  loop {
    match check() {
      Err(Error::Io(error)) if cfg!(windows) && error.kind() == ErrorKind::PermissionDenied && Instant::now() < end => {
        std::thread::sleep(Duration::from_millis(10));
      }
      result => return result,
    }
  }
}

fn trust(connection: &Connection, host: &str, certificate: &str) -> Result<(), Error> {
  connection.execute(
    "INSERT OR REPLACE INTO certificates (host, sha256) VALUES (?1, ?2)",
    [host, certificate],
  )?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  const HOUR: i64 = 60 * 60 * 1000;

  /// The CPU of each average that a span longer than the detail shows.
  fn averages(store: &Store, host: &str) -> Vec<f64> {
    cpus(&store.history(host, 0, 25 * HOUR, 25 * 6).unwrap())
  }

  fn cpu(at: i64, cpu: f64) -> Reading {
    Reading::default().with_at(at).with_cpu(Some(cpu))
  }

  fn cpus(readings: &[Reading]) -> Vec<f64> {
    readings.iter().filter_map(Reading::cpu).collect()
  }

  fn store() -> (tempfile::TempDir, Store) {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(&directory.path().join("nested/history.db")).unwrap();
    (directory, store)
  }

  mod change {
    use super::*;

    mod clean_up {
      use pretty_assertions::assert_eq;
      use rusqlite::hooks::{AuthAction, AuthContext, Authorization, TransactionOperation};

      use super::*;

      /// Lets the connection do nothing that this test turns down.
      fn deny(connection: &mut Connection, is_denied: fn(&AuthAction<'_>) -> bool) {
        connection
          .authorizer(Some(move |context: AuthContext<'_>| {
            if is_denied(&context.action) {
              Authorization::Deny
            } else {
              Authorization::Allow
            }
          }))
          .unwrap();
      }

      fn steps(change: &Change<'_>) -> Vec<&'static str> {
        change.clean_up().into_iter().map(|(step, _)| step).collect()
      }

      #[test]
      fn it_keeps_everyone_out_of_a_change_that_it_cannot_undo() {
        let (_directory, store) = store();
        store.trust("pi", "old").unwrap();
        deny(&mut store.lock().unwrap(), |action| {
          matches!(
            action,
            AuthAction::Transaction {
              operation: TransactionOperation::Rollback
            }
          )
        });
        let change = store.begin().unwrap();
        change.trust("pi", "new").unwrap();
        assert_eq!(steps(&change), ["roll back"]);
        drop(change);
        assert!(store.certificate("pi").is_err());
        assert!(store.trust("nas", "abc").is_err());
        assert!(store.begin().is_err());
        deny(&mut store.connection.lock().unwrap(), |_| false);
        assert_eq!(store.certificate("pi").unwrap().as_deref(), Some("old"));
        assert_eq!(store.certificate("nas").unwrap(), None);
      }

      #[test]
      fn it_names_each_setting_that_it_cannot_restore() {
        let (_directory, store) = store();
        let mut change = store.begin_import("first").unwrap();
        deny(&mut change.connection, |action| {
          matches!(action, AuthAction::Pragma { .. })
        });
        assert_eq!(steps(&change), ["restore `synchronous` in", "restore `fullfsync` in"]);
      }
    }

    mod forget {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_drops_one_host_and_its_certificate() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(1, 1.0)]).unwrap();
        store.record("nas", &[cpu(1, 1.0)]).unwrap();
        store.trust("nas", "abc").unwrap();
        let change = store.begin().unwrap();
        change.forget("nas").unwrap();
        change.commit().unwrap();
        assert_eq!(store.latest("nas").unwrap(), None);
        assert_eq!(store.certificate("nas").unwrap(), None);
        assert_eq!(store.latest("pi").unwrap(), Some(1));
        assert_eq!(averages(&store, "nas"), [0.0; 0]);
        assert_eq!(averages(&store, "pi"), [1.0]);
      }
    }

    mod forget_docs {
      use mako_model::EntryKind;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_forgets_the_docs_of_one_host_and_no_readings() {
        let (_directory, store) = store();
        let hosts = ["nas", "pi"];
        let entry = |host: &str| Entry::new(EntryKind::Changes, 1, 7).with_id(format!("{host}-1"));
        let looked = |host: &str| Looked::default().with_series(host.into()).with_number(1);
        let change = store.begin().unwrap();
        for host in hosts {
          change.keep_look(host, &looked(host), &[entry(host)]).unwrap();
        }
        change.commit().unwrap();
        for host in hosts {
          store.record(host, &[cpu(1, 1.0)]).unwrap();
        }
        let change = store.begin().unwrap();
        change.forget_docs("nas").unwrap();
        change.commit().unwrap();
        let entries = |host| {
          let changes = store.changes(host).unwrap().into_iter();
          changes.map(|(_, entry)| entry).collect::<Vec<_>>()
        };
        assert_eq!(
          (store.looked("nas").unwrap(), entries("nas")),
          (Looked::default(), vec![])
        );
        assert_eq!(
          (store.looked("pi").unwrap(), entries("pi")),
          (looked("pi"), vec![entry("pi")])
        );
        let left: u32 = (store.lock().unwrap())
          .query_row("SELECT count(*) FROM changes", [], |row| row.get(0))
          .unwrap();
        assert_eq!(left, 1);
        for host in hosts {
          assert_eq!(store.latest(host).unwrap(), Some(1));
          assert_eq!(averages(&store, host), [1.0]);
        }
      }
    }

    mod keep_look {
      use mako_model::EntryKind;
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_a_look_and_its_changes_with_the_host() {
        let (directory, store) = store();
        let looked = Looked::default()
          .with_look(Some(Look::new(7, Inventory::default())))
          .with_series("m1".into());
        let entry = |id: &str| Entry::new(EntryKind::Changes, 1, 7).with_id(id.into());
        for (at, found) in [["m1-1", "m1-2"], ["m1-3", "m1-4"]].iter().enumerate() {
          let change = store.begin().unwrap();
          change
            .keep_look("pi", &looked.clone().with_number(at as u32), &found.map(entry))
            .unwrap();
          change.commit().unwrap();
        }
        drop(store);
        let store = Store::open(&directory.path().join("nested/history.db")).unwrap();
        let entries = ["m1-1", "m1-2", "m1-3", "m1-4"].map(entry);
        let change = store.begin().unwrap();
        change.rename("pi", "berry").unwrap();
        change.commit().unwrap();
        assert_eq!(store.looked("pi").unwrap(), Looked::default());
        assert_eq!(store.looked("berry").unwrap(), looked.with_number(1));
        let waiting = store.changes("berry").unwrap();
        let (numbers, waiting): (Vec<i64>, Vec<Entry>) = waiting.into_iter().unzip();
        assert_eq!(waiting, entries);
        store.drop_changes(&[]).unwrap();
        store.drop_changes(&numbers[..3]).unwrap();
        assert_eq!(store.changes("berry").unwrap(), [(numbers[3], entry("m1-4"))]);
        let change = store.begin().unwrap();
        change.forget("berry").unwrap();
        change.commit().unwrap();
        assert_eq!(store.looked("berry").unwrap(), Looked::default());
        assert_eq!(store.changes("berry").unwrap(), []);
        let left: u32 = (store.lock().unwrap())
          .query_row("SELECT count(*) FROM changes", [], |row| row.get(0))
          .unwrap();
        assert_eq!(left, 0);
      }
    }

    mod rename {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_leaves_a_host_that_keeps_its_name() {
        let (_directory, store) = store();
        let looked = Looked::default().with_series("m1".into());
        let entry = Entry::new(mako_model::EntryKind::Changes, 1, 7).with_id("m1-1".into());
        store.record("pi", &[cpu(1, 1.0)]).unwrap();
        store.trust("pi", "abc").unwrap();
        let change = store.begin().unwrap();
        change.keep_look("pi", &looked, std::slice::from_ref(&entry)).unwrap();
        change.rename("pi", "pi").unwrap();
        change.commit().unwrap();
        assert_eq!(store.latest("pi").unwrap(), Some(1));
        assert_eq!(averages(&store, "pi"), [1.0]);
        assert_eq!(store.certificate("pi").unwrap().as_deref(), Some("abc"));
        assert_eq!(store.looked("pi").unwrap(), looked);
        assert_eq!(store.changes("pi").unwrap()[0].1, entry);
      }

      #[test]
      fn it_moves_history_and_the_certificate_over_old_leftovers() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(1, 1.0), cpu(2, 1.0)]).unwrap();
        store.record("berry", &[cpu(1, 9.0), cpu(ROLLUP_MS, 9.0)]).unwrap();
        store.trust("pi", "abc").unwrap();
        let change = store.begin().unwrap();
        change.rename("pi", "berry").unwrap();
        change.commit().unwrap();
        assert_eq!(store.latest("pi").unwrap(), None);
        assert_eq!(store.latest("berry").unwrap(), Some(2));
        assert_eq!(averages(&store, "pi"), [0.0; 0]);
        assert_eq!(averages(&store, "berry"), [1.0]);
        assert_eq!(store.certificate("berry").unwrap().as_deref(), Some("abc"));
        let change = store.begin().unwrap();
        change.distrust("berry").unwrap();
        change.commit().unwrap();
        assert_eq!(store.certificate("berry").unwrap(), None);
      }

      #[test]
      fn it_undoes_everything_when_it_is_dropped() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(1, 1.0)]).unwrap();
        store.record("berry", &[cpu(9, 9.0)]).unwrap();
        store.begin().unwrap().rename("pi", "berry").unwrap();
        assert_eq!(store.latest("pi").unwrap(), Some(1));
        assert_eq!(store.latest("berry").unwrap(), Some(9));
      }
    }
  }

  #[cfg(windows)]
  mod settled {
    use std::{
      cell::{Cell, RefCell},
      fs::{File, OpenOptions},
      os::windows::fs::OpenOptionsExt,
    };

    use pretty_assertions::assert_eq;

    use super::*;

    /// Makes a file and removes it while this still has it open, as another program can have.
    fn removed(path: &Path) -> File {
      const DELETE: u32 = 0x1_0000;
      const DELETE_ON_CLOSE: u32 = 0x400_0000;

      let held = File::create(path).unwrap();
      let mut options = OpenOptions::new();
      drop(
        options
          .access_mode(DELETE)
          .custom_flags(DELETE_ON_CLOSE)
          .open(path)
          .unwrap(),
      );
      held
    }

    #[test]
    fn it_refuses_a_file_that_nobody_can_look_at_for_long() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("history.db");
      let open: fn(&Path) -> Result<(), Error> = |path| Store::open(path).map(drop);
      let ask: fn(&Path) -> Result<(), Error> = |path| Store::has_import(path, "one").map(drop);
      for (file, look) in [("history.db-wal", open), ("history.db-shm", ask)] {
        open(&path).unwrap();
        let held = removed(&folder.path().join(file));
        let result = look(&path);
        assert!(
          matches!(&result, Err(Error::Io(error)) if error.kind() == ErrorKind::PermissionDenied),
          "{file}: {result:?}"
        );
        drop(held);
        look(&path).unwrap();
      }
    }

    #[test]
    fn it_waits_until_a_removed_file_is_gone() {
      let folder = tempfile::tempdir().unwrap();
      let path = folder.path().join("history.db-wal");
      let held = RefCell::new(Some(removed(&path)));
      let looks = Cell::new(0);
      let result = settled(|| {
        looks.set(looks.get() + 1);
        let result = check_private(&path);
        // The other program lets go after the first look.
        held.take();
        result
      });
      assert!(
        matches!(&result, Err(Error::Io(error)) if error.kind() == ErrorKind::NotFound),
        "{result:?}"
      );
      assert_eq!(looks.get(), 2);
    }
  }

  mod store {
    use super::*;

    mod begin_import {
      use pretty_assertions::assert_eq;

      use super::*;

      fn sync(connection: &Connection) -> (i32, bool) {
        let level = connection
          .pragma_query_value(None, "synchronous", |row| row.get(0))
          .unwrap();
        let full = connection
          .pragma_query_value(None, "fullfsync", |row| row.get(0))
          .unwrap();
        (level, full)
      }

      #[test]
      fn it_keeps_the_id_and_the_history_together_and_restores_both_settings() {
        let (folder, store) = store();
        let path = folder.path().join("nested/history.db");
        let before = sync(&store.lock().unwrap());
        assert_eq!(before, (1, false));
        for (id, commit) in [("first", true), ("next", false)] {
          let change = store.begin_import(id).unwrap();
          assert_eq!(sync(&change.connection), (2, cfg!(target_os = "macos")));
          change.trust(id, "abc").unwrap();
          if commit {
            change.commit().unwrap();
          } else {
            drop(change);
          }
          assert_eq!(sync(&store.lock().unwrap()), before);
          assert_eq!(store.certificate(id).unwrap().is_some(), commit);
          assert_eq!(Store::has_import(&path, id).unwrap(), commit);
        }
        assert!(store.begin_import("first").is_err());
        assert_eq!(sync(&store.lock().unwrap()), before);
        store.begin_import("last").unwrap().commit().unwrap();
        drop(store);
        assert!(Store::has_import(&path, "first").unwrap());
        assert!(Store::has_import(&path, "last").unwrap());
      }

      #[test]
      fn it_loses_an_uncommitted_import_after_a_stop() {
        let (folder, store) = store();
        let folder = folder.path().join("nested");
        let change = store.begin_import("first").unwrap();
        change.trust("box", "abc").unwrap();
        for ending in ["", "-wal"] {
          let name = |stem: &str| folder.join(format!("{stem}.db{ending}"));
          std::fs::write(name("after"), std::fs::read(name("history")).unwrap()).unwrap();
          rights::make_private(&name("after")).unwrap();
        }
        let path = folder.join("after.db");
        assert!(!Store::has_import(&path, "first").unwrap());
        assert_eq!(Store::open(&path).unwrap().certificate("box").unwrap(), None);
      }
    }

    mod has_import {
      use std::io::Write;

      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_does_not_guess_when_another_writer_holds_the_history() {
        let (folder, store) = store();
        let _change = store.begin_import("first").unwrap();
        assert!(Store::has_import(&folder.path().join("nested/history.db"), "first").is_err());
      }

      #[test]
      fn it_gives_no_answer_from_a_history_that_others_can_open() {
        let (directory, store) = store();
        store.begin_import("first").unwrap().commit().unwrap();
        let folder = directory.path().join("nested");
        let path = folder.join("history.db");
        // The other two files are there while the store is open.
        for part in ["", "history.db", "history.db-shm", "history.db-wal"] {
          let part = folder.join(part);
          assert!(Store::has_import(&path, "first").unwrap());
          rights::share(&part, "r");
          let before = rights::read(&part).unwrap();
          let result = Store::has_import(&path, "first");
          assert!(matches!(result, Err(Error::Open(_))), "{}: {result:?}", part.display());
          assert_eq!(rights::read(&part).unwrap(), before);
          rights::make_private(&part).unwrap();
        }
      }

      #[test]
      fn it_never_makes_or_repairs_a_history_to_answer() {
        let folder = tempfile::tempdir().unwrap();
        rights::make_private(folder.path()).unwrap();
        let path = folder.path().join("history.db");
        let ask = || Store::has_import(&path, "one");
        assert!(ask().is_err());
        assert!(!path.exists());
        rights::create_file(&path)
          .unwrap()
          .write_all(b"broken history")
          .unwrap();
        assert!(matches!(ask(), Err(Error::Sqlite(_))));
        std::fs::write(&path, "").unwrap();
        let old = Connection::open(&path).unwrap();
        old.execute_batch(include_str!("schema.sql")).unwrap();
        old.pragma_update(None, "user_version", VERSION).unwrap();
        assert!(ask().is_err());
        assert_eq!(
          old
            .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'imports'", [], |row| {
              row.get::<_, i64>(0)
            })
            .unwrap(),
          0
        );
        old.pragma_update(None, "user_version", 9).unwrap();
        assert!(matches!(ask(), Err(Error::Newer(9))));
      }
    }

    mod history {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_averages_readings_into_the_asked_number_of_points() {
        let (_directory, store) = store();
        let readings: Vec<Reading> = (0..60).map(|index| cpu(index * 60_000, index as f64)).collect();
        store.record("pi", &readings).unwrap();
        let history = store.history("pi", 0, HOUR, 6).unwrap();
        assert_eq!(history.len(), 6);
        assert_eq!(history[0].cpu(), Some(4.5));
        assert_eq!(history[0].gpu(), None);
        assert_eq!(history[5].at(), 50 * 60_000);
      }

      #[test]
      fn it_gives_each_metric_in_its_own_place() {
        let (_directory, store) = store();
        let reading = cpu(ROLLUP_MS, 1.0)
          .with_disk(Some(2.0))
          .with_download(Some(3.0))
          .with_gpu(Some(4.0))
          .with_latency(Some(5.0))
          .with_load(Some(6.0))
          .with_memory(Some(7.0))
          .with_upload(Some(8.0));
        store.record("pi", &[reading]).unwrap();
        for hours in [1, 25] {
          let history = store.history("pi", ROLLUP_MS, ROLLUP_MS + hours * HOUR, 1).unwrap();
          assert_eq!(history, [reading], "{hours} hours");
        }
      }

      #[test]
      fn it_gives_no_more_points_than_asked() {
        let (_directory, store) = store();
        store.record("pi", &[0, 10, 20].map(|at| cpu(at, at as f64))).unwrap();
        let points = |to, points| {
          let history = store.history("pi", 0, to, points).unwrap();
          let points = history.iter().map(|reading| (reading.at(), reading.cpu().unwrap()));
          points.collect::<Vec<_>>()
        };
        assert_eq!(points(20, 2), [(0, 0.0), (10, 10.0)]);
        // Two points of 11 ms, since 21 does not divide by two.
        assert_eq!(points(21, 2), [(0, 5.0), (11, 20.0)]);
        assert_eq!(points(21, 0), [(0, 10.0)]);
      }

      #[test]
      fn it_keeps_latency_gaps_in_detail_and_averages() {
        let (_directory, store) = store();
        let readings = [
          cpu(0, 10.0).with_latency(Some(10.0)),
          cpu(1, 20.0),
          cpu(2, 30.0).with_latency(Some(20.0)),
          cpu(ROLLUP_MS, 40.0),
        ];
        store.record("pi", &readings).unwrap();
        assert_eq!(store.history("pi", 0, ROLLUP_MS + 1, ROLLUP_MS + 1).unwrap(), readings);
        for hours in [1, 25] {
          let rows = store.history("pi", 0, hours * HOUR, hours * 6).unwrap();
          assert_eq!(rows, [cpu(0, 20.0).with_latency(Some(15.0)), cpu(ROLLUP_MS, 40.0)]);
        }
      }

      #[test]
      fn it_serves_long_ranges_after_the_detail_is_pruned() {
        let (_directory, store) = store();
        store
          .record("pi", &[cpu(HOUR, 10.0), cpu(HOUR + 1000, 30.0), cpu(100 * HOUR, 50.0)])
          .unwrap();
        let detail = || cpus(&store.history("pi", 0, 24 * HOUR, 24 * 60 * 60).unwrap());
        let long = || cpus(&store.history("pi", 0, 168 * HOUR, 168).unwrap());
        assert_eq!(detail(), [10.0, 30.0]);
        store.prune(100 * HOUR, Duration::from_secs(30 * 24 * 60 * 60)).unwrap();
        assert_eq!(detail(), [0.0; 0]);
        assert_eq!(long(), [20.0, 50.0]);
        store.prune(100 * HOUR, Duration::from_secs(60 * 60)).unwrap();
        assert_eq!(long(), [50.0]);
      }
    }

    mod import {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_clears_old_detail_also_when_it_keeps_no_reading() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(0, 1.0), cpu(99 * HOUR, 2.0)]).unwrap();
        store
          .import("pi", &[cpu(HOUR, 3.0)], 100 * HOUR, Duration::from_secs(24 * 60 * 60))
          .unwrap();
        assert_eq!(cpus(&store.history("pi", 0, 24 * HOUR, 24).unwrap()), [0.0; 0]);
        assert_eq!(store.latest("pi").unwrap(), Some(99 * HOUR));
        assert_eq!(averages(&store, "pi"), [1.0]);
      }

      #[test]
      fn it_keeps_local_latency_even_after_pruning_the_detail() {
        let (_directory, store) = store();
        let keep = Duration::from_secs(7 * 24 * 60 * 60);
        store.record("pi", &[cpu(0, 1.0).with_latency(Some(12.0))]).unwrap();
        store.import("pi", &[cpu(0, 2.0)], HOUR, keep).unwrap();
        assert_eq!(
          store.history("pi", 0, HOUR, 1).unwrap(),
          [cpu(0, 2.0).with_latency(Some(12.0))]
        );
        store.prune(72 * HOUR, keep).unwrap();
        store.import("pi", &[cpu(0, 3.0)], 72 * HOUR, keep).unwrap();
        assert_eq!(
          store.history("pi", 0, 72 * HOUR, 1).unwrap(),
          [cpu(0, 3.0).with_latency(Some(12.0))]
        );
      }

      #[test]
      fn it_keeps_no_more_of_90_days_than_a_limit_of_seven_allows() {
        let (_directory, store) = store();
        let now = 90 * 24 * HOUR;
        let readings: Vec<Reading> = (0..90 * 24).map(|hour| cpu(hour * HOUR + 60_000, 5.0)).collect();
        let keep = Duration::from_secs(7 * 24 * 60 * 60);
        store.import("pi", &readings, now, keep).unwrap();
        let kept = |from, to| store.history("pi", from, to, (to - from) / HOUR).unwrap();
        let averages = kept(0, now);
        assert_eq!((averages.len(), averages[0].at()), (7 * 24, now - 7 * 24 * HOUR));
        assert_eq!(kept(now - 72 * HOUR, now - 49 * HOUR), []);
        assert_eq!(kept(now - 48 * HOUR, now - 25 * HOUR).len(), 23);
        store.prune(now, keep).unwrap();
        assert_eq!(kept(0, now), averages);
      }
    }

    mod keep_files {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_keeps_them_only_over_what_the_caller_saw() {
        let (_directory, store) = store();
        assert!(store.keep_files("pi", "", "A").unwrap());
        assert!(store.keep_files("pi", "A", "B").unwrap());
        assert!(!store.keep_files("pi", "A", "C").unwrap());
        assert!(!store.keep_files("pi", "", "C").unwrap());
        assert_eq!(store.files("pi").unwrap(), "B");
      }
    }

    mod latest {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_gives_the_newest_average_once_the_detail_is_pruned() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(HOUR, 10.0), cpu(HOUR + 1000, 30.0)]).unwrap();
        assert_eq!(store.latest("pi").unwrap(), Some(HOUR + 1000));
        store.prune(100 * HOUR, Duration::from_secs(30 * 24 * 60 * 60)).unwrap();
        assert_eq!(store.latest("pi").unwrap(), Some(HOUR));
        assert_eq!(store.latest("nas").unwrap(), None);
      }

      #[test]
      fn it_passes_over_readings_from_the_future_and_keeps_them() {
        let (_directory, store) = store();
        let now = mako_model::now();
        let future = now + HOUR;
        store.record("pi", &[cpu(future, 1.0), cpu(i64::MAX / 2, 1.0)]).unwrap();
        assert_eq!(store.latest("pi").unwrap(), None);
        // Two clocks can be a little apart.
        for at in [now - 30 * 24 * HOUR, now - HOUR, now + 60_000] {
          store.record("pi", &[cpu(at, 2.0)]).unwrap();
          assert_eq!(store.latest("pi").unwrap(), Some(at));
        }
        assert_eq!(store.history("pi", future, future + 1, 1).unwrap().len(), 1);
      }
    }

    mod looked {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_reads_a_look_from_before_mako_kept_the_ports() {
        let (directory, store) = store();
        // As Mako 26.12.3 wrote it.
        let old = r#"{"baseline":null,"look":null,"number":7,"origin":"agent pi.lan","series":"m1","shown":null}"#;
        (store.lock().unwrap())
          .execute("INSERT INTO docs (host, looked) VALUES ('pi', ?1)", [old])
          .unwrap();
        drop(store);
        let store = Store::open(&directory.path().join("nested/history.db")).unwrap();
        let looked = store.looked("pi").unwrap();
        assert_eq!((looked.series().as_str(), looked.number()), ("m1", 7));
        assert_eq!(looked.ports(), &None);
      }
    }

    mod open {
      use mako_files::rights::share;
      use pretty_assertions::assert_eq;

      use super::*;

      fn is_private(path: &Path) -> bool {
        let rights = rights::read(path).unwrap();
        rights.is_own && !rights.is_read_by_others && !rights.is_written_by_others
      }

      #[test]
      fn it_adds_latency_once_and_still_accepts_writes_from_26_12_3() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(include_str!("schema.sql")).unwrap();
        old.pragma_update(None, "user_version", 1).unwrap();
        let write = |value| {
          old
            .execute(
              "INSERT OR REPLACE INTO readings (host, at, cpu, disk, download, gpu, load, memory, upload)
            VALUES ('pi', 0, ?1, NULL, NULL, NULL, NULL, NULL, NULL)",
              [value],
            )
            .unwrap();
          old.execute("INSERT OR REPLACE INTO rollups (host, at, cpu, disk, download, gpu, load, memory, upload)
            SELECT host, at / 600000 * 600000, avg(cpu), avg(disk), avg(download), avg(gpu), avg(load), avg(memory), avg(upload)
            FROM readings WHERE host = 'pi' GROUP BY at / 600000", []).unwrap();
        };
        write(5.0);
        old
          .execute_batch("BEGIN; ALTER TABLE readings ADD COLUMN latency REAL; ROLLBACK")
          .unwrap();
        for value in [5.0, 6.0] {
          let store = Store::open(&path).unwrap();
          for hours in [1, 25] {
            assert_eq!(store.history("pi", 0, hours * HOUR, 1).unwrap(), [cpu(0, value)]);
          }
          write(6.0);
        }
        let store = Store::open(&path).unwrap();
        let measured = cpu(0, 7.0).with_latency(Some(9.0));
        store.record("pi", &[measured]).unwrap();
        assert_eq!(store.history("pi", 0, 25 * HOUR, 1).unwrap(), [measured]);
      }

      #[test]
      fn it_adds_what_a_database_of_26_12_2_lacks() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.db");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(include_str!("schema.sql")).unwrap();
        old.pragma_update(None, "user_version", 1).unwrap();
        old
          .execute("INSERT INTO readings (host, at, cpu) VALUES ('pi', 7, 5.0)", [])
          .unwrap();
        // What Mako does first when it opens it, until the power goes.
        old.execute_batch("PRAGMA journal_mode = WAL; BEGIN IMMEDIATE").unwrap();
        old.execute_batch(include_str!("docs.sql")).unwrap();
        // SQLite builds the shared memory again from the log. Windows copies no file that another handle locked, but
        // reads the parts that hold no lock.
        for ending in ["", "-wal"] {
          let name = |stem: &str| directory.path().join(format!("{stem}.db{ending}"));
          std::fs::write(name("after"), std::fs::read(name("history")).unwrap()).unwrap();
        }
        let store = Store::open(&directory.path().join("after.db")).unwrap();
        assert_eq!(store.latest("pi").unwrap(), Some(7));
        let change = store.begin().unwrap();
        change.keep_look("pi", &Looked::default().with_number(3), &[]).unwrap();
        change.commit().unwrap();
        assert_eq!(store.looked("pi").unwrap().number(), 3);
      }

      #[test]
      fn it_keeps_history_across_restarts_and_refuses_newer_files() {
        let (directory, store) = store();
        store.record("pi", &[cpu(1, 1.0)]).unwrap();
        drop(store);
        let path = directory.path().join("nested/history.db");
        assert!(Store::open(&path).unwrap().latest("pi").unwrap().is_some());
        Connection::open(&path)
          .unwrap()
          .pragma_update(None, "user_version", 9)
          .unwrap();
        assert!(matches!(Store::open(&path), Err(Error::Newer(9))));
      }

      #[test]
      fn it_keeps_others_out_of_a_new_history_and_of_an_open_one() {
        let directory = tempfile::tempdir().unwrap();
        share(directory.path(), "rw");
        let folder = directory.path().join("mako");
        let files = ["history.db", "history.db-shm", "history.db-wal"];
        let is_closed = || {
          let mut names: Vec<_> = (folder.read_dir().unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
          names.sort();
          assert_eq!(names, files);
          for path in files.map(|name| folder.join(name)).iter().chain([&folder]) {
            assert!(is_private(path), "{}", path.display());
          }
        };
        let store = Store::open(&folder.join("history.db")).unwrap();
        store.record("pi", &[cpu(1, 1.0)]).unwrap();
        is_closed();
        share(&folder, "rw");
        for file in files {
          share(&folder.join(file), "rw");
        }
        let again = Store::open(&folder.join("history.db")).unwrap();
        is_closed();
        assert_eq!(again.latest("pi").unwrap(), Some(1));
      }

      #[test]
      fn it_leaves_a_history_that_mako_26_12_2_still_opens() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("history.db");
        for before in [None, Some(2)] {
          if let Some(version) = before {
            Connection::open(&path)
              .unwrap()
              .pragma_update(None, "user_version", version)
              .unwrap();
          }
          let store = Store::open(&path).unwrap();
          let change = store.begin().unwrap();
          change.keep_look("pi", &Looked::default().with_number(3), &[]).unwrap();
          change.commit().unwrap();
          drop(store);
          // Mako 26.12.2 opens only a history at version 1.
          let version: u32 = Connection::open(&path)
            .unwrap()
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
          assert_eq!(version, 1, "{before:?}");
          assert_eq!(Store::open(&path).unwrap().looked("pi").unwrap().number(), 3);
        }
      }

      #[cfg(unix)]
      #[test]
      fn it_refuses_what_it_cannot_close() {
        // Root owns this folder and may write there, so it closes nothing in it.
        if rights::read(Path::new("/")).unwrap().is_own {
          return;
        }
        let result = Store::open(Path::new("/history.db"));
        assert!(matches!(result, Err(Error::Open(_))));
      }
    }

    mod record {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_works_out_each_average_of_readings_in_any_order() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(0, 1.0), cpu(3 * ROLLUP_MS, 1.0)]).unwrap();
        let readings = [
          cpu(2 * ROLLUP_MS, 5.0),
          cpu(3 * ROLLUP_MS, 7.0),
          cpu(0, 3.0),
          cpu(ROLLUP_MS, 4.0),
        ];
        store.record("pi", &readings).unwrap();
        assert_eq!(averages(&store, "pi"), [3.0, 4.0, 5.0, 7.0]);
        store.record("pi", &[]).unwrap();
        assert_eq!(averages(&store, "pi"), [3.0, 4.0, 5.0, 7.0]);
      }

      #[test]
      fn it_works_out_the_average_again_when_a_reading_changes() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(0, 10.0), cpu(1000, 30.0)]).unwrap();
        store.record("pi", &[cpu(1000, 50.0)]).unwrap();
        assert_eq!(cpus(&store.history("pi", 0, 2000, 2).unwrap()), [10.0, 50.0]);
        assert_eq!(averages(&store, "pi"), [30.0]);
      }
    }
  }
}
