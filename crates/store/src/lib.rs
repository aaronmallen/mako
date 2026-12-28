use std::{
  path::Path,
  sync::{Mutex, MutexGuard},
  time::Duration,
};

use mako_model::Reading;
use rusqlite::{Connection, OptionalExtension, Row, named_params, params};

const DETAIL_MS: i64 = 48 * 60 * 60 * 1000;
const ROLLUP_MS: i64 = 10 * 60 * 1000;

/// Changes to what is kept for hosts that happen together. Dropping it before `commit` undoes them all.
pub struct Change<'store> {
  connection: MutexGuard<'store, Connection>,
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

  pub fn forget(&self, host: &str) -> Result<(), Error> {
    for table in ["certificates", "readings", "rollups"] {
      self
        .connection
        .execute(&format!("DELETE FROM {table} WHERE host = ?1"), [host])?;
    }
    Ok(())
  }

  /// Moves everything kept for one host to another name, over whatever that name held.
  pub fn rename(&self, from: &str, to: &str) -> Result<(), Error> {
    self.forget(to)?;
    for table in ["certificates", "readings", "rollups"] {
      self
        .connection
        .execute(&format!("UPDATE {table} SET host = ?2 WHERE host = ?1"), [from, to])?;
    }
    Ok(())
  }

  pub fn trust(&self, host: &str, certificate: &str) -> Result<(), Error> {
    trust(&self.connection, host, certificate)
  }
}

impl Drop for Change<'_> {
  fn drop(&mut self) {
    // A commit that worked leaves nothing to undo.
    if !self.connection.is_autocommit() {
      let _ = self.connection.execute_batch("ROLLBACK");
    }
  }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
  #[error("cannot create the history folder: {0}")]
  Io(#[from] std::io::Error),
  #[error("this history was written by a newer Mako (version {0})")]
  Newer(i64),
  #[error("history database: {0}")]
  Sqlite(#[from] rusqlite::Error),
}

pub struct Store {
  connection: Mutex<Connection>,
}

impl Store {
  pub fn open(path: &Path) -> Result<Self, Error> {
    if let Some(parent) = path.parent() {
      std::fs::create_dir_all(parent)?;
    }
    let mut connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(5))?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    let transaction = connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    match transaction.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))? {
      0 => {
        transaction.execute_batch(include_str!("schema.sql"))?;
        transaction.pragma_update(None, "user_version", 1)?;
      }
      1 => {}
      newer => return Err(Error::Newer(newer)),
    }
    transaction.commit()?;
    Ok(Self {
      connection: Mutex::new(connection),
    })
  }

  /// Waits for its turn to write, so a database that is locked fails here, before anything changed.
  pub fn begin(&self) -> Result<Change<'_>, Error> {
    let connection = self.lock();
    connection.execute_batch("BEGIN IMMEDIATE")?;
    Ok(Change {
      connection,
    })
  }

  pub fn certificate(&self, host: &str) -> Result<Option<String>, Error> {
    Ok(
      self
        .lock()
        .query_row("SELECT sha256 FROM certificates WHERE host = ?1", [host], |row| {
          row.get(0)
        })
        .optional()?,
    )
  }

  pub fn history(&self, host: &str, from: i64, to: i64, points: i64) -> Result<Vec<Reading>, Error> {
    let bucket = ((to - from) / points.max(1)).max(1);
    let table = if to - from > DETAIL_MS / 2 {
      "rollups"
    } else {
      "readings"
    };
    let connection = self.lock();
    let mut statement = connection.prepare_cached(&format!(
      "SELECT (at - :from) / :bucket * :bucket + :from AS bucket_at, avg(cpu), avg(disk), avg(download), avg(gpu),
              avg(load), avg(memory), avg(upload)
         FROM {table}
        WHERE host = :host AND at >= :from AND at <= :to
        GROUP BY bucket_at
        ORDER BY bucket_at"
    ))?;
    let rows = statement.query_map(
      named_params! {":bucket": bucket, ":from": from, ":host": host, ":to": to},
      read,
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
  }

  pub fn latest(&self, host: &str) -> Result<Option<i64>, Error> {
    Ok(
      self
        .lock()
        .query_row("SELECT max(at) FROM readings WHERE host = ?1", [host], |row| row.get(0))?,
    )
  }

  pub fn prune(&self, now: i64, keep: Duration) -> Result<(), Error> {
    let connection = self.lock();
    let detail = (now - DETAIL_MS) / ROLLUP_MS * ROLLUP_MS;
    connection.execute("DELETE FROM readings WHERE at < ?1", [detail])?;
    connection.execute("DELETE FROM rollups WHERE at < ?1", [now - keep.as_millis() as i64])?;
    Ok(())
  }

  pub fn record(&self, host: &str, readings: &[Reading]) -> Result<(), Error> {
    let (Some(first), Some(last)) = (
      readings.iter().map(Reading::at).min(),
      readings.iter().map(Reading::at).max(),
    ) else {
      return Ok(());
    };
    let mut connection = self.lock();
    let transaction = connection.transaction()?;
    {
      let mut insert = transaction.prepare_cached(
        "INSERT OR REPLACE INTO readings (host, at, cpu, disk, download, gpu, load, memory, upload)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
      )?;
      for reading in readings {
        insert.execute(params![
          host,
          reading.at(),
          reading.cpu(),
          reading.disk(),
          reading.download(),
          reading.gpu(),
          reading.load(),
          reading.memory(),
          reading.upload(),
        ])?;
      }
    }
    transaction.execute(
      "INSERT OR REPLACE INTO rollups (host, at, cpu, disk, download, gpu, load, memory, upload)
       SELECT host, at / :size * :size, avg(cpu), avg(disk), avg(download), avg(gpu), avg(load), avg(memory), avg(upload)
         FROM readings
        WHERE host = :host AND at >= :first / :size * :size AND at < (:last / :size + 1) * :size
        GROUP BY at / :size",
      named_params! {":first": first, ":host": host, ":last": last, ":size": ROLLUP_MS},
    )?;
    Ok(transaction.commit()?)
  }

  pub fn trust(&self, host: &str, certificate: &str) -> Result<(), Error> {
    trust(&self.lock(), host, certificate)
  }

  fn lock(&self) -> MutexGuard<'_, Connection> {
    self.connection.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
  }
}

fn read(row: &Row<'_>) -> rusqlite::Result<Reading> {
  Ok(
    Reading::default()
      .with_at(row.get(0)?)
      .with_cpu(row.get(1)?)
      .with_disk(row.get(2)?)
      .with_download(row.get(3)?)
      .with_gpu(row.get(4)?)
      .with_load(row.get(5)?)
      .with_memory(row.get(6)?)
      .with_upload(row.get(7)?),
  )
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

  mod store {
    use super::*;

    fn cpu(at: i64, cpu: f64) -> Reading {
      Reading::default().with_at(at).with_cpu(Some(cpu))
    }

    fn store() -> (tempfile::TempDir, Store) {
      let directory = tempfile::tempdir().unwrap();
      let store = Store::open(&directory.path().join("nested/history.db")).unwrap();
      (directory, store)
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
      fn it_serves_long_ranges_after_the_detail_is_pruned() {
        let (_directory, store) = store();
        store
          .record("pi", &[cpu(HOUR, 10.0), cpu(HOUR + 1000, 30.0), cpu(100 * HOUR, 50.0)])
          .unwrap();
        store.prune(100 * HOUR, Duration::from_secs(30 * 24 * 60 * 60)).unwrap();
        let history = store.history("pi", 0, 168 * HOUR, 168).unwrap();
        assert_eq!(
          history.iter().filter_map(Reading::cpu).collect::<Vec<_>>(),
          [20.0, 50.0]
        );
        store.prune(100 * HOUR, Duration::from_secs(60 * 60)).unwrap();
        assert_eq!(store.history("pi", 0, 168 * HOUR, 168).unwrap().len(), 1);
      }
    }

    mod open {
      use super::*;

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
    }

    mod rename {
      use pretty_assertions::assert_eq;

      use super::*;

      #[test]
      fn it_moves_history_and_the_certificate_over_old_leftovers() {
        let (_directory, store) = store();
        store.record("pi", &[cpu(1, 1.0), cpu(2, 1.0)]).unwrap();
        store.record("berry", &[cpu(1, 9.0), cpu(9, 9.0)]).unwrap();
        store.trust("pi", "abc").unwrap();
        let change = store.begin().unwrap();
        change.rename("pi", "berry").unwrap();
        change.commit().unwrap();
        assert_eq!(store.latest("pi").unwrap(), None);
        assert_eq!(store.latest("berry").unwrap(), Some(2));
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
}
